//! 项目级互斥、备份和可重入的文件事务。
#[cfg(windows)]
pub mod credentials;
#[cfg(test)]
mod tests;
use crate::{
    Error, Project, Result, download, package,
    project::linked,
    provider::{Asset, Settings, Source, validate_proxy},
    version,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const STATE: &str = ".maa-updater";
type Manifest = BTreeMap<String, String>;

#[derive(Clone, Copy)]
pub enum Event {
    Step(u8),
    Bytes(u64),
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Snapshot {
    pub project: String,
    pub version: String,
    pub created: i64,
    #[serde(flatten)]
    scope: Scope,
    // None 标记当时不存在的文件，回滚时只删除这些新增文件。
    files: BTreeMap<String, Option<String>>,
}

// 保留旧整包记录的 manifest 字段。旧版缺少增量处理能力，读到增量记录时必须停止。
#[derive(Serialize, Deserialize)]
enum Scope {
    #[serde(rename = "manifest")]
    Full(Manifest),
    #[serde(rename = "incremental")]
    Incremental {
        from: String,
        manifest: Manifest,
        directories: BTreeMap<String, bool>,
    },
}

#[derive(Serialize, Deserialize)]
struct Transaction {
    committed: bool,
    change_config: bool,
}

pub(crate) struct Store {
    root: PathBuf,
    state: PathBuf,
    _lock: File,
}

/// 文件系统错误仅展示操作系统提示。
fn disk(e: io::Error) -> Error {
    Error::new(8, format!("文件操作失败，请检查权限和占用（{e}）"))
}

/// 路径中任一层是链接或 Windows 联接点都停止操作。
pub(crate) fn regular(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if linked(&m) => Err(Error::new(8, "安装路径含链接或重解析点，已停止")),
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(disk(e)),
    }
}

/// 对远端清单及本地备份一视同仁，约束到指定根目录。
fn guarded(root: &Path, name: &str) -> Result<PathBuf> {
    package::safe_path(name)?;
    let mut path = root.to_owned();
    for part in name.split('/') {
        path.push(part);
        regular(&path)?;
    }
    Ok(path)
}

/// 只访问本更新器创建的状态目录。
pub(crate) fn state_dir(root: &Path) -> Result<Option<PathBuf>> {
    let state = root.join(STATE);
    if !regular(&state)? {
        return Ok(None);
    }
    if !regular(&state.join("v3.lock"))? {
        return Err(Error::new(8, "已有同名运行目录，无法确认归属"));
    }
    Ok(Some(state))
}

/// 读取事务数据，损坏时保留现场。
pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
    regular(path)?;
    serde_json::from_slice(&fs::read(path).map_err(disk)?)
        .map_err(|_| Error::new(8, "更新记录损坏，已保留现场"))
}

/// 在目标同目录同步内容，再一次重命名提交，失败时保留原文件。
fn write_atomic(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    regular(path)?;
    let mut file = NamedTempFile::new_in(path.parent().unwrap()).map_err(disk)?;
    write(file.as_file_mut())?;
    file.as_file().sync_all().map_err(disk)?;
    file.persist(path).map_err(|e| disk(e.error))?;
    Ok(())
}

/// 将更新记录或菜单设置序列化为 JSON。
fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    write_atomic(path, |file| {
        serde_json::to_writer(file, value).map_err(|_| Error::new(8, "无法写入事务记录"))
    })
}

/// 只读加载本项目的菜单设置，不存在时不创建状态目录。
pub fn load_settings(root: &Path) -> Result<Settings> {
    let Some(state) = state_dir(root)? else {
        return Ok(Settings::default());
    };
    let path = state.join("settings.json");
    if !regular(&path)? {
        return Ok(Settings::default());
    }
    let settings: Settings = read(&path).map_err(|_| Error::new(8, "无法读取 settings.json"))?;
    if !(1..=32).contains(&settings.threads) {
        return Err(Error::new(2, "settings.json 中的线程数应为 1～32"));
    }
    if let Some(url) = settings.proxy.as_deref().filter(|url| !url.is_empty()) {
        validate_proxy(url)?;
    }
    Ok(settings)
}

/// 只获取项目锁，保存设置时不初始化安装事务或清理暂存目录。
fn lock_state(root: &Path) -> Result<(PathBuf, File)> {
    let state = root.join(STATE);
    if state_dir(root)?.is_none() {
        fs::create_dir(&state).map_err(disk)?;
        File::create_new(state.join("v3.lock")).map_err(disk)?;
    }
    let lock = File::options()
        .read(true)
        .write(true)
        .open(state.join("v3.lock"))
        .map_err(disk)?;
    lock.try_lock()
        .map_err(|_| Error::new(8, "另一个更新器正在操作此项目"))?;
    Ok((state, lock))
}

