use serde_json::Value;
use std::{fs, process::Command};

/// 建立隔离的中文安装目录，使用最小 PE 文件头，不启动任何客户端。
fn fixture(mirror: bool) -> tempfile::TempDir {
    fixture_version(mirror, "v1.0.0-beta.111")
}

/// 用开发版版本号让菜单在联网前返回版本错误，避免集成测试依赖公网。
fn menu_fixture() -> tempfile::TempDir {
    fixture_version(true, "dev")
}

/// 只改变本地版本，保留正常的项目和镜像识别条件。
fn fixture_version(mirror: bool, version: &str) -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix("灰烬 战线")
        .tempdir()
        .unwrap();
    let mut pi = serde_json::json!({
        "interface_version": 2, "name":"MaaAshArms", "version":version,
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
    let dir = menu_fixture();
    let exe = dir.path().join("MaaAshArmsUpdater.exe");
    fs::copy(env!("CARGO_BIN_EXE_MaaAshArmsUpdater"), &exe).unwrap();
    let mut child = Command::new(&exe)
        .env_remove("MAAASHARMS_MIRRORCHYAN_CDK")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"7\n8\n4\nsocks5h://127.0.0.1:31088\n4\n2\n6\n1\nr\n8\n0\n0\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    for word in [
        "MaaAshArms",
        "客户端      未知 · Windows x64",
        "客户端 UI    未知",
        "Beta",
        "[1] 更新摘要",
        "[2] 指定版本",
        "[3] 回滚版本",
        "常用设置（自动保存）",
        "[4] GitHub 代理",
        "[5] 配置 CDK",
        "[6] 更新频道      正式版",
        "[7] 下载线程      4",
        "[8] 项目信息",
        "项目 ID",
        "GitHub 代理   手动指定",
        "GitHub 代理   直连",
        "GitHub 代理   跟随系统环境",
        "更新前请退出 MaaAshArms。\n",
    ] {
        assert!(text.contains(word), "缺少 {word}")
    }
    assert!(!text.contains("更新设置") && !text.contains("MirrorChyan 管理"));
    assert!(!text.contains("更新来源") && !text.contains("整包更新"));
    assert!(!text.contains("127.0.0.1:31088"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 4);
    let mut expected = format!("MaaAshArmsUpdater v{}", env!("CARGO_PKG_VERSION"));
    if let Ok(git) = Command::new("git")
        .args(["log", "-1", "--format=%h", "--abbrev=7"])
        .output()
        && git.status.success()
    {
        expected.push(' ');
        expected.push_str(String::from_utf8_lossy(&git.stdout).trim());
    }
    let version = Command::new(exe).arg("--version").output().unwrap();
    assert!(version.status.success());
    assert_eq!(String::from_utf8(version.stdout).unwrap().trim(), expected);
    assert!(text.contains(&format!("{expected}  ·  灰烬战线小助手更新器")));
}

/// 启动独立菜单进程，只使用测试指定的环境变量，绝不继承真实 CDK。
fn run_menu(dir: &tempfile::TempDir, keys: &[u8], key: &str) -> (String, String) {
    use std::{io::Write, process::Stdio};
    let mut child = Command::new(env!("CARGO_BIN_EXE_MaaAshArmsUpdater"))
        .arg("-p")
        .arg(dir.path())
        .env("MAAASHARMS_MIRRORCHYAN_CDK", key)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(keys).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(!stdout.contains("private") && !stderr.contains("private"));
    (stdout, stderr)
}

/// 启动即检查，查看信息和调整线程不重复请求，失败可重试，查询条件改变后刷新。
#[test]
fn menu_startup_check() {
    let dir = menu_fixture();
    let keys = b"8\n0\n7\n6\n6\n1\n6\n2\n6\n2\n4\n2\nr\n0\n";
    let (text, error) = run_menu(&dir, keys, "private");
    let first = text.split_once("请选择操作").unwrap().0;
    assert!(first.contains("正在检查更新"));
    assert!(first.contains("最新版本    检查失败") && first.contains("按 1 重试"));
    assert!(first.contains("[1] 更新摘要") && !text.contains("[1] 检查更新"));
    assert_eq!(text.matches("正在检查更新").count(), 3, "{text}");
    assert!(!text.contains("正在查询 CDK") && !text.contains("下载并安装"));
    assert!(error.is_empty(), "{error}");
}

/// 启动检查失败后，摘要能重新查询，大小写更新快捷键都可直接重试。
#[test]
fn menu_retries_failed_check_from_summary_or_update() {
    let dir = menu_fixture();
    let (text, error) = run_menu(&dir, b"1\nu\nU\n0\n", "");
    assert!(error.is_empty(), "{error}");
    assert!(text.contains("[U] 执行更新"));
    assert!(!text.contains("[1] 下载并安装"), "{text}");
    assert_eq!(text.matches("正在检查更新").count(), 4);
    assert_eq!(text.matches("·  检查更新失败").count(), 3);
    assert!(!text.contains("按任意键"));
}

/// 退出子菜单后重绘主菜单，重定向输出保留记录且不插入清屏控制字符。
#[test]
fn return_to_menu() {
    let dir = menu_fixture();
    let (out, err) = run_menu(&dir, b"4\n0\n6\n0\n7\n0\n8\n0\n0\n", "");
    assert!(err.is_empty(), "{err}");
    assert_eq!(out.matches("[1] 更新摘要").count(), 5);
    assert_eq!(out.matches("正在检查更新").count(), 1);
    assert!(out.contains("项目 ID") && out.contains("输入无凭据的代理地址"));
    for (title, current, action) in [
        ("GitHub 代理", "当前代理    跟随系统环境", "[2] 直连"),
        ("更新频道", "当前频道    Beta", "[3] Alpha"),
        ("下载线程", "当前线程数  4", "1～32"),
    ] {
        let heading = format!("MaaAshArmsUpdater {}  ·  {title}", env!("UPDATER_VERSION"));
        let (_, next) = out
            .split_once(&heading)
            .unwrap_or_else(|| panic!("缺少 {title} 标题"));
        let (page, _) = next.split_once("·  灰烬战线小助手更新器").unwrap();
        assert!(
            page.contains(current) && page.contains(action) && page.contains("[0] 返回"),
            "{page}"
        );
    }
    assert!(!out.contains('\x1b'));
    assert!(!dir.path().join(".maa-updater").exists());
}

/// 只浏览回滚选项不执行还原，重置后展示实际默认值。
#[test]
fn rollback_and_reset_pages() {
    let dir = menu_fixture();
    let backup = dir.path().join(".maa-updater/backup");
    fs::create_dir_all(&backup).unwrap();
    fs::write(dir.path().join(".maa-updater/v3.lock"), "").unwrap();
    let record = backup.join("record.json");
    let original =
        r#"{"project":"MaaAshArms","version":"v1","created":1,"manifest":{},"files":{}}"#;
    fs::write(&record, original).unwrap();
    let (out, err) = run_menu(&dir, b"3\n0\nr\n0\n", "");
    assert!(err.is_empty(), "{err}");
    assert!(out.contains("·  回滚版本") && out.contains("备份版本    v1"));
    assert!(out.contains("[2] 回滚程序及备份时的配置"));
    assert!(out.contains("·  重置设置") && out.contains("已恢复默认设置"));
    assert_eq!(fs::read_to_string(record).unwrap(), original);
}

/// 重定向菜单的失败信息保留原 stderr，下一条菜单输入照常处理。
#[test]
fn menu_failure_result_page_preserves_redirected_input() {
    let dir = menu_fixture();
    let (out, err) = run_menu(&dir, b"3\n8\n0\n0\n", "");
    let title = format!("MaaAshArmsUpdater {}  ·  操作失败", env!("UPDATER_VERSION"));
    assert!(out.contains(&title), "{out}");
    assert!(!out.contains("按任意键"));
    assert!(out.contains("项目 ID"), "下一条输入没有回到菜单：{out}");
    assert!(err.contains("没有可用备份"), "{err}");
    assert!(!out.contains('\x1b') && !err.contains('\x1b'));
}

/// 菜单设置跨进程生效，环境密钥不落盘，重置和无效配置都能回到默认值。
#[test]
fn persistent_settings() {
    let dir = menu_fixture();
    let settings = dir.path().join(".maa-updater/settings.json");
    let run = |keys: &[u8]| {
        let (text, error) = run_menu(&dir, keys, "private");
        text + &error
    };
    run(b"4\n0\n6\n0\n7\n0\n8\n0\n7\n33\n0\n");
    assert!(!dir.path().join(".maa-updater").exists());
    run(b"4\nhttp://127.0.0.1:10809\n6\n1\n7\n12\n0\n");
    let stored: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(
        stored,
        serde_json::json!({"proxy":"http://127.0.0.1:10809","source":"auto","channel":"stable","threads":12})
    );
    assert!(!dir.path().join(".maa-updater/backup").exists());
    assert!(!dir.path().join(".maa-updater/credentials.dat").exists());
    let text = run(b"R\n0\n");
    for word in ["手动指定", "更新频道      正式版", "下载线程      12"] {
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
    fs::write(
        &settings,
        r#"{"proxy":"http://127.0.0.1:10809","source":"github","channel":"stable","threads":12}"#,
    )
    .unwrap();
    run(b"0\n");
    let migrated: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(migrated["source"], "auto");
}

/// 单独启动显示构建版本和放置说明，重定向和子命令保持非交互退出。
#[test]
fn standalone_startup_error() {
    let folder = tempfile::tempdir().unwrap();
    let exe = folder.path().join("MaaAshArmsUpdater.exe");
    fs::copy(env!("CARGO_BIN_EXE_MaaAshArmsUpdater"), &exe).unwrap();
    let other = fixture(true);
    let mut command = Command::new(&exe);
    command
        .current_dir(other.path())
        .env_remove("MAAASHARMS_MIRRORCHYAN_CDK");
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(3));
    let message = String::from_utf8(output.stderr).unwrap();
    assert_eq!(
        message.lines().collect::<Vec<_>>(),
        [
            "",
            concat!(
                "  MaaAshArmsUpdater ",
                env!("UPDATER_VERSION"),
                "  ·  启动失败"
            ),
            "",
            "错误：未找到 interface.json",
            "",
            "解决方案：",
            "请使用 --project 命令指定项目目录。",
            "",
            "或将更新器放入 MaaAshArms 安装目录。",
            "确认以下三个文件在同一文件夹内，然后重新双击更新器。",
            "",
            "MaaAshArms.exe",
            "interface.json",
            "MaaAshArmsUpdater.exe",
        ]
    );
    assert!(output.stdout.is_empty());
    let info = command.arg("info").arg("--json").output().unwrap();
    assert_eq!(info.status.code(), Some(3));
    let json: Value = serde_json::from_slice(&info.stdout).unwrap();
    assert_eq!(json["error"]["code"], 3);
    assert!(info.stderr.is_empty());
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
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
    let dir = menu_fixture();
    let (text, error) = run_menu(&dir, b"x\nc\n0\n", "private");
    assert!(error.is_empty());
    assert!(!dir.path().join(".maa-updater").exists());
    assert!(text.contains("CDK 状态    已设置（未验证）"));
    assert!(text.contains("CDK 状态    未设置"));
    let (before, after) = text.split_once("已清除 CDK").unwrap();
    assert!(before.contains("[5] 更换 CDK") && !before.contains("[5] 配置 CDK"));
    assert!(after.contains("[5] 配置 CDK") && !after.contains("[5] 更换 CDK"));
    assert!(text.contains("请先提供本次使用的 CDK"));
    assert!(!text.contains("正在查询") && !text.contains("private"));
}

/// CDK 页显示当前状态，无法读取候选时不更换会话或重复检查版本。
#[test]
fn cdk_input_page_preserves_current_session() {
    for (key, title, status) in [
        ("", "配置 CDK", "未设置"),
        ("private-current", "更换 CDK", "已设置（未验证）"),
    ] {
        let dir = menu_fixture();
        let (text, error) = run_menu(&dir, b"5\n0\n", key);
        let page = format!("MaaAshArmsUpdater {}  ·  {title}", env!("UPDATER_VERSION"));
        let (_, after) = text.split_once(&page).expect("缺少 CDK 输入页标题");
        let (entry, home) = after.split_once("·  灰烬战线小助手更新器").unwrap();
        for label in [
            "MirrorChyan 状态",
            "CDK 状态",
            status,
            "CDK 有效期",
            "CDK 存储",
        ] {
            assert!(entry.contains(label) && home.contains(label), "{label}");
        }
        assert!(entry.contains("Delete") && entry.contains("回车"));
        assert!(home.contains(&format!("[5] {title}")));
        assert!(error.contains("请在交互终端输入 CDK"));
        assert_eq!(text.matches("正在检查更新").count(), 1);
        assert!(!dir.path().join(".maa-updater").exists());
    }
}

/// 凭据损坏不能禁用菜单或泄漏内容，只有明确清除才删除文件。
#[test]
#[cfg(windows)]
fn damaged_credentials() {
    let dir = menu_fixture();
    let state = dir.path().join(".maa-updater");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("v3.lock"), "").unwrap();
    let file = state.join("credentials.dat");
    fs::write(&file, b"private-corrupt").unwrap();
    let (text, error) = run_menu(&dir, b"6\n2\n0\n", "");
    assert!(error.contains("无法读取已保存的 CDK"));
    assert!(text.contains("CDK 状态    未设置") && !text.contains("更新来源"));
    assert_eq!(fs::read(&file).unwrap(), b"private-corrupt");
    let (text, error) = run_menu(&dir, b"x\n0\n", "private");
    assert!(error.is_empty() && text.contains("CDK 状态    已设置（未验证）"));
    assert!(!file.exists());
    assert!(state.join("settings.json").exists());
}

