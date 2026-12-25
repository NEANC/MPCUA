/// 仅在临时目录执行当前测试程序的副本，验证运行中替换和离线撤销。
#[test]
#[cfg(windows)]
fn running_updater() {
    let exe = std::env::current_exe().unwrap();
    if exe.file_name().unwrap() == "MaaUpdater.exe" {
        let root = exe.parent().unwrap();
        let p = Project::load(root).unwrap();
        let store = Store::open(root, &p.project).unwrap();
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
                None,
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

/// 构造一份带本地资源、旧目录和可回滚配置的桌面版安装。
fn ash_fixture() -> tempfile::TempDir {
    let d = fixture();
    let root = d.path();
    for name in [
        "MaaAshArms.exe",
        "maafw/MaaFramework.dll",
        "python/python.exe",
    ] {
        let file = root.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, pe(0x8664)).unwrap();
    }
    fs::write(root.join("interface.json"), ash_pi(1)).unwrap();
    for name in [
        "agent/main.py",
        "agent/custom.py",
        "resource/keep",
        "resource/old/sub/item",
        "local/save",
        "logs/keep",
        "debug/keep",
        "MaaAshArmsUpdater.exe",
    ] {
        let file = root.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "old").unwrap();
    }
    d
}

/// 测试包与本地副本使用相同的项目和镜像声明。
fn ash_pi(v: u8) -> String {
    format!(
        r#"{{"name":"MaaAshArms","interface_version":2,"version":"v{v}","github":"melancholyFishAndWater/MaaAshArms","mirrorchyan_rid":"MaaAshArms","mirrorchyan_multiplatform":true}}"#
    )
}

/// 仅用本地 ZIP 替代下载的字节，执行真实摘要校验、解包和安装。
fn apply_delta(
    root: &Path,
    changes: serde_json::Value,
    base: &str,
    notify: &impl Fn(Event),
) -> Result<()> {
    use std::io::Write;
    let p = Project::load(root)?;
    let store = Store::open(&p.root, &p.project)?;
    let path = store.stage().join("package.zip");
    let mut writer = zip::ZipWriter::new(File::create(&path).unwrap());
    for (name, bytes) in [
        ("changes.json", changes.to_string()),
        ("interface.json", ash_pi(2)),
        ("agent/main.py", "changed".into()),
        ("resource/new/nested/file", "added".into()),
    ] {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(bytes.as_bytes()).unwrap();
    }
    drop(writer.finish().unwrap());
    let asset = Asset {
        name: "MirrorChyan.zip".into(),
        size: None,
        sha256: Some(download::hash(&path).unwrap()),
        incremental_from: Some(base.into()),
        url: "https://example.org/update".into(),
        api_url: None,
    };
    store.deploy(&p, "v2", &asset, Source::Mirrorchyan, notify)
}

/// 清单特意省略父目录，验证自动创建及回滚移除。
fn delta_list() -> serde_json::Value {
    serde_json::json!({
        "added":["resource/new/nested/file"],
        "modified":["interface.json","agent/main.py"],
        "deleted":["resource/old/sub/item","absent","config/maa_pi_config.json","logs/keep","debug/keep","MaaAshArmsUpdater.exe"],
        "deleted_dir":["resource/old","resource/old/sub","local","absent-dir"],
        "added_dir":["empty/sub"]
    })
}

