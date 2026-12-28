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
    fs::write(d.path().join("MaaFramework.dll"), pe(0x8664)).unwrap();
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

/// 用户拒绝跨客户端安装时，应先于任何包体校验或请求返回。
#[test]
fn declined_switch_precedes_package_fetch() {
    let dir = fixture();
    upgrade(dir.path(), 2, &|_| {}).unwrap();
    let p = Project::load(dir.path()).unwrap();
    let provider = crate::provider::Provider::new(&Settings::default()).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let requests = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let server_requests = requests.clone();
    let (finished, stop) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    drop(stream);
                    server_requests.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if stop.try_recv().is_ok() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Err(error) => panic!("本地监听失败：{error}"),
            }
        }
    });
    let asset = Asset {
        repo: p.repo.clone(),
        name: "demo-MXU-win-x64-v3.zip".into(),
        size: Some(12),
        sha256: Some("0".repeat(64)),
        client: Some("MXU".into()),
        architecture: Some("x64".into()),
        incremental_from: None,
        reason: None,
        url: format!("https://{address}/package.zip"),
        api_url: None,
    };
    let mut confirmed = false;
    let bytes = std::sync::atomic::AtomicU64::new(0);
    let result = install_with_provider(
        &p,
        "v3",
        &asset,
        Source::Github,
        &|event| {
            if let Event::Bytes(n) = event {
                bytes.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
            }
        },
        Intent::Manual(&mut |_| {
            confirmed = true;
            Err(Error::new(8, "用户拒绝"))
        }),
        &provider,
    );
    assert!(confirmed);
    assert_eq!(bytes.load(std::sync::atomic::Ordering::Relaxed), 0);
    assert_eq!(result.unwrap_err().message, "用户拒绝");
    finished.send(()).unwrap();
    server.join().unwrap();
    assert_eq!(requests.load(std::sync::atomic::Ordering::Relaxed), 0);
}

/// 首次切换可查旧版元数据。用户确认期间同名附件变更时，两个 ZIP 都不能下载。
#[test]
fn changed_manual_asset_stops_before_both_archives() {
    let dir = fixture();
    let p = Project::load(dir.path()).unwrap();
    let release = |tag: &str, client: &str, hash: &str| {
        serde_json::json!({
            "tag_name":tag,"assets":[{"name":format!("demo-win-x64-{tag}-{client}.zip"),"size":50,
            "browser_download_url":"https://127.0.0.1:1/test.zip","digest":format!("sha256:{}",hash.repeat(64))}]
        })
    };
    let (provider, requests) = crate::provider::tests::server(vec![
        (200, "", release("v2", "MXU", "a")),
        (200, "", release("v1", "PiCLI", "a")),
        (200, "", release("v2", "MXU", "b")),
    ]);
    let target = provider.manual_assets(&p, "v2").unwrap().remove(0);
    let mut count = 0;
    let error = install_with_provider(
        &p,
        "v2",
        &target,
        Source::Github,
        &|_| panic!("不能开始下载"),
        Intent::Manual(&mut |switch| {
            count += 1;
            assert!(switch.needs_original);
            assert_eq!(switch.original_size, Some(50));
            assert_eq!(requests.lock().unwrap().len(), 2);
            Ok(())
        }),
        &provider,
    )
    .unwrap_err();
    assert_eq!(count, 1);
    assert_eq!(error.code, 5);
    assert_eq!(requests.lock().unwrap().len(), 3);
    assert_eq!(Project::load(dir.path()).unwrap(), p);
}

