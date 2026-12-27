//! 镜像补丁只修改已核实的发行文件，沿用整包的差异快照和提交点。
use super::*;

type Directories = BTreeMap<String, bool>;

/// 下载前和取得项目锁后都核对起始版本、镜像身份和完整受管文件。
fn check_baseline(p: &Project, old: &Manifest) -> Result<()> {
    if !p.mirror_enabled
        || p.rid.is_none()
        || pending(&p.root)?
        || !old
            .identity
            .as_ref()
            .is_some_and(|id| id.source == Source::Mirrorchyan && id.matches(p))
    {
        return Err(Error::new(
            7,
            "无法确认增量起始客户端或镜像来源，请重新选择全量包",
        ));
    }
    require_baseline(p, old)?;
    verify_files(&p.root, &old.files)
}

/// 浏览候选只读检查基线，不申请新的下载链接。
pub fn incremental_ready(p: &Project) -> bool {
    identity::load(&p.root)
        .and_then(|old| check_baseline(p, &old))
        .is_ok()
}

/// 仅资源补丁沿用原 PI，只替换顶层版本字符串，保留注释、嵌套字段和 BOM。
fn update_version(p: &Project, dest: &Path, tag: &str) -> Result<()> {
    let invalid = || Error::new(7, "增量包缺少项目声明，无法定位原版本字段");
    let mut text = fs::read_to_string(guarded(&p.root, "interface.json")?).map_err(disk)?;
    let pi = text.trim_start_matches('\u{feff}');
    let offset = text.len() - pi.len();
    let parsed = jsonc_parser::parse_to_ast(pi, &Default::default(), &Default::default())
        .map_err(|_| invalid())?;
    let value = parsed
        .value
        .as_ref()
        .and_then(|v| v.as_object())
        .and_then(|obj| obj.get_string("version"))
        .ok_or_else(invalid)?;
    if value.value != p.current_version {
        return Err(invalid());
    }
    let range = value.range;
    text.replace_range(
        offset + range.start..offset + range.end,
        &serde_json::to_string(tag).map_err(|_| invalid())?,
    );
    use std::io::Write;
    File::create_new(dest.join("interface.json"))
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map_err(disk)
}

/// 仅在暂存区补齐识别入口、运行库和辅助文件所需的未变内容，不链接原文件。
fn preview_files(root: &Path, dest: &Path, files: &Hashes) -> Result<()> {
    for name in files.keys() {
        let lower = name.to_ascii_lowercase();
        if !(lower.ends_with(".exe")
            || lower.ends_with("maaframework.dll")
            || lower == "mfaavalonia.dll"
            || lower == "page/index.html"
            || lower.ends_with(".deps.json")
            || lower.ends_with(".runtimeconfig.json"))
        {
            continue;
        }
        let output = guarded(dest, name)?;
        if !output.exists() {
            fs::create_dir_all(output.parent().unwrap()).map_err(disk)?;
            let mut file = File::create_new(&output).map_err(disk)?;
            io::copy(
                &mut File::open(guarded(root, name)?).map_err(disk)?,
                &mut file,
            )
            .map_err(disk)?;
        }
    }
    Ok(())
}

impl Store {
    /// 清单新增路径必须不存在，修改和删除路径必须归属于该起始发行版。
    pub(super) fn incremental(
        &self,
        p: &Project,
        tag: &str,
        path: &Path,
        old: Manifest,
        notify: &impl Fn(Event),
    ) -> Result<()> {
        check_baseline(p, &old)?;
        if !version::newer(tag, &p.current_version)? {
            return Err(Error::new(7, "增量包仅可升级到较新的版本"));
        }
        let dest = self.stage().join("new");
        let changes = package::unpack_incremental(path, &dest)?;
        let keep = protected(p, &old)?;
        let mut next = old.clone();
        let mut dirs = Directories::new();
        let invalid =
            |path: &str| Error::new(7, format!("增量路径与受管文件或本地数据冲突：{path}"));
        for name in changes.deleted.iter().chain(&changes.modified) {
            if !old.files.contains_key(name) || conflict(&keep, name) {
                return Err(invalid(name));
            }
        }
        for name in &changes.deleted {
            if name.eq_ignore_ascii_case("interface.json")
                || name.eq_ignore_ascii_case("MaaUpdater.exe")
            {
                return Err(invalid(name));
            }
            next.files.remove(name);
        }
        for name in changes.added.iter().chain(&changes.added_dir) {
            if regular(&guarded(&p.root, name)?)? || conflict(&keep, name) {
                return Err(invalid(name));
            }
        }
        for name in changes.added.iter().chain(&changes.modified) {
            next.files.insert(
                name.clone(),
                download::hash(&guarded(&dest, name)?).map_err(disk)?,
            );
        }
        for dir in &changes.deleted_dir {
            let original = guarded(&p.root, dir)?;
            let prefix = format!("{dir}/");
            if conflict(&keep, dir)
                || !original.is_dir()
                || !old.files.keys().any(|name| name.starts_with(&prefix))
                || next.files.keys().any(|name| name.starts_with(&prefix))
            {
                return Err(invalid(dir));
            }
            dirs.insert(dir.clone(), false);
        }
        for name in changes.added.iter().chain(&changes.added_dir) {
            let mut child = name.as_str();
            while let Some((parent, _)) = child.rsplit_once('/') {
                let path = guarded(&p.root, parent)?;
                if !path.exists() {
                    dirs.insert(parent.into(), true);
                } else if !path.is_dir() {
                    return Err(invalid(parent));
                }
                child = parent;
            }
        }
        dirs.extend(changes.added_dir.into_iter().map(|name| (name, true)));
        if !dest.join("interface.json").exists() {
            update_version(p, &dest, tag)?;
            next.files.insert(
                "interface.json".into(),
                download::hash(&dest.join("interface.json")).map_err(disk)?,
            );
        }
        preview_files(&p.root, &dest, &next.files)?;
        let target = package::inspect(&dest, p, tag)?;
        if target.client != p.client
            || target.rid != p.rid
            || target.multiplatform != p.multiplatform
            || target.repo != p.repo
        {
            return Err(Error::new(7, "增量包不能改变客户端、仓库或镜像身份"));
        }
        next.identity = Some(Identity::new(&target, Source::Mirrorchyan)?);
        self.deploy(p, old, next, dirs, false, notify)
    }
}

/// 目录只允许按需新建或清理空目录，用户后来新增的内容留在原处。
pub(super) fn apply_directories(root: &Path, dirs: &Directories) -> Result<()> {
    for (name, &exists) in dirs.iter().rev() {
        let path = guarded(root, name)?;
        if exists {
            fs::create_dir_all(&path).map_err(disk)?;
        } else if path.try_exists().map_err(disk)?
            && fs::read_dir(&path).map_err(disk)?.next().is_none()
        {
            fs::remove_dir(&path).map_err(disk)?;
        }
    }
    Ok(())
}
