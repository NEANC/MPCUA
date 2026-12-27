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
            || part.eq_ignore_ascii_case(".mpcua")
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

/// 日志、调试数据和本地配置不随发行包替换。
pub(crate) fn protected(name: &str) -> bool {
    config(name)
        || matches!(
            name.split('/')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str(),
            "log" | "logs" | "debug"
        )
}

/// 检查可用空间，未知时不启动文件替换。
pub(crate) fn space(dir: &Path, needed: u64) -> Result<()> {
    if fs2::available_space(dir).is_ok_and(|free| free >= needed) {
        Ok(())
    } else {
        Err(Error::new(8, "空间不足或无法查询剩余空间"))
    }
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

/// 在独立目录中确认完整项目，切换前由安装器另行核对用户所选客户端。
pub(crate) fn inspect(dest: &Path, p: &Project, tag: &str) -> Result<Project> {
    let invalid = || Error::new(7, "整包的项目、版本、客户端或平台不匹配");
    let new = Project::load(dest).map_err(|_| invalid())?;
    let entry = new.require_entry().map_err(|_| invalid())?;
    if !p.project.eq_ignore_ascii_case(&new.project)
        || version::parse(&new.current_version).map_err(|_| invalid())? != version::parse(tag)?
        || new.architecture.as_deref() != Some("x64")
        || crate::project::pe_architecture(&dest.join(entry)).as_deref() != Some("x64")
    {
        return Err(invalid());
    }
    for file in ["MaaUpdater.exe", "MaaFramework.dll"] {
        let path = dest.join(file);
        if path.exists() && crate::project::pe_architecture(&path).as_deref() != Some("x64") {
            return Err(invalid());
        }
    }
    Ok(new)
}

/// 供自动更新使用，未经用户选择的整包只能匹配当前客户端。
pub fn unpack(path: &Path, dest: &Path, p: &Project, tag: &str) -> Result<Vec<String>> {
    let files = extract(path, dest)?;
    let new = inspect(dest, p, tag)?;
    if new.client != p.client {
        return Err(Error::new(7, "整包客户端与当前安装不符"));
    }
    Ok(files)
}

/// 检查 ZIP，再在全新目录中逐项解压及校验 CRC，返回发行文件清单。
pub(crate) fn extract(path: &Path, dest: &Path) -> Result<Vec<String>> {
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
    // 只有整个发行包共享一层外壳且该层含 PI 时，才能安全去掉这层目录。
    let wrapped = !names.contains("interface.json")
        && !names.contains("changes.json")
        && names
            .iter()
            .filter_map(|s| s.strip_suffix("/interface.json"))
            .any(|root| {
                !root.contains('/')
                    && names
                        .iter()
                        .all(|n| n == root || n.split_once('/').is_some_and(|(dir, _)| dir == root))
            });
    fs::create_dir(dest).map_err(|_| disk())?;
    space(dest, total)?;
    let mut files = vec![];
    for i in 0..archive.len() {
        let mut f = archive.by_index(i).map_err(|_| invalid())?;
        if f.is_dir() {
            continue;
        }
        let name = if wrapped {
            f.name().split_once('/').ok_or_else(invalid)?.1
        } else {
            f.name()
        }
        .to_owned();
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
