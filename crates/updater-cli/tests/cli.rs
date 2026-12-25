use serde_json::Value;
use std::{fs, process::Command};

/// 建立隔离的中文安装目录，使用最小 PE 文件头，不启动任何客户端。
fn fixture(mirror: bool) -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix("灰烬 战线")
        .tempdir()
        .unwrap();
    let mut pi = serde_json::json!({
        "interface_version": 2, "name":"MaaAshArms", "version":"v1.0.0-beta.111",
        "github":"https://github.com/melancholyFishAndWater/MaaAshArms"
    });
    if mirror {
        pi["mirrorchyan_rid"] = "MaaAshArms".into();
        pi["mirrorchyan_multiplatform"] = true.into();
    }
    fs::write(dir.path().join("interface.json"), pi.to_string()).unwrap();
    let mut exe = [0; 70];
    exe[..2].copy_from_slice(b"MZ");
    exe[60] = 64;
    exe[64..].copy_from_slice(b"PE\0\0\x64\x86");
    fs::write(dir.path().join("MaaAshArms.exe"), exe).unwrap();
    dir
}

/// 机器模式在发出请求或写入前检查授权，拒绝不适用的参数。
#[test]
fn unattended() {
    let dir = fixture(true);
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
        (
            vec!["update", "--source", "mirrorchyan", "-y", "-t", "2"],
            2,
        ),
        (vec!["check", "--yes"], 2),
        (
            vec!["cdk", "check", "--proxy", "http://localhost", "--yes"],
            2,
        ),
        (
            vec!["update", "--proxy", "http://localhost:7890/path", "-y"],
            2,
        ),
        (vec!["rollback", "--proxy", "http://localhost"], 2),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_MaaAshArmsUpdater"))
            .arg("--project")
            .arg(dir.path())
            .args(&args)
            .arg("--json")
            .env("MAAASHARMS_MIRRORCHYAN_CDK", "private")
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

/// 从其他工作目录运行同目录部署的程序，修改常用设置后回到主菜单。
#[test]
fn bundled_menu() {
    use std::{io::Write, process::Stdio};
    let dir = fixture(true);
    let exe = dir.path().join("MaaAshArmsUpdater.exe");
    fs::copy(env!("CARGO_BIN_EXE_MaaAshArmsUpdater"), &exe).unwrap();
    let mut child = Command::new(&exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"8\n8\n4\nsocks5h://127.0.0.1:31088\n4\n2\n6\n2\n7\n1\nr\n9\n0\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    for word in [
        "MaaAshArms",
        "MXU",
        "Beta",
        "[1] 检查更新",
        "[2] 指定版本",
        "[3] 回滚版本",
        "常用设置（自动保存，CDK 仅本次有效）",
        "[4] GitHub 代理",
        "[5] 输入或更换 CDK",
        "[6] 更新来源      GitHub",
        "[7] 更新频道      正式版",
        "[8] 下载线程      8",
        "[9] 项目信息",
        "项目 ID",
        "GitHub 代理   手动指定",
        "GitHub 代理   直连",
        "GitHub 代理   跟随系统环境",
        "更新前请退出 MaaAshArms。\n",
    ] {
        assert!(text.contains(word), "缺少 {word}")
    }
    assert!(!text.contains("更新设置") && !text.contains("MirrorChyan 管理"));
    assert!(!text.contains("127.0.0.1:31088"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 4);
    let version = Command::new(exe).arg("--version").output().unwrap();
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        "MaaAshArmsUpdater 1.0.0"
    );
}

/// 菜单设置跨进程生效，密钥不落盘，重置和无效配置都能回到默认值。
#[test]
fn persistent_settings() {
    use std::{io::Write, process::Stdio};
    let dir = fixture(true);
    let settings = dir.path().join(".maa-updater/settings.json");
    let run = |keys: &[u8]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_MaaAshArmsUpdater"))
            .arg("-p")
            .arg(dir.path())
            .env("MAAASHARMS_MIRRORCHYAN_CDK", "private")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(keys).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        let text = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
        assert!(!text.contains("private"));
        text
    };
    run(b"4\n0\n6\n0\n7\n0\n8\n0\n8\n33\n0\n");
    assert!(!dir.path().join(".maa-updater").exists());
    run(b"4\nhttp://127.0.0.1:10809\n6\n2\n7\n1\n8\n12\n0\n");
    let stored: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(
        stored,
        serde_json::json!({"proxy":"http://127.0.0.1:10809","source":"github","channel":"stable","threads":12})
    );
    assert!(!dir.path().join(".maa-updater/backup").exists());
    let text = run(b"R\n0\n");
    for word in [
        "手动指定",
        "更新来源      GitHub",
        "更新频道      正式版",
        "下载线程      12",
    ] {
        assert!(text.contains(word), "缺少 {word}");
    }
    let defaults = run(b"0\n");
    assert!(defaults.contains("跟随系统环境") && defaults.contains("下载线程      4"));
    for invalid in [
        r#"{"threads":33}"#,
        r#"{"proxy":"http://user:private@localhost"}"#,
        "{",
    ] {
        fs::write(&settings, invalid).unwrap();
        let output = run(b"0\n");
        assert!(output.contains("使用默认设置") && output.contains("下载线程      4"));
        assert_eq!(fs::read_to_string(&settings).unwrap(), invalid);
    }
}

