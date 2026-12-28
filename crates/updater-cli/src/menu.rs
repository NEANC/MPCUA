use crate::{
    actions::{self, CdkStatus, CdkStorage, ManualSelection, Mode, Session},
    output::*,
};
use std::{
    io::{self, IsTerminal, Write},
    sync::{
        Arc,
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};
use updater_core::{
    Error, Project, Result,
    compat::{Catalog, MirrorRoute, remote::RefreshMode},
    install,
    provider::{Channel, Provider, Release, Settings, Source, validate_proxy},
    rollback, version,
};
use zeroize::Zeroizing;

/// 按字符位置编辑，避免把控制键或半个多字节字符传给镜像。
fn edit_key(value: &mut Vec<char>, cursor: &mut usize, key: console::Key) {
    use console::Key::*;
    match key {
        Home => *cursor = 0,
        End => *cursor = value.len(),
        ArrowLeft => *cursor = cursor.saturating_sub(1),
        ArrowRight => *cursor = (*cursor + 1).min(value.len()),
        Del if *cursor < value.len() => {
            value.remove(*cursor);
        }
        Del | Backspace | Char('\x08' | '\x7f') if *cursor > 0 => {
            *cursor -= 1;
            value.remove(*cursor);
        }
        Char(ch) if !ch.is_control() => {
            value.insert(*cursor, ch);
            *cursor += 1;
        }
        _ => (),
    }
}

/// 退格向前删除，Delete 在中间向后删除，末尾也能撤销刚输入的字符。
#[test]
fn edit_masked_cdk() {
    use console::Key::*;
    let mut value = Vec::new();
    let mut cursor = 0;
    for key in [
        Backspace,
        Del,
        Char('a'),
        Char('乙'),
        Char('c'),
        ArrowLeft,
        Del,
        Home,
        ArrowRight,
        Char('b'),
        End,
        Del,
        Char('x'),
        Char('\x7f'),
    ] {
        edit_key(&mut value, &mut cursor, key);
    }
    assert_eq!(value, ['a', 'b']);
    assert_eq!(cursor, 2);
    edit_key(&mut value, &mut cursor, Backspace);
    assert_eq!(value, ['a']);
    assert_eq!(cursor, 1);
}

/// 逐键读取且不回显原文，长凭据只显示当前行可容纳的星号。
fn read_masked() -> io::Result<Zeroizing<String>> {
    let term = console::Term::stdout();
    let mut value = Zeroizing::new(Vec::with_capacity(64));
    let mut cursor = 0;
    let prompt = "  请输入 CDK > ";
    let mut out = io::stdout().lock();
    write!(out, "{prompt}")?;
    loop {
        out.flush()?;
        match term.read_key()? {
            console::Key::Enter => break,
            console::Key::Escape | console::Key::CtrlC => {
                value.clear();
                break;
            }
            key => edit_key(&mut value, &mut cursor, key),
        }
        // 给计数和清除上一帧尾部的两个空格留位置，长 CDK 仍能核对完整长度。
        let count = format!("  ({})", value.len());
        let limit = usize::from(term.size().1)
            .saturating_sub(console::measure_text_width(prompt) + count.len() + 3);
        let stars = value.len().min(limit);
        let back = (value.len() - cursor).min(stars) + count.len() + 2;
        write!(
            out,
            "\r{prompt}{}{count}  {}",
            "*".repeat(stars),
            "\x08".repeat(back)
        )?;
    }
    writeln!(out)?;
    Ok(Zeroizing::new(value.iter().collect()))
}

/// 用星号反馈输入进度，确认时只显示去除首尾空白后的字符数。
pub fn read_key() -> Result<Zeroizing<String>> {
    Mode::default()
        .authorize()
        .map_err(|_| Error::new(11, "请在交互终端输入 CDK"))?;
    println!("  [Enter] 确认    [Esc] 返回    留空回车也可返回。");
    let key = read_masked().map_err(|_| Error::new(11, "无法读取 CDK"))?;
    let key = key.trim();
    if key.is_empty() {
        return Err(Error::new(130, "已取消输入"));
    }
    Ok(key.to_owned().into())
}

/// 从终端读取一行，关闭输入时结束交互。
pub fn ask(prompt: &str) -> Result<String> {
    print!("{prompt} > ");
    io::stdout()
        .flush()
        .map_err(|_| Error::new(1, "无法写入终端"))?;
    let mut line = String::new();
    if io::stdin()
        .read_line(&mut line)
        .map_err(|_| Error::new(130, "已中断"))?
        == 0
    {
        return Ok("0".into());
    }
    Ok(line.trim().to_owned())
}

/// 只有交互终端可以清屏和等待单次按键。
fn interactive() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// 同时擦除可见页和滚动历史，再将光标移回左上角。
fn erase_terminal() -> io::Result<()> {
    #[cfg(windows)]
    use windows_sys::Win32::System::Console::{
        ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, SetConsoleMode,
    };
    let mut out = io::stdout().lock();
    #[cfg(windows)]
    let (handle, mode) = {
        use std::os::windows::io::AsRawHandle;
        let handle = out.as_raw_handle();
        let mut mode = 0;
        let vt = ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
        // SAFETY: 持有标准输出期间句柄有效，mode 是可写的本地变量。
        if unsafe {
            GetConsoleMode(handle, &mut mode) == 0 || SetConsoleMode(handle, mode | vt) == 0
        } {
            return console::Term::stdout().clear_screen();
        }
        (handle, mode)
    };
    let result = out
        .write_all(b"\x1b[2J\x1b[3J\x1b[H")
        .and_then(|_| out.flush());
    // SAFETY: 即使写入失败也要恢复同一输出句柄原有的控制台模式。
    #[cfg(windows)]
    if unsafe { SetConsoleMode(handle, mode) } == 0 {
        return Err(io::Error::last_os_error());
    }
    result
}

/// 清屏失败时仍允许用户查看结果和继续操作。
fn clear_screen() {
    if interactive()
        && let Err(e) = erase_terminal()
    {
        eprintln!("提示 · 无法清理终端窗口。{e}");
    }
}

/// 启动错误和菜单结果均标出当前构建版本。
pub fn heading(title: &str) -> String {
    format!("  MaaUpdater {}  ·  {title}", crate::VERSION)
}

/// 仅交互窗口需要根据可见行数压缩留白。
fn terminal_rows() -> Option<u16> {
    if interactive() {
        console::Term::stdout().size_checked().map(|(rows, _)| rows)
    } else {
        None
    }
}

/// 子菜单、确认页和结果页共用带构建版本的页眉。
pub fn page(title: &str) {
    if terminal_rows().is_some_and(|rows| rows < 30) {
        println!("{}", heading(title));
    } else {
        println!("\n{}\n", heading(title));
    }
}

/// 复用启动失败页的按键判断，管道和脚本无需输入额外字符。
pub fn wait_for_key(action: &str) {
    if !interactive() {
        return;
    }
    println!("\n按任意键{action}......");
    #[cfg(windows)]
    let pressed = crate::startup_key::wait();
    #[cfg(not(windows))]
    let pressed = console::Term::stdout().read_key();
    if pressed.is_err() {
        let _ = ask(&format!("无法读取按键，请按回车键{action}"));
    }
}

/// 将结果单独留在屏幕上，用户确认后再返回菜单。
pub fn result_page(title: &str, body: impl FnOnce()) {
    clear_screen();
    page(title);
    body();
    wait_for_key("返回");
    clear_screen();
}

/// 信息和日志页允许任意键返回，重定向菜单沿用原有的 0 返回指令。
fn return_from_view() -> Result<()> {
    if interactive() {
        wait_for_key("返回");
    } else {
        ask("[0] 返回")?;
    }
    Ok(())
}

/// 清理交互页面后返回用户输入，重定向输出不包含控制字符。
pub fn submenu(prompt: &str) -> Result<String> {
    let choice = ask(prompt)?;
    clear_screen();
    Ok(choice)
}

/// 展示本地项目识别依据。
pub fn info(p: &Project) -> Result<()> {
    let protected = install::protected_paths(p)?;
    let evidence = match p.client.as_deref() {
        Some("PiCLI") => "控制台 PE、MaaPiCli 标识及框架库",
        Some("MFAA") => "MFAAvalonia 入口、运行配置及原生框架库",
        Some("MXU") => "MXU 产品或内部标识及 maafw 框架库",
        Some("MFW-CFA") => "MFW 产品信息、MFWUpdater 和 maafw 框架库",
        Some("MWU") => "MWU 入口、Web 目录、更新器及框架库",
        _ => "未确认",
    };
    let (multi, platform) = match p.multiplatform {
        Some(true) => ("是", "windows / amd64"),
        Some(false) => ("否", "省略"),
        None => ("未知", "未知"),
    };
    println!(
        "  项目 ID      {}\n  PI 协议版本  {}\n  项目版本     {}\n  客户端       {}\n  客户端入口   {}\n  运行平台     Windows {}\n  识别原因     {}\n  外加 CLI     {}\n  未完成事务   {}\n  项目目录     {}\n  声明仓库     {}\n  更新仓库     {}\n  识别方式     {}\n  镜像 RID     {}\n  多平台       {multi}\n  平台参数     {platform}\n  镜像状态     {}",
        p.project,
        p.interface_version,
        p.current_version,
        p.client.as_deref().unwrap_or("未知"),
        p.entry.as_deref().unwrap_or("未知或冲突"),
        p.architecture.as_deref().unwrap_or("未知"),
        p.reason.as_deref().unwrap_or(evidence),
        if protected.is_empty() {
            "无".into()
        } else {
            protected.join(", ")
        },
        if install::pending(&p.root)? {
            "有"
        } else {
            "无"
        },
        directory(p),
        p.declared_repo,
        p.repo,
        if p.adapted {
            "内置项目适配"
        } else {
            "标准 PI"
        },
        p.rid.as_deref().unwrap_or("未声明"),
        p.mirror_status()
    );
    Ok(())
}

/// 频道的显示名称与请求值分开。
fn channel(c: Channel) -> &'static str {
    match c {
        Channel::Stable => "正式版",
        Channel::Beta => "Beta",
        Channel::Alpha => "Alpha",
    }
}

