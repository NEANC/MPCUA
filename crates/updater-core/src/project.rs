use crate::{Error, Result, clean};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(windows)]
mod identity;

#[derive(Deserialize)]
struct Pi {
    interface_version: u32,
    name: String,
    version: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    github: String,
    mirrorchyan_rid: Option<String>,
    mirrorchyan_multiplatform: Option<bool>,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Project {
    pub root: PathBuf,
    pub interface_version: u32,
    pub project: String,
    pub label: String,
    pub current_version: String,
    pub declared_repo: String,
    pub repo: String,
    pub entry: Option<String>,
    pub client: Option<String>,
    pub architecture: Option<String>,
    pub reason: Option<String>,
    pub cli_paths: Vec<String>,
    pub adapted: bool,
    pub rid: Option<String>,
    pub multiplatform: Option<bool>,
    pub mirror_enabled: bool,
}

/// 只接受 GitHub 仓库定位符，不能通过 PI 指定 API 主机或凭据。
fn repository(value: &str) -> String {
    let s = value.trim().trim_end_matches('/');
    let s = s.strip_prefix("https://github.com/").unwrap_or(s);
    let s = s.strip_suffix(".git").unwrap_or(s);
    let parts: Vec<_> = s.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|p| {
            matches!(*p, "" | "." | "..")
                || !p
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
        })
    {
        return String::new();
    }
    s.to_owned()
}

/// 正常识别和同版本修复共用声明仓库，只有官方 M9A 按客户端分仓。
pub(crate) fn release_repository(
    project: &str,
    declared: &str,
    client: Option<&str>,
) -> (String, bool) {
    let adapted = client.is_some()
        && project.eq_ignore_ascii_case("m9a")
        && matches!(
            declared.to_ascii_lowercase().as_str(),
            "maa1999/m9a" | "maa1999/m9a-cli"
        );
    let repo = match (adapted, client) {
        (true, Some("PiCLI")) => "MAA1999/m9a-cli",
        (true, _) => "MAA1999/M9A",
        _ => declared,
    };
    (repo.to_owned(), adapted)
}

/// 不跟随 Windows 联接点或其他重解析点。
pub fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

/// 从 PE 头读取机器架构，不映射或执行目标程序。
pub(crate) fn pe_architecture(path: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(path).ok()?;
    let mut dos = [0; 64];
    file.read_exact(&mut dos).ok()?;
    if &dos[..2] != b"MZ" {
        return None;
    }
    let offset = u64::from(u32::from_le_bytes(dos[60..64].try_into().ok()?));
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut pe = [0; 6];
    file.read_exact(&mut pe).ok()?;
    if &pe[..4] != b"PE\0\0" {
        return None;
    }
    match u16::from_le_bytes(pe[4..6].try_into().ok()?) {
        0x8664 => Some("x64".into()),
        0xaa64 => Some("arm64".into()),
        0x014c => Some("x86".into()),
        _ => None,
    }
}

/// 从 PE 可选头读取 Windows GUI 或 console 子系统类型。
fn pe_subsystem(path: &Path) -> Option<u16> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(path).ok()?;
    let mut dos = [0; 64];
    file.read_exact(&mut dos).ok()?;
    if &dos[..2] != b"MZ" {
        return None;
    }
    let offset = u64::from(u32::from_le_bytes(dos[60..64].try_into().ok()?));
    file.seek(SeekFrom::Start(offset + 24)).ok()?;
    let mut optional = [0; 70];
    file.read_exact(&mut optional).ok()?;
    Some(u16::from_le_bytes(optional[68..70].try_into().ok()?))
}

/// 在 PE 原始字节和版本资源中核对客户端标识。
fn contains_ascii(path: &Path, needle: &[u8]) -> std::io::Result<bool> {
    use std::io::Read;
    let mut file = fs::File::open(path)?;
    let mut chunk = vec![0; 64 * 1024];
    let mut prior = Vec::new();
    loop {
        let count = file.read(&mut chunk)?;
        if count == 0 {
            return Ok(false);
        }
        let mut bytes = prior;
        bytes.extend_from_slice(&chunk[..count]);
        if bytes
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
        {
            return Ok(true);
        }
        let keep = needle.len().saturating_sub(1).min(bytes.len());
        prior = bytes[bytes.len() - keep..].to_vec();
    }
}

