//! 项目级互斥、备份和可重入的文件事务。
#[cfg(windows)]
pub mod credentials;
#[cfg(test)]
pub(crate) mod tests;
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

const STATE: &str = ".mpcua";
const LEGACY: &str = ".maa-updater";
mod identity;
mod incremental;
use identity::{Hashes, Identity, Manifest, conflict, protected, verify_files};
pub use identity::{protected_paths, repair_project, trusted_mirror};
pub use incremental::incremental_ready;

pub struct Switch {
    pub from: String,
    pub to: String,
    pub original_size: Option<u64>,
    pub needs_original: bool,
}

pub enum Intent<'a> {
    Automatic,
    Manual(&'a mut dyn FnMut(&Switch) -> Result<()>),
    Repair,
}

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
    manifest: Manifest,
    #[serde(default)]
    applies_to: Option<Identity>,
    #[serde(default)]
    protected: Hashes,
    #[serde(default)]
    directories: BTreeMap<String, bool>,
    // 仅用于将预检结果与实际捕获的原件比对，不随备份持久化。
    #[serde(skip)]
    observed: BTreeMap<String, Option<String>>,
    // None 标记当时不存在的文件，回滚时只删除这些新增文件。
    files: BTreeMap<String, Option<String>>,
}

#[derive(Serialize, Deserialize)]
struct Transaction {
    committed: bool,
    change_config: bool,
    #[serde(default)]
    repair: bool,
}

pub(crate) struct Store {
    root: PathBuf,
    state: PathBuf,
    _lock: File,
}

