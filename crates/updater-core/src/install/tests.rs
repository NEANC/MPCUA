/// 仅在临时目录执行当前测试程序的副本，验证运行中替换和离线撤销。
#[test]
#[cfg(windows)]
fn running_updater() {
    let exe = std::env::current_exe().unwrap();
    if exe.file_name().unwrap() == "MaaUpdater.exe" {
        let root = exe.parent().unwrap();
        let p = Project::load(root).unwrap();
        let store = Store::open(root).unwrap();
        let new = store.stage().join("new");
        fs::create_dir(&new).unwrap();
        fs::write(new.join("interface.json"), pi(2)).unwrap();
        let mut bytes = fs::read(&exe).unwrap();
        bytes.extend(b"new");
        fs::write(new.join("MaaUpdater.exe"), bytes).unwrap();
        store
            .install_tree(
                &p,
                "v2",
                vec!["MaaUpdater.exe".into(), "interface.json".into()],
                &|_| {},
            )
            .unwrap();
        return;
    }
    let folder = fixture();
    let path = folder.path().join("MaaUpdater.exe");
    fs::copy(&exe, &path).unwrap();
    let child = std::process::Command::new(&path)
        .args(["--exact", "install::tests::running_updater"])
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
    assert!(fs::read(&path).unwrap().ends_with(b"new"));
    rollback::restore(&Project::load(folder.path()).unwrap(), false).unwrap();
    assert_eq!(
        download::hash(&path).unwrap(),
        download::hash(&exe).unwrap()
    );
}

use super::*;
use crate::package::tests::pe;
use crate::rollback;

/// 建立独立的可识别项目。
pub(super) fn fixture() -> tempfile::TempDir {
    let d = tempfile::Builder::new()
        .prefix("安装 测试")
        .tempdir()
        .unwrap();
    fs::write(d.path().join("interface.json"), pi(1)).unwrap();
    fs::write(d.path().join("MaaPiCli.exe"), pe(0x8664)).unwrap();
    fs::write(d.path().join("user.txt"), b"private").unwrap();
    fs::create_dir(d.path().join("config")).unwrap();
    fs::write(d.path().join("config/maa_pi_config.json"), b"old").unwrap();
    d
}

/// 生成不同版本的 PI 声明。
fn pi(v: u8) -> String {
    format!(r#"{{"interface_version":2,"name":"demo","github":"x/p","version":"v{v}"}}"#)
}

/// 直接准备已验包目录，在文件事务边界注入测试数据。
fn upgrade(root: &Path, v: u8, notify: &impl Fn(Event)) -> Result<()> {
    let p = Project::load(root)?;
    let store = Store::open(root)?;
    let dest = store.stage().join("new");
    fs::create_dir(&dest).unwrap();
    let mut files = vec!["interface.json".to_owned(), "MaaPiCli.exe".to_owned()];
    fs::write(dest.join("interface.json"), pi(v)).unwrap();
    let mut bytes = pe(0x8664);
    bytes.push(v);
    fs::write(dest.join("MaaPiCli.exe"), bytes).unwrap();
    if v == 2 {
        files.push("special.bin".to_owned());
        fs::write(dest.join("special.bin"), b"added").unwrap();
    }
    store.install_tree(&p, &format!("v{v}"), files, notify)?;
    // 已解压且同卷的文件应直接重命名，避免为数千个资源逐一创建、刷写临时副本。
    assert!(!dest.join("interface.json").exists());
    Ok(())
}

/// 更新仅管理已知文件，回滚支持保留配置或恢复整份快照，回滚本身也可撤销。
#[test]
fn reversible() {
    let dir = fixture();
    let d = dir.path();
    let cfg = d.join("config/maa_pi_config.json");
    upgrade(d, 2, &|_| {}).unwrap();
    assert!(d.join("special.bin").exists());
    fs::write(&cfg, b"updated").unwrap();
    upgrade(d, 3, &|_| {}).unwrap();
    assert!(!d.join("special.bin").exists());
    fs::write(&cfg, b"latest").unwrap();
    fs::write(d.join("config/new"), b"new").unwrap();
    assert_eq!(rollback::info(d).unwrap().unwrap().version, "v2");
    rollback::restore(&Project::load(d).unwrap(), true).unwrap();
    assert_eq!(fs::read(&cfg).unwrap(), b"updated");
    assert!(!d.join("config/new").exists());
    assert_eq!(fs::read(d.join("special.bin")).unwrap(), b"added");
    rollback::restore(&Project::load(d).unwrap(), false).unwrap();
    assert_eq!(fs::read(&cfg).unwrap(), b"updated");
    assert_eq!(fs::read(d.join("user.txt")).unwrap(), b"private");
    assert_eq!(Project::load(d).unwrap().current_version, "v3");
    assert!(!d.join("special.bin").exists());
}

/// 排斥并发写入且拒绝被修改的备份。
#[test]
fn lock_and_tamper() {
    let d = fixture();
    let root = d.path();
    let store = Store::open(root).unwrap();
    assert!(Store::open(root).is_err());
    drop(store);
    upgrade(root, 2, &|_| {}).unwrap();
    fs::write(root.join(".mpcua/backup/files/interface.json"), b"wrong").unwrap();
    assert_eq!(
        rollback::restore(&Project::load(root).unwrap(), false)
            .unwrap_err()
            .code,
        9
    );
    assert_eq!(Project::load(root).unwrap().current_version, "v2");
}

/// 用测试钩子模拟替换后被终止，下次启动先恢复，且不消耗上一版备份。
#[test]
fn interrupted() {
    let d = fixture();
    let root = d.path();
    upgrade(root, 2, &|_| {}).unwrap();
    let result = std::panic::catch_unwind(|| {
        upgrade(root, 3, &|event| {
            if matches!(event, Event::Step(6)) {
                panic!("power loss")
            }
        })
    });
    assert!(result.is_err());
    assert!(recover(root).unwrap());
    assert_eq!(Project::load(root).unwrap().current_version, "v2");
    assert_eq!(rollback::info(root).unwrap().unwrap().version, "v1");
    assert!(!recover(root).unwrap());
}

/// 模拟安装后验证失败，未提交的文件应全部恢复。
#[test]
fn failed_validation() {
    let d = fixture();
    let root = d.path();
    let r = upgrade(root, 2, &|event| {
        if matches!(event, Event::Step(6)) {
            fs::write(root.join("interface.json"), b"corrupt").unwrap();
        }
    });
    assert!(r.is_err());
    assert_eq!(Project::load(root).unwrap().current_version, "v1");
    assert!(!root.join("special.bin").exists());
    assert!(!root.join(".mpcua/transaction.json").exists());
}

/// Windows 打开文件禁止写共享时，项目保持原状。
#[test]
#[cfg(windows)]
fn occupied() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = fixture();
    let _file = File::options()
        .read(true)
        .share_mode(1)
        .open(d.path().join("MaaPiCli.exe"))
        .unwrap();
    assert_eq!(upgrade(d.path(), 2, &|_| {}).unwrap_err().code, 8);
    assert_eq!(Project::load(d.path()).unwrap().current_version, "v1");
}