/// 主菜单和设置页只显示代理模式，避免回显用户填写的地址。
fn proxy_mode(s: &Settings) -> &'static str {
    match s.proxy.as_deref() {
        None => "跟随系统环境",
        Some("") => "直连",
        Some(_) => "手动指定",
    }
}

/// 从主界面直接修改单项设置，取消或输入错误时保留原值。
fn setting(p: &Project, choice: &str, s: &mut Settings) -> Result<()> {
    match choice {
        "4" => {
            page("GitHub 代理");
            println!(
                "  当前代理    {}\n  适用范围    GitHub 版本查询和发行包下载",
                proxy_mode(s)
            );
            println!("\n  可直接输入无凭据的代理地址，端口请按实际设置填写。");
            println!(
                "  HTTP 示例     http://127.0.0.1:10809\n  SOCKS5 示例   socks5://127.0.0.1:10809"
            );
            println!("\n  [1] 跟随系统环境    [2] 直连    [0] 返回\n");
            let input = submenu("  请输入地址或编号")?;
            s.proxy = match input.as_str() {
                "0" | "" => return Ok(()),
                "1" => None,
                "2" => Some(String::new()),
                _ => {
                    validate_proxy(&input)?;
                    Some(input)
                }
            };
        }
        "6" => {
            page("更新频道");
            println!("  当前频道    {}\n", channel(s.channel));
            println!(
                "  [1] 正式版    仅正式发布\n  [2] Beta      正式版、Beta 和 RC\n  [3] Alpha     包含所有预发布版本\n  [0] 返回\n"
            );
            s.channel = match submenu("  请选择频道")?.as_str() {
                "1" => Channel::Stable,
                "2" => Channel::Beta,
                "3" => Channel::Alpha,
                _ => return Ok(()),
            }
        }
        "7" => {
            page("下载线程");
            println!(
                "  当前线程数  {}\n  适用范围    GitHub 发行包下载",
                s.threads
            );
            println!("\n  请输入 1～32 之间的整数。\n  [0] 返回\n");
            match submenu("  请输入线程数")?.parse::<u8>() {
                Ok(n @ 1..=32) => s.threads = n,
                Ok(0) => return Ok(()),
                _ => return Err(Error::new(2, "请填写 1～32 之间的整数")),
            }
        }
        "r" => *s = Settings::default(),
        _ => return Err(Error::new(2, "请输入菜单编号或快捷键")),
    }
    if let Err(e) = install::save_settings(p, s) {
        result_page("设置未保存", || eprintln!("设置仅本次运行有效。{e}"));
    } else if choice == "r" {
        result_page("重置设置", || {
            println!("  已恢复默认设置，CDK 和备份保持不变。\n");
            println!(
                "  GitHub 代理   {}\n  更新频道      {}\n  下载线程      {}",
                proxy_mode(s),
                channel(s.channel),
                s.threads
            );
        });
    }
    Ok(())
}

/// 主菜单和输入页根据当前会话使用相同的操作名称。
fn cdk_action(session: &Session) -> &'static str {
    if session.key.is_empty() {
        "配置 CDK"
    } else {
        "更换 CDK"
    }
}

/// 项目声明符合要求后，仍需在当前快照中核对 RID 和目标版本。
fn mirror_status(p: &Project, session: &Session) -> (&'static str, bool) {
    if !p.mirror_enabled {
        return (p.mirror_status(), false);
    }
    let Some(rules) = &session.catalog else {
        return ("正在核对兼容规则", false);
    };
    if rules.expires <= chrono::Utc::now() {
        return ("兼容规则损坏或已过期，仅可查看版本", false);
    }
    match rules.mirror_route(p, session.target_tag.as_deref()) {
        MirrorRoute::GithubOnly => ("兼容规则不允许当前客户端使用该镜像", false),
        MirrorRoute::CheckVersionFirst => ("需先核对目标版本", true),
        MirrorRoute::Allowed => (p.mirror_status(), true),
    }
}