impl Snapshot {
    /// 旧备份仅含版本，无法确认客户端时不猜测名称。
    pub(crate) fn client(&self) -> Option<String> {
        self.manifest.identity.as_ref().map(|id| id.client.clone())
    }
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
    let current = root.join(STATE);
    let old = root.join(LEGACY);
    let state = match (regular(&current)?, regular(&old)?) {
        (true, true) => {
            return Err(Error::new(
                8,
                ".mpcua 和 .maa-updater 同时存在，请核对后只保留一套更新记录",
            ));
        }
        (true, false) => current,
        (false, true) => old,
        _ => return Ok(None),
    };
    let marker = state.join("v3.lock");
    if !regular(&marker)? || !marker.is_file() {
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
fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    regular(path)?;
    let mut file = NamedTempFile::new_in(path.parent().unwrap()).map_err(disk)?;
    serde_json::to_writer(&mut file, value).map_err(|_| Error::new(8, "无法写入更新记录"))?;
    file.as_file().sync_all().map_err(disk)?;
    file.persist(path).map_err(|e| disk(e.error))?;
    Ok(())
}

/// 仅在拿到项目锁后比较磁盘快照，刷新缓存不得触发旧版状态迁移。
pub(crate) fn save_compat_cache(
    root: &Path,
    value: &impl Serialize,
    check: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let (state, _lock) = acquire(root)?;
    if state.ends_with(LEGACY) || regular(&state.join("transaction.json"))? {
        return Err(Error::new(8, "状态目录待迁移或恢复，暂不写入兼容规则"));
    }
    let dir = state.join("cache");
    if !regular(&dir)? {
        fs::create_dir(&dir).map_err(disk)?;
    }
    let path = dir.join("compatibility.json");
    regular(&path)?;
    check(&path)?;
    save(&path, value)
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

/// 只读提示中断状态，查看信息和查版不会回放事务。
pub fn pending(root: &Path) -> Result<bool> {
    match state_dir(root)? {
        Some(state) => regular(&state.join("transaction.json")),
        None => Ok(false),
    }
}

/// 先锁住实际使用的目录，旧目录未处理完的事务必须留在原处恢复。
fn acquire(root: &Path) -> Result<(PathBuf, File)> {
    let state = if let Some(existing) = state_dir(root)? {
        existing
    } else {
        let new = root.join(STATE);
        fs::create_dir(&new).map_err(disk)?;
        File::create_new(new.join("v3.lock")).map_err(disk)?;
        new
    };
    let lock = File::options()
        .read(true)
        .write(true)
        .open(state.join("v3.lock"))
        .map_err(disk)?;
    lock.try_lock()
        .map_err(|_| Error::new(8, "另一个更新器正在操作此项目"))?;
    Ok((state, lock))
}

/// 只获取项目锁，保存设置时不初始化安装事务或清理暂存目录。
fn lock_state(root: &Path) -> Result<(PathBuf, File)> {
    let (state, lock) = acquire(root)?;
    if !state.ends_with(LEGACY) {
        return Ok((state, lock));
    }
    if regular(&state.join("transaction.json"))? {
        return Err(Error::new(8, "旧目录有未完成的事务，请先恢复"));
    }
    // Windows 不允许重命名含打开句柄的目录。并发占用时重命名失败，重新加锁前不写数据。
    drop(lock);
    fs::rename(&state, root.join(STATE)).map_err(disk)?;
    acquire(root)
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

/// 仅枚举 config 下的常规文件，保留相对路径。
fn configs(root: &Path, folder: &str, names: &mut Vec<String>) -> Result<()> {
    let dir = guarded(root, folder)?;
    if !dir.exists() {
        return Ok(());
    }
    for item in fs::read_dir(&dir).map_err(disk)? {
        let item = item.map_err(disk)?;
        let part = item
            .file_name()
            .into_string()
            .map_err(|_| Error::new(8, "配置文件名无法读取"))?;
        let name = format!("{folder}/{part}");
        regular(&item.path())?;
        if item.path().is_dir() {
            configs(root, &name, names)?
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
        for attempt in 0..3 {
            match File::options()
                .read(true)
                .write(true)
                .share_mode(0)
                .open(path)
            {
                Ok(_) => break,
                Err(e) if attempt < 2 && matches!(e.raw_os_error(), Some(32 | 33)) => {
                    std::thread::sleep(std::time::Duration::from_millis(180))
                }
                Err(_) => {
                    return Err(Error::new(
                        8,
                        format!(
                            "目标文件被占用或只读，请退出相关程序后重试（{}）",
                            path.display()
                        ),
                    ));
                }
            }
        }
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
    /// 更新和回滚先恢复旧事务，再准备全新的同卷暂存区。
    pub(crate) fn open(root: &Path) -> Result<Self> {
        let root = root.canonicalize().map_err(disk)?;
        if let Some(legacy) = state_dir(&root)?
            && legacy.ends_with(LEGACY)
            && pending(&root)?
        {
            let (state, lock) = acquire(&root)?;
            let previous = Store {
                root: root.clone(),
                state,
                _lock: lock,
            };
            previous.resume()?;
        }
        let (state, lock) = lock_state(&root)?;
        let store = Store {
            root,
            state,
            _lock: lock,
        };
        store.resume()?;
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
        identity::load(&self.root)
    }

    /// 在写目标目录前完成文件占用、容量、原始文件及配置快照。
    fn capture(&self, p: &Project, target: &Snapshot, previous: Manifest) -> Result<()> {
        let mut names = target.files.keys().cloned().collect::<Vec<_>>();
        configs(&self.root, "config", &mut names)?;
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
        let mut snap = Snapshot {
            project: p.project.clone(),
            version: p.current_version.clone(),
            created: chrono::Utc::now().timestamp(),
            manifest: previous,
            applies_to: target.manifest.identity.clone(),
            protected: target.protected.clone(),
            directories: BTreeMap::new(),
            files: BTreeMap::new(),
            observed: BTreeMap::new(),
        };
        if snap.manifest.identity.is_none() && p.entry.is_some() {
            snap.manifest.identity = Some(Identity::new(p, Source::Auto)?);
        }
        for name in target.directories.keys() {
            snap.directories
                .insert(name.clone(), guarded(&self.root, name)?.is_dir());
        }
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
            if target
                .observed
                .get(&name)
                .is_some_and(|expected| expected != &hash)
            {
                return Err(Error::new(8, format!("文件在预检后发生变化：{name}")));
            }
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
        for name in target.directories.keys() {
            let dir = guarded(&self.root, name)?;
            if package::protected(name)
                || conflict(&target.protected, name)
                || (dir.exists() && !dir.is_dir())
            {
                return Err(Error::new(8, format!("目录与本地文件冲突：{name}")));
            }
        }
        let mut max = 0;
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

    /// 新包同卷重命名，回放时保留备份原件，已恢复的内容不再改写。
    fn apply(&self, target: &Snapshot, from: &Path) -> Result<()> {
        let mut own = None;
        let staging = self.stage();
        let fresh = from == staging.join("new");
        for (name, hash) in &target.files {
            if hash.is_none() {
                let path = guarded(&self.root, name)?;
                if !current(&path) && path.try_exists().map_err(disk)? {
                    fs::remove_file(path).map_err(disk)?;
                }
            }
        }
        incremental::apply_directories(&self.root, &target.directories)?;
        for (name, hash) in target.files.iter().filter(|(_, hash)| hash.is_some()) {
            let path = guarded(&self.root, name)?;
            if current(&path) {
                if let Some(h) = hash
                    && download::verify(&path, h).is_err()
                {
                    if !name.eq_ignore_ascii_case("MaaUpdater.exe") {
                        return Err(Error::new(8, "更新器与目标文件路径冲突"));
                    }
                    own = Some(guarded(from, name)?);
                }
                continue;
            }
            if let Some(h) = hash {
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
        }
        if let Some(next) = own {
            self_replace::self_replace(next).map_err(disk)?
        }
        save(&self.state.join("manifest.json"), &target.manifest)
    }

    /// 核对写入内容、已移除文件和版本，恢复时也执行。
    fn verify(&self, target: &Snapshot, damaged: bool) -> Result<()> {
        for (name, hash) in &target.files {
            let path = guarded(&self.root, name)?;
            if let Some(h) = hash {
                download::verify(&path, h)?
            } else if path.try_exists().map_err(disk)? && !current(&path) {
                return Err(Error::new(8, "旧文件清理失败"));
            }
        }
        for (name, exists) in &target.directories {
            let path = guarded(&self.root, name)?;
            if *exists && !path.is_dir() {
                return Err(Error::new(8, format!("目标目录缺失：{name}")));
            }
        }
        verify_files(&self.root, &target.protected)?;
        if damaged {
            return Ok(());
        }
        let p = Project::load(&self.root)?;
        p.require_entry()?;
        if target
            .manifest
            .identity
            .as_ref()
            .is_some_and(|id| !id.matches(&p))
        {
            return Err(Error::new(8, "安装后的客户端身份不符"));
        }
        verify_files(&self.root, &target.manifest.files)?;
        if !p.project.eq_ignore_ascii_case(&target.project)
            || version::parse(&p.current_version)? != version::parse(&target.version)?
        {
            return Err(Error::new(8, "安装结果与目标版本不符"));
        }
        Ok(())
    }

    /// 单元测试直接注入已确认身份的文件，正式安装通过 inspect 读取目标。
    #[cfg(test)]
    fn install_tree(
        &self,
        p: &Project,
        tag: &str,
        files: Vec<String>,
        notify: &impl Fn(Event),
    ) -> Result<()> {
        let mut next = p.clone();
        next.current_version = tag.into();
        let new = self.tree_manifest(&next, Source::Github, files)?;
        let old = self.manifest()?;
        self.deploy(p, old, new, BTreeMap::new(), false, notify)
    }

    /// 构造完整受管清单，变更集另行计算。
    fn tree_manifest(&self, p: &Project, source: Source, files: Vec<String>) -> Result<Manifest> {
        let from = self.stage().join("new");
        let mut manifest = Manifest {
            identity: Some(Identity::new(p, source)?),
            files: Hashes::new(),
        };
        for name in files {
            let hash = download::hash(&guarded(&from, &name)?).map_err(disk)?;
            manifest.files.insert(name, hash);
        }
        Ok(manifest)
    }

    /// 在备份前比较本地文件，仅将会写入或移除的路径纳入事务。
    fn deploy(
        &self,
        p: &Project,
        mut old: Manifest,
        mut new: Manifest,
        directories: BTreeMap<String, bool>,
        repair: bool,
        notify: &impl Fn(Event),
    ) -> Result<()> {
        let from = self.stage().join("new");
        let switching = !repair && new.identity.as_ref().map(|v| &v.client) != p.client.as_ref();
        if !repair && old.identity.as_ref().is_some_and(|id| !id.matches(p)) {
            return Err(Error::new(8, "安装记录与当前项目身份不符，已停止写入"));
        }
        let keep = protected(p, &old)?;
        let mut changes = BTreeMap::new();
        let mut observed = BTreeMap::new();
        let mut new_names = std::collections::HashSet::new();
        let previous: BTreeMap<_, _> = old
            .files
            .iter()
            .map(|(k, v)| (k.to_lowercase(), v))
            .collect();
        for (name, hash) in &new.files {
            let path = guarded(&self.root, name)?;
            let lower = name.to_lowercase();
            let exists = path.try_exists().map_err(disk)?;
            let actual = if exists {
                Some(download::hash(&path).map_err(disk)?)
            } else {
                None
            };
            if conflict(&keep, name) && actual.as_ref() != Some(hash) {
                return Err(Error::new(8, format!("更新将覆盖外加 CLI：{name}")));
            }
            new_names.insert(lower.clone());
            if actual.as_ref() == Some(hash) {
                continue;
            }
            if repair && !previous.contains_key(&lower) {
                return Err(Error::new(8, format!("修复范围超出原发行清单：{name}")));
            }
            if switching && exists && previous.get(&lower).copied() != actual.as_ref() {
                return Err(Error::new(
                    8,
                    format!("切换将覆盖来源不明或已修改的文件：{name}"),
                ));
            }
            observed.insert(name.clone(), actual);
            changes.insert(name.clone(), Some(hash.clone()));
        }
        new.files.retain(|name, _| !conflict(&keep, name));
        // 已改动的旧文件不再作为可删除的发行文件，也不能当作快照外的原件。
        for name in old.files.keys() {
            guarded(&self.root, name)?;
        }
        if !repair {
            old.files.retain(|name, hash| {
                !conflict(&keep, name) && download::verify(&self.root.join(name), hash).is_ok()
            });
        }
        for name in old.files.keys() {
            if !new_names.contains(&name.to_lowercase())
                && !package::protected(name)
                && !conflict(&keep, name)
                && !name.eq_ignore_ascii_case("MaaUpdater.exe")
                && !repair
            {
                observed.insert(name.clone(), Some(old.files[name].clone()));
                changes.insert(name.clone(), None);
            }
        }
        let target = Snapshot {
            project: p.project.clone(),
            version: new.identity.as_ref().unwrap().version.clone(),
            created: 0,
            manifest: new,
            files: changes,
            observed,
            applies_to: None,
            protected: keep,
            directories,
        };
        self.change(p, &target, &from, notify, repair, old)
    }

    /// 安装和回滚共享提交点，结果验证前的任何失败都回放原文件。
    fn change(
        &self,
        p: &Project,
        target: &Snapshot,
        from: &Path,
        notify: &impl Fn(Event),
        repair: bool,
        previous: Manifest,
    ) -> Result<()> {
        if p != &Project::load(&self.root)? || !p.project.eq_ignore_ascii_case(&target.project) {
            return Err(Error::new(8, "项目已变化或备份不属于当前项目，请重新检查"));
        }
        verify_files(&self.root, &target.protected)?;
        if let Some(path) = target
            .files
            .keys()
            .find(|path| conflict(&target.protected, path))
        {
            return Err(Error::new(8, format!("文件与受保护的 CLI 冲突：{path}")));
        }
        self.validate(target, from)?;
        notify(Event::Step(4));
        if !repair {
            verify_files(&self.root, &previous.files)?;
        }
        self.capture(p, target, previous)?;
        verify_files(&self.root, &target.protected)?;
        if !repair && Project::load(&self.root)? != *p {
            return Err(Error::new(8, "备份期间项目发生变化，请重新检查"));
        }
        let journal = self.state.join("transaction.json");
        let mut tx = Transaction {
            committed: false,
            repair,
            change_config: target.files.keys().any(|s| package::config(s)),
        };
        save(&journal, &tx)?;
        notify(Event::Step(5));
        let applied = self.apply(target, from).and_then(|_| {
            notify(Event::Step(6));
            self.verify(target, false)?;
            tx.committed = true;
            save(&journal, &tx)
        });
        self.resume()?;
        applied.map_err(|e| Error::new(8, format!("安装未完成，已恢复原版本。{e}")))
    }

    /// 未提交时恢复，已提交时继续轮换备份，重复中断可再次执行。
    fn resume(&self) -> Result<()> {
        let journal = self.state.join("transaction.json");
        if !regular(&journal)? {
            return Ok(());
        }
        let tx: Transaction = read(&journal)?;
        regular(&self.stage())?;
        let before = self.stage().join("before");
        if tx.committed && tx.repair {
            // 修复前的损坏状态不能替换上一次健康回滚点。
        } else if tx.committed {
            let backup = self.state.join("backup");
            if regular(&before)? {
                discard(&backup)?;
                fs::rename(&before, &backup).map_err(disk)?;
            } else if !regular(&backup)? {
                return Err(Error::new(9, "缺少待完成的备份记录"));
            }
        } else {
            regular(&before)?;
            let mut snap: Snapshot = read(&before.join("record.json"))?;
            if !tx.change_config {
                snap.files.retain(|name, _| !package::config(name))
            }
            let from = before.join("files");
            self.validate(&snap, &from)
                .and_then(|_| self.apply(&snap, &from))
                .and_then(|_| self.verify(&snap, tx.repair))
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
        if target.applies_to.as_ref().is_some_and(|id| !id.matches(p)) {
            return Err(Error::new(9, "备份适用的客户端或版本不符"));
        }
        let current_manifest = self.manifest()?;
        if current_manifest
            .identity
            .as_ref()
            .is_some_and(|id| !id.matches(p))
        {
            return Err(Error::new(9, "当前安装与受管记录不符"));
        }
        target.protected = protected(p, &current_manifest)?;
        // Windows 上不同客户端的同一入口可能仅大小写不同，例如 m9a.exe 与 M9A.exe。
        let changed: std::collections::HashSet<_> =
            target.files.keys().map(|s| s.to_lowercase()).collect();
        for (name, hash) in &current_manifest.files {
            if changed.contains(&name.to_lowercase()) {
                download::verify(&guarded(&self.root, name)?, hash)
                    .map_err(|_| Error::new(9, format!("回滚将覆盖已修改的文件：{name}")))?;
            }
        }
        for (name, hash) in &target.manifest.files {
            if !changed.contains(&name.to_lowercase()) {
                download::verify(&guarded(&self.root, name)?, hash)?;
            }
        }
        if restore_config {
            let mut now = vec![];
            configs(&self.root, "config", &mut now)?;
            for name in now {
                if !changed.contains(&name.to_lowercase()) {
                    target.files.insert(name, None);
                }
            }
        } else {
            target.files.retain(|name, _| !package::config(name));
        }
        self.change(
            p,
            &target,
            &self.state.join("backup/files"),
            &|_| {},
            false,
            current_manifest,
        )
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
pub fn recover(root: &Path) -> Result<bool> {
    if let Some(state) = state_dir(root)?
        && regular(&state.join("transaction.json"))?
    {
        Store::open(root)?;
        return Ok(true);
    }
    Ok(false)
}

/// 在同一项目锁内下载、校验和部署自动匹配的发行包。
pub fn install(
    p: &Project,
    tag: &str,
    asset: &Asset,
    source: Source,
    settings: &Settings,
    notify: &(impl Fn(Event) + Sync),
) -> Result<()> {
    let provider = crate::provider::Provider::new(settings)?;
    install_with_provider(p, tag, asset, source, notify, Intent::Automatic, &provider)
}

/// 目标包和用来核实最初安装的原版包都必须独立通过校验。
fn fetch_checked(
    asset: &Asset,
    source: Source,
    settings: &Settings,
    path: &Path,
    notify: &(impl Fn(Event) + Sync),
) -> Result<()> {
    let hash = asset.checked_hash()?;
    package::space(path.parent().unwrap(), asset.size.unwrap_or(0))?;
    download::fetch(asset, source, settings, path, &|n| notify(Event::Bytes(n)))?;
    if let Some(size) = asset.size
        && path.metadata().map_err(disk)?.len() != size
    {
        return Err(Error::new(7, "实际文件大小与发行包记录不符"));
    }
    notify(Event::Step(2));
    download::verify(path, hash)
}

/// 原版只能从当前客户端的精确标签中唯一选出。
fn original_asset(p: &Project, provider: &crate::provider::Provider) -> Result<Asset> {
    let release = provider.by_tag(p, &p.current_version)?;
    let original = release.select(None)?;
    original.checked_hash()?;
    Ok(original.clone())
}

/// 首次切换仅接管与旧版原包逐字节一致的文件，保留用户加装内容。
fn original_manifest(
    p: &Project,
    asset: &Asset,
    settings: &Settings,
    stage: &Path,
    notify: &(impl Fn(Event) + Sync),
) -> Result<Manifest> {
    let path = stage.join("original.zip");
    fetch_checked(asset, Source::Github, settings, &path, notify)?;
    let dest = stage.join("original");
    let files = package::unpack(&path, &dest, p, &p.current_version)?;
    let mut old = Manifest {
        identity: Some(Identity::new(p, Source::Github)?),
        files: Hashes::new(),
    };
    for name in files {
        let hash = download::hash(&guarded(&dest, &name)?).map_err(disk)?;
        if download::verify(&guarded(&p.root, &name)?, &hash).is_ok() {
            old.files.insert(name, hash);
        }
    }
    require_baseline(p, &old)?;
    Ok(old)
}

/// 必须能核实原客户端和项目文件，才能据此清理旧文件。
fn require_baseline(p: &Project, old: &Manifest) -> Result<()> {
    for name in [p.require_entry()?, "interface.json"] {
        let hash = old
            .files
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
            .ok_or_else(|| Error::new(8, format!("原版文件归属无法确认：{name}")))?;
        download::verify(&guarded(&p.root, name)?, hash)?;
    }
    Ok(())
}

/// 找出整包将替换且旧清单无法证明归属的纯 CLI 文件。
fn unverified_cli<'a>(p: &'a Project, old: &Manifest, new: &Manifest) -> Result<Option<&'a str>> {
    if p.client.as_deref() != Some("PiCLI") {
        return Ok(None);
    }
    for name in &p.cli_paths {
        if old.files.keys().any(|key| key.eq_ignore_ascii_case(name)) {
            continue;
        }
        if let Some((_, hash)) = new
            .files
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            && download::verify(&guarded(&p.root, name)?, hash).is_err()
        {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

/// 在项目锁内重新验证已选目标，跨客户端安装必须经 TUI 的独立确认。
pub fn install_with(
    p: &Project,
    tag: &str,
    asset: &Asset,
    source: Source,
    settings: &Settings,
    notify: &(impl Fn(Event) + Sync),
    intent: Intent<'_>,
) -> Result<()> {
    let provider = crate::provider::Provider::new(settings)?;
    install_with_provider(p, tag, asset, source, notify, intent, &provider)
}

/// 按单一 Provider 快照复核所选目标和旧版原包，再进入可回滚事务。
pub fn install_with_provider(
    p: &Project,
    tag: &str,
    asset: &Asset,
    source: Source,
    notify: &(impl Fn(Event) + Sync),
    mut intent: Intent<'_>,
    provider: &crate::provider::Provider,
) -> Result<()> {
    p.require_entry()?;
    let repair = matches!(intent, Intent::Repair);
    let store = Store::open(&p.root)?;
    let current = Project::load(&p.root)?;
    if repair {
        if repair_project(&current)? != *p
            || version::parse(tag)? != version::parse(&p.current_version)?
        {
            return Err(Error::new(8, "修复必须使用已核实的原版本"));
        }
    } else if current != *p {
        return Err(Error::new(8, "本地项目已变化，请重新选包"));
    }
    provider.ensure_current(&current)?;
    let mut old = store.manifest()?;
    let keep = protected(&current, &old)?;
    let stage = store.stage();
    let path = stage.join("package.zip");
    if source == Source::Github
        && asset.repo != p.repo
        && !(p.adapted
            && matches!(intent, Intent::Manual(_))
            && matches!(asset.repo.as_str(), "MAA1999/M9A" | "MAA1999/m9a-cli"))
    {
        return Err(Error::new(7, "发行包与项目仓库不匹配"));
    }
    if let Some(from) = &asset.incremental_from
        && (source != Source::Mirrorchyan
            || repair
            || from != &p.current_version
            || asset.client != p.client
            || asset.architecture != p.architecture
            || !version::newer(tag, &p.current_version)?
            || !incremental_ready(p))
    {
        return Err(Error::new(
            7,
            "增量包的来源、客户端或起始版本已失效，请重新选包",
        ));
    }

    let expected_client = asset.client.as_deref().ok_or_else(|| {
        Error::new(
            7,
            if source == Source::Mirrorchyan {
                "镜像附件尚未绑定本地客户端，禁止安装"
            } else {
                "GitHub 附件未能确认客户端身份，禁止安装"
            },
        )
    })?;
    if asset.architecture.as_deref() != Some("x64") {
        return Err(Error::new(7, "发行附件未能确认 Windows x64 架构，禁止安装"));
    }
    let switching = Some(expected_client) != p.client.as_deref();
    if switching
        && (source != Source::Github
            || asset.incremental_from.is_some()
            || !matches!(intent, Intent::Manual(_)))
    {
        return Err(Error::new(7, "仅允许手动确认 GitHub 整包切换客户端"));
    }
    asset.checked_hash()?;

    let trusted_old =
        old.identity.as_ref().is_some_and(|id| id.matches(p)) && !old.files.is_empty();
    let mut original = if switching && !trusted_old {
        Some(original_asset(p, provider)?)
    } else {
        None
    };
    if switching && trusted_old {
        require_baseline(p, &old)?;
    }
    if let Intent::Manual(confirm) = &mut intent {
        confirm(&Switch {
            from: p
                .client
                .clone()
                .ok_or_else(|| Error::new(7, "当前客户端身份不明"))?,
            to: expected_client.to_owned(),
            original_size: original.as_ref().and_then(|a| a.size),
            needs_original: original.is_some(),
        })?;
        let latest = Project::load(&p.root)?;
        if latest != *p {
            return Err(Error::new(8, "确认期间本地项目已变化，请重新选包"));
        }
        provider.ensure_current(&latest)?;
    }

    notify(Event::Step(1));
    fetch_checked(asset, source, provider.settings(), &path, notify)?;
    notify(Event::Step(3));
    if asset.incremental_from.is_some() {
        verify_files(&p.root, &keep)?;
        return store.incremental(p, tag, &path, old, notify);
    }
    let dest = stage.join("new");
    let files = package::extract(&path, &dest)?;
    if files
        .iter()
        .any(|name| name.eq_ignore_ascii_case("changes.json"))
    {
        return Err(Error::new(7, "全量包不能含有增量清单"));
    }
    let next = package::inspect(&dest, p, tag)?;
    if source == Source::Mirrorchyan
        && (next.rid != p.rid || next.repo != p.repo || next.multiplatform != p.multiplatform)
    {
        return Err(Error::new(
            7,
            "镜像包对应的仓库或资源声明已变化，请核实 GitHub 整包",
        ));
    }
    if source == Source::Github && !asset.repo.eq_ignore_ascii_case(&next.repo) {
        return Err(Error::new(7, "包内仓库与所选仓库不一致"));
    }
    if asset.client.as_deref() != next.client.as_deref() {
        return Err(Error::new(7, "附件标记与包内客户端不符"));
    }
    if switching && let Some(asset) = original.take() {
        old = original_manifest(p, &asset, provider.settings(), &stage, notify)?;
    }
    verify_files(&p.root, &keep)?;
    let new = store.tree_manifest(&next, source, files)?;
    if !repair && p.client == next.client && unverified_cli(p, &old, &new)?.is_some() {
        let original = match original.take() {
            Some(asset) => asset,
            None => original_asset(p, provider)?,
        };
        old = original_manifest(p, &original, provider.settings(), &stage, notify)?;
        if let Some(name) = unverified_cli(p, &old, &new)? {
            return Err(Error::new(8, format!("原包无法证明 CLI 文件归属：{name}")));
        }
        // 首次普通升级不推断旧版的删除项。
        old.files.retain(|name, _| new.files.contains_key(name));
    }
    store.deploy(&current, old, new, BTreeMap::new(), repair, notify)
}