/// 空目录或只有 PI 时，即使指定标签、代理和自动确认也不能开始下载。
#[test]
fn missing_client() {
    let dir = fixture(true);
    fs::remove_file(dir.path().join("MaaAshArms.exe")).unwrap();
    for count in [1, 0] {
        let out = Command::new(env!("CARGO_BIN_EXE_MaaAshArmsUpdater"))
            .arg("-p")
            .arg(dir.path())
            .args([
                "update",
                "--tag",
                "v1.0.0-beta.113",
                "--proxy",
                "http://127.0.0.1:1",
                "--yes",
                "--json",
            ])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(3));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), count);
        if count == 1 {
            fs::remove_file(dir.path().join("interface.json")).unwrap();
        }
    }
}

/// 环境变量只提供会话凭据，查看和清除 CDK 不应触发查询或显示明文。
#[test]
fn cdk_menu() {
    use std::{io::Write, process::Stdio};
    let dir = fixture(true);
    let mut child = Command::new(env!("CARGO_BIN_EXE_MaaAshArmsUpdater"))
        .arg("-p")
        .arg(dir.path())
        .env("MAAASHARMS_MIRRORCHYAN_CDK", "private")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"x\nc\n0\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("CDK 状态    已设置（未验证）"));
    assert!(text.contains("CDK 状态    未设置"));
    assert!(text.contains("请先提供本次使用的 CDK"));
    assert!(!text.contains("正在查询") && !text.contains("private"));
}

/// 未配置镜像时明确返回来源错误，额度查询必须先得到授权。
#[test]
fn readonly_commands() {
    let dir = fixture(false);
    for (args, code) in [
        (vec!["check", "--source", "mirrorchyan"], 4),
        (vec!["cdk", "check"], 2),
        (
            vec!["versions", "--proxy", "http://user:private@example.org"],
            2,
        ),
    ] {
        let run = Command::new(env!("CARGO_BIN_EXE_MaaAshArmsUpdater"))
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
/// 本地信息可识别官方镜像，定制版拒绝其他可用的 PiCLI 项目。
#[test]
fn info_is_local() {
    let dir = fixture(true);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_MaaAshArmsUpdater"));
    cmd.arg("-p").arg(dir.path()).args(["info", "--json"]);
    let run = cmd.output().unwrap();
    let info: Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(info["repo"], "melancholyFishAndWater/MaaAshArms");
    assert_eq!(info["entry"], "MaaAshArms.exe");
    assert_eq!(info["mirror_enabled"], true);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    fs::write(dir.path().join("interface.json"),r#"{
        // 项目元数据
        "interface_version":2,"name":"m9a","version":"v1.2","github":"https://github.com/MAA1999/M9A",
        "mirrorchyan_rid":"M9A","mirrorchyan_multiplatform":true,
    }"#).unwrap();
    fs::write(dir.path().join("M9A.exe"), b"local").unwrap();
    assert_eq!(cmd.output().unwrap().status.code(), Some(3));
}

/// 再次操作时回到菜单，重定向输入结束也能退出。
#[test]
fn resident_menu() {
    use std::io::Write;
    use std::process::Stdio;
    let dir = fixture(true);
    let mut child = Command::new(env!("CARGO_BIN_EXE_MaaAshArmsUpdater"))
        .arg("-p")
        .arg(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"9\n0\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout)
            .unwrap()
            .matches("[9]")
            .count(),
        2
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

/// 其他项目即使遗留同格式的更新记录，也不能被定制版轮换备份或写回文件。
#[test]
fn foreign_recovery() {
    for committed in [false, true] {
        let dir = fixture(true);
        let state = dir.path().join(".maa-updater");
        let before = state.join("staging/before");
        fs::create_dir_all(before.join("files")).unwrap();
        fs::create_dir(state.join("backup")).unwrap();
        fs::write(state.join("backup/keep"), "untouched").unwrap();
        fs::write(state.join("v3.lock"), "").unwrap();
        fs::write(
            state.join("transaction.json"),
            serde_json::json!({
                "committed":committed, "change_config":false
            })
            .to_string(),
        )
        .unwrap();
        fs::write(before.join("record.json"), r#"{"project":"other","version":"v1","created":0,"manifest":{},"files":{"MaaAshArms.exe":null}}"#).unwrap();
        let run = Command::new(env!("CARGO_BIN_EXE_MaaAshArmsUpdater"))
            .arg("-p")
            .arg(dir.path())
            .args(["info", "--json"])
            .output()
            .unwrap();
        assert!(dir.path().join("MaaAshArms.exe").exists());
        assert!(state.join("backup/keep").exists());
        assert!(state.join("transaction.json").exists());
        assert!(!run.status.success());
    }
}