/// 未绑定客户端的镜像附件不能作为安装目标。
#[test]
fn unbound_mirror_is_rejected_before_package_fetch() {
    let dir = fixture();
    let p = Project::load(dir.path()).unwrap();
    let provider = crate::provider::Provider::new(&Settings::default()).unwrap();
    let asset = Asset {
        repo: "MirrorChyan".into(),
        name: "demo-win-x64-v2.zip".into(),
        size: Some(12),
        sha256: Some("0".repeat(64)),
        client: None,
        architecture: Some("x64".into()),
        incremental_from: None,
        reason: None,
        url: "https://example.invalid/package.zip".into(),
        api_url: None,
    };
    let error = install_with_provider(
        &p,
        "v2",
        &asset,
        Source::Mirrorchyan,
        &|_| {},
        Intent::Automatic,
        &provider,
    )
    .unwrap_err();
    assert_eq!(error.message, "镜像附件尚未绑定本地客户端，禁止安装");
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

/// 临时项目使用不同凭据名，但共享 Windows 用户的凭据库，串行验证写入和回读。
#[cfg(windows)]
pub(super) fn credential_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 真实凭据管理器只操作临时项目的独立记录，验证跨目录隔离、替换和清除。
#[test]
#[cfg(windows)]
fn protected_cdk() {
    let _credential_guard = credential_guard();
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
    let _credential_guard = credential_guard();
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
    let _credential_guard = credential_guard();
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
    let _credential_guard = credential_guard();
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

/// 只改版本时不应备份未变化的可执行文件，回滚后版本应恢复。
#[test]
fn unchanged_files_not_copied() {
    let d = fixture();
    let p = Project::load(d.path()).unwrap();
    let store = Store::open(&p.root).unwrap();
    let stage = store.stage().join("new");
    fs::create_dir(&stage).unwrap();
    fs::write(stage.join("interface.json"), pi(2)).unwrap();
    fs::copy(p.root.join("MaaPiCli.exe"), stage.join("MaaPiCli.exe")).unwrap();
    store
        .install_tree(
            &p,
            "v2",
            vec!["interface.json".into(), "MaaPiCli.exe".into()],
            &|_| {},
        )
        .unwrap();
    assert!(!store.state.join("backup/files/MaaPiCli.exe").exists());
    drop(store);
    rollback::restore(&Project::load(&p.root).unwrap(), false).unwrap();
    assert_eq!(Project::load(&p.root).unwrap().current_version, "v1");
}

/// 旧安装在快照后新增 CLI 时，回滚不得删除该入口。
#[test]
fn preserve_later_cli_on_rollback() {
    let d = fixture();
    let root = d.path();
    fs::create_dir(root.join("maafw")).unwrap();
    fs::write(root.join("maafw/MaaFramework.dll"), pe(0x8664)).unwrap();
    let mut mxu = pe(0x8664);
    mxu[156..158].copy_from_slice(&2u16.to_le_bytes());
    mxu.extend_from_slice(b"mxu_lib::commands");
    fs::write(root.join("MXU.exe"), mxu).unwrap();
    fs::remove_file(root.join("MaaPiCli.exe")).unwrap();
    let p = Project::load(root).unwrap();
    assert_eq!(p.client.as_deref(), Some("MXU"));
    let store = Store::open(root).unwrap();
    let dest = store.stage().join("new");
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join("MaaPiCli.exe"), pe(0x8664)).unwrap();
    fs::write(dest.join("interface.json"), pi(2)).unwrap();
    store
        .install_tree(
            &p,
            "v2",
            vec!["MaaPiCli.exe".into(), "interface.json".into()],
            &|_| {},
        )
        .unwrap();
    drop(store);
    let mut user = pe(0x8664);
    user.extend_from_slice(b"user");
    fs::write(root.join("MaaPiCli.exe"), &user).unwrap();
    let current = Project::load(root).unwrap();
    assert!(
        protected_paths(&current)
            .unwrap()
            .iter()
            .any(|v| v == "MaaPiCli.exe")
    );
    assert!(rollback::restore(&current, false).is_err());
    assert_eq!(fs::read(root.join("MaaPiCli.exe")).unwrap(), user);
    assert_eq!(Project::load(root).unwrap().current_version, "v2");
}

/// 缺失入口时也不能让清单指定其他仓库或把未知客户端名带入修复界面。
#[test]
fn repair_checks_repository_and_client_before_lookup() {
    let d = fixture();
    let root = d.path();
    upgrade(root, 2, &|_| {}).unwrap();
    fs::remove_file(root.join("MaaPiCli.exe")).unwrap();
    let broken = Project::load(root).unwrap();
    let mut manifest = identity::load(root).unwrap();
    let path = root.join(STATE).join("manifest.json");
    for (repo, client) in [("other/repo", "PiCLI"), ("x/p", "Unknown")] {
        let id = manifest.identity.as_mut().unwrap();
        id.repo = repo.into();
        id.client = client.into();
        save(&path, &manifest).unwrap();
        assert!(repair_project(&broken).is_err(), "{repo} {client}");
    }
}

/// 官方 M9A 缺失 PiCLI 入口时，仍须根据原客户端选择专用仓库。
#[test]
fn repair_recovers_m9a_cli_repository() {
    let d = fixture();
    let root = d.path();
    fs::write(
        root.join("interface.json"),
        pi(1).replace("demo", "M9A").replace("x/p", "MAA1999/M9A"),
    )
    .unwrap();
    let project = Project::load(root).unwrap();
    let store = Store::open(root).unwrap();
    let manifest = Manifest {
        identity: Some(Identity::new(&project, Source::Github).unwrap()),
        files: ["interface.json", "MaaPiCli.exe"]
            .into_iter()
            .map(|file| (file.into(), download::hash(&root.join(file)).unwrap()))
            .collect(),
    };
    save(&store.state.join("manifest.json"), &manifest).unwrap();
    drop(store);
    fs::remove_file(root.join("MaaPiCli.exe")).unwrap();
    let repaired = repair_project(&Project::load(root).unwrap()).unwrap();
    assert!(repaired.adapted);
    assert_eq!(repaired.repo, "MAA1999/m9a-cli");
}

/// 同版本修复应恢复入口，同时保留上个已知可用的备份。
#[test]
fn repair_retains_healthy_backup() {
    let d = fixture();
    let root = d.path();
    upgrade(root, 2, &|_| {}).unwrap();
    fs::remove_file(root.join("MaaPiCli.exe")).unwrap();
    let broken = Project::load(root).unwrap();
    let fixed = repair_project(&broken).unwrap();
    assert_eq!(fixed.client.as_deref(), Some("PiCLI"));
    let store = Store::open(root).unwrap();
    let dest = store.stage().join("new");
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join("MaaPiCli.exe"), pe(0x8664)).unwrap();
    fs::write(dest.join("interface.json"), pi(2)).unwrap();
    let new = store
        .tree_manifest(
            &fixed,
            Source::Github,
            vec!["MaaPiCli.exe".into(), "interface.json".into()],
        )
        .unwrap();
    store
        .deploy(
            &broken,
            store.manifest().unwrap(),
            new,
            BTreeMap::new(),
            true,
            &|_| {},
        )
        .unwrap();
    drop(store);
    assert_eq!(rollback::info(root).unwrap().unwrap().version, "v1");
    rollback::restore(&Project::load(root).unwrap(), false).unwrap();
    assert_eq!(Project::load(root).unwrap().current_version, "v1");
}

