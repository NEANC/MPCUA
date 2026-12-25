//! ZIP 只解压到全新的暂存目录，检查完成后才允许进入安装事务。
#[cfg(test)]
pub(crate) mod tests;
use crate::{Error, Project, Result, version};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};
use zip::ZipArchive;

/// 拒绝 Windows 设备名、短路径别名、文件流、路径穿越和运行目录覆盖。
pub(crate) fn safe_path(name: &str) -> Result<()> {
    for part in name.split('/') {
        let base = part
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        let device = matches!(
            base.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || ["COM", "LPT"].iter().any(|p| {
            base.strip_prefix(p)
                .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
        });
        if part.is_empty()
            || part.ends_with([' ', '.'])
            || device
            || part
                .chars()
                .any(|c| c.is_control() || "\\:*?\"<>|".contains(c))
            // 8.3 别名的主文件名最多八个字符。长资源名中的波浪号可用于表示范围。
            || (base.chars().count() <= 8 && base.as_bytes().windows(2)
                .any(|w| w[0] == b'~' && w[1].is_ascii_digit()))
            || part.eq_ignore_ascii_case(".maa-updater")
        {
            return Err(Error::new(7, "路径包含越界、系统保留名或无效字符"));
        }
    }
    Ok(())
}

/// 判断用户配置目录，包内默认配置不得覆盖本地设置。
pub(crate) fn config(name: &str) -> bool {
    name.split('/')
        .next()
        .is_some_and(|n| n.eq_ignore_ascii_case("config"))
}

/// ZIP 文件和增量删除项遵守同一套用户数据保护规则。
fn protected(name: &str) -> bool {
    let root = name.split('/').next().unwrap_or_default();
    config(name)
        || ["debug", "logs", "MaaAshArmsUpdater.exe"]
            .iter()
            .any(|s| root.eq_ignore_ascii_case(s))
}

/// 检查可用空间，未知时不启动文件替换。
pub(crate) fn space(dir: &Path, needed: u64) -> Result<()> {
    if fs2::available_space(dir).is_ok_and(|free| free >= needed) {
        Ok(())
    } else {
        Err(Error::new(8, "空间不足或无法查询剩余空间"))
    }
}

/// 读取 PE 的机器类型，不加载代码。
pub(crate) fn x64(path: &Path) -> io::Result<bool> {
    let mut f = File::open(path)?;
    let mut header = [0; 64];
    f.read_exact(&mut header)?;
    if &header[..2] != b"MZ" {
        return Ok(false);
    }
    let offset = u32::from_le_bytes(header[60..64].try_into().unwrap());
    f.seek(SeekFrom::Start(u64::from(offset)))?;
    let mut pe = [0; 6];
    f.read_exact(&mut pe)?;
    Ok(pe == *b"PE\0\0\x64\x86")
}

/// 核对原始中央目录的条目数，zip 的按名称索引会覆盖同名记录。
fn unique_records(path: &Path, archive: &ZipArchive<File>) -> io::Result<bool> {
    let mut f = io::BufReader::new(File::open(path)?);
    f.seek(SeekFrom::Start(archive.central_directory_start()))?;
    let mut header = [0; 46];
    for _ in 0..archive.len() {
        f.read_exact(&mut header)?;
        if &header[..4] != b"PK\x01\x02" {
            return Ok(false);
        }
        let skip = [28, 30, 32]
            .into_iter()
            .map(|i| i64::from(u16::from_le_bytes([header[i], header[i + 1]])))
            .sum();
        f.seek_relative(skip)?;
    }
    f.read_exact(&mut header[..4])?;
    Ok(&header[..4] != b"PK\x01\x02")
}

/// 校验已解压项目的身份、版本、入口和附带的更新器。
pub(crate) fn check_tree(dest: &Path, p: &Project, tag: &str) -> Result<()> {
    let invalid = || Error::new(7, "项目、版本、客户端或平台不匹配");
    let new = Project::load(dest).map_err(|_| invalid())?;
    let entry = p.require_entry()?;
    if !p.project.eq_ignore_ascii_case(&new.project)
        || new.entry != Some(entry)
        || version::parse(&new.current_version).map_err(|_| invalid())? != version::parse(tag)?
        || !x64(&dest.join(entry)).unwrap_or(false)
    {
        return Err(invalid());
    }
    for file in ["MaaUpdater.exe", "MaaFramework.dll"] {
        let path = dest.join(file);
        if path.exists() && !x64(&path).unwrap_or(false) {
            return Err(invalid());
        }
    }
    if entry == crate::project::ASH_ARMS_ENTRY
        && (!dest.join("resource").is_dir()
            || !dest.join("agent/main.py").is_file()
            || !x64(&dest.join("maafw/MaaFramework.dll")).unwrap_or(false)
            || !x64(&dest.join("python/python.exe")).unwrap_or(false))
    {
        return Err(Error::new(
            7,
            "MaaAshArms 缺少任务资源、脚本或 x64 运行环境，请使用 GitHub 全量包",
        ));
    }
    Ok(())
}

/// 全量包必须独立包含完整项目，不能把增量清单当作发行文件安装。
pub fn unpack(path: &Path, dest: &Path, p: &Project, tag: &str) -> Result<Vec<String>> {
    let files = extract(path, dest)?;
    if files.iter().any(|s| s.eq_ignore_ascii_case("changes.json")) {
        return Err(Error::new(7, "全量包中包含增量清单，已停止安装"));
    }
    check_tree(dest, p, tag)?;
    Ok(files)
}

/// 检查 ZIP，再在全新目录中逐项解压及校验 CRC，返回可安装文件。
fn extract(path: &Path, dest: &Path) -> Result<Vec<String>> {
    let invalid = || Error::new(7, "ZIP 损坏、条目重复或包含链接");
    let disk = || Error::new(8, "无法写入暂存目录");
    let mut archive =
        ZipArchive::new(File::open(path).map_err(|_| invalid())?).map_err(|_| invalid())?;
    if !unique_records(path, &archive).unwrap_or(false) {
        return Err(invalid());
    }
    let mut names = HashSet::new();
    let mut total = 0u64;
    for i in 0..archive.len() {
        let f = archive.by_index_raw(i).map_err(|_| invalid())?;
        let name = f.name().strip_suffix('/').unwrap_or(f.name());
        safe_path(name)?;
        if f.is_symlink() || f.encrypted() || !names.insert(name.to_lowercase()) {
            return Err(invalid());
        }
        total = total.checked_add(f.size()).ok_or_else(invalid)?;
    }
    fs::create_dir(dest).map_err(|_| disk())?;
    space(dest, total)?;
    let mut files = vec![];
    for i in 0..archive.len() {
        let mut f = archive.by_index(i).map_err(|_| invalid())?;
        let name = f.name().to_owned();
        if f.is_dir() {
            continue;
        }
        let size = f.size();
        let mut input = (&mut f).take(size.saturating_add(1));
        let count = if protected(&name) {
            io::copy(&mut input, &mut io::sink())
        } else {
            let out = dest.join(&name);
            fs::create_dir_all(out.parent().unwrap()).map_err(|_| disk())?;
            let mut file = File::create_new(out).map_err(|_| disk())?;
            files.push(name);
            io::copy(&mut input, &mut file)
        };
        if count.map_err(|_| invalid())? != size {
            return Err(invalid());
        }
    }
    Ok(files)
}

#[derive(serde::Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Changes {
    added: Vec<String>,
    modified: Vec<String>,
    deleted: Vec<String>,
    added_dir: Vec<String>,
    deleted_dir: Vec<String>,
}