/// 结合 PE 产品信息、入口标识和完整运行库布局确定客户端类型。
fn client_identity(path: &Path, root: &Path, name: &str) -> std::io::Result<Option<&'static str>> {
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    #[cfg(windows)]
    let product = identity::labels(path)
        .into_iter()
        .map(|value| value.to_ascii_lowercase())
        .collect::<Vec<_>>();
    #[cfg(not(windows))]
    let product = Vec::<String>::new();
    let product_has = |needle: &str| product.iter().any(|p| p.contains(needle));
    let has_framework =
        regular_file(root, "MaaFramework.dll") || regular_file(root, "maafw/MaaFramework.dll");
    if product_has("mfw-chainflow assistant")
        && regular_file(root, "MFWUpdater/MFWUpdater.exe")
        && regular_file(root, "maafw/MaaFramework.dll")
    {
        return Ok(Some("MFW-CFA"));
    }
    if (name.eq_ignore_ascii_case("MWU.exe") || product_has("mwu"))
        && regular_file(root, "page/index.html")
        && regular_file(root, "mwu-updater.exe")
        && regular_file(root, "maa/bin/MaaFramework.dll")
    {
        return Ok(Some("MWU"));
    }
    let mfa_runtime = [
        format!("{stem}.runtimeconfig.json"),
        "MFAAvalonia.runtimeconfig.json".into(),
    ]
    .iter()
    .any(|file| regular_file(root, file));
    let mfa_deps = [format!("{stem}.deps.json"), "MFAAvalonia.deps.json".into()]
        .iter()
        .any(|file| regular_file(root, file));
    if mfa_runtime
        && regular_file(root, "MFAAvalonia.dll")
        && (product_has("mfaavalonia") || contains_ascii(path, b"MFAAvalonia.dll")?)
        && mfa_deps
        && regular_file(root, "runtimes/win-x64/native/MaaFramework.dll")
    {
        return Ok(Some("MFAA"));
    }
    if pe_subsystem(path) == Some(2)
        && regular_file(root, "maafw/MaaFramework.dll")
        && (product_has("mxu") || contains_ascii(path, b"mxu_lib::")?)
    {
        return Ok(Some("MXU"));
    }
    if has_framework && pe_subsystem(path) == Some(3) && contains_ascii(path, b"MaaPiCli")? {
        return Ok(Some("PiCLI"));
    }
    Ok(None)
}

/// 仅接受普通文件，并将相对路径格式统一为发行清单使用的斜杠。
fn regular_file(root: &Path, relative: &str) -> bool {
    let mut path = root.to_owned();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let Ok(meta) = fs::symlink_metadata(&path) else {
            return false;
        };
        if linked(&meta) {
            return false;
        }
        if parts.peek().is_none() {
            return meta.is_file() && meta.len() > 0;
        }
    }
    false
}

/// 收集 PiCLI 入口及其专属运行配置和私有框架目录。
fn cli_paths(root: &Path, entries: &[String], has_ui: bool) -> Vec<String> {
    let mut paths = Vec::new();
    for name in entries {
        if regular_file(root, name) {
            paths.push(name.to_owned());
        }
    }
    for name in ["MaaPiCli.exe", "maafw/MaaPiCli.exe"] {
        if !paths.iter().any(|v| v.eq_ignore_ascii_case(name)) && regular_file(root, name) {
            paths.push(name.to_owned());
        }
    }
    if !paths.is_empty() {
        for name in [
            "MaaPiCli.runtimeconfig.json",
            "MaaPiCli.deps.json",
            "maafw/MaaPiCli.runtimeconfig.json",
            "maafw/MaaPiCli.deps.json",
        ] {
            if regular_file(root, name) {
                paths.push(name.to_owned());
            }
        }
    }
    if !paths.is_empty() && regular_file(root, "MaaFramework.dll") {
        paths.push("MaaFramework.dll".into());
    }
    if !has_ui && !paths.is_empty() && regular_file(root, "maafw/MaaFramework.dll") {
        paths.push("maafw/MaaFramework.dll".into());
    }
    paths
}