/// 设置与轮换备份并排存放，CDK 不属于 Settings。
pub fn save_settings(p: &Project, settings: &Settings) -> Result<()> {
    let (state, _lock) = lock_state(&p.root)?;
    save(&state.join("settings.json"), settings)
}

/// 只清理已确认的缓存或已被新快照取代的备份。
fn discard(dir: &Path) -> Result<()> {
    if regular(dir)? {
        fs::remove_dir_all(dir).map_err(disk)?
    }
    Ok(())
}

/// 枚举受管理目录的常规文件，保留相对路径且不跟随链接。
fn collect_files(root: &Path, folder: &str, names: &mut Vec<String>) -> Result<()> {
    let dir = guarded(root, folder)?;
    if !dir.exists() {
        return Ok(());
    }
    for item in fs::read_dir(&dir).map_err(disk)? {
        let item = item.map_err(disk)?;
        let part = item
            .file_name()
            .into_string()
            .map_err(|_| Error::new(8, "文件名无法读取"))?;
        let name = format!("{folder}/{part}");
        regular(&item.path())?;
        if item.path().is_dir() {
            collect_files(root, &name, names)?
        } else {
            names.push(name)
        }
    }
    Ok(())
}

/// 在替换前确认目标可写，正在运行的更新器走自身替换流程。
fn occupied(path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        File::options()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(path)
            .map_err(|_| {
                Error::new(
                    8,
                    format!(
                        "目标文件被占用或只读，请退出相关程序后重试（{}）",
                        path.display()
                    ),
                )
            })?;
    }
    Ok(())
}

/// 文件名不区分大小写，规范化路径后再判断是否为当前进程。
fn current(path: &Path) -> bool {
    let Ok(exe) = std::env::current_exe().and_then(|p| p.canonicalize()) else {
        return false;
    };
    path.canonicalize().is_ok_and(|p| p == exe)
}

impl Store {
    /// 不等锁，批处理和交互入口共享同一把目录锁。
    pub(crate) fn open(root: &Path, project: &str) -> Result<Self> {
        let root = root.canonicalize().map_err(disk)?;
        let (state, lock) = lock_state(&root)?;
        let store = Self {
            root,
            state,
            _lock: lock,
        };
        store.resume(project)?;
        discard(&store.stage())?;
        fs::create_dir(store.stage()).map_err(disk)?;
        Ok(store)
    }

    /// 暂存区和目标位于同一卷。
    fn stage(&self) -> PathBuf {
        self.state.join("staging")
    }

    /// 只读取此前成功安装的发行清单。
    fn manifest(&self) -> Result<Manifest> {
        let path = self.state.join("manifest.json");
        if regular(&path)? {
            read(&path)
        } else {
            Ok(Manifest::new())
        }
    }

    /// 在写目标目录前完成文件占用、容量、原始文件及配置快照。
    fn capture(&self, p: &Project, target: &Snapshot) -> Result<()> {
        let mut names = target.files.keys().cloned().collect::<Vec<_>>();
        collect_files(&self.root, "config", &mut names)?;
        names.sort();
        names.dedup();
        let mut bytes = 0u64;
        let mut largest = 0u64;
        for name in &names {
            let path = guarded(&self.root, name)?;
            if path.try_exists().map_err(disk)? {
                if target.files.contains_key(name) && !current(&path) {
                    occupied(&path)?
                }
                let len = path.metadata().map_err(disk)?.len();
                largest = largest.max(len);
                bytes = bytes.saturating_add(len);
            }
        }
        package::space(&self.state, bytes.saturating_add(largest))?;
        let before = self.stage().join("before");
        let files = before.join("files");
        fs::create_dir_all(&files).map_err(disk)?;
        let manifest = self.manifest()?;
        let scope = match &target.scope {
            Scope::Full(_) => Scope::Full(manifest),
            Scope::Incremental { directories, .. } => {
                let mut prior = BTreeMap::new();
                for name in directories.keys() {
                    let exists = guarded(&self.root, name)?.try_exists().map_err(disk)?;
                    prior.insert(name.clone(), exists);
                }
                Scope::Incremental {
                    from: target.version.clone(),
                    manifest,
                    directories: prior,
                }
            }
        };
        let mut snap = Snapshot {
            project: p.project.clone(),
            version: p.current_version.clone(),
            created: chrono::Utc::now().timestamp(),
            scope,
            files: BTreeMap::new(),
        };
        for name in names {
            let original = guarded(&self.root, &name)?;
            let hash = if original.try_exists().map_err(disk)? {
                let dest = files.join(&name);
                fs::create_dir_all(dest.parent().unwrap()).map_err(disk)?;
                let mut out = File::create_new(&dest).map_err(disk)?;
                io::copy(&mut File::open(original).map_err(disk)?, &mut out).map_err(disk)?;
                drop(out);
                Some(download::hash(&dest).map_err(disk)?)
            } else {
                None
            };
            snap.files.insert(name, hash);
        }
        save(&before.join("record.json"), &snap)?;
        Ok(())
    }

