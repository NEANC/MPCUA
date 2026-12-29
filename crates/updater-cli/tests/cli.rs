use serde_json::Value;

/// 合成带 console 子系统和 MaaPiCli 标识的 x64 PE 头。
fn pe_x64() -> Vec<u8> {
    let mut bytes = vec![0; 176];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
    bytes[64..68].copy_from_slice(b"PE\0\0");
    bytes[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
    bytes[156..158].copy_from_slice(&3u16.to_le_bytes());
    bytes[160..168].copy_from_slice(b"MaaPiCli");
    bytes
}

/// 机器模式在发出请求或写入前检查授权，拒绝不适用的参数。
#[test]
fn unattended() {
    // 即使两处远程规则都不可用，也能从代理连接发现提前发出的请求。
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    proxy.set_nonblocking(true).unwrap();
    let address = format!("http://{}", proxy.local_addr().unwrap());
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("interface.json"),
        r#"{"interface_version":2,"version":"1.0","name":"Demo"}"#,
    )
    .unwrap();
    fs::write(dir.path().join("MaaPiCli.exe"), pe_x64()).unwrap();
    fs::write(dir.path().join("MaaFramework.dll"), pe_x64()).unwrap();
    for (args, code) in [
        (vec!["update"], 2),
        (vec!["update", "--repair"], 2),
        (vec!["update", "--repair", "--yes"], 8),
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
        (vec!["update", "--source", "mirrorchyan", "-y"], 4),
        (vec!["update", "-y"], 4),
        (vec!["check", "--yes"], 2),
        (vec!["rollback", "--proxy", "http://localhost"], 2),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_MaaUpdater"))
            .arg("--project")
            .arg(dir.path())
            .args(&args)
            .arg("--json")
            .env("HTTPS_PROXY", &address)
            .env_remove("NO_PROXY")
            .env("MAA_UPDATER_MIRRORCHYAN_CDK", "private")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}");
        let v: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(v["error"]["code"], code);
        assert!(!v.to_string().contains("private"));
        assert!(output.stderr.is_empty());
        assert_eq!(
            proxy.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "{args:?}"
        );
        assert!(!dir.path().join(".mpcua").exists(), "{args:?}");
    }
}

/// 从其他工作目录运行同目录部署的程序，修改常用设置后回到主菜单。
#[test]
fn bundled_menu() {
    use std::{io::Write, process::Stdio};
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("interface.json"),
        r#"{"interface_version":2,"version":"dev","name":"Sample","mirrorchyan_rid":"Demo-PiCLI","mirrorchyan_multiplatform":true}"#,
    )
    .unwrap();
    fs::write(dir.path().join("MaaPiCli.exe"), pe_x64()).unwrap();
    fs::write(dir.path().join("MaaFramework.dll"), pe_x64()).unwrap();
    let exe = dir.path().join("MaaUpdater.exe");
    fs::copy(env!("CARGO_BIN_EXE_MaaUpdater"), &exe).unwrap();
    let mut child = Command::new(&exe)
        .env_remove("MAA_UPDATER_MIRRORCHYAN_CDK")
        .env_remove("M9A_UPDATE_ASSISTANT_MIRRORCHYAN_CDK")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"7\n8\n4\nsocks5h://127.0.0.1:31088\n4\n2\n6\n2\nr\n8\n0\n0\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let expected = concat!("MaaUpdater v", env!("CARGO_PKG_VERSION"));
    for word in [
        expected,
        "Sample",
        "Beta",
        "[U] 执行更新",
        "[1] 更新摘要",
        "[2] 指定版本",
        "[3] 回滚版本",
        "[4] GitHub 代理",
        "[5] 配置 CDK",
        "[6] 更新频道      正式版",
        "[7] 下载线程      4",
        "[8] 项目信息",
        "[9] 选择包体",
        "MaaPiCli.exe",
        "GitHub 代理   手动指定",
        "GitHub 代理   直连",
        "项目 ID",
        "下载线程      8",
    ] {
        assert!(text.contains(word), "缺少 {word}")
    }
    assert!(!text.contains("127.0.0.1:31088") && !text.contains("MaaAshArms"));
    assert!(dir.path().join(".mpcua/settings.json").is_file());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 5);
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
    fs::write(dir.path().join("M9A.exe"), pe_x64()).unwrap();
    fs::create_dir_all(dir.path().join("maafw")).unwrap();
    fs::write(dir.path().join("maafw/MaaFramework.dll"), pe_x64()).unwrap();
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
    assert_eq!(info["client"], "PiCLI");
    assert!(info.get("architecture").is_some());
    assert!(info.get("reason").is_some());
    assert!(info.get("cli_paths").is_some());
    assert!(info.get("selection").is_some());
    assert!(info.get("protected_paths").is_some());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
}