/// 纯 CLI 项目的本地替换入口也不能被下一次发行包覆盖。
#[test]
fn preserve_replaced_primary_cli() {
    let d = fixture();
    let root = d.path();
    upgrade(root, 2, &|_| {}).unwrap();
    let mut user = pe(0x8664);
    user.extend_from_slice(b"custom CLI");
    fs::write(root.join("MaaPiCli.exe"), &user).unwrap();
    assert!(upgrade(root, 3, &|_| {}).is_err());
    assert_eq!(fs::read(root.join("MaaPiCli.exe")).unwrap(), user);
    assert_eq!(Project::load(root).unwrap().current_version, "v2");
    assert_eq!(rollback::info(root).unwrap().unwrap().version, "v1");
}

/// 首次核验的旧整包应随快照回滚，且未变文件被改动后回滚必须提前停止。
#[test]
fn snapshot_preserves_verified_baseline() {
    let dir = fixture();
    let root = dir.path();
    let p = Project::load(root).unwrap();
    let store = Store::open(root).unwrap();
    let mut old = Manifest {
        identity: Some(Identity::new(&p, Source::Github).unwrap()),
        ..Default::default()
    };
    for name in ["MaaPiCli.exe", "interface.json", "MaaFramework.dll"] {
        old.files
            .insert(name.into(), download::hash(&root.join(name)).unwrap());
    }
    let mut new = old.clone();
    let dest = store.stage().join("new");
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join("interface.json"), pi(2)).unwrap();
    new.files.insert(
        "interface.json".into(),
        download::hash(&dest.join("interface.json")).unwrap(),
    );
    new.identity.as_mut().unwrap().version = "v2".into();
    store
        .deploy(&p, old.clone(), new, BTreeMap::new(), false, &|_| {})
        .unwrap();
    let snapshot: Snapshot = read(&store.state.join("backup/record.json")).unwrap();
    assert_eq!(snapshot.manifest.files, old.files);
    drop(store);
    let current = Project::load(root).unwrap();
    let mut bytes = pe(0x8664);
    bytes.extend_from_slice(b"other");
    fs::write(root.join("MaaFramework.dll"), bytes).unwrap();
    assert!(rollback::restore(&current, false).is_err());
    assert_eq!(Project::load(root).unwrap().current_version, "v2");
    fs::write(root.join("MaaFramework.dll"), pe(0x8664)).unwrap();
    rollback::restore(&current, false).unwrap();
    assert_eq!(identity::load(root).unwrap().files, old.files);
}