/// 输入页、验证结果和主菜单共用状态行，永远不包含凭据内容。
fn cdk_details(p: &Project, session: &Session, next: &str) -> String {
    let (mirror, enabled) = mirror_status(p, session);
    if !enabled {
        return format!("  MirrorChyan 状态    {mirror}");
    }
    let (status, until) = session.cdk_info();
    let storage = match session.storage {
        _ if session.key.is_empty() => "—",
        CdkStorage::Temporary => "仅本次使用（环境变量）",
        #[cfg(windows)]
        CdkStorage::Entered if !session.authorization_failed => "保存未确认，按 C 重试",
        CdkStorage::Entered => "本次输入未保存（原记录不变）",
        #[cfg(windows)]
        CdkStorage::Saved => "本地密文，密钥存于 Windows 凭据管理器",
    };
    format!(
        "  MirrorChyan 状态    {}{next}  CDK 状态    {status}\n  CDK 有效期  {until}\n  CDK 存储    {storage}",
        mirror
    )
}

/// 新输入在独立会话中验证，只有实际更换凭据才需要丢弃原下载链接。
fn cdk(p: &Project, session: &mut Session, enter: bool) -> Result<bool> {
    let (status, enabled) = mirror_status(p, session);
    if !enabled {
        return Err(Error::new(4, status));
    }
    let provider = session.provider()?;
    provider.ensure_current(p)?;
    let mut candidate = if enter {
        page(cdk_action(session));
        println!("{}\n", cdk_details(p, session, "\n"));
        println!("  回车后按 MirrorChyan 最新版本查询 CDK 状态。");
        #[cfg(windows)]
        println!(
            "  验证通过后，密文保存到 .mpcua\\cdk.dat。\n  密钥经 DPAPI 保护后存入 Windows 凭据管理器。验证失败时保留原凭据。"
        );
        println!("\n  支持粘贴，括号内为输入字符数。");
        println!("  按 ← / → 移动光标，按退格或 Delete 删除。");
        let key = match read_key() {
            Ok(key) => key,
            Err(e) if e.code == 130 => return Ok(false),
            Err(e) => return Err(e),
        };
        clear_screen();
        page("验证 CDK");
        println!("  已接收 CDK（{} 个字符）", key.chars().count());
        Some(Session {
            key,
            storage: CdkStorage::Entered,
            settings: session.settings.clone(),
            catalog: session.catalog.clone(),
            target_tag: session.target_tag.clone(),
            ..Default::default()
        })
    } else {
        if session.key.is_empty() {
            result_page("查询 CDK", || {
                println!("  请先提供本次使用的 CDK。按 5 配置 CDK。")
            });
            return Ok(false);
        }
        page("查询 CDK");
        println!("{}\n", cdk_details(p, session, "\n"));
        Mode::default().confirm("按 MirrorChyan 最新版本查询 CDK 状态，继续吗")?;
        page("查询 CDK");
        None
    };
    let target = candidate.as_mut().unwrap_or(session);
    println!("  正在查询 CDK 状态...");
    let result = provider.check_cdk(p, target.settings.channel, &target.key);
    let save_error = match result {
        Ok(until) => target.checked_cdk(p, until).err(),
        Err(e) => {
            target.authorization_failed = true;
            target.cdk = CdkStatus::Failed(e.message);
            None
        }
    };
    result_page("CDK 验证结果", || {
        println!("{}", cdk_details(p, target, "\n"));
        if enter {
            println!("\n  已接收 CDK（{} 个字符）", target.key.chars().count());
        }
        if let Some(e) = save_error {
            eprintln!("  新 CDK 本次可用，但未能确认保存成功。{e}");
        } else if enter && target.authorization_failed {
            println!("  本次输入未生效，返回后保持原有 CDK 状态。");
        }
    });
    if let Some(new) = candidate
        && !new.authorization_failed
    {
        let changed = session.key != new.key;
        *session = new;
        return Ok(changed);
    }
    Ok(false)
}

/// 先清空当前会话，任一处删除失败都提示重试。
fn clear_cdk(p: &Project, session: &mut Session) -> Result<()> {
    session.key = Default::default();
    session.cdk = CdkStatus::Unchecked;
    session.storage = CdkStorage::Temporary;
    session.authorization_failed = false;
    #[cfg(windows)]
    install::credentials::clear(p).map_err(|e| {
        Error::new(
            11,
            format!("当前会话已清空，本机 CDK 清除未完成。{e}\n  解决问题后按 X 重试。"),
        )
    })?;
    result_page("清除 CDK", || {
        println!("  已清除 CDK。设置和备份保持不变。")
    });
    Ok(())
}