/// 增量及两次回滚只处理清单中的变更，并保留原发行清单中的未变更项。
#[test]
fn incremental_roundtrip() {
    let dir = ash_fixture();
    let root = dir.path();
    let old = "resource/old/sub/item";
    let new = "resource/new/nested/file";
    let state = root.join(STATE);
    let store = Store::open(root, "MaaAshArms").unwrap();
    let prior = Manifest::from([
        ("resource/keep".into(), "unchanged".into()),
        (old.into(), "removed".into()),
    ]);
    save(&state.join("manifest.json"), &prior).unwrap();
    drop(store);
    apply_delta(root, delta_list(), "v1", &|_| {}).unwrap();
    assert!(root.join("empty/sub").is_dir());
    assert!(!root.join("resource/old").exists());
    assert_eq!(fs::read(root.join(new)).unwrap(), b"added");
    assert_eq!(fs::read(root.join("agent/main.py")).unwrap(), b"changed");
    let after: Manifest = read(&state.join("manifest.json")).unwrap();
    assert_eq!(after["resource/keep"], "unchanged");
    assert!(after.contains_key(new) && !after.contains_key(old));
    assert!(state.join("backup/files").join(old).exists());
    let record: serde_json::Value = read(&state.join("backup/record.json")).unwrap();
    assert!(
        record.get("manifest").is_none(),
        "旧更新器不得识别增量快照为整包"
    );
    assert_eq!(record["incremental"]["from"], "v2");
    assert!(!state.join("backup/files/resource/keep").exists());
    assert!(!root.join("changes.json").exists());
    for name in [
        "agent/custom.py",
        "resource/keep",
        "local/save",
        "config/maa_pi_config.json",
        "logs/keep",
        "debug/keep",
        "MaaAshArmsUpdater.exe",
    ] {
        assert_eq!(fs::read(root.join(name)).unwrap(), b"old", "{name}");
    }
    let cfg = root.join("config/maa_pi_config.json");
    fs::write(&cfg, "my settings").unwrap();
    fs::write(root.join("agent/new-local"), "keep").unwrap();
    rollback::restore(&Project::load(root).unwrap(), false).unwrap();
    assert_eq!(fs::read(&cfg).unwrap(), b"my settings");
    assert_eq!(fs::read(root.join(old)).unwrap(), b"old");
    assert!(!root.join("resource/new").exists() && !root.join("empty").exists());
    assert_eq!(
        read::<Manifest>(&state.join("manifest.json")).unwrap(),
        prior
    );
    fs::write(&cfg, "post rollback").unwrap();
    rollback::restore(&Project::load(root).unwrap(), true).unwrap();
    assert_eq!(fs::read(&cfg).unwrap(), b"my settings");
    assert_eq!(fs::read(root.join("agent/new-local")).unwrap(), b"keep");
    assert_eq!(fs::read(root.join("resource/keep")).unwrap(), b"old");
    assert_eq!(fs::read(root.join(new)).unwrap(), b"added");
    assert!(root.join("empty/sub").is_dir() && !root.join("resource/old").exists());
}

/// 外部手动替换客户端后，旧增量快照不能覆盖新基线。
#[test]
fn incremental_stale_backup() {
    let dir = ash_fixture();
    let root = dir.path();
    apply_delta(root, delta_list(), "v1", &|_| {}).unwrap();
    fs::write(root.join("interface.json"), ash_pi(3)).unwrap();
    assert!(rollback::restore(&Project::load(root).unwrap(), false).is_err());
    assert_eq!(Project::load(root).unwrap().current_version, "v3");
    assert_eq!(rollback::info(root).unwrap().unwrap().version, "v1");
}

/// 字段缺失视为空，越界、重复、清单错配或基线不符时在备份前停止。
#[test]
fn incremental_manifest() {
    let dir = ash_fixture();
    let root = dir.path();
    let minimal = serde_json::json!({"modified":["interface.json","agent/main.py","resource/new/nested/file"]});
    let mut invalid = vec![serde_json::json!({}), serde_json::json!({"modified":false})];
    for (field, name) in [
        ("added", "missing"),
        ("modified", "../bad"),
        ("deleted", "C:/bad"),
        ("added_dir", "//server/test"),
        ("deleted_dir", "../escape"),
        ("deleted_dir", ".maa-updater"),
        ("deleted", "AGENT/MAIN.PY"),
        ("deleted", "changes.json"),
        ("deleted_dir", "resource/new"),
        ("added_dir", "interface.json/sub"),
        ("deleted", "resource/new"),
        ("added_dir", "changes.json/extra"),
    ] {
        let mut change = minimal.clone();
        change[field] = serde_json::json!([name]);
        invalid.push(change);
    }
    for change in invalid {
        assert_eq!(
            apply_delta(root, change.clone(), "v1", &|_| {})
                .unwrap_err()
                .code,
            7,
            "{change}"
        );
    }
    assert_eq!(
        apply_delta(root, minimal.clone(), "v0", &|_| {})
            .unwrap_err()
            .code,
        7
    );
    assert!(!root.join(".maa-updater/backup").exists());
    assert_eq!(Project::load(root).unwrap().current_version, "v1");
    apply_delta(root, minimal, "v1", &|_| {}).unwrap();
    assert_eq!(Project::load(root).unwrap().current_version, "v2");
    assert!(root.join("resource/old/sub/item").exists());
}