/// 模拟已写提交点、尚未轮换备份时断电，恢复只完成轮换。
#[test]
fn finalize_after_commit() {
    let dir = fixture();
    let root = dir.path();
    upgrade(root, 2, &|_| {}).unwrap();
    let state = root.join(STATE);
    fs::create_dir(state.join("staging")).unwrap();
    fs::rename(state.join("backup"), state.join("staging/before")).unwrap();
    save(
        &state.join("transaction.json"),
        &Transaction {
            committed: true,
            repair: false,
            change_config: false,
        },
    )
    .unwrap();
    assert!(pending(root).unwrap());
    assert!(recover(root).unwrap());
    assert_eq!(Project::load(root).unwrap().current_version, "v2");
    assert_eq!(rollback::info(root).unwrap().unwrap().version, "v1");
    assert!(!recover(root).unwrap());
}

/// 旧清单、旧快照与未完成的恢复应先在原目录处理，再整体迁移并离线回滚。
#[test]
fn migrate_and_restore_legacy_backup() {
    let d = fixture();
    let root = d.path();
    upgrade(root, 2, &|_| {}).unwrap();
    let state = root.join(STATE);
    let path = state.join("backup/record.json");
    let mut record: serde_json::Value = read(&path).unwrap();
    record["manifest"] = record["manifest"]["files"].take();
    record.as_object_mut().unwrap().remove("applies_to");
    save(&path, &record).unwrap();
    save(
        &state.join("manifest.json"),
        &identity::load(root).unwrap().files,
    )
    .unwrap();
    fs::rename(&state, root.join(LEGACY)).unwrap();
    assert_eq!(rollback::info(root).unwrap().unwrap().version, "v1");
    assert!(!state.exists());
    rollback::restore(&Project::load(root).unwrap(), false).unwrap();
    assert_eq!(Project::load(root).unwrap().current_version, "v1");
    assert!(state.exists());
}

/// 本地清单不能将未知来源的文件纳入同版修复。
#[test]
fn restrict_repair_to_verified_content() {
    let dir = fixture();
    let root = dir.path();
    upgrade(root, 2, &|_| {}).unwrap();
    let p = Project::load(root).unwrap();
    let store = Store::open(root).unwrap();
    let dest = store.stage().join("new");
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join("user.txt"), b"foreign").unwrap();
    let new = store
        .tree_manifest(&p, Source::Github, vec!["user.txt".into()])
        .unwrap();
    assert!(
        store
            .deploy(
                &p,
                store.manifest().unwrap(),
                new,
                BTreeMap::new(),
                true,
                &|_| {}
            )
            .is_err()
    );
    assert_eq!(fs::read(root.join("user.txt")).unwrap(), b"private");
}

/// 校验完成后若客户端入口被其他程序改写，本轮写入必须停止。
#[test]
fn check_again_before_write() {
    let dir = fixture();
    let root = dir.path();
    upgrade(root, 2, &|_| {}).unwrap();
    let mut changed = pe(0x8664);
    changed.extend(b"changed by another process");
    let result = upgrade(root, 3, &|event| {
        if matches!(event, Event::Step(4)) {
            fs::write(root.join("MaaPiCli.exe"), &changed).unwrap();
        }
    });
    assert!(result.is_err());
    assert_eq!(fs::read(root.join("MaaPiCli.exe")).unwrap(), changed);
    assert_eq!(Project::load(root).unwrap().current_version, "v2");
}