/// 只展示本地备份信息，不初始化网络客户端。
fn rollback_menu(p: &Project) -> Result<()> {
    let backup = rollback::info(&p.root)?.ok_or_else(|| Error::new(9, "没有可用备份"))?;
    let time = chrono::DateTime::from_timestamp(backup.created, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default();
    page("回滚版本");
    println!(
        "  当前客户端  {}\n  恢复客户端  {}\n  当前版本    {}\n  备份版本    {}\n  备份时间    {time}\n\n  [1] 回滚程序，保留当前配置\n  [2] 回滚程序及备份时的配置\n  [0] 返回\n",
        p.client.as_deref().unwrap_or("未知"),
        backup.client.as_deref().unwrap_or("未知"),
        p.current_version,
        backup.version
    );
    match submenu("  请选择回滚方式")?.as_str() {
        "1" => actions::restore(p, false, Mode::default()),
        "2" => actions::restore(p, true, Mode::default()),
        _ => Ok(()),
    }
}

/// 仅自动保存菜单输入且已验证的 CDK，环境变量、过期值及重复查询不改写凭据。
#[test]
#[cfg(windows)]
fn cdk_autosave() {
    use std::os::windows::fs::OpenOptionsExt;
    use updater_core::install::credentials;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("interface.json"),
        r#"{"interface_version":2,"name":"demo","github":"x/p","version":"v1","mirrorchyan_rid":"demo-picli","mirrorchyan_multiplatform":true}"#,
    )
    .unwrap();
    let mut executable = vec![0; 176];
    executable[..2].copy_from_slice(b"MZ");
    executable[60..64].copy_from_slice(&64u32.to_le_bytes());
    executable[64..68].copy_from_slice(b"PE\0\0");
    executable[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
    executable[156..158].copy_from_slice(&3u16.to_le_bytes());
    executable[160..168].copy_from_slice(b"MaaPiCli");
    std::fs::write(dir.path().join("MaaPiCli.exe"), &executable).unwrap();
    std::fs::write(dir.path().join("MaaFramework.dll"), executable).unwrap();
    let p = Project::load(dir.path()).unwrap();
    assert_eq!(p.client.as_deref(), Some("PiCLI"));
    assert!(p.mirror_enabled);
    let mut session = Session {
        key: String::from("private-env").into(),
        catalog: Some(Arc::new(Catalog::builtin())),
        ..Session::default()
    };
    let until = Some(chrono::Utc::now().timestamp() + 3600);
    session.checked_cdk(&p, until).unwrap();
    assert!(credentials::load(&p).unwrap().is_none());
    session.key = String::from("private-first").into();
    session.storage = CdkStorage::Entered;
    session.checked_cdk(&p, until).unwrap();
    assert!(matches!(session.storage, CdkStorage::Saved));
    assert_eq!(session.cdk_info().0, "有效");
    assert_eq!(
        credentials::load(&p).unwrap().unwrap().as_str(),
        "private-first"
    );
    let original = credentials::load(&p).unwrap().unwrap();
    session.checked_cdk(&p, until).unwrap();
    assert_eq!(credentials::load(&p).unwrap().unwrap(), original);
    session.key = String::from("private-second").into();
    session.storage = CdkStorage::Entered;
    session.checked_cdk(&p, Some(1)).unwrap();
    assert!(session.authorization_failed);
    assert!(matches!(session.storage, CdkStorage::Entered));
    let invalid = cdk_details(&p, &session, "\n");
    assert_eq!(credentials::load(&p).unwrap().unwrap(), original);
    let held = std::fs::File::options()
        .read(true)
        .share_mode(1)
        .open(p.root.join(".mpcua/cdk.dat"))
        .unwrap();
    assert!(session.checked_cdk(&p, until).is_err());
    let unconfirmed = cdk_details(&p, &session, "\n");
    drop(held);
    assert_eq!(credentials::load(&p).unwrap().unwrap(), original);
    session.checked_cdk(&p, until).unwrap();
    assert!(!session.authorization_failed);
    assert!(matches!(session.storage, CdkStorage::Saved));
    assert_eq!(
        credentials::load(&p).unwrap().unwrap().as_str(),
        "private-second"
    );
    credentials::clear(&p).unwrap();
    assert!(invalid.contains("原记录不变"));
    assert!(unconfirmed.contains("保存未确认") && !unconfirmed.contains("原记录不变"));
}

/// 浏览 GitHub 的整页发行记录，允许直接输入标签。
fn choose_version(provider: &Provider, p: &Project) -> Result<Option<Release>> {
    // 打开列表时固定页长，避免调整窗口后翻页跳过记录。
    let limit = terminal_rows().map_or(30, |rows| usize::from(rows.saturating_sub(10)));
    let mut number = 1;
    loop {
        let rows = provider.versions_with_limit(p, number, limit)?;
        loop {
            page("指定版本");
            println!(
                "  当前版本    {}    GitHub 全量更新    第 {number} 页",
                p.current_version
            );
            println!("\n  序号  版本                      类型    状态");
            versions(p, &rows, number);
            println!("\n  [N] 下一页    [P] 上一页    [T] 手动输入版本号    [0] 返回\n");
            let input = submenu("  请输入版本序号或快捷键")?;
            match input.to_ascii_lowercase().as_str() {
                "n" if !rows.is_empty() => {
                    number += 1;
                    break;
                }
                "p" if number > 1 => {
                    number -= 1;
                    break;
                }
                "t" => {
                    page("手动输入版本号");
                    println!(
                        "  当前版本    {}\n  版本来源    GitHub 全量包",
                        p.current_version
                    );
                    println!("\n  请输入完整发布标签，例如 v1.2.0。\n  [0] 返回版本列表\n");
                    let tag = submenu("  请输入版本号")?;
                    if tag != "0" && !tag.is_empty() {
                        return provider.by_tag(p, &tag).map(Some);
                    }
                }
                "0" => return Ok(None),
                _ => {
                    if let Some(index) = input
                        .parse::<usize>()
                        .ok()
                        .and_then(|v| v.checked_sub(1))
                        .filter(|i| *i < rows.len())
                    {
                        return Ok(rows.into_iter().nth(index));
                    } else {
                        result_page("指定版本", || println!("没有对应的记录或页码。"))
                    }
                }
            }
        }
    }
}

type CheckResult = (Result<Release>, Vec<Error>, bool, Option<Arc<Catalog>>);
enum Latest {
    Pending(mpsc::Receiver<CheckResult>),
    Ready {
        release: Release,
        cdk_status: Option<CdkStatus>,
        fallback: Option<String>,
    },
    Failed {
        error: Error,
        cdk_status: Option<CdkStatus>,
    },
}

impl Latest {
    /// 启动检查可授权一次，后续刷新传入空密钥避免重复签发链接。
    fn check(p: &Project, session: &mut Session, authorize: bool) -> Self {
        println!("正在检查更新...");
        let (tx, rx) = mpsc::channel();
        let (p, s) = (p.clone(), session.settings.clone());
        let key = if authorize {
            session.key.clone()
        } else {
            Zeroizing::default()
        };
        session.catalog = None;
        session.target_tag = None;
        std::thread::spawn(move || {
            let mut warnings = vec![];
            let result = match Provider::for_project(&p, &s, RefreshMode::Writable) {
                Ok(mut api) => {
                    let (release, sent) = api.startup(&p, s.source, s.channel, &key, &mut warnings);
                    let release = release.and_then(|mut r| {
                        api.refresh_missing(&p, &mut r, true)?;
                        Ok(r)
                    });
                    (release, warnings, sent, Some(api.catalog()))
                }
                Err(error) => (Err(error), warnings, false, None),
            };
            let _ = tx.send(result);
        });
        let mut latest = Self::Pending(rx);
        latest.poll(Duration::from_secs(3), session);
        latest
    }

    /// 超时保留正在进行的请求，查看摘要时继续取同一份结果。
    fn poll(&mut self, timeout: Duration, session: &mut Session) {
        let Self::Pending(rx) = self else { return };
        *self = match rx.recv_timeout(timeout) {
            Ok((Ok(release), warnings, had_key, catalog)) => {
                session.set_catalog(catalog);
                session.target_tag = Some(release.tag.clone());
                if !interactive() && release.source == Source::Github {
                    print_warnings(&warnings);
                }
                let cdk_status = had_key.then(|| {
                    if let Some(error) = warnings.first() {
                        CdkStatus::Failed(error.message.clone())
                    } else {
                        CdkStatus::Checked(release.expires)
                    }
                });
                Self::Ready {
                    fallback: warnings
                        .last()
                        .filter(|_| release.source == Source::Github)
                        .map(|error| error.message.clone()),
                    release,
                    cdk_status,
                }
            }
            Ok((Err(error), warnings, had_key, catalog)) => {
                session.set_catalog(catalog);
                print_warnings(&warnings);
                let cdk_status = (had_key && error.code != 2 && error.code != 3)
                    .then(|| CdkStatus::Failed(error.message.clone()));
                Self::Failed { error, cdk_status }
            }
            Err(RecvTimeoutError::Timeout) => return,
            Err(RecvTimeoutError::Disconnected) => Self::Failed {
                error: Error::new(4, "检查中断"),
                cdk_status: None,
            },
        };
    }

    /// 每次启动检查只向会话应用一次 CDK 结果，独立的 C 查询不会被覆盖。
    fn take_cdk_status(&mut self) -> Option<CdkStatus> {
        match self {
            Self::Ready { cdk_status, .. } | Self::Failed { cdk_status, .. } => cdk_status.take(),
            Self::Pending(_) => None,
        }
    }

    /// 失败检查允许按 1 重试。
    fn failed(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }

    /// 只有当前频道存在更高版本时才提示升级。
    fn status(&self, current: &str) -> Result<String> {
        Ok(match self {
            Self::Pending(_) => "检查中，按 1 查看结果".into(),
            Self::Failed { error, .. } => format!("检查失败，按 1 重试（{error}）"),
            Self::Ready {
                release, fallback, ..
            } => {
                let state = if version::newer(&release.tag, current)? {
                    "有新版本"
                } else if version::newer(current, &release.tag)? {
                    "当前版本更高"
                } else {
                    "已是最新"
                };
                match fallback {
                    Some(reason) => format!(
                        "{}（{state}）\n  检查提示    {reason}，已回退到 GitHub",
                        release.tag
                    ),
                    None => format!("{}（{state}）", release.tag),
                }
            }
        })
    }
}

/// 用户主动查询后不再用迟到的启动状态覆盖 CDK 结果。
fn apply_startup_cdk_status(latest: &mut Latest, session: &mut Session) {
    if let Some(status) = latest.take_cdk_status()
        && matches!(session.cdk, CdkStatus::Unchecked)
    {
        session.authorization_failed = match &status {
            CdkStatus::Failed(_) => true,
            CdkStatus::Checked(Some(t)) => *t > 0 && *t <= chrono::Utc::now().timestamp(),
            _ => false,
        };
        session.cdk = status;
    }
}

/// 慢请求完成后可反复查看同一结果，切换频道遇到旧版本时不提示升级。
#[test]
fn latest_status() {
    let (tx, rx) = mpsc::channel();
    let mut latest = Latest::Pending(rx);
    latest.poll(Duration::ZERO, &mut Session::default());
    assert!(latest.status("v1").unwrap().contains("检查中"));
    let release = Release {
        tag: "v2".into(),
        prerelease: false,
        notes: "测试".into(),
        source: Source::Github,
        assets: vec![],
        expires: None,
    };
    tx.send((Ok(release), vec![], false, None)).unwrap();
    drop(tx);
    latest.poll(Duration::ZERO, &mut Session::default());
    assert_eq!(latest.status("v1").unwrap(), "v2（有新版本）");
    latest.poll(Duration::ZERO, &mut Session::default());
    assert_eq!(latest.status("v2").unwrap(), "v2（已是最新）");
    assert_eq!(latest.status("v3").unwrap(), "v2（当前版本更高）");
}

/// 菜单重绘后，仍可看到自动切换来源的原因。
#[test]
fn fallback_stays_in_version_status() {
    let (tx, rx) = mpsc::channel();
    let mut latest = Latest::Pending(rx);
    let release = Release {
        tag: "v2".into(),
        prerelease: false,
        notes: String::new(),
        source: Source::Github,
        assets: vec![],
        expires: None,
    };
    tx.send((Ok(release), vec![Error::new(4, "镜像超时")], false, None))
        .unwrap();
    latest.poll(Duration::ZERO, &mut Session::default());
    let status = latest.status("v1").unwrap();
    assert!(status.contains("镜像超时") && status.contains("GitHub"));
    let Latest::Ready { release, .. } = &latest else {
        panic!("更新检查应已完成")
    };
    let package = release_package_status(release);
    assert!(package.contains("v2") && package.contains("GitHub"));
    assert!(package.contains("没有可自动匹配的包体，按 [9] 查看原因"));
}

/// 匿名镜像查版只报告版本，不得伪装成已经匹配下载包。
#[test]
fn anonymous_mirror_has_no_matched_package() {
    let release = Release {
        tag: "v2".into(),
        prerelease: false,
        notes: String::new(),
        source: Source::Mirrorchyan,
        assets: vec![],
        expires: None,
    };
    let status = release_package_status(&release);
    assert!(status.contains("v2"));
    assert!(status.contains("MirrorChyan 匿名查版"));
    assert!(status.contains("尚未取得下载包"));
    assert!(!status.contains("全量"));
}

/// CDK 失效后的手选状态必须提示明确重选，不允许静默回退。
#[test]
fn stale_selection_status_requires_reselection() {
    let session = Session {
        selection_stale: true,
        ..Session::default()
    };
    let release = Release {
        tag: "v2".into(),
        prerelease: false,
        notes: String::new(),
        source: Source::Github,
        assets: vec![],
        expires: None,
    };
    let status = selection_status(&session, &release);
    assert!(status.contains("选包状态失效"));
    assert!(status.contains("重新选择"));
}

/// 手选包体状态明确显示全量或增量基线。
#[test]
fn package_type_status() {
    assert_eq!(update_type(None), "全量");
    assert_eq!(update_type(Some("v1.2")), "增量自 v1.2");
}

/// 失效的手选包不能继续执行更新。
#[test]
fn stale_selection_blocks_update() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("interface.json"),
        r#"{"interface_version":2,"name":"demo","version":"v1"}"#,
    )
    .unwrap();
    let project = Project::load(dir.path()).unwrap();
    let mut session = Session {
        selection_stale: true,
        ..Session::default()
    };
    let error = update(&project, &mut session, None, None).unwrap_err();
    assert!(error.message.contains("已失效"));
}