/// JSON 信息只报告未完成事务，不能尝试恢复或删除事务记录。
#[test]
fn info_does_not_recover_pending_transaction() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("interface.json"),
        r#"{"interface_version":2,"name":"demo","version":"v1","github":"org/demo"}"#,
    )
    .unwrap();
    let state = dir.path().join(".mpcua");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("v3.lock"), "").unwrap();
    fs::write(state.join("transaction.json"), "pending").unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_MaaUpdater"))
        .args(["--project", dir.path().to_str().unwrap(), "info", "--json"])
        .output()
        .unwrap();
    assert!(run.status.success());
    let info: Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(info["pending"], true);
    assert_eq!(
        fs::read_to_string(state.join("transaction.json")).unwrap(),
        "pending"
    );
}

/// 再次操作时回到菜单，重定向输入结束也能退出。
#[test]
fn resident_menu() {
    use std::io::Write;
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("interface.json"),
        r#"{"name":"demo","interface_version":2,"version":"dev","github":"owner/repo"}"#,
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

/// 开发版本在联网前停止，保留真实的项目和镜像识别逻辑。
fn menu_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("interface.json"),r#"{"interface_version":2,"name":"demo","version":"dev","github":"org/demo","mirrorchyan_rid":"Demo-PiCLI","mirrorchyan_multiplatform":true}"#).unwrap();
    fs::write(dir.path().join("MaaPiCli.exe"), pe_x64()).unwrap();
    fs::write(dir.path().join("MaaFramework.dll"), pe_x64()).unwrap();
    dir
}

/// 规则损坏时仍可查看菜单和清除 CDK，不能误报凭据无效。
#[test]
fn disabled_rules_keep_cdk_management() {
    let dir = menu_fixture();
    let state = dir.path().join(".mpcua");
    fs::create_dir_all(state.join("cache")).unwrap();
    fs::write(state.join("v3.lock"), b"").unwrap();
    fs::write(state.join("cache/compatibility.json"), b"{}").unwrap();
    let (text, err) = run_menu(&dir, b"0\n", "private-stale");
    assert!(text.contains("兼容规则") && text.contains("[X] 清除 CDK"));
    assert!(!text.contains("更换 CDK") && !text.contains("CDK 无效"));
    assert!(!text.contains("private-stale") && !err.contains("private-stale"));
}

/// 启动独立菜单进程，只使用测试指定的环境变量，绝不继承真实 CDK。
fn run_menu(dir: &tempfile::TempDir, keys: &[u8], key: &str) -> (String, String) {
    use std::{io::Write, process::Stdio};
    let mut child = Command::new(env!("CARGO_BIN_EXE_MaaUpdater"))
        .arg("-p")
        .arg(dir.path())
        .env_remove("M9A_UPDATE_ASSISTANT_MIRRORCHYAN_CDK")
        .env("MAA_UPDATER_MIRRORCHYAN_CDK", key)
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
        ("更新频道", "当前频道    正式版", "[3] Alpha"),
        ("下载线程", "当前线程数  4", "1～32"),
    ] {
        let heading = format!(
            "MaaUpdater {}  ·  {title}",
            concat!("v", env!("CARGO_PKG_VERSION"))
        );
        let (_, next) = out
            .split_once(&heading)
            .unwrap_or_else(|| panic!("缺少 {title} 标题"));
        let (page, _) = next.split_once("·  MaaPiCli 项目更新器").unwrap();
        assert!(
            page.contains(current) && page.contains(action) && page.contains("[0] 返回"),
            "{page}"
        );
    }
    assert!(!out.contains('\x1b'));
    assert!(!dir.path().join(".mpcua").exists());
}