/// 安装验证失败和进程中断都要恢复原文件、目录及版本。
#[test]
fn incremental_recovery() {
    let dir = ash_fixture();
    let root = dir.path();
    let mut bad = delta_list();
    bad["deleted"] = serde_json::json!(["python/python.exe"]);
    assert!(apply_delta(root, bad, "v1", &|_| {}).is_err());
    assert!(root.join("python/python.exe").is_file());
    let result = std::panic::catch_unwind(|| {
        apply_delta(root, delta_list(), "v1", &|event| {
            if matches!(event, Event::Step(6)) {
                panic!("power loss")
            }
        })
    });
    assert!(result.is_err());
    assert!(recover(root, "MaaAshArms").unwrap());
    assert_eq!(Project::load(root).unwrap().current_version, "v1");
    assert!(!root.join("resource/new").exists() && !root.join("empty").exists());
    assert!(root.join("resource/old/sub/item").exists() && root.join("agent/custom.py").exists());
    assert!(!root.join(".maa-updater/backup").exists());
}

/// 首次整包安装也清除旧任务，回滚能找回旧文件且不影响日志和配置。
#[test]
fn ash_arms_first_install() {
    let d = fixture();
    let root = d.path();
    let pi = |v: u8| {
        format!(
            r#"{{"name":"MaaAshArms","interface_version":2,"version":"v{v}","github":"melancholyFishAndWater/MaaAshArms"}}"#
        )
    };
    fs::write(root.join("interface.json"), pi(1)).unwrap();
    fs::write(root.join("MaaAshArms.exe"), pe(0x8664)).unwrap();
    let old = ["resource/pipeline/old.json", "agent/old.py"];
    for name in old.into_iter().chain(["debug/agent/run.log", "user.txt"]) {
        let file = root.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "before").unwrap();
    }
    let p = Project::load(root).unwrap();
    save_settings(
        &p,
        &Settings {
            threads: 8,
            ..Settings::default()
        },
    )
    .unwrap();
    let store = Store::open(root, &p.project).unwrap();
    let dest = store.stage().join("new");
    fs::create_dir_all(dest.join("resource")).unwrap();
    fs::write(dest.join("interface.json"), pi(2)).unwrap();
    fs::write(dest.join("resource/new.json"), "{}").unwrap();
    store
        .install_tree(
            &p,
            "v2",
            vec!["interface.json".into(), "resource/new.json".into()],
            None,
            &|_| {},
        )
        .unwrap();
    drop(store);
    for name in old {
        assert!(!root.join(name).exists(), "{name}");
    }
    assert_eq!(
        fs::read(root.join("debug/agent/run.log")).unwrap(),
        b"before"
    );
    assert_eq!(
        fs::read(root.join("config/maa_pi_config.json")).unwrap(),
        b"old"
    );
    fs::write(root.join("agent/generated.py"), "after").unwrap();
    rollback::restore(&Project::load(root).unwrap(), false).unwrap();
    for name in old {
        assert_eq!(fs::read(root.join(name)).unwrap(), b"before");
    }
    assert!(!root.join("resource/new.json").exists());
    assert!(!root.join("agent/generated.py").exists());
    assert_eq!(fs::read(root.join("user.txt")).unwrap(), b"before");
    rollback::restore(&Project::load(root).unwrap(), false).unwrap();
    assert_eq!(fs::read(root.join("agent/generated.py")).unwrap(), b"after");
    assert_eq!(load_settings(root).unwrap().threads, 8);
}