/// 启动查询晚于手动 C 查询完成时，不能覆盖用户刚确认的 CDK 状态。
#[test]
fn late_startup_cdk_status_preserves_manual_result() {
    let release = Release {
        tag: "v2".into(),
        prerelease: false,
        notes: String::new(),
        source: Source::Github,
        assets: vec![],
        expires: Some(2_000_000_000),
    };
    let (tx, rx) = mpsc::channel();
    let mut latest = Latest::Pending(rx);
    tx.send((Ok(release), vec![], true, None)).unwrap();
    drop(tx);
    latest.poll(Duration::ZERO, &mut Session::default());

    let mut session = Session {
        key: "test-key".to_owned().into(),
        cdk: CdkStatus::Failed("手动查询失败".into()),
        authorization_failed: true,
        ..Default::default()
    };
    apply_startup_cdk_status(&mut latest, &mut session);
    assert!(matches!(session.cdk, CdkStatus::Failed(_)));
    assert!(session.authorization_failed);

    let (tx, rx) = mpsc::channel();
    let mut latest = Latest::Pending(rx);
    tx.send((Err(Error::new(11, "CDK 无效")), vec![], true, None))
        .unwrap();
    drop(tx);
    latest.poll(Duration::ZERO, &mut Session::default());
    let mut session = Session {
        key: "test-key".to_owned().into(),
        cdk: CdkStatus::Checked(Some(2_000_000_000)),
        ..Default::default()
    };
    apply_startup_cdk_status(&mut latest, &mut session);
    assert!(matches!(
        session.cdk,
        CdkStatus::Checked(Some(2_000_000_000))
    ));
    assert!(!session.authorization_failed);
}

/// 完整日志只接受返回操作，退出后清屏，交由来源页重新渲染。
fn full_notes(r: &Release) -> Result<()> {
    page("完整更新日志");
    println!("  版本    {}\n", r.tag);
    if r.notes.is_empty() {
        println!("此版本没有更新日志");
    } else {
        println!("{}", r.notes);
    }
    return_from_view()?;
    clear_screen();
    Ok(())
}

/// 摘要只提供日志和返回，不触发选包或安装。
fn update_summary(p: &Project, settings: &Settings, r: &Release) -> Result<()> {
    page("更新摘要");
    actions::checked(p, settings, r, &[], false)?;
    if submenu("  [2] 查看完整更新日志    [0] 返回")? == "2" {
        full_notes(r)?;
    }
    Ok(())
}

