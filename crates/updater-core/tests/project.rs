use std::fs;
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
