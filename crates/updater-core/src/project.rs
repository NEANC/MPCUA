use crate::{Error, Result, clean};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(windows)]
mod ui;

pub const ASH_ARMS_REPO: &str = "melancholyFishAndWater/MaaAshArms";
pub const ASH_ARMS_ENTRY: &str = "MaaAshArms.exe";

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
    pub entry: Option<&'static str>,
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

impl Project {
    /// 仅检查本地元数据及入口，永不加载项目 DLL 或启动客户端。
    pub fn load(root: &Path) -> Result<Self> {
        Self::load_with_interface(root, &root.join("interface.json"))
    }

    /// 增量包可省略未变的入口，写入前用现有客户端核对暂存的项目声明。
    pub(crate) fn load_with_interface(root: &Path, path: &Path) -> Result<Self> {
        let dir = root
            .canonicalize()
            .map_err(|_| Error::new(3, "项目目录不存在或无法访问"))?;
        let meta = fs::symlink_metadata(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Error::new(3, "未找到 interface.json"),
            _ => Error::new(3, "无法读取 interface.json"),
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
        let exists = |name: &str| {
            fs::symlink_metadata(dir.join(name))
                .is_ok_and(|m| m.is_file() && !linked(&m) && m.len() > 0)
        };
        if pi.name.eq_ignore_ascii_case("MaaAshArms") {
            if !declared_repo.eq_ignore_ascii_case(ASH_ARMS_REPO)
                || !exists(ASH_ARMS_ENTRY)
                || !crate::package::x64(&dir.join(ASH_ARMS_ENTRY)).unwrap_or(false)
            {
                return Err(Error::new(
                    3,
                    "请选择官方 Windows x64 版 MaaAshArms.exe 所在目录",
                ));
            }
            let mirror_enabled = pi.mirrorchyan_rid.as_deref() == Some("MaaAshArms")
                && pi.mirrorchyan_multiplatform == Some(true);
            return Ok(Self {
                root: dir,
                interface_version: pi.interface_version,
                label: pi.name.clone(),
                project: pi.name,
                current_version: clean(pi.version.trim()),
                declared_repo,
                repo: ASH_ARMS_REPO.into(),
                entry: Some(ASH_ARMS_ENTRY),
                adapted: true,
                rid: pi.mirrorchyan_rid,
                multiplatform: pi.mirrorchyan_multiplatform,
                mirror_enabled,
            });
        }
        let m9a = pi.name.eq_ignore_ascii_case("m9a");
        let adapted =
            m9a && matches!(
                declared_repo.to_ascii_lowercase().as_str(),
                "maa1999/m9a" | "maa1999/m9a-cli"
            ) && exists("M9A.exe");
        let conflict = ["MXU.exe", "MFAA.exe", "MFAAvalonia.exe", "MFA.exe"]
            .iter()
            .any(|p| exists(p))
            || (exists("MaaPiCli.exe") && exists("M9A.exe"));
        let entry = if conflict {
            None
        } else if adapted {
            Some("M9A.exe")
        } else if !m9a && exists("MaaPiCli.exe") {
            Some("MaaPiCli.exe")
        } else {
            None
        };
        let repo = if adapted {
            "MAA1999/m9a-cli".to_owned()
        } else {
            declared_repo.clone()
        };
        let rid = pi.mirrorchyan_rid.filter(|v| {
            !v.is_empty()
                && v.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
                && v != "."
                && v != ".."
        });
        let mirror_enabled = entry.is_some()
            && !m9a
            && rid.as_ref().is_some_and(|r| {
                // 同一项目可能共用 GUI 的 PI，不能仅凭本地有 CLI 就向通用 RID 申请下载。
                r.split(['-', '_', '.']).any(|part| {
                    part.eq_ignore_ascii_case("picli") || part.eq_ignore_ascii_case("maapicli")
                })
            })
            && pi.mirrorchyan_multiplatform.is_some();
        let label = if pi.label.is_empty() || pi.label.starts_with('$') {
            if adapted {
                "M9A".to_owned()
            } else {
                pi.name.clone()
            }
        } else {
            clean(&pi.label)
        };
        Ok(Self {
            root: dir,
            interface_version: pi.interface_version,
            project: pi.name,
            label,
            current_version: clean(pi.version.trim()),
            declared_repo,
            repo,
            entry,
            adapted,
            rid,
            multiplatform: pi.mirrorchyan_multiplatform,
            mirror_enabled,
        })
    }

    /// 交叉核对入口和运行库布局。只用于展示，不参与选包或安装。
    pub fn client_ui(&self) -> Option<&'static str> {
        if self.entry != Some(ASH_ARMS_ENTRY) {
            return None;
        }
        #[cfg(windows)]
        let product = ui::detect(&self.root.join(ASH_ARMS_ENTRY));
        #[cfg(not(windows))]
        let product = None;
        let has = |file: &str| self.root.join(file).is_file();
        let mxu = has("maafw/MaaFramework.dll");
        let mfa = has("MFAAvalonia.dll")
            && has("MFAAvalonia.runtimeconfig.json")
            && has("runtimes/win-x64/native/MaaFramework.dll");
        match (mxu, mfa, product) {
            (true, false, Some("MFAAvalonia")) | (false, true, Some("MXU")) => None,
            (true, false, None) if has("MXU-NOTICE") => Some("MXU"),
            (false, true, None) => Some("MFAAvalonia"),
            // 两套布局共存时，只有入口本身能指明当前客户端。
            _ => product,
        }
    }

    /// 在授权、下载和安装前拒绝不明确的客户端。
    pub fn require_entry(&self) -> Result<&'static str> {
        self.entry
            .ok_or_else(|| Error::new(3, "未识别唯一可信的 MaaPiCli 入口，禁止安装"))
    }

    /// 说明镜像不可用的具体原因。
    pub fn mirror_status(&self) -> &'static str {
        if self.mirror_enabled {
            "可用"
        } else if self.entry == Some(ASH_ARMS_ENTRY) {
            "项目未声明 MaaAshArms 多平台镜像，使用 GitHub"
        } else if self.adapted
            || self
                .rid
                .as_ref()
                .is_some_and(|r| r.eq_ignore_ascii_case("M9A"))
        {
            "尚未确认 PiCLI 对应资源，禁用 M9A 镜像"
        } else {
            "未确认 PiCLI 专用 RID，或缺少有效入口和多平台声明"
        }
    }
}