/// 把一次性包体选择绑定到标签、仓库和附件。
fn choose_package(
    p: &Project,
    session: &mut Session,
    release: &Release,
    mirror_release: Option<&Release>,
) -> Result<()> {
    let tag = release.tag.as_str();
    let provider = session.provider()?;
    provider.ensure_current(p)?;
    let mirror = mirror_release
        .filter(|mirror| {
            !session.authorization_failed && !session.key.is_empty() && mirror.tag == release.tag
        })
        .and_then(|mirror| provider.confirmed_mirror(p, mirror).ok().flatten())
        .filter(|asset| asset.repo == "MirrorChyan" && asset.checked_hash().is_ok());
    let mut assets = match provider.manual_assets(p, tag) {
        Ok(assets) => assets,
        Err(_) if mirror.is_some() => Vec::new(),
        Err(error) => return Err(error),
    };
    if let Some(mirror) = mirror {
        assets.push(mirror);
    }
    assets.sort_by_key(|asset| {
        let supported = asset.reason.is_none()
            && asset.checked_hash().is_ok()
            && asset.architecture.as_ref().is_none_or(|architecture| {
                Some(architecture.as_str()) == p.architecture.as_deref()
            });
        let matches_client = p.client.is_some() && asset.client == p.client;
        let matches_architecture = p.architecture.is_some() && asset.architecture == p.architecture;
        (
            !supported,
            !matches_client,
            !matches_architecture,
            asset.repo.clone(),
            asset.name.clone(),
        )
    });
    let unique = assets
        .iter()
        .filter(|a| {
            a.client == p.client && a.architecture == p.architecture && a.checked_hash().is_ok()
        })
        .count()
        == 1;
    let page_size = terminal_rows().map_or(assets.len().max(1), |rows| {
        usize::from((rows.saturating_sub(10) / 2).max(1))
    });
    let mut page_number = 0;
    loop {
        let start = page_number * page_size;
        let end = (start + page_size).min(assets.len());
        clear_screen();
        page("选择包体");
        println!(
            "  项目名称    {}\n  目标版本    {}\n  当前客户端  {}\n  运行平台    Windows {}",
            p.label,
            tag,
            p.client.as_deref().unwrap_or("未知"),
            p.architecture.as_deref().unwrap_or("未知")
        );
        if assets.len() > page_size {
            println!("  当前范围    {}–{} / {}", start + 1, end, assets.len());
        }
        if assets.is_empty() {
            println!("\n  此标签没有可展示的 GitHub 或 MirrorChyan 包体。");
        }
        for (i, asset) in assets.iter().enumerate().skip(start).take(page_size) {
            let reason = asset.reason.as_deref();
            let architecture_matches = asset.architecture.as_ref().is_none_or(|architecture| {
                Some(architecture.as_str()) == p.architecture.as_deref()
            });
            let available =
                reason.is_none() && architecture_matches && asset.checked_hash().is_ok();

            let marker = session.selection.as_ref().is_some_and(|selected| {
                !session.selection_stale && selected.tag == tag && &selected.asset == asset
            });
            let client = asset.client.as_deref().unwrap_or("未标记");
            println!(
                "  [{}] {}  ·  {}  ·  {}  ·  {}  ·  {}{}",
                i + 1,
                asset.name,
                asset.repo,
                client,
                update_type(asset.incremental_from.as_deref()),
                download_size(asset.size),
                if marker {
                    "  已选"
                } else if !available {
                    "  不可选"
                } else if asset.client == p.client {
                    if unique { "  推荐" } else { "  可选" }
                } else {
                    "  切换客户端，须确认"
                }
            );
            if let Some(reason) = reason {
                println!("      {reason}");
            }
        }
        let mut prompt = String::from("  [A] 自动匹配");
        if page_number > 0 {
            prompt.push_str("    [P] 上页");
        }
        if end < assets.len() {
            prompt.push_str("    [N] 下页");
        }
        prompt.push_str("    [0] 返回    请选择包体编号");
        match submenu(&prompt)?.to_ascii_lowercase().as_str() {
            "0" | "" => return Ok(()),
            "a" => {
                session.selection = None;
                session.selection_stale = false;
                return Ok(());
            }
            "p" if page_number > 0 => page_number -= 1,
            "n" if end < assets.len() => page_number += 1,
            choice => {
                let selected = choice
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| i.checked_sub(1))
                    .filter(|i| *i >= start && *i < end)
                    .and_then(|i| assets.get(i))
                    .ok_or_else(|| Error::new(5, "请输入当前页显示的包体编号"))?;
                if selected.architecture.as_ref().is_some_and(|architecture| {
                    Some(architecture.as_str()) != p.architecture.as_deref()
                }) {
                    return Err(Error::new(7, "所选包体架构与当前项目不匹配"));
                }
                if let Some(reason) = &selected.reason {
                    return Err(Error::new(5, reason.clone()));
                }
                selected.checked_hash()?;
                session.selection = Some(ManualSelection {
                    tag: tag.to_owned(),
                    asset: selected.clone(),
                    catalog_digest: provider.catalog().digest.clone(),
                });
                session.selection_stale = false;
                return Ok(());
            }
        }
    }
}

/// 按附件信息展示实际来源与更新类型。
fn asset_status(asset: &updater_core::provider::Asset, fallback: Source) -> String {
    let source_name = if asset.repo == "MirrorChyan" {
        "MirrorChyan"
    } else {
        source(fallback)
    };
    let update_type = update_type(asset.incremental_from.as_deref());
    format!("{source_name} · {update_type} · {}", asset.name)
}

/// 根据包体基线明确区分全量和增量更新。
fn update_type(incremental_from: Option<&str>) -> String {
    incremental_from.map_or_else(|| "全量".into(), |base| format!("增量自 {base}"))
}

/// 汇总指定版本实际能自动选择的来源和发行包。
fn release_package_status(release: &Release) -> String {
    let source_name = source(release.source);
    match release.select(None) {
        Ok(asset) => format!("{} · {}", release.tag, asset_status(asset, release.source)),
        Err(_) if release.assets.is_empty() && release.source == Source::Mirrorchyan => {
            format!("{} · MirrorChyan 匿名查版 · 尚未取得下载包", release.tag)
        }
        Err(_) if release.assets.is_empty() => {
            format!(
                "{} · {} · 没有可自动匹配的包体，按 [9] 查看原因",
                release.tag, source_name
            )
        }
        Err(_) if release.assets.len() > 1 => format!(
            "{} · {} · 候选包冲突，请按 [9] 选择",
            release.tag, source_name
        ),
        Err(_) => format!("{} · {} · 包体核验未通过", release.tag, source_name),
    }
}

