//! 每次安装记录目标身份，旧版仅存散列表的清单仍可读。
use super::*;

pub(super) type Hashes = BTreeMap<String, String>;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(super) struct Identity {
    pub project: String,
    pub version: String,
    pub client: String,
    pub architecture: String,
    pub entry: String,
    pub repo: String,
    pub declared_repo: String,
    pub rid: Option<String>,
    pub source: Source,
}

impl Identity {
    /// 记录实际核验过的入口和仓库，不保存授权链接或凭据。
    pub fn new(p: &Project, source: Source) -> Result<Self> {
        let entry = p.require_entry()?.to_owned();
        Ok(Self {
            project: p.project.clone(),
            version: p.current_version.clone(),
            client: p
                .client
                .clone()
                .ok_or_else(|| Error::new(3, "未知客户端"))?,
            architecture: p.architecture.clone().unwrap_or_default(),
            entry,
            repo: p.repo.clone(),
            declared_repo: p.declared_repo.clone(),
            rid: p.rid.clone(),
            source,
        })
    }

    /// 同一标签也可能有多种客户端，必须与清单中的安装身份逐项核对。
    pub fn matches(&self, p: &Project) -> bool {
        Self::new(p, self.source).as_ref().is_ok_and(|other| {
            let mut actual = other.clone();
            if self.entry.eq_ignore_ascii_case(&actual.entry) {
                actual.entry.clone_from(&self.entry);
            }
            self == &actual
        })
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(from = "Record")]
pub(super) struct Manifest {
    pub identity: Option<Identity>,
    pub files: Hashes,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Record {
    Current {
        identity: Option<Identity>,
        files: Hashes,
    },
    Legacy(Hashes),
}

impl From<Record> for Manifest {
    /// 不从旧清单推断镜像归属或增量基线。
    fn from(value: Record) -> Self {
        match value {
            Record::Current { identity, files } => Self { identity, files },
            Record::Legacy(files) => Self {
                identity: None,
                files,
            },
        }
    }
}

/// 读取正常提交的清单，缺少清单表示首次接管。
pub(super) fn load(root: &Path) -> Result<Manifest> {
    if let Some(state) = state_dir(root)? {
        let path = state.join("manifest.json");
        if regular(&path)? {
            let m: Manifest = read(&path)?;
            let mut seen = std::collections::HashSet::new();
            for (name, hash) in &m.files {
                package::safe_path(name)?;
                if package::protected(name)
                    || !seen.insert(name.to_lowercase())
                    || crate::provider::digest(hash).is_none()
                {
                    return Err(Error::new(8, "受管文件清单损坏，请保留现场"));
                }
            }
            return Ok(m);
        }
    }
    Ok(Manifest::default())
}

/// 上一次通过独立核验的镜像整包才能建立同一 RID 的身份绑定。
pub fn trusted_mirror(p: &Project) -> bool {
    p.rid.is_some()
        && matches!(pending(&p.root), Ok(false))
        && load(&p.root).is_ok_and(|m| {
            m.identity.as_ref().is_some_and(|id| {
                id.source == Source::Mirrorchyan && id.matches(p) && m.files.contains_key(&id.entry)
            })
        })
}

/// 仅凭可信安装记录修复缺失的入口和依赖，不允许借修复切换项目或客户端。
pub fn repair_project(p: &Project) -> Result<Project> {
    let m = load(&p.root)?;
    let invalid = || Error::new(8, "无法核实原发行版，请保留当前目录和备份");
    let id = m.identity.ok_or_else(invalid)?;
    let (repo, adapted) =
        crate::project::release_repository(&p.project, &p.declared_repo, Some(&id.client));
    if pending(&p.root)?
        || id.repo != repo
        || !matches!(
            id.client.as_str(),
            "MXU" | "MFAA" | "MFW-CFA" | "MWU" | "PiCLI"
        )
        || id.project != p.project
        || id.version != p.current_version
        || id.architecture != "x64"
        || id.declared_repo != p.declared_repo
        || id.rid != p.rid
        || p.client.as_ref().is_some_and(|client| client != &id.client)
        || !m.files.contains_key(&id.entry)
        || !m.files.contains_key("interface.json")
    {
        return Err(invalid());
    }
    package::safe_path(&id.entry)?;
    let mut expected = p.clone();
    expected.entry = Some(id.entry);
    expected.client = Some(id.client);
    expected.architecture = Some(id.architecture);
    expected.reason = None;
    expected.repo = repo;
    expected.adapted = adapted;
    Ok(expected)
}

/// 修改过、后来加入或无法确认随包发布的 CLI 及专用文件原地保护。
pub(super) fn protected(p: &Project, m: &Manifest) -> Result<Hashes> {
    let mut keep = Hashes::new();
    for name in &p.cli_paths {
        // 纯 CLI 的主程序和框架是安装目标，存在发行记录时仍须核对实际内容。
        if p.client.as_deref() == Some("PiCLI")
            && (p.entry.as_ref() == Some(name) || name.ends_with("MaaFramework.dll"))
            && !m.files.keys().any(|key| key.eq_ignore_ascii_case(name))
        {
            continue;
        }
        let path = guarded(&p.root, name)?;
        let actual = download::hash(&path).map_err(disk)?;
        if !m
            .identity
            .as_ref()
            .map_or(p.client.as_deref() == Some("PiCLI"), |id| id.matches(p))
            || !m
                .files
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case(name) && v == &actual)
        {
            keep.insert(name.clone(), actual);
        }
    }
    Ok(keep)
}

/// 对外只展示相对路径，摘要仅供本地事务检查。
pub fn protected_paths(p: &Project) -> Result<Vec<String>> {
    Ok(protected(p, &load(&p.root)?)?.into_keys().collect())
}

/// 核验被保护文件或清单中的每一项，避免已改动的文件混入完成的版本。
pub(super) fn verify_files(root: &Path, files: &Hashes) -> Result<()> {
    for (name, hash) in files {
        download::verify(&guarded(root, name)?, hash)
            .map_err(|_| Error::new(7, format!("文件与记录不符：{name}")))?;
    }
    Ok(())
}

/// 目标文件和它的父子路径都不能覆盖受保护的路径。
pub(super) fn conflict(keep: &Hashes, name: &str) -> bool {
    let name = name.to_lowercase();
    keep.keys().any(|key| {
        let path = key.to_lowercase();
        path == name
            || path.starts_with(&format!("{name}/"))
            || name.starts_with(&format!("{path}/"))
    })
}
