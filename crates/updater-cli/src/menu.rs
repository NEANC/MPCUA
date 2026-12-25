use crate::{
    actions::{self, CdkStatus, Mode, Session},
    output::*,
};
use std::io::{self, Write};
use updater_core::{
    Error, Project, Result, install,
    provider::{Channel, Provider, Release, Settings, Source, validate_proxy},
    rollback,
};

/// 只有明确同意才继续。
pub fn confirm(question: &str) -> Result<()> {
    if matches!(
        ask(&format!("{question}？[y/N]"))?
            .to_ascii_lowercase()
            .as_str(),
        "y" | "yes"
    ) {
        Ok(())
    } else {
        Err(Error::new(130, "操作已取消"))
    }
}

/// 用星号反馈输入进度，确认时只显示去除首尾空白后的字符数。
pub fn read_key() -> Result<String> {
    Mode::default()
        .authorize()
        .map_err(|_| Error::new(11, "请在交互终端输入 CDK"))?;
    let config = rpassword::ConfigBuilder::new()
        .password_feedback_mask('*')
        .build();
    let key = rpassword::prompt_password_with_config("请输入 CDK（回车确认，留空取消） > ", config)
        .map_err(|_| Error::new(11, "无法隐藏输入"))?;
    let key = key.trim();
    if key.is_empty() {
        return Err(Error::new(130, "已取消输入"));
    }
    println!(
        "已接收 CDK（{} 个字符，仅本次会话有效）",
        key.chars().count()
    );
    Ok(key.to_owned())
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

/// 展示本地项目识别依据。
pub fn info(p: &Project) {
    println!(
        "  项目 ID      {}\n  PI 协议版本  {}\n  项目版本     {}\n  客户端入口   {}\n  项目目录     {}\n  声明仓库     {}\n  更新仓库     {}\n  识别方式     {}\n  镜像 RID     {}\n  镜像状态     {}",
        p.project,
        p.interface_version,
        p.current_version,
        p.entry.unwrap_or("未知或冲突"),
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
}

/// 频道的显示名称与请求值分开。
fn channel(c: Channel) -> &'static str {
    match c {
        Channel::Stable => "正式版",
        Channel::Beta => "Beta",
        Channel::Alpha => "Alpha",
    }
}

/// 显示会话设置，手动代理只展示是否已设置。
fn settings(s: &mut Settings) -> Result<()> {
    loop {
        let proxy = match s.proxy.as_deref() {
            None => "跟随系统环境",
            Some("") => "直连",
            Some(_) => "手动指定",
        };
        println!(
            "\n  [1] 更新频道      {}\n  [2] 更新来源      {}\n  [3] 下载线程      {}\n  [4] 代理设置      {}\n  [5] 重置本次设置\n  [0] 返回\n\n  设置仅在本次运行期间有效。MirrorChyan 固定使用单连接。",
            channel(s.channel),
            source(s.source),
            s.threads,
            proxy
        );
        match ask("请选择操作")?.as_str() {
            "1" => {
                s.channel = match ask("[1] 正式版  [2] Beta  [3] Alpha  [0] 返回")?.as_str() {
                    "1" => Channel::Stable,
                    "2" => Channel::Beta,
                    "3" => Channel::Alpha,
                    _ => continue,
                }
            }
            "2" => {
                s.source = match ask("[1] 自动  [2] GitHub  [3] MirrorChyan  [0] 返回")?.as_str()
                {
                    "1" => Source::Auto,
                    "2" => Source::Github,
                    "3" => Source::Mirrorchyan,
                    _ => continue,
                }
            }
            "3" => match ask("GitHub 下载线程 1～32，0 返回")?.parse::<u8>() {
                Ok(n @ 1..=32) => s.threads = n,
                Ok(0) => (),
                _ => println!("请填写 1～32 之间的整数"),
            },
            "4" => {
                s.proxy = match ask("[1] 跟随环境  [2] 手动指定  [3] 直连  [0] 返回")?.as_str()
                {
                    "1" => None,
                    "2" => {
                        let url = ask("请输入不含凭据的代理地址，0 返回")?;
                        if url == "0" {
                            continue;
                        }
                        if let Err(e) = validate_proxy(&url) {
                            eprintln!("{e}");
                            continue;
                        }
                        Some(url)
                    }
                    "3" => Some(String::new()),
                    _ => continue,
                }
            }
            "5" => *s = Settings::default(),
            "0" => return Ok(()),
            _ => println!("请输入菜单编号"),
        }
    }
}

/// 输入前说明额度影响，回车后查询一次。重新显示菜单时复用本次结果。
fn mirror(p: &Project, session: &mut Session) -> Result<()> {
    loop {
        let (multi, platform) = match p.multiplatform {
            Some(true) => ("是", "windows / amd64"),
            Some(false) => ("否", "省略"),
            None => ("未知", "未知"),
        };
        let (status, until) = session.cdk_info();
        println!(
            "\n  资源标识    {}\n  多平台      {multi}\n  平台参数    {platform}\n  镜像状态    {}\n  CDK 状态    {status}\n  有效期      {until}\n\n  [1] 输入或更换 CDK\n  [2] 查询 CDK 状态和有效期\n  [3] 清除当前 CDK\n  [0] 返回",
            p.rid.as_deref().unwrap_or("未声明"),
            p.mirror_status(),
        );
        match ask("请选择操作")?.as_str() {
            "1" | "2" if !p.mirror_enabled => println!("{}", p.mirror_status()),
            "2" if session.key.is_empty() => println!("请先提供本次使用的 CDK"),
            choice @ ("1" | "2") => {
                if choice == "1" {
                    println!("回车后自动查询 CDK 状态，可能消耗一次当日下载额度。");
                    match read_key() {
                        Ok(key) => session.key = key,
                        Err(e) => {
                            eprintln!("提示 · {e}，CDK 保持不变");
                            continue;
                        }
                    }
                } else {
                    Mode::default().confirm("查询可能消耗一次当日下载额度，继续吗")?;
                }
                println!("正在查询 CDK 状态...");
                let settings = &session.settings;
                session.cdk = match Provider::new(settings)
                    .and_then(|api| api.check_cdk(p, settings.channel, &session.key))
                {
                    Ok(until) => CdkStatus::Checked(until),
                    Err(e) => CdkStatus::Failed(e.message),
                };
            }
            "3" => {
                session.key.clear();
                session.cdk = CdkStatus::Unchecked
            }
            "0" => return Ok(()),
            _ => println!("请输入菜单编号"),
        }
    }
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
    println!(
        "\n  当前版本    {}\n  备份版本    {}\n  备份时间    {time}\n\n  [1] 回滚程序，保留当前配置\n  [2] 回滚程序及备份时的配置\n  [0] 返回",
        p.current_version, backup.version
    );
    match ask("请选择操作")?.as_str() {
        "1" => actions::restore(p, false, Mode::default()),
        "2" => actions::restore(p, true, Mode::default()),
        _ => Ok(()),
    }
}

/// 浏览 GitHub 的整页发行记录，允许直接输入标签。
fn choose_version(provider: &Provider, p: &Project) -> Result<Option<Release>> {
    let mut page = 1;
    loop {
        let rows = provider.versions(p, page)?;
        println!("\n  第 {page} 页    版本                      类型    状态");
        versions(p, &rows, page);
        loop {
            let input = ask("[N] 下一页  [P] 上一页  [T] 手动输入版本号  [0] 返回")?;
            match input.to_ascii_lowercase().as_str() {
                "n" if !rows.is_empty() => {
                    page += 1;
                    break;
                }
                "p" if page > 1 => {
                    page -= 1;
                    break;
                }
                "t" => {
                    let tag = ask("请输入版本号，0 返回")?;
                    if tag != "0" {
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
                        println!("没有对应的记录或页码")
                    }
                }
            }
        }
    }
}

/// 普通检查禁止自动降级，指定版本总是使用已选的 GitHub 记录。
fn update(p: &Project, session: &mut Session, specific: bool) -> Result<()> {
    let s = &session.settings;
    let provider = Provider::new(s)?;
    let r = if specific {
        let Some(r) = choose_version(&provider, p)? else {
            return Ok(());
        };
        preview(p, &r);
        r
    } else {
        println!("正在检查更新...");
        let mut warnings = vec![];
        let r = provider.check(p, s.source, s.channel, &mut warnings)?;
        if !actions::checked(p, s, &r, &warnings, false)? {
            return Ok(());
        }
        r
    };
    loop {
        match ask("[1] 下载并安装  [2] 查看完整更新日志  [0] 返回")?.as_str() {
            "1" => return session.install(p, &provider, r, Mode::default(), None, vec![]),
            "2" => println!(
                "{}",
                if r.notes.is_empty() {
                    "此版本没有更新日志"
                } else {
                    &r.notes
                }
            ),
            "0" => return Ok(()),
            _ => println!("请输入菜单编号"),
        }
    }
}

/// 保留滚动记录。返回主菜单时先检查上次事务并重新读取本地 PI。
pub fn run(mut p: Project, key: String) -> Result<()> {
    let mut session = Session {
        key,
        ..Default::default()
    };
    loop {
        let s = &session.settings;
        let backup = match rollback::info(&p.root) {
            Ok(Some(b)) => b.version,
            Ok(None) => "无".into(),
            Err(e) => e.message,
        };
        let provider = if s.source == Source::Auto {
            if p.mirror_enabled {
                "自动（MirrorChyan 优先）"
            } else {
                "自动（GitHub）"
            }
        } else {
            source(s.source)
        };
        println!(
            "\n  MaaAshArmsUpdater v{}  ·  灰烬战线小助手整包更新\n\
             \n  项目名称    {}\n  当前版本    {}\n  客户端      MXU · Windows x64\n  项目目录    {}\n\
             \n  更新频道    {}\n  更新来源    {provider}\n  MirrorChyan {}\n  CDK 状态    {}\n  本地备份    {backup}\n\
             \n  [1] 检查更新\n  [2] 指定版本\n  [3] 回滚版本\n  [4] 更新设置\n  [5] MirrorChyan 管理\n  [6] 项目信息\n\n  [0] 退出\n\
             \n  更新前请退出 MaaAshArms。可在 [5] 输入本次使用的 CDK。\n",
            env!("CARGO_PKG_VERSION"),
            p.label,
            p.current_version,
            directory(&p),
            channel(s.channel),
            p.mirror_status(),
            session.cdk_info().0
        );
        let result = match ask("请选择操作")?.as_str() {
            "1" => update(&p, &mut session, false),
            "2" => update(&p, &mut session, true),
            "3" => rollback_menu(&p),
            "4" => settings(&mut session.settings),
            "5" => mirror(&p, &mut session),
            "6" => {
                info(&p);
                Ok(())
            }
            "0" => return Ok(()),
            _ => {
                println!("请输入菜单编号");
                continue;
            }
        };
        if let Err(e) = result {
            eprintln!("提示 · {e}")
        }
        install::recover(&p.root, &p.project)?;
        p = crate::load_project(&p.root)?;
    }
}
