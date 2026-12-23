use serde_json::Value;
use std::{fs, process::Command};

/// 使用独立的中文目录验证 PI、M9A 仓库修正和只读行为。
#[test]
fn info_is_local() {
    let dir = tempfile::Builder::new()
        .prefix("项目 有空格")
        .tempdir()
        .unwrap();
    fs::write(dir.path().join("interface.json"),r#"{
        // 项目元数据
        "interface_version":2,"name":"m9a","version":"v1.2","github":"https://github.com/MAA1999/M9A",
        "mirrorchyan_rid":"M9A","mirrorchyan_multiplatform":true,
    }"#).unwrap();
    fs::write(dir.path().join("M9A.exe"), b"local").unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_MaaUpdater"))
        .arg("--project")
        .arg(dir.path())
        .args(["info", "--json"])
        .output()
        .unwrap();
    let info: Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(info["repo"], "MAA1999/m9a-cli");
    assert_eq!(info["entry"], "M9A.exe");
    assert_eq!(info["mirror_enabled"], false);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

/// 再次操作时回到菜单，重定向输入结束也能退出。
#[test]
fn resident_menu() {
    use std::io::Write;
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("interface.json"),
        r#"{"name":"demo","interface_version":2,"version":"1.0.0","github":"owner/repo"}"#,
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_MaaUpdater"))
        .arg("-p")
        .arg(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"6\n0\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout)
            .unwrap()
            .matches("[6]")
            .count(),
        2
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
