use serde_json::Value;

/// 机器模式在发出请求或写入前检查授权，拒绝不适用的参数。
#[test]
fn unattended() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("interface.json"),
        r#"{"interface_version":2,"version":"1.0","name":"Demo"}"#,
    )
    .unwrap();
    fs::write(dir.path().join("MaaPiCli.exe"), b"local").unwrap();
    for (args, code) in [
        (vec!["update"], 2),
        (vec!["rollback"], 2),
        (vec!["rollback", "--restore-config", "--yes"], 9),
        (
            vec!["update", "-y", "--tag", "v2", "--source", "mirrorchyan"],
            2,
        ),
        (
            vec![
                "update",
                "-y",
                "--asset",
                "demo.zip",
                "--source",
                "mirrorchyan",
            ],
            2,
        ),
        (vec!["update", "-y", "-t", "33"], 2),
        (
            vec!["update", "-y", "--proxy", "http://user:private@localhost"],
            2,
        ),
        (vec!["update", "--source", "github", "-y", "-t", "1"], 4),
        (vec!["check", "--yes"], 2),
        (vec!["rollback", "--proxy", "http://localhost"], 2),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_MaaUpdater"))
            .arg("--project")
            .arg(dir.path())
            .args(&args)
            .arg("--json")
            .env("MAA_UPDATER_MIRRORCHYAN_CDK", "private")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}");
        let v: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(v["error"]["code"], code);
        assert!(!v.to_string().contains("private"));
        assert!(output.stderr.is_empty());
    }
    assert!(!dir.path().join(".maa-updater").exists());
}

/// 从其他工作目录运行同目录部署的程序，修改会话设置后回到主菜单。
#[test]
fn bundled_menu() {
    use std::{io::Write, process::Stdio};
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("interface.json"),
        r#"{"interface_version":2,"version":"1.1","name":"Sample"}"#,
    )
    .unwrap();
    let exe = dir.path().join("MaaUpdater.exe");
    fs::copy(env!("CARGO_BIN_EXE_MaaUpdater"), &exe).unwrap();
    let mut child = Command::new(&exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"4\n1\n2\n3\n8\n0\n6\n0\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let expected = concat!("MaaUpdater v", env!("CARGO_PKG_VERSION"));
    for word in [
        expected,
        "Sample",
        "Beta",
        "[1] 检查更新",
        "[2] 指定版本",
        "[3] 回滚版本",
        "[5] MirrorChyan",
        "项目 ID",
        "下载线程      8",
    ] {
        assert!(text.contains(word), "缺少 {word}")
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    let version = Command::new(exe).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8(version.stdout).unwrap().trim(), expected);
}

/// 未配置镜像时明确返回来源错误，额度查询必须先得到授权。
#[test]
fn readonly_commands() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("interface.json"),
        r#"{"interface_version":2,"name":"demo","version":"v1.2","github":"org/repo"}"#,
    )
    .unwrap();
    for (args, code) in [
        (vec!["check", "--source", "mirrorchyan"], 4),
        (vec!["cdk", "check"], 2),
        (
            vec!["versions", "--proxy", "http://user:private@example.org"],
            2,
        ),
    ] {
        let run = Command::new(env!("CARGO_BIN_EXE_MaaUpdater"))
            .arg("-p")
            .arg(dir.path())
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(code));
        let value: Value = serde_json::from_slice(&run.stdout).unwrap();
        assert_eq!(value["error"]["code"], code);
        assert!(!value.to_string().contains("private"));
    }
}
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