/// 建立独立的可识别项目。
fn fixture() -> tempfile::TempDir {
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
    let store = Store::open(root, &p.project)?;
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
    store.install_tree(&p, &format!("v{v}"), files, None, notify)?;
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

/// 写菜单设置与安装互斥，且不触碰已有暂存文件。
#[test]
fn settings_only_lock_state() {
    let d = fixture();
    let p = Project::load(d.path()).unwrap();
    let store = Store::open(&p.root, &p.project).unwrap();
    assert!(save_settings(&p, &Settings::default()).is_err());
    let staging = store.stage();
    drop(store);
    fs::create_dir(&staging).unwrap();
    let file = staging.join("keep");
    fs::write(&file, b"pending").unwrap();
    save_settings(&p, &Settings::default()).unwrap();
    assert_eq!(fs::read(file).unwrap(), b"pending");
}

/// 验证实际 DPAPI 往返、重复保存随机性、损坏拒绝和项目锁。
#[test]
#[cfg(windows)]
fn protected_cdk() {
    let dir = fixture();
    let p = Project::load(dir.path()).unwrap();
    let file = p.root.join(".maa-updater/credentials.dat");
    let key = "private-dummy-cdk-for-local-tests";
    assert!(credentials::load(&p.root).unwrap().is_none());
    credentials::clear(&p.root).unwrap();
    assert!(!p.root.join(".maa-updater").exists());
    credentials::save(&p, key).unwrap();
    let original = fs::read(&file).unwrap();
    assert!(!original.windows(key.len()).any(|s| s == key.as_bytes()));
    assert_eq!(credentials::load(&p.root).unwrap().unwrap().as_str(), key);
    credentials::save(&p, key).unwrap();
    let mut bytes = fs::read(&file).unwrap();
    assert_ne!(
        &original[..credentials::HEADER_LEN],
        &bytes[..credentials::HEADER_LEN]
    );
    let store = Store::open(&p.root, &p.project).unwrap();
    assert!(credentials::save(&p, "private-other").is_err());
    assert!(credentials::clear(&p.root).is_err());
    assert_eq!(fs::read(&file).unwrap(), bytes);
    drop(store);
    bytes[credentials::HEADER_LEN - 1] ^= 1;
    fs::write(&file, bytes).unwrap();
    assert!(credentials::load(&p.root).is_err());
    credentials::clear(&p.root).unwrap();
    assert!(!file.exists());
}

/// 排斥并发写入且拒绝被修改的备份。
#[test]
fn lock_and_tamper() {
    let d = fixture();
    let root = d.path();
    let store = Store::open(root, "demo").unwrap();
    assert!(Store::open(root, "demo").is_err());
    drop(store);
    upgrade(root, 2, &|_| {}).unwrap();
    fs::write(
        root.join(".maa-updater/backup/files/interface.json"),
        b"wrong",
    )
    .unwrap();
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
    fs::write(root.join("interface.json"), "corrupt").unwrap();
    assert!(recover(root, "demo").unwrap());
    assert_eq!(Project::load(root).unwrap().current_version, "v2");
    assert_eq!(rollback::info(root).unwrap().unwrap().version, "v1");
    assert!(!recover(root, "demo").unwrap());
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
    assert!(!root.join(".maa-updater/transaction.json").exists());
}

/// 授权摘要与下载包不符时拒绝安装并保留本地项目原状。
#[test]
fn damaged_package_hash_is_rejected_before_install() {
    use std::io::Write;

    let d = ash_fixture();
    let root = d.path();
    let p = Project::load(root).unwrap();
    let store = Store::open(root, &p.project).unwrap();
    let package_path = store.stage().join("package.zip");
    let mut writer = zip::ZipWriter::new(File::create(&package_path).unwrap());
    writer
        .start_file("payload.txt", zip::write::SimpleFileOptions::default())
        .unwrap();
    writer.write_all(b"package bytes").unwrap();
    writer.finish().unwrap();
    let asset = Asset {
        name: "MirrorChyan.zip".into(),
        incremental_from: None,
        size: None,
        sha256: Some("0".repeat(64)),
        url: "https://example.org/update".into(),
        api_url: None,
    };

    let error = store
        .deploy(&p, "v2", &asset, Source::Mirrorchyan, &|_| {})
        .unwrap_err();

    assert_eq!(error.code, 7);
    assert!(error.message.contains("SHA-256"));
    assert_eq!(Project::load(root).unwrap().current_version, "v1");
    assert_eq!(fs::read(root.join("agent/main.py")).unwrap(), b"old");
    assert!(!root.join(".maa-updater/transaction.json").exists());
    assert!(!root.join(".maa-updater/backup").exists());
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