impl Project {
    /// 仅检查本地元数据及入口，永不加载项目 DLL 或启动客户端。
    pub fn load(root: &Path) -> Result<Self> {
        let dir = root
            .canonicalize()
            .map_err(|_| Error::new(3, "项目目录不存在或无法访问"))?;
        let path = dir.join("interface.json");
        let meta = fs::symlink_metadata(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Error::new(3, "未找到 interface.json")
            } else {
                Error::new(3, "无法访问 interface.json，请检查读取权限")
            }
        })?;
        if linked(&meta) || !meta.is_file() || meta.len() > 32 * 1024 * 1024 {
            return Err(Error::new(3, "无效的项目声明文件"));
        }
        let text =
            fs::read_to_string(path).map_err(|_| Error::new(3, "无法读取 interface.json"))?;
        let pi: Pi = jsonc_parser::parse_to_serde_value(
            text.trim_start_matches('\u{feff}'),
            &Default::default(),
        )
        .map_err(|_| {
            Error::new(
                3,
                "interface.json 格式错误或缺少项目标识、版本、PI 协议版本",
            )
        })?;
        if pi.interface_version != 2
            || pi.name.trim().is_empty()
            || pi.name.chars().any(char::is_control)
        {
            return Err(Error::new(3, "需要有效的 ProjectInterface V2 项目标识"));
        }
        let declared_repo = repository(&pi.github);
        let exists = |name: &str| regular_file(&dir, name);
        let m9a = pi.name.eq_ignore_ascii_case("m9a");
        let running = std::env::current_exe().and_then(fs::canonicalize).ok();
        let mut candidates = Vec::<(String, String)>::new();
        let mut unknown_ui = false;
        let mut reason = None;
        let items =
            fs::read_dir(&dir).map_err(|_| Error::new(3, "无法读取项目目录以识别客户端"))?;
        for item in items {
            let item = item.map_err(|_| Error::new(3, "无法读取项目目录条目"))?;
            let path = item.path();
            let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            if !name.to_ascii_lowercase().ends_with(".exe") || !regular_file(&dir, name) {
                continue;
            }
            let ignored = [
                "MaaUpdater.exe",
                "MaaUpdaterAgent.exe",
                "mwu-updater.exe",
                "MaaAgent.exe",
                "MFWUpdater.exe",
                "MaaControllerProvider.exe",
                "python.exe",
                "pythonw.exe",
            ]
            .iter()
            .any(|item| name.eq_ignore_ascii_case(item));
            if ignored || running.as_deref() == Some(path.as_path()) {
                continue;
            }
            let detected = client_identity(&path, &dir, name)
                .map_err(|_| Error::new(3, format!("无法读取 PE 入口 {name}")))?;
            if let Some(client) = detected {
                candidates.push((name.to_owned(), client.to_owned()));
            } else if pe_subsystem(&path) == Some(2) {
                unknown_ui = true;
            }
        }
        let cli_path = dir.join("maafw/MaaPiCli.exe");
        if regular_file(&dir, "maafw/MaaPiCli.exe") {
            let detected = client_identity(&cli_path, &dir, "MaaPiCli.exe")
                .map_err(|_| Error::new(3, "无法读取 PE 入口 maafw/MaaPiCli.exe"))?;
            if detected == Some("PiCLI") {
                candidates.push(("maafw/MaaPiCli.exe".into(), "PiCLI".into()));
            } else if pe_subsystem(&cli_path) == Some(2) {
                unknown_ui = true;
            }
        }
        if unknown_ui {
            reason = Some("发现无法识别的 UI 入口或产品信息，禁止自动选择客户端".into());
        }
        let ui_count = candidates.iter().filter(|(_, c)| c != "PiCLI").count();
        let cli_entries = candidates
            .iter()
            .filter(|(_, c)| c == "PiCLI")
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        if ui_count > 1 {
            reason = Some("发现多个 UI 入口，无法安全确定当前客户端".into());
        } else if ui_count == 0 && candidates.len() > 1 {
            reason = Some("发现多个 CLI 入口，无法安全确定当前客户端".into());
        }
        let chosen = if ui_count == 1 {
            candidates.iter().position(|(_, c)| c != "PiCLI")
        } else if candidates.len() == 1 {
            Some(0)
        } else {
            None
        };
        let (candidate_entry, candidate_client) = chosen
            .map(|index| candidates.remove(index))
            .unwrap_or_default();
        if candidate_entry.is_empty() && reason.is_none() {
            reason = Some("未识别到唯一可信的客户端入口".into());
        }
        let architecture = if candidate_entry.is_empty() {
            None
        } else {
            pe_architecture(&dir.join(&candidate_entry))
        };
        if !candidate_entry.is_empty() && architecture.is_none() {
            reason = Some("客户端入口不是可识别的 Windows PE 文件".into());
        }
        if candidate_client == "PiCLI" {
            let framework = ["MaaFramework.dll", "maafw/MaaFramework.dll"]
                .into_iter()
                .find(|name| exists(name));
            if framework.is_none() {
                reason = Some("PiCLI 缺少专属 MaaFramework.dll，身份无法核验".into());
            } else if architecture.as_deref()
                != framework
                    .and_then(|name| pe_architecture(&dir.join(name)))
                    .as_deref()
            {
                reason = Some("PiCLI 入口与 MaaFramework.dll 架构不一致".into());
            }
        }
        let ui_framework = match candidate_client.as_str() {
            "MXU" | "MFW-CFA" => Some("maafw/MaaFramework.dll"),
            "MFAA" => Some("runtimes/win-x64/native/MaaFramework.dll"),
            "MWU" => Some("maa/bin/MaaFramework.dll"),
            _ => None,
        };
        if let Some(framework) = ui_framework
            && architecture.as_deref() != pe_architecture(&dir.join(framework)).as_deref()
        {
            reason = Some("客户端入口与 MaaFramework.dll 架构不一致".into());
        }
        for cli in &cli_entries {
            let cli_arch = pe_architecture(&dir.join(cli));
            if cli_arch.is_none()
                || architecture
                    .as_deref()
                    .is_some_and(|arch| Some(arch) != cli_arch.as_deref())
            {
                reason = Some("PiCLI 与当前客户端的 PE 架构不一致".into());
                break;
            }
            if let Some(framework) = ["MaaFramework.dll", "maafw/MaaFramework.dll"]
                .into_iter()
                .find(|name| exists(name))
                && pe_architecture(&dir.join(framework)).as_deref() != cli_arch.as_deref()
            {
                reason = Some("PiCLI 与 MaaFramework.dll 架构不一致".into());
                break;
            }
        }
        let supported = architecture.as_deref() == Some("x64");
        if let Some(arch) = architecture.as_deref()
            && !supported
        {
            reason = Some(format!("当前客户端架构为 {arch}，仅支持 Windows x64 安装"));
        }
        let entry = if reason.is_none() && !candidate_entry.is_empty() && supported {
            Some(candidate_entry.clone())
        } else {
            None
        };
        let client = if entry.is_some() {
            Some(candidate_client)
        } else {
            None
        };
        let (repo, adapted) = release_repository(&pi.name, &declared_repo, client.as_deref());
        let rid = pi.mirrorchyan_rid.filter(|v| {
            !v.is_empty()
                && v.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
                && v != "."
                && v != ".."
        });
        // RID 仅供查版，实际安装还需历史绑定或同标签 GitHub 摘要。
        let mirror_enabled = entry.is_some()
            && rid.is_some()
            && pi.mirrorchyan_multiplatform.is_some()
            && !(m9a && client.as_deref() == Some("PiCLI"));
        let label = if pi.label.is_empty() || pi.label.starts_with('$') {
            if adapted {
                "M9A".to_owned()
            } else {
                pi.name.clone()
            }
        } else {
            clean(&pi.label)
        };
        let protected_cli_paths = cli_paths(
            &dir,
            &cli_entries,
            matches!(client.as_deref(), Some("MXU" | "MFW-CFA")),
        );
        Ok(Self {
            root: dir,
            interface_version: pi.interface_version,
            project: pi.name,
            label,
            current_version: clean(pi.version.trim()),
            declared_repo,
            repo,
            entry,
            client,
            architecture,
            reason,
            cli_paths: protected_cli_paths,
            adapted,
            rid,
            multiplatform: pi.mirrorchyan_multiplatform,
            mirror_enabled,
        })
    }

    /// 在授权、下载和安装前拒绝不明确的客户端。
    pub fn require_entry(&self) -> Result<&str> {
        self.entry.as_deref().ok_or_else(|| {
            Error::new(
                3,
                self.reason
                    .as_deref()
                    .unwrap_or("未识别唯一可信的客户端入口，禁止安装"),
            )
        })
    }

    /// 说明镜像不可用的具体原因。
    pub fn mirror_status(&self) -> &'static str {
        if self.mirror_enabled {
            "可用"
        } else if self.client.as_deref() == Some("PiCLI")
            && (self.adapted
                || self
                    .rid
                    .as_ref()
                    .is_some_and(|r| r.eq_ignore_ascii_case("M9A")))
        {
            "尚未确认 PiCLI 对应资源，禁用 M9A 镜像"
        } else {
            "缺少可信客户端、RID 或多平台声明"
        }
    }
}