pub(crate) struct Delta {
    pub deleted: Vec<String>,
    pub directories: BTreeMap<String, bool>,
}

/// 核对所有路径及增改文件集合，未通过前不接触安装目录中的文件。
pub(crate) fn unpack_incremental(
    path: &Path,
    dest: &Path,
    p: &Project,
    tag: &str,
) -> Result<(Vec<String>, Delta)> {
    let invalid = || {
        Error::new(
            7,
            "增量包的 changes.json 缺失、冲突或与文件不符，请使用 GitHub 全量包",
        )
    };
    let mut files = extract(path, dest)?;
    let file = File::open(dest.join("changes.json")).map_err(|_| invalid())?;
    let mut changes: Changes =
        serde_json::from_reader(io::BufReader::new(file)).map_err(|_| invalid())?;
    files.retain(|name| name != "changes.json");
    let mut seen = HashSet::new();
    changes.added.append(&mut changes.modified);
    for list in [
        &mut changes.added,
        &mut changes.deleted,
        &mut changes.added_dir,
        &mut changes.deleted_dir,
    ] {
        for name in list.iter() {
            safe_path(name)?;
            if name.eq_ignore_ascii_case("changes.json") || !seen.insert(name.to_lowercase()) {
                return Err(invalid());
            }
        }
        list.retain(|name| !protected(name));
    }
    files.sort_unstable();
    changes.added.sort_unstable();
    if files != changes.added {
        return Err(invalid());
    }
    let mut directories = BTreeMap::new();
    let mut blocked: HashSet<_> = files
        .iter()
        .chain(&changes.deleted)
        .chain(&changes.deleted_dir)
        .map(|n| n.to_lowercase())
        .collect();
    blocked.insert("changes.json".into());
    for name in files.iter().chain(&changes.added_dir) {
        let mut child = name.as_str();
        while let Some((parent, _)) = child.rsplit_once('/') {
            if blocked.contains(&parent.to_lowercase()) {
                return Err(invalid());
            }
            directories.insert(parent.to_owned(), true);
            child = parent;
        }
    }
    directories.extend(changes.added_dir.into_iter().map(|n| (n, true)));
    directories.extend(changes.deleted_dir.into_iter().map(|n| (n, false)));
    let new = Project::load_with_interface(&p.root, &dest.join("interface.json"))
        .map_err(|_| invalid())?;
    if !new.project.eq_ignore_ascii_case(&p.project)
        || new.entry != p.entry
        || version::parse(&new.current_version).map_err(|_| invalid())? != version::parse(tag)?
    {
        return Err(Error::new(7, "增量包项目或目标版本不匹配"));
    }
    Ok((
        files,
        Delta {
            deleted: changes.deleted,
            directories,
        },
    ))
}