/// 显示主菜单当前包体结果，并保留 CDK 刷新前明确选择的内容。
fn package_status(session: &Session, latest: &Latest) -> String {
    let selected = session.selection.as_ref();
    if session.selection_stale {
        return selected.map_or_else(
            || "选包状态失效，请按 [9] 重新选择包体".into(),
            |selection| {
                format!(
                    "手选包体失效 · {} · {} · 按 [9] 重选或 [A] 自动匹配",
                    selection.tag,
                    asset_status(&selection.asset, Source::Github)
                )
            },
        );
    }
    match latest {
        Latest::Ready { release, .. } => {
            if let Some(selected) = selected {
                if selected.tag == release.tag {
                    format!(
                        "手选 {} · {}",
                        selected.tag,
                        asset_status(&selected.asset, Source::Github)
                    )
                } else {
                    format!(
                        "手选 {} · {}（最新版本 {}）",
                        selected.tag,
                        asset_status(&selected.asset, Source::Github),
                        release.tag
                    )
                }
            } else {
                release_package_status(release)
            }
        }
        Latest::Failed { error, .. } => selected.map_or_else(
            || format!("无匹配包 · 检查失败：{error}"),
            |selection| {
                format!(
                    "手选 {} · {}（最新版本查询失败）",
                    selection.tag,
                    asset_status(&selection.asset, Source::Github)
                )
            },
        ),
        Latest::Pending(_) => selected.map_or_else(
            || "自动匹配检查中，尚无包体结果".into(),
            |selection| {
                format!(
                    "手选 {} · {}（自动匹配检查中）",
                    selection.tag,
                    asset_status(&selection.asset, Source::Github)
                )
            },
        ),
    }
}

/// 指定版本页清楚显示自动匹配结果或保留的手选内容。
fn selection_status(session: &Session, release: &Release) -> String {
    if session.selection_stale {
        return session.selection.as_ref().map_or_else(
            || "选包状态失效，请按 [9] 重新选择包体".into(),
            |selected| {
                format!(
                    "手选包体失效 · {} · {} · 请按 [9] 重选或恢复自动匹配",
                    selected.tag,
                    asset_status(&selected.asset, Source::Github)
                )
            },
        );
    }
    session.selection.as_ref().map_or_else(
        || release_package_status(release),
        |selected| {
            if selected.tag == release.tag {
                format!(
                    "手选 {} · {}",
                    selected.tag,
                    asset_status(&selected.asset, Source::Github)
                )
            } else {
                format!(
                    "手选目标 {}，当前目标 {}，请重新选择或按 [A] 恢复自动匹配",
                    selected.tag, release.tag
                )
            }
        },
    )
}

/// 执行更新复用启动检查结果，只有指定版本允许降级。
fn update(
    p: &Project,
    session: &mut Session,
    latest: Option<&Release>,
    mirror_release: Option<&Release>,
) -> Result<()> {
    if session.selection_stale {
        return Err(Error::new(
            5,
            "手选包体已失效，请按 [9] 重新选择或恢复自动匹配",
        ));
    }
    let provider = session.provider()?;
    provider.ensure_current(p)?;
    let r = if let Some(r) = latest {
        let manually_selected = session
            .selection
            .as_ref()
            .is_some_and(|selected| selected.tag == r.tag);
        if !version::newer(&r.tag, &p.current_version)? && !manually_selected {
            result_page("无需更新", || {
                println!(
                    "  当前版本    {}\n  最新版本    {}",
                    p.current_version, r.tag
                );
            });
            return Ok(());
        }
        let mut r = r.clone();
        if session.authorization_failed && r.source == Source::Mirrorchyan {
            r.assets.clear();
        }
        r
    } else {
        let Some(r) = choose_version(&provider, p)? else {
            return Ok(());
        };
        loop {
            page("指定版本详情");
            preview(p, &r);
            println!("  目标包体    {}", selection_status(session, &r));
            match submenu("  [1] 下载并安装    [2] 查看完整更新日志    [9] 选择包体    [0] 返回")?
                .as_str()
            {
                "1" => break,
                "2" => full_notes(&r)?,
                "9" => {
                    choose_package(p, session, &r, mirror_release)?;
                }
                "0" => return Ok(()),
                _ => result_page("指定版本", || println!("请输入菜单编号。")),
            }
        }
        r
    };
    if session
        .selection
        .as_ref()
        .is_some_and(|selection| selection.tag != r.tag)
    {
        return Err(Error::new(
            5,
            "目标版本已变化，请按 [9] 重新选择包体或恢复自动匹配",
        ));
    }
    if let Some(selection) = session
        .selection
        .as_ref()
        .filter(|selected| selected.tag == r.tag)
        .cloned()
    {
        session.install_manual(p, selection, Mode::default())
    } else {
        session.install(p, &provider, r, Mode::default(), None, vec![])
    }
}

/// 菜单修复始终请求当前已核实版本的 GitHub 整包。
fn repair(p: &Project, session: &mut Session) -> Result<()> {
    let target = install::repair_project(p)?;
    let provider = session.provider()?;
    provider.ensure_current(&target)?;
    let release = provider.by_tag(&target, &target.current_version)?;
    session.repair(&target, &provider, release, Mode::default())
}