    /// 先检查全部文件，损坏的离线备份不能被部分还原。
    fn validate(&self, target: &Snapshot, from: &Path) -> Result<()> {
        if !regular(from)? {
            return Err(Error::new(9, "恢复文件目录不存在"));
        }
        let mut max = 0;
        if let Scope::Incremental { directories, .. } = &target.scope {
            for name in directories.keys() {
                let path = guarded(&self.root, name)?;
                if path.try_exists().map_err(disk)? && !path.is_dir() {
                    return Err(Error::new(8, "增量目录与本地文件冲突"));
                }
            }
        }
        for (name, hash) in &target.files {
            guarded(&self.root, name)?;
            if let Some(hash) = hash {
                let source = guarded(from, name)?;
                download::verify(&source, hash)?;
                max = max.max(source.metadata().map_err(disk)?.len());
            }
        }
        package::space(&self.state, max)
    }

    /// 从最深层开始只移除空目录，清单外的用户文件留在原位。
    fn apply_directories(&self, dirs: &BTreeMap<String, bool>) -> Result<()> {
        let mut removed: Vec<_> = dirs.iter().filter(|(_, keep)| !**keep).collect();
        removed.sort_by_key(|(name, _)| std::cmp::Reverse(name.matches('/').count()));
        for (name, _) in removed {
            let path = guarded(&self.root, name)?;
            if let Err(e) = fs::remove_dir(path)
                && !matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                )
            {
                return Err(disk(e));
            }
        }
        for (name, keep) in dirs {
            if *keep {
                fs::create_dir_all(guarded(&self.root, name)?).map_err(disk)?;
            }
        }
        Ok(())
    }

    /// 删除旧文件后再处理目录，新包同卷重命名，回放时保留备份原件。
    fn apply(&self, target: &Snapshot, from: &Path) -> Result<()> {
        let mut own = None;
        let staging = self.stage();
        let fresh = from == staging.join("new");
        for (name, hash) in &target.files {
            if hash.is_none() {
                let path = guarded(&self.root, name)?;
                if path.try_exists().map_err(disk)? && !current(&path) {
                    fs::remove_file(path).map_err(disk)?;
                }
            }
        }
        let manifest = match &target.scope {
            Scope::Full(manifest) => manifest,
            Scope::Incremental {
                directories,
                manifest,
                ..
            } => {
                self.apply_directories(directories)?;
                manifest
            }
        };
        for (name, hash) in &target.files {
            let Some(h) = hash else { continue };
            let path = guarded(&self.root, name)?;
            if current(&path) {
                if download::verify(&path, h).is_err() {
                    if !name.eq_ignore_ascii_case("MaaUpdater.exe") {
                        return Err(Error::new(8, "更新器与目标文件路径冲突"));
                    }
                    own = Some(guarded(from, name)?);
                }
                continue;
            }
            if path.is_file() && download::verify(&path, h).is_ok() {
                continue;
            }
            let parent = path.parent().unwrap();
            fs::create_dir_all(parent).map_err(disk)?;
            let src = guarded(from, name)?;
            if fresh {
                fs::rename(src, path).map_err(disk)?;
            } else {
                let mut file = NamedTempFile::new_in(&staging).map_err(disk)?;
                io::copy(&mut File::open(src).map_err(disk)?, &mut file).map_err(disk)?;
                file.persist(path).map_err(|e| disk(e.error))?;
            }
        }
        if let Some(next) = own {
            self_replace::self_replace(next).map_err(disk)?
        }
        save(&self.state.join("manifest.json"), manifest)
    }

    /// 核对写入内容、已移除文件和版本，恢复时也执行。
    fn verify(&self, target: &Snapshot) -> Result<()> {
        for (name, hash) in &target.files {
            let path = guarded(&self.root, name)?;
            if let Some(h) = hash {
                download::verify(&path, h)?
            } else if path.try_exists().map_err(disk)? && !current(&path) {
                return Err(Error::new(8, "旧文件清理失败"));
            }
        }
        let p = Project::load(&self.root)?;
        p.require_entry()?;
        if !p.project.eq_ignore_ascii_case(&target.project)
            || version::parse(&p.current_version)? != version::parse(&target.version)?
        {
            return Err(Error::new(8, "安装结果与目标版本不符"));
        }
        if matches!(target.scope, Scope::Incremental { .. }) {
            package::check_tree(&self.root, &p, &target.version)?;
        }
        Ok(())
    }

    /// 下载完成后只使用同一份授权的摘要、包型和基线版本。
    fn deploy(
        &self,
        p: &Project,
        tag: &str,
        asset: &Asset,
        source: Source,
        notify: &impl Fn(Event),
    ) -> Result<()> {
        let path = self.stage().join("package.zip");
        let dest = self.stage().join("new");
        notify(Event::Step(2));
        download::verify(&path, asset.checked_hash()?)?;
        notify(Event::Step(3));
        if let Some(base) = &asset.incremental_from {
            if source != Source::Mirrorchyan
                || !p.mirror_enabled
                || p.entry != Some(crate::project::ASH_ARMS_ENTRY)
                || base != &p.current_version
                || !version::newer(tag, base)?
            {
                return Err(Error::new(7, "增量包与本地版本或来源不符，请重新检查更新"));
            }
            package::check_tree(&self.root, p, base)?;
            let (files, delta) = package::unpack_incremental(&path, &dest, p, tag)?;
            self.install_tree(p, tag, files, Some(delta), notify)
        } else {
            let files = package::unpack(&path, &dest, p, tag)?;
            self.install_tree(p, tag, files, None, notify)
        }
    }

    /// 全量按新清单清理，增量保留未变更项并只删除明确列出的文件。
    fn install_tree(
        &self,
        p: &Project,
        tag: &str,
        files: Vec<String>,
        delta: Option<package::Delta>,
        notify: &impl Fn(Event),
    ) -> Result<()> {
        let from = self.stage().join("new");
        let mut manifest = Manifest::new();
        let mut changes = BTreeMap::new();
        for name in files {
            let hash = download::hash(&guarded(&from, &name)?).map_err(disk)?;
            manifest.insert(name.clone(), hash.clone());
            changes.insert(name, Some(hash));
        }
        let directories = delta.map(|d| {
            changes.extend(d.deleted.into_iter().map(|name| (name, None)));
            d.directories
        });
        let changed: std::collections::HashSet<_> =
            changes.keys().map(|s| s.to_lowercase()).collect();
        for (name, hash) in self.manifest()? {
            if changed.contains(&name.to_lowercase()) {
                continue;
            }
            if directories.is_some() {
                manifest.insert(name, hash);
            } else if !package::config(&name)
                && !name.eq_ignore_ascii_case("MaaUpdater.exe")
                && download::verify(&guarded(&self.root, &name)?, &hash).is_ok()
            {
                changes.insert(name, None);
            }
        }
        let target = Snapshot {
            project: p.project.clone(),
            version: tag.to_string(),
            created: 0,
            scope: match directories {
                Some(directories) => Scope::Incremental {
                    from: p.current_version.clone(),
                    manifest,
                    directories,
                },
                None => Scope::Full(manifest),
            },
            files: changes,
        };
        self.change(p, target, &from, notify)
    }

    /// 安装和回滚共享提交点，结果验证前的任何失败都回放原文件。
    fn change(
        &self,
        p: &Project,
        mut target: Snapshot,
        from: &Path,
        notify: &impl Fn(Event),
    ) -> Result<()> {
        if p != &Project::load(&self.root)? || !p.project.eq_ignore_ascii_case(&target.project) {
            return Err(Error::new(8, "项目已变化或备份不属于当前项目，请重新检查"));
        }
        // 只有整包及其回滚替换整套任务，增量的反向快照也必须保留未变更文件。
        if let Scope::Incremental { from, .. } = &target.scope {
            if version::parse(&p.current_version)? != version::parse(from)? {
                return Err(Error::new(
                    8,
                    "当前版本与增量备份不匹配，请使用 GitHub 全量包",
                ));
            }
        } else if p.entry == Some(crate::project::ASH_ARMS_ENTRY) {
            let mut previous = vec![];
            for folder in ["agent", "resource"] {
                collect_files(&self.root, folder, &mut previous)?;
            }
            let names: std::collections::HashSet<_> =
                target.files.keys().map(|s| s.to_lowercase()).collect();
            for name in previous {
                if !names.contains(&name.to_lowercase()) {
                    target.files.insert(name, None);
                }
            }
        }
        self.validate(&target, from)?;
        notify(Event::Step(4));
        self.capture(p, &target)?;
        let journal = self.state.join("transaction.json");
        let mut tx = Transaction {
            committed: false,
            change_config: target.files.keys().any(|s| package::config(s)),
        };
        save(&journal, &tx)?;
        notify(Event::Step(5));
        let applied = self.apply(&target, from).and_then(|_| {
            notify(Event::Step(6));
            self.verify(&target)?;
            tx.committed = true;
            save(&journal, &tx)
        });
        self.resume(&p.project)?;
        applied.map_err(|e| Error::new(8, format!("安装未完成，已恢复原版本。{e}")))
    }

    /// 未提交时恢复，已提交时继续轮换备份，重复中断可再次执行。
    fn resume(&self, project: &str) -> Result<()> {
        let journal = self.state.join("transaction.json");
        if !regular(&journal)? {
            return Ok(());
        }
        let tx: Transaction = read(&journal)?;
        regular(&self.stage())?;
        let before = self.stage().join("before");
        let backup = self.state.join("backup");
        let pending = regular(&before)?;
        let record = if pending {
            &before
        } else if tx.committed && regular(&backup)? {
            &backup
        } else {
            return Err(Error::new(9, "缺少待恢复的备份记录"));
        };
        let mut snap: Snapshot = read(&record.join("record.json"))?;
        // 中断可能使 interface.json 不可读，此时仍可用已保存的项目标识恢复。
        if !snap.project.eq_ignore_ascii_case(project)
            || Project::load(&self.root).is_ok_and(|p| !p.project.eq_ignore_ascii_case(project))
        {
            return Err(Error::new(9, "未完成的更新记录与当前项目不符，已保留现场"));
        }
        if tx.committed {
            if pending {
                discard(&backup)?;
                fs::rename(&before, &backup).map_err(disk)?;
            }
        } else {
            if !tx.change_config {
                snap.files.retain(|name, _| !package::config(name))
            }
            let from = before.join("files");
            self.validate(&snap, &from)
                .and_then(|_| self.apply(&snap, &from))
                .and_then(|_| self.verify(&snap))
                .map_err(|e| {
                    Error::new(
                        9,
                        format!("恢复未完成，已保留备份与事务，请处理后重试。{e}"),
                    )
                })?;
        }
        fs::remove_file(journal).map_err(disk)
    }

    /// 还原备份中的程序，可选恢复当时整份配置。
    pub(crate) fn restore(
        &self,
        p: &Project,
        mut target: Snapshot,
        restore_config: bool,
    ) -> Result<()> {
        if restore_config {
            let mut now = vec![];
            collect_files(&self.root, "config", &mut now)?;
            let old: std::collections::HashSet<_> =
                target.files.keys().map(|s| s.to_lowercase()).collect();
            for name in now {
                if !old.contains(&name.to_lowercase()) {
                    target.files.insert(name, None);
                }
            }
        } else {
            target.files.retain(|name, _| !package::config(name));
        }
        self.change(p, target, &self.state.join("backup/files"), &|_| {})
    }
}