/// M9A 的 UI 与 CLI 使用大小写不同的入口名，回滚不能将该入口误判为未变文件。
#[test]
#[cfg(windows)]
fn rollback_across_entry_case() {
    let dir = fixture();
    let root = dir.path();
    upgrade(root, 2, &|_| {}).unwrap();
    let p = Project::load(root).unwrap();
    let store = Store::open(root).unwrap();
    let dest = store.stage().join("new");
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join("interface.json"), pi(3)).unwrap();
    fs::write(dest.join("maapicli.exe"), pe(0x8664)).unwrap();
    store
        .install_tree(
            &p,
            "v3",
            vec!["interface.json".into(), "maapicli.exe".into()],
            &|_| {},
        )
        .unwrap();
    drop(store);
    rollback::restore(&Project::load(root).unwrap(), false).unwrap();
    assert_eq!(Project::load(root).unwrap().current_version, "v2");
}

/// 模拟同一份带注释的项目声明，资源补丁须仅改顶层版本值。
fn mirror_pi(v: u8) -> String {
    format!(
        r#"{{"interface_version":2,"name":"demo","github":"x/p","nested":{{"version":"v1"}},/* 备注 */"version":"v{v}","mirrorchyan_rid":"demo-picli","mirrorchyan_multiplatform":true,}}"#
    )
}

/// 通过真实 ZIP 校验和整包事务建立可重复使用的镜像基线。
pub(crate) fn mirror_fixture() -> tempfile::TempDir {
    let dir = fixture();
    mirror_full(dir.path(), 1);
    dir
}

/// 在项目锁内生成已校验的镜像整包并写入统一安装事务。
fn mirror_full(root: &Path, v: u8) {
    let p = Project::load(root).unwrap();
    let store = Store::open(root).unwrap();
    let path = store.stage().join("package.zip");
    let tag = format!("v{v}");
    let entry = pe(0x8664);
    let pi = mirror_pi(v);
    let mut items = vec![
        ("interface.json", pi.as_bytes()),
        ("MaaPiCli.exe", entry.as_slice()),
        ("MaaFramework.dll", entry.as_slice()),
        ("resource/common", b"same".as_slice()),
    ];
    if v == 1 {
        items.extend([
            ("old/sub/logo", b"icon".as_slice()),
            ("resource/task", b"original".as_slice()),
        ]);
    } else {
        items.extend([
            ("icons/light/logo", b"icon".as_slice()),
            ("resource/task", b"updated".as_slice()),
        ]);
    }
    write_zip(&path, &items);
    let dest = store.stage().join("new");
    let names = package::unpack(&path, &dest, &p, &tag).unwrap();
    let next = Project::load(&dest).unwrap();
    let new = store
        .tree_manifest(&next, Source::Mirrorchyan, names)
        .unwrap();
    store
        .deploy(
            &p,
            store.manifest().unwrap(),
            new,
            BTreeMap::new(),
            false,
            &|_| {},
        )
        .unwrap();
}