/// 只浏览回滚选项不执行还原，重置后展示实际默认值。
#[test]
fn rollback_and_reset_pages() {
    let dir = menu_fixture();
    let backup = dir.path().join(".mpcua/backup");
    fs::create_dir_all(&backup).unwrap();
    fs::write(dir.path().join(".mpcua/v3.lock"), "").unwrap();
    let record = backup.join("record.json");
    let original = r#"{"project":"demo","version":"v1","created":1,"manifest":{},"files":{}}"#;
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
    let title = format!(
        "MaaUpdater {}  ·  操作失败",
        concat!("v", env!("CARGO_PKG_VERSION"))
    );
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
    let settings = dir.path().join(".mpcua/settings.json");
    let run = |keys: &[u8]| {
        let (text, error) = run_menu(&dir, keys, "private");
        text + &error
    };
    run(b"4\n0\n6\n0\n7\n0\n8\n0\n7\n33\n0\n");
    assert!(!dir.path().join(".mpcua").exists());
    run(b"4\nhttp://127.0.0.1:10809\n6\n1\n7\n12\n0\n");
    let stored: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(
        stored,
        serde_json::json!({"proxy":"http://127.0.0.1:10809","source":"auto","channel":"stable","threads":12})
    );
    assert!(!dir.path().join(".mpcua/backup").exists());
    assert!(!dir.path().join(".mpcua/credentials.dat").exists());
    assert!(!dir.path().join(".mpcua/cdk.dat").exists());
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

/// 环境变量只提供会话凭据，查看和清除 CDK 不应触发查询或显示明文。
#[test]
fn cdk_menu() {
    let dir = menu_fixture();
    let (text, error) = run_menu(&dir, b"x\nc\n0\n", "private");
    assert!(error.is_empty());
    assert!(!dir.path().join(".mpcua").exists());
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
        let page = format!(
            "MaaUpdater {}  ·  {title}",
            concat!("v", env!("CARGO_PKG_VERSION"))
        );
        let (_, after) = text.split_once(&page).expect("缺少 CDK 输入页标题");
        let (entry, home) = after.split_once("·  MaaPiCli 项目更新器").unwrap();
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
        #[cfg(windows)]
        assert!(entry.contains("cdk.dat") && entry.contains("Windows 凭据管理器"));
        assert!(home.contains(&format!("[5] {title}")));
        assert!(error.contains("请在交互终端输入 CDK"));
        assert_eq!(text.matches("正在检查更新").count(), 1);
        assert!(!dir.path().join(".mpcua").exists());
    }
}

/// 无项目时输出放置说明，机器模式和重定向调用不等待。
#[test]
fn standalone_error() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("MaaUpdater.exe");
    fs::copy(env!("CARGO_BIN_EXE_MaaUpdater"), &exe).unwrap();
    let output = Command::new(&exe).output().unwrap();
    assert_eq!(output.status.code(), Some(3));
    let error = String::from_utf8(output.stderr).unwrap();
    for label in [
        concat!("MaaUpdater v", env!("CARGO_PKG_VERSION")),
        "启动失败",
        "请使用 --project 命令指定项目目录。",
        "MaaPiCli.exe",
        "M9A.exe",
        "MaaUpdater.exe",
        "interface.json",
    ] {
        assert!(error.contains(label), "缺少 {label}");
    }
    assert!(error.contains("错误：未找到 interface.json"));
    assert_eq!(error.matches("--project").count(), 1);
    assert!(output.stdout.is_empty() && !error.contains("按任意键"));
    let output = Command::new(exe).args(["info", "--json"]).output().unwrap();
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["error"]["code"], 3);
    assert!(output.stderr.is_empty());
}