impl Drop for Store {
    /// 只丢弃可重建的下载缓存，未完成的事务必须保留。
    fn drop(&mut self) {
        if matches!(regular(&self.state.join("transaction.json")), Ok(false)) {
            let _ = discard(&self.stage());
        }
    }
}

/// 仅在存在事务时获取写锁，正常启动不创建任何文件。
pub fn recover(root: &Path, project: &str) -> Result<bool> {
    if let Some(state) = state_dir(root)?
        && regular(&state.join("transaction.json"))?
    {
        Store::open(root, project)?;
        return Ok(true);
    }
    Ok(false)
}

/// 在同一项目锁内下载、校验和部署发行包。
pub fn install(
    p: &Project,
    tag: &str,
    asset: &Asset,
    source: Source,
    settings: &Settings,
    notify: &(impl Fn(Event) + Sync),
) -> Result<()> {
    p.require_entry()?;
    asset.checked_hash()?;
    let store = Store::open(&p.root, &p.project)?;
    let stage = store.stage();
    package::space(&stage, asset.size.unwrap_or(0))?;
    let path = stage.join("package.zip");
    notify(Event::Step(1));
    download::fetch(asset, source, settings, &path, &|n| notify(Event::Bytes(n)))?;
    store.deploy(p, tag, asset, source, notify)
}