/// 制作本地 ZIP，无需访问付费下载链路。
fn write_zip(path: &Path, files: &[(&str, &[u8])]) {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(File::create_new(path).unwrap());
    for &(name, data) in files {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

/// 按实际签发的版本处理 ZIP，测试时只替换下载步骤。
fn mirror_patch(root: &Path, files: &[(&str, &[u8])], notify: &impl Fn(Event)) -> Result<()> {
    let p = Project::load(root)?;
    let store = Store::open(root)?;
    let zip = store.stage().join("package.zip");
    write_zip(&zip, files);
    store.incremental(&p, "v2", &zip, store.manifest()?, notify)
}

const RESOURCE_PATCH: &[(&str,&[u8])] = &[
    ("changes.json",br#"{"added":["icons/light/logo"],"modified":["resource/task"],"deleted":["old/sub/logo"],"added_dir":["icons","icons/light"],"deleted_dir":["old","old/sub"]}"#),
    ("icons/light/logo", b"icon"),
    ("resource/task", b"updated"),
];

/// 同一起点的全量与纯资源增量应生成相同发行清单，并且都可以反向回滚。
#[test]
fn mirror_delta_matches_full_and_rolls_back() {
    let full = mirror_fixture();
    let delta = mirror_fixture();
    let start = identity::load(delta.path()).unwrap();
    assert!(incremental_ready(&Project::load(delta.path()).unwrap()));
    mirror_full(full.path(), 2);
    mirror_patch(delta.path(), RESOURCE_PATCH, &|_| {}).unwrap();
    assert!(!delta.path().join("old").exists());
    assert!(!delta.path().join("changes.json").exists());
    assert!(
        !delta
            .path()
            .join(".mpcua/backup/files/resource/common")
            .exists()
    );
    let expected = identity::load(full.path()).unwrap();
    let actual = identity::load(delta.path()).unwrap();
    assert_eq!(expected.files, actual.files);
    assert_eq!(expected.identity, actual.identity);
    assert_eq!(
        fs::read_to_string(delta.path().join("interface.json")).unwrap(),
        mirror_pi(2)
    );
    for root in [delta.path(), full.path()] {
        rollback::restore(&Project::load(root).unwrap(), false).unwrap();
        assert_eq!(identity::load(root).unwrap().files, start.files);
        assert!(incremental_ready(&Project::load(root).unwrap()));
        assert_eq!(fs::read(root.join("old/sub/logo")).unwrap(), b"icon");
    }
    assert!(!delta.path().join("icons").exists());
    rollback::restore(&Project::load(delta.path()).unwrap(), false).unwrap();
    assert!(!delta.path().join("old").exists());
    assert_eq!(identity::load(delta.path()).unwrap().files, expected.files);
}

/// 摘要失配、未知删除、重复新增、跨端和不受管的个人文件均须阻断。
#[test]
fn delta_requires_baseline_and_known_paths() {
    let dir = mirror_fixture();
    let root = dir.path();
    let p = Project::load(root).unwrap();
    for patch in [
        vec![("changes.json", br#"{"deleted":["user.txt"]}"#.as_slice())],
        vec![
            ("changes.json", br#"{"added":["resource/task"]}"#.as_slice()),
            ("resource/task", b"oops"),
        ],
        vec![
            ("changes.json", br#"{"modified":["user.txt"]}"#.as_slice()),
            ("user.txt", b"oops"),
        ],
        vec![(
            "changes.json",
            br#"{"deleted":["MaaFramework.dll"]}"#.as_slice(),
        )],
        vec![(
            "changes.json",
            br#"{"deleted":["interface.json"]}"#.as_slice(),
        )],
        vec![
            (
                "changes.json",
                br#"{"modified":["interface.json"]}"#.as_slice(),
            ),
            (
                "interface.json",
                br#"{"interface_version":2,"name":"different","version":"v2"}"#,
            ),
        ],
        vec![(
            "changes.json",
            br#"{"added_dir":["config/user"]}"#.as_slice(),
        )],
    ] {
        assert!(mirror_patch(root, &patch, &|_| {}).is_err());
        assert_eq!(Project::load(root).unwrap(), p);
        assert!(incremental_ready(&p));
    }
    fs::write(root.join("resource/common"), b"changed").unwrap();
    assert!(!incremental_ready(&p));
    assert!(mirror_patch(root, RESOURCE_PATCH, &|_| {}).is_err());
    assert_eq!(fs::read(root.join("user.txt")).unwrap(), b"private");
    assert_eq!(fs::read(root.join("resource/common")).unwrap(), b"changed");
}

/// 增量同样使用提交点前恢复机制，目录变更也应撤销。
#[test]
fn interrupted_incremental_restores_directories() {
    let dir = mirror_fixture();
    let root = dir.path();
    let result = std::panic::catch_unwind(|| {
        mirror_patch(root, RESOURCE_PATCH, &|event| {
            if matches!(event, Event::Step(6)) {
                panic!("interrupt delta")
            }
        })
    });
    assert!(result.is_err());
    assert!(recover(root).unwrap());
    assert!(!root.join("icons").exists());
    assert!(root.join("old/sub/logo").is_file());
    assert_eq!(fs::read(root.join("resource/task")).unwrap(), b"original");
}

/// 清单可省略没有变化的类别，归属不明的用户文件不能被清理。
#[test]
fn modified_only_and_external_files() {
    let dir = mirror_fixture();
    let root = dir.path();
    let patch: [(&str, &[u8]); 2] = [
        ("changes.json", br#"{"modified":["resource/task"]}"#),
        ("resource/task", b"updated"),
    ];
    mirror_patch(root, &patch, &|_| {}).unwrap();
    assert!(root.join("old/sub/logo").is_file());
    rollback::restore(&Project::load(root).unwrap(), false).unwrap();
    fs::write(root.join("old/sub/my-file"), b"personal").unwrap();
    mirror_patch(root, RESOURCE_PATCH, &|_| {}).unwrap();
    assert_eq!(fs::read(root.join("old/sub/my-file")).unwrap(), b"personal");
}

/// 新文件在备份前被外部程序创建时，不能覆盖用户刚写入的内容。
#[test]
fn incremental_added_after_planning() {
    let dir = mirror_fixture();
    let root = dir.path();
    let patch: [(&str, &[u8]); 2] = [
        ("changes.json", br#"{"added":["later"]}"#),
        ("later", b"update"),
    ];
    let result = mirror_patch(root, &patch, &|event| {
        if matches!(event, Event::Step(4)) {
            fs::write(root.join("later"), b"new user data").unwrap();
        }
    });
    assert!(result.is_err());
    assert_eq!(fs::read(root.join("later")).unwrap(), b"new user data");
}

/// 已核验的 UI 旁加装 CLI 时，增量包不能以新增或删除为名替换用户入口。
#[test]
fn incremental_keeps_external_cli() {
    let dir = mirror_fixture();
    let root = dir.path();
    let mut ui = pe(0x8664);
    ui[156..158].copy_from_slice(&2u16.to_le_bytes());
    ui.extend_from_slice(b"mxu_lib::");
    fs::create_dir(root.join("maafw")).unwrap();
    fs::write(root.join("maafw/MaaFramework.dll"), pe(0x8664)).unwrap();
    fs::write(root.join("MXU.exe"), ui).unwrap();
    let p = Project::load(root).unwrap();
    assert_eq!(p.client.as_deref(), Some("MXU"));
    let mut m = identity::load(root).unwrap();
    m.identity = Some(Identity::new(&p, Source::Mirrorchyan).unwrap());
    m.files.remove("MaaPiCli.exe");
    m.files.remove("MaaFramework.dll");
    for name in ["maafw/MaaFramework.dll", "MXU.exe"] {
        m.files
            .insert(name.into(), download::hash(&root.join(name)).unwrap());
    }
    save(&root.join(STATE).join("manifest.json"), &m).unwrap();
    assert!(incremental_ready(&p));
    assert!(
        mirror_patch(
            root,
            &[("changes.json", br#"{"deleted":["MaaPiCli.exe"]}"#)],
            &|_| {}
        )
        .is_err()
    );
    assert!(
        mirror_patch(
            root,
            &[
                ("changes.json", br#"{"added":["MaaPiCli.exe"]}"#),
                ("MaaPiCli.exe", b"other")
            ],
            &|_| {}
        )
        .is_err()
    );
    mirror_patch(root, RESOURCE_PATCH, &|_| {}).unwrap();
    assert_eq!(fs::read(root.join("MaaPiCli.exe")).unwrap(), pe(0x8664));
}

/// 首次纯 CLI 更新仅在确实要替换来源不明的文件时要求原包。
#[test]
fn verify_first_cli_replacement() {
    let dir = fixture();
    let p = Project::load(dir.path()).unwrap();
    let mut old = Manifest::default();
    let mut new = Manifest::default();
    let entry = p.require_entry().unwrap();
    let hash = download::hash(&p.root.join(entry)).unwrap();
    new.files.insert(entry.into(), hash.clone());
    assert_eq!(unverified_cli(&p, &old, &new).unwrap(), None);
    new.files.insert(entry.into(), "a".repeat(64));
    assert_eq!(unverified_cli(&p, &old, &new).unwrap(), Some(entry));
    old.files.insert(entry.into(), hash);
    assert_eq!(unverified_cli(&p, &old, &new).unwrap(), None);
}