/// 写菜单设置与安装互斥，且不触碰已有暂存文件。
#[test]
fn settings_only_lock_state() {
    let d = fixture();
    let p = Project::load(d.path()).unwrap();
    let store = Store::open(&p.root).unwrap();
    assert!(save_settings(&p, &Settings::default()).is_err());
    let staging = store.stage();
    drop(store);
    fs::create_dir(&staging).unwrap();
    let file = staging.join("keep");
    fs::write(&file, b"pending").unwrap();
    save_settings(&p, &Settings::default()).unwrap();
    assert_eq!(fs::read(file).unwrap(), b"pending");
}

/// 真实凭据管理器只操作临时项目的独立记录，验证跨目录隔离、替换和清除。
#[test]
#[cfg(windows)]
fn protected_cdk() {
    let dir = fixture();
    let other = fixture();
    let p = Project::load(dir.path()).unwrap();
    let second = Project::load(other.path()).unwrap();
    let key = "private-dummy-cdk-for-local-tests";
    let file = p.root.join(STATE).join("cdk.dat");
    assert!(credentials::load(&p).unwrap().is_none());
    credentials::clear(&p).unwrap();
    assert!(!p.root.join(STATE).exists());
    credentials::save(&p, key).unwrap();
    let first = fs::read(&file);
    let loaded = credentials::load(&p);
    let isolated = credentials::load(&second);
    let invalid = credentials::save(&p, &"X".repeat(3000));
    let retained = fs::read(&file);
    let unchanged = credentials::load(&p);
    let replaced = credentials::save(&p, "private-other");
    let newer = credentials::load(&p);
    let last = fs::read(&file);
    credentials::clear(&p).unwrap();
    assert!(credentials::load(&p).unwrap().is_none());
    assert_eq!(loaded.unwrap().unwrap().as_str(), key);
    assert!(isolated.unwrap().is_none());
    assert!(invalid.is_err());
    assert_eq!(unchanged.unwrap().unwrap().as_str(), key);
    replaced.unwrap();
    assert_eq!(newer.unwrap().unwrap().as_str(), "private-other");
    let first = first.unwrap();
    assert!(!first.windows(key.len()).any(|w| w == key.as_bytes()));
    assert_eq!(first, retained.unwrap());
    assert_ne!(first, last.unwrap());
    assert!(!file.exists());
}