/// 菜单启动时检查一次，项目或查询条件改变后重新检查。
pub fn run(mut p: Project, key: Zeroizing<String>) -> Result<()> {
    let mut settings = install::load_settings(&p.root).unwrap_or_else(|e| {
        result_page("读取设置失败", || eprintln!("{e}，使用默认设置。"));
        Settings::default()
    });
    let source_changed = settings.source != Source::Auto;
    settings.source = Source::Auto;
    if source_changed && let Err(e) = install::save_settings(&p, &settings) {
        result_page("设置未保存", || eprintln!("设置仅本次运行有效。{e}"));
    }
    let use_credentials = p.mirror_enabled && !install::pending(&p.root)?;
    let mut session = Session {
        key: if use_credentials {
            key
        } else {
            Default::default()
        },
        settings,
        ..Default::default()
    };
    #[cfg(windows)]
    if session.key.is_empty() && use_credentials {
        match install::credentials::load(&p) {
            Ok(Some(key)) => {
                session.key = key;
                session.storage = CdkStorage::Saved;
            }
            Ok(None) => (),
            Err(e) => result_page("读取 CDK 失败", || {
                eprintln!("{e}\n  本次未加载 CDK。按 5 重新配置，按 X 清除，或继续匿名检查。")
            }),
        }
    }
    let mut latest = Latest::check(&p, &mut session, true);
    loop {
        latest.poll(Duration::ZERO, &mut session);
        apply_startup_cdk_status(&mut latest, &mut session);
        let s = &session.settings;
        let previous = (s.source, s.channel);
        let backup = match rollback::info(&p.root) {
            Ok(Some(b)) => b.client.map_or_else(
                || b.version.clone(),
                |client| format!("{client} {}", b.version),
            ),
            Ok(None) => "无".into(),
            Err(e) => e.message,
        };
        let pending = install::pending(&p.root)?;
        let repair_available = !pending && install::repair_project(&p).is_ok();
        let repair_action = if repair_available {
            "[F] 同版本全量修复"
        } else {
            ""
        };
        let proxy = proxy_mode(s);
        let (cdk_action, cdk_commands) = if mirror_status(&p, &session).1 {
            (cdk_action(&session), "    [C] 查询 CDK    [X] 清除 CDK")
        } else if p.mirror_enabled {
            ("CDK 暂不可用", "    [X] 清除 CDK")
        } else {
            ("CDK 不可用", "")
        };
        let mut package_line = package_status(&session, &latest);
        if !p.cli_paths.is_empty()
            && install::protected_paths(&p).is_ok_and(|paths| !paths.is_empty())
        {
            package_line.push_str("\n  外加 CLI    已识别，将原地保留");
        }
        // 小窗口里合并短行，给回车留一行，避免旧版控制台把菜单顶部推入历史。
        let compact = terminal_rows().is_some_and(|rows| rows < 30);
        let (gap, next) = if compact { ("", "  ") } else { ("\n", "\n") };
        clear_screen();
        println!(
            "{gap}{}{gap}\n  项目名称    {}{next}  当前客户端  {}\n  运行平台    Windows {}\n  当前版本    {}\n  最新版本    {}\n  项目目录    {}\n  本地备份    {backup}\n  未完成事务  {}\n  目标包体    {package_line}\n\
             {gap}{}\n\
             {gap}  [U] 执行更新    [1] 更新摘要    [2] 指定版本    [3] 回滚版本\n  [9] 选择包体\n\
             {gap}  常用设置（自动保存）\n  [4] GitHub 代理   {proxy}{next}  [5] {cdk_action}\n  [6] 更新频道      {}{next}  [7] 下载线程      {}（仅 GitHub）\n\
             {gap}  [8] 项目信息{cdk_commands}\n  {repair_action}    [R] 重置设置    [0] 退出\n\
             {gap}  更新前请退出项目客户端。{gap}",
            heading("MaaPiCli 项目更新器"),
            p.label,
            p.client
                .as_deref()
                .unwrap_or_else(|| p.reason.as_deref().unwrap_or("未知或冲突")),
            p.architecture.as_deref().unwrap_or("未知"),
            p.current_version,
            latest.status(&p.current_version)?,
            directory(&p),
            if pending {
                "待恢复，执行更新或回滚时处理"
            } else {
                "无"
            },
            cdk_details(&p, &session, next),
            channel(s.channel),
            s.threads,
        );
        let choice = ask("请选择操作")?.to_ascii_lowercase();
        if choice.is_empty() {
            continue;
        }
        if choice == "0" {
            return Ok(());
        }
        if matches!(choice.as_str(), "u" | "2" | "3" | "f") && install::recover(&p.root)? {
            result_page("中断恢复完成", || {
                println!("已恢复安装状态，请核对客户端和版本后重新选择操作。")
            });
            return run(Project::load(&p.root)?, Default::default());
        }
        clear_screen();
        if matches!(choice.as_str(), "u" | "2" | "5" | "c" | "9" | "f")
            && let Some(rules) = &session.catalog
            && session.provider()?.ensure_current(&p).is_err()
        {
            let expired = rules.expires <= chrono::Utc::now();
            session.selection_stale = session.selection.is_some();
            latest = Latest::check(&p, &mut session, false);
            result_page(
                if expired {
                    "兼容规则已过期或损坏"
                } else {
                    "兼容规则已更新"
                },
                || println!("  已重新查版，请核对规则状态后重新选择包体。"),
            );
            continue;
        }
        let mut cdk_changed = false;
        let result = match choice.as_str() {
            "1" | "u" => {
                if latest.failed() {
                    // 重试只取版本信息，待执行更新时再申请缺失的链接。
                    latest = Latest::check(&p, &mut session, false);
                    clear_screen();
                } else {
                    latest.poll(Duration::from_secs(3), &mut session);
                }
                apply_startup_cdk_status(&mut latest, &mut session);
                match &latest {
                    Latest::Ready { release, .. } if choice == "1" => {
                        update_summary(&p, &session.settings, release)
                    }
                    Latest::Ready { release, .. } => update(
                        &p,
                        &mut session,
                        Some(release),
                        (release.source == Source::Mirrorchyan).then_some(release),
                    ),
                    Latest::Failed { error, .. } => {
                        result_page("检查更新失败", || println!("错误：{error}"));
                        Ok(())
                    }
                    Latest::Pending(_) => {
                        result_page("检查更新", || {
                            println!("正在检查更新，请稍后按 1 查看结果。")
                        });
                        Ok(())
                    }
                }
            }
            "2" => {
                let mirror_release = match &latest {
                    Latest::Ready { release, .. } if release.source == Source::Mirrorchyan => {
                        Some(release)
                    }
                    _ => None,
                };
                // 指定版本页面有独立的临时选择，退出后恢复主菜单的原选择。
                let home = session.selection.take();
                let stale = std::mem::take(&mut session.selection_stale);
                let result = update(&p, &mut session, None, mirror_release);
                session.selection = home;
                session.selection_stale = stale;
                result
            }
            "f" => repair(&p, &mut session),
            "9" => {
                if latest.failed() {
                    latest = Latest::check(&p, &mut session, false);
                }
                latest.poll(Duration::from_secs(3), &mut session);
                match &latest {
                    Latest::Ready { release, .. } => choose_package(
                        &p,
                        &mut session,
                        release,
                        (release.source == Source::Mirrorchyan).then_some(release),
                    ),
                    Latest::Failed { error, .. } => {
                        Err(Error::new(error.code, error.message.clone()))
                    }
                    Latest::Pending(_) => Err(Error::new(4, "版本查询仍在进行，请稍后重试")),
                }
            }
            "3" => rollback_menu(&p),
            "5" | "c" => cdk(&p, &mut session, choice == "5").map(|changed| cdk_changed = changed),
            "x" if p.mirror_enabled => clear_cdk(&p, &mut session),
            "8" => {
                page("项目信息");
                info(&p)?;
                return_from_view()
            }
            choice => setting(&p, choice, &mut session.settings),
        };
        if let Err(e) = result {
            if e.code == 130 {
                result_page("操作取消", || eprintln!("{e}"));
            } else {
                result_page("操作失败", || eprintln!("错误：{e}"));
            }
        }
        let next = Project::load(&p.root)?;
        let identity_changed = next.project != p.project
            || next.rid != p.rid
            || next.client != p.client
            || next.architecture != p.architecture
            || next.mirror_enabled != p.mirror_enabled;
        if identity_changed {
            let mut updated = Session {
                settings: session.settings.clone(),
                ..Default::default()
            };
            #[cfg(windows)]
            if next.mirror_enabled {
                match install::credentials::load(&next) {
                    Ok(Some(key)) => {
                        updated.key = key;
                        updated.storage = CdkStorage::Saved;
                    }
                    Ok(None) => (),
                    Err(e) => result_page("读取 CDK 失败", || {
                        eprintln!("{e}\n  当前会话不加载原客户端的 CDK。")
                    }),
                }
            }
            session = updated;
        }
        if next.current_version != p.current_version {
            session.selection = None;
            session.selection_stale = false;
        }
        let s = &session.settings;
        if (cdk_changed
            || choice == "x"
            || session.startup_link_failed
            || previous != (s.source, s.channel))
            && session
                .selection
                .as_ref()
                .is_some_and(|selection| selection.asset.repo == "MirrorChyan")
        {
            session.selection_stale = true;
        }
        if session.startup_link_failed
            || cdk_changed
            || choice == "x"
            || next != p
            || previous != (s.source, s.channel)
        {
            session.startup_link_failed = false;
            latest = Latest::check(&next, &mut session, false);
        }
        p = next;
    }
}