/// 重启只在本机读取，环境变量可临时覆盖，重置设置保留密文，X 清除两处。
#[test]
#[cfg(windows)]
fn remembered_cdk() {
    use updater_core::{Project, install::credentials};
    let dir = menu_fixture();
    let p = Project::load(dir.path()).unwrap();
    let file = dir.path().join(".maa-updater/credentials.dat");
    credentials::save(&p, "private-remembered").unwrap();
    let original = fs::read(&file).unwrap();
    let (text, error) = run_menu(&dir, b"R\n0\n", "");
    assert!(error.is_empty() && !text.contains("正在查询"));
    assert!(text.contains("CDK 状态    已从本机加载") && text.contains("CDK 有效期  按 C 查询"));
    assert!(text.contains("[5] 更换 CDK"));
    assert_eq!(text.matches("已加密保存（当前用户）").count(), 2);
    let (text, error) = run_menu(&dir, b"0\n", "private-environment");
    assert!(error.is_empty() && text.contains("仅本次使用"));
    assert_eq!(fs::read(&file).unwrap(), original);
    let (text, error) = run_menu(&dir, b"X\nC\n0\n", "");
    assert!(error.is_empty() && text.contains("请先提供本次使用的 CDK"));
    assert!(!file.exists());
    let (text, _) = run_menu(&dir, b"0\n", "");
    assert!(text.contains("CDK 状态    未设置"));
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
    assert_eq!(info.get("client_ui"), Some(&Value::Null));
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

/// 旧安装可能残留另一套 UI 的文件，不能代替当前入口的产品信息。
#[test]
fn client_ui_ignores_leftovers() {
    let dir = menu_fixture();
    for name in ["MFAAvalonia.dll", "MXU-NOTICE", "MFAAvalonia.exe"] {
        fs::write(dir.path().join(name), b"leftover").unwrap();
    }
    let (menu, _) = run_menu(&dir, b"8\n0\n", "");
    assert!(menu.contains("客户端      未知 · Windows x64"));
    assert!(menu.contains("客户端 UI    未知"));
    assert!(menu.contains("MirrorChyan 状态    可用"));
}

/// 入口缺少产品名时，仅采用能唯一指向一套 UI 的运行库与专用文件组合。
#[test]
fn client_ui_from_layout() {
    let dir = fixture(true);
    let root = dir.path();
    let info = || {
        let out = Command::new(env!("CARGO_BIN_EXE_MaaAshArmsUpdater"))
            .arg("-p")
            .arg(root)
            .args(["info", "--json"])
            .output()
            .unwrap();
        assert!(out.status.success());
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    fs::create_dir(root.join("maafw")).unwrap();
    fs::write(root.join("maafw/MaaFramework.dll"), b"framework").unwrap();
    assert_eq!(info()["client_ui"], Value::Null);
    fs::write(root.join("MXU-NOTICE"), b"mxu").unwrap();
    assert_eq!(info()["client_ui"], "MXU");
    fs::create_dir_all(root.join("runtimes/win-x64/native")).unwrap();
    fs::write(
        root.join("runtimes/win-x64/native/MaaFramework.dll"),
        b"framework",
    )
    .unwrap();
    fs::write(root.join("MFAAvalonia.dll"), b"mfa").unwrap();
    fs::write(root.join("MFAAvalonia.runtimeconfig.json"), b"{}").unwrap();
    assert_eq!(info()["client_ui"], Value::Null);
    fs::remove_file(root.join("maafw/MaaFramework.dll")).unwrap();
    assert_eq!(info()["client_ui"], "MFAAvalonia");
}

/// 再次操作时回到菜单，重定向输入结束也能退出。
#[test]
fn resident_menu() {
    use std::io::Write;
    use std::process::Stdio;
    let dir = menu_fixture();
    let mut child = Command::new(env!("CARGO_BIN_EXE_MaaAshArmsUpdater"))
        .arg("-p")
        .arg(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"8\n0\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout)
            .unwrap()
            .matches("[8]")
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
