//! 整包只解压到全新的暂存目录，检查完成后才允许进入安装事务。
#[cfg(test)]
pub(crate) mod tests;
use crate::{Error, Project, Result, version};
use std::{
    collections::HashSet,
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
    let invalid = || Error::new(7, "整包的项目、版本、客户端或平台不匹配");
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
            "MaaAshArms 整包缺少任务资源、脚本或 x64 运行环境",
        ));
    }
    Ok(())
}

/// 检查 ZIP，再在全新目录中逐项解压及校验 CRC，返回发行文件清单。
pub fn unpack(path: &Path, dest: &Path, p: &Project, tag: &str) -> Result<Vec<String>> {
    let invalid = || Error::new(7, "整包 ZIP 损坏、条目重复或包含链接");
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
        let root = name.split('/').next().unwrap_or_default();
        let count = if config(&name)
            || root.eq_ignore_ascii_case("debug")
            || root.eq_ignore_ascii_case("logs")
            || root.eq_ignore_ascii_case("MaaAshArmsUpdater.exe")
        {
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
    check_tree(dest, p, tag)?;
    Ok(files)
}