/// 适配项目不加载环境凭据、不显示可配置状态，也不引导输入。
#[test]
fn github_only_menu() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("interface.json"),r#"{"interface_version":2,"name":"M9A","version":"dev","github":"MAA1999/M9A","mirrorchyan_rid":"M9A","mirrorchyan_multiplatform":true}"#).unwrap();
    fs::write(dir.path().join("M9A.exe"), pe_x64()).unwrap();
    fs::create_dir_all(dir.path().join("maafw")).unwrap();
    fs::write(dir.path().join("maafw/MaaFramework.dll"), pe_x64()).unwrap();
    let (text, _) = run_menu(&dir, b"8\n0\n5\n0\n", "private");
    assert!(text.contains("MAA1999/m9a-cli") && text.contains("M9A.exe"));
    assert!(text.contains("禁用 M9A 镜像"));
    for label in [
        "配置 CDK",
        "更换 CDK",
        "[C] 查询 CDK",
        "已设置（未验证）",
        "请输入 CDK",
    ] {
        assert!(!text.contains(label), "{label}");
    }
    assert!(!dir.path().join(".mpcua").exists());
}

/// 跨进程读取临时项目的凭据，环境变量只覆盖会话，重置设置保留凭据。
#[test]
#[cfg(windows)]
fn remembered_cdk() {
    use updater_core::{Project, install::credentials};
    let dir = menu_fixture();
    let p = Project::load(dir.path()).unwrap();
    credentials::save(&p, "private-saved").unwrap();
    let file = dir.path().join(".mpcua/cdk.dat");
    let original = fs::read(&file).unwrap();
    let (saved, _) = run_menu(&dir, b"r\n0\n", "");
    let (temporary, _) = run_menu(&dir, b"0\n", "private-env");
    let retained = fs::read(&file).unwrap();
    let loaded = credentials::load(&p);
    let (cleared, _) = run_menu(&dir, b"x\n0\n", "");
    let after = credentials::load(&p);
    let deleted = !file.exists();
    credentials::clear(&p).unwrap();
    assert!(
        saved.contains("已从本机加载")
            && saved.contains("本地密文")
            && saved.contains("Windows 凭据管理器")
    );
    assert!(temporary.contains("仅本次使用（环境变量）"));
    assert_eq!(retained, original);
    assert_eq!(loaded.unwrap().unwrap().as_str(), "private-saved");
    assert!(cleared.contains("已清除 CDK") && deleted && after.unwrap().is_none());
    assert!(!dir.path().join(".mpcua/credentials.dat").exists());
}

/// 清除受阻时提示重试，残留密文缺少密钥也能重新清除。
#[test]
#[cfg(windows)]
fn cdk_partial_clear() {
    use std::os::windows::fs::OpenOptionsExt;
    use updater_core::{Project, install::credentials};
    let dir = menu_fixture();
    let p = Project::load(dir.path()).unwrap();
    credentials::save(&p, "private-saved").unwrap();
    let file = dir.path().join(".mpcua/cdk.dat");
    let held = fs::File::options()
        .read(true)
        .share_mode(1)
        .open(&file)
        .unwrap();
    let (out, error) = run_menu(&dir, b"x\n0\n", "");
    drop(held);
    let (retried, warning) = run_menu(&dir, b"x\n0\n", "");
    let deleted = !file.exists();
    credentials::clear(&p).unwrap();
    assert!(!out.contains("已清除 CDK"));
    assert!(error.contains("清除未完成") && error.contains("按 X"));
    assert!(warning.contains("缺少密钥") && warning.contains("按 5"));
    assert!(retried.contains("[5] 配置 CDK") && retried.contains("已清除 CDK") && deleted);
}
