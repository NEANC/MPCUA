use std::fs;

/// 同名项目可以有多个客户端，未指明 PiCLI 的 RID 不用于授权。
#[test]
fn mirror_identity() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("MaaPiCli.exe"), b"MZ").unwrap();
    for (rid, enabled) in [
        ("Demo", false),
        ("Demo-MFAA", false),
        ("Demo-PiCLI", true),
        ("Demo_MaaPiCli", true),
    ] {
        let pi = serde_json::json!({"interface_version":2,"name":"demo","version":"1.2","github":"org/demo","mirrorchyan_rid":rid,"mirrorchyan_multiplatform":false});
        fs::write(d.path().join("interface.json"), pi.to_string()).unwrap();
        assert_eq!(
            Project::load(d.path()).unwrap().mirror_enabled,
            enabled,
            "{rid}"
        );
    }
}
use updater_core::{Project, version::parse};

/// 缺失入口、混合客户端只允许查询本地信息。
#[test]
fn mixed_client() {
    let d = tempfile::tempdir().unwrap();
    fs::write(
        d.path().join("interface.json"),
        r#"{"interface_version":2,"name":"Demo","version":"1.2","github":"org/demo"}"#,
    )
    .unwrap();
    assert!(Project::load(d.path()).unwrap().entry.is_none());
    fs::write(d.path().join("MaaPiCli.exe"), b"MZ").unwrap();
    assert!(Project::load(d.path()).unwrap().entry.is_some());
    fs::write(d.path().join("MXU.exe"), b"MZ").unwrap();
    assert!(Project::load(d.path()).unwrap().entry.is_none());
}

/// 正式版优于同一版本的预发布，禁止把路径当版本号。
#[test]
fn version_order() {
    assert!(parse("v1.0.0-beta.2").unwrap() < parse("1.0-rc.1").unwrap());
    assert!(parse("V1.0.0-rc.1").unwrap() < parse("v1.0").unwrap());
    assert_eq!(parse("1").unwrap(), parse("v1.0.0").unwrap());
    assert!(parse("../1.0").is_err());
}

/// 点号 beta.112 是较早发布的独立整包，不能阻塞同编号修正版。
#[test]
fn ash_arms_beta_order() {
    use updater_core::version::newer;
    let old = "v1.0.0.beta.112";
    let fixed = "v1.0.0-beta.112";
    assert!(newer(old, "v1.0.0-beta.99").unwrap());
    assert!(newer(fixed, old).unwrap());
    assert!(!newer(old, fixed).unwrap());
    assert!(!newer(old, old).unwrap());
    assert!(newer("v1.0.0-beta.113", fixed).unwrap());
    assert!(newer("v1.0.0", fixed).unwrap());
    assert_ne!(parse(old).unwrap(), parse(fixed).unwrap());
}