/// 拒绝原子替换时，仍可读回原密文和配套密钥。
#[test]
#[cfg(windows)]
fn cdk_replace_failure() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = fixture();
    let p = Project::load(dir.path()).unwrap();
    save_settings(&p, &Settings::default()).unwrap();
    let file = p.root.join(STATE).join("cdk.dat");
    credentials::save(&p, "private-first").unwrap();
    let held = File::options().read(true).share_mode(1).open(file).unwrap();
    let replaced = credentials::save(&p, "private-later");
    drop(held);
    let loaded = credentials::load(&p);
    credentials::clear(&p).unwrap();
    assert!(replaced.is_err());
    assert_eq!(loaded.unwrap().unwrap().as_str(), "private-first");
}

/// 共用目录的不同 RID 在升级、回滚和单独清除后仍可使用各自的凭据。
#[test]
#[cfg(windows)]
fn cdk_survives_rollback() {
    let dir = fixture();
    let p = Project::load(dir.path()).unwrap();
    let mut other = p.clone();
    other.rid = Some("demo-other".into());
    credentials::save(&p, "private-first").unwrap();
    credentials::save(&other, "private-second").unwrap();
    upgrade(dir.path(), 2, &|_| {}).unwrap();
    rollback::restore(&Project::load(dir.path()).unwrap(), true).unwrap();
    let first = credentials::load(&p);
    credentials::clear(&p).unwrap();
    let file = p.root.join(STATE).join("cdk.dat");
    let kept = file.exists();
    let second = credentials::load(&other);
    credentials::clear(&other).unwrap();
    assert_eq!(first.unwrap().unwrap().as_str(), "private-first");
    assert!(kept && !file.exists());
    assert_eq!(second.unwrap().unwrap().as_str(), "private-second");
    assert!(rollback::info(&p.root).unwrap().is_some());
}

/// 缺省频道仍为正式版，恢复项目配置不改写更新器设置。
#[test]
fn settings_survive_rollback() {
    use crate::provider::Channel;
    let d = fixture();
    let p = Project::load(d.path()).unwrap();
    assert_eq!(load_settings(&p.root).unwrap().channel, Channel::Stable);
    assert!(!p.root.join(STATE).exists());
    upgrade(&p.root, 2, &|_| {}).unwrap();
    let settings = Settings {
        threads: 8,
        ..Settings::default()
    };
    save_settings(&p, &settings).unwrap();
    rollback::restore(&Project::load(d.path()).unwrap(), true).unwrap();
    assert_eq!(load_settings(&p.root).unwrap().threads, 8);
    for invalid in [
        r#"{"threads":0}"#,
        r#"{"proxy":"http://user:password@localhost"}"#,
    ] {
        fs::write(p.root.join(STATE).join("settings.json"), invalid).unwrap();
        assert!(load_settings(&p.root).is_err());
    }
}

/// 只读加载不改目录，首次写操作保留旧设置、备份及凭据密文。
#[test]
fn migrate_legacy() {
    let d = fixture();
    let p = Project::load(d.path()).unwrap();
    let old = p.root.join(".maa-updater");
    fs::create_dir_all(old.join("backup")).unwrap();
    fs::write(old.join("v3.lock"), b"").unwrap();
    fs::write(old.join("settings.json"), br#"{"threads":7}"#).unwrap();
    fs::write(old.join("cdk.dat"), b"opaque").unwrap();
    fs::write(old.join("backup/test"), b"backup").unwrap();
    assert_eq!(load_settings(&p.root).unwrap().threads, 7);
    assert!(!p.root.join(".mpcua").exists());
    save_settings(&p, &Settings::default()).unwrap();
    assert!(!old.exists());
    assert_eq!(fs::read(p.root.join(".mpcua/cdk.dat")).unwrap(), b"opaque");
    assert_eq!(
        fs::read(p.root.join(".mpcua/backup/test")).unwrap(),
        b"backup"
    );
    fs::create_dir(&old).unwrap();
    assert!(save_settings(&p, &Settings::default()).is_err());
    assert!(old.is_dir());
}

/// 既有凭据仅随目录迁移，不重新封装密钥或改写密文。
#[cfg(windows)]
#[test]
fn preserves_credentials_after_rename() {
    let dir = fixture();
    let p = Project::load(dir.path()).unwrap();
    credentials::save(&p, "dummy-test-only").unwrap();
    let state = p.root.join(STATE);
    let bytes = fs::read(state.join("cdk.dat")).unwrap();
    fs::rename(&state, p.root.join(LEGACY)).unwrap();
    let loaded = credentials::load(&p);
    let migrated = fs::read(state.join("cdk.dat"));
    credentials::clear(&p).unwrap();
    assert_eq!(loaded.unwrap().unwrap().as_str(), "dummy-test-only");
    assert_eq!(migrated.unwrap(), bytes);
}
