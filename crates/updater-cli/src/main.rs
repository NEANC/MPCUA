mod actions;
mod args;
use actions::{Mode, Session, checked};
mod menu;
mod output;
#[cfg(windows)]
mod startup_key;
use args::{Args, Cdk, Command};
use clap::Parser;
use output::*;
use serde_json::json;
use std::{
    env,
    io::{self, IsTerminal},
    process::ExitCode,
};
use updater_core::{
    Error, Project, Result, install,
    provider::{Channel, Provider, Source},
    rollback, version,
};
use zeroize::Zeroizing;

const VERSION: &str = env!("UPDATER_VERSION");

/// 提取一次环境凭据。只在 main 起始处、创建线程和子进程之前调用。
fn take_key() -> Zeroizing<String> {
    const NAME: &str = "MAAASHARMS_MIRRORCHYAN_CDK";
    let key = Zeroizing::new(env::var(NAME).unwrap_or_default());
    // SAFETY: Windows 允许修改进程环境，此处尚未启动工作线程。
    unsafe { env::remove_var(NAME) }
    key.trim().to_owned().into()
}

/// 仅允许定制版操作目标客户端，避免误用其他项目声明的镜像。
fn load_project(root: &std::path::Path) -> Result<Project> {
    let p = Project::load(root)?;
    if p.entry != Some(updater_core::project::ASH_ARMS_ENTRY) {
        return Err(Error::new(
            3,
            "请将更新器放在 Windows x64 版 MaaAshArms.exe 旁",
        ));
    }
    Ok(p)
}

/// 依据程序位置解析项目，路径参数优先。
fn run(args: Args, mut key: Zeroizing<String>) -> Result<u8> {
    let root = match args.project {
        Some(path) => path,
        None => env::current_exe()
            .map_err(|_| Error::new(3, "无法确定程序位置"))?
            .parent()
            .unwrap()
            .to_owned(),
    };
    let machine = args.json;
    if args.command.is_none() && machine {
        return Err(Error::new(2, "--json 需要配合子命令"));
    }
    if install::recover(&root, "MaaAshArms")? && !machine {
        eprintln!("已处理上次中断的安装事务");
    }
    let p = load_project(&root)?;
    match args.command {
        None => menu::run(p, key)?,
        Some(Command::Info) => {
            if machine {
                let mut value = json!(p);
                value["client_ui"] = json!(p.client_ui());
                value["backup"] = json!(rollback::info(&p.root)?);
                value["root"] = json!(directory(&p));
                value["status"] = json!("ok");
                value["error"] = json!(null);
                value["mirror_status"] = json!(p.mirror_status());
                println!("{value}");
            } else {
                menu::info(&p)
            }
        }
        Some(Command::Check(query)) => {
            let s = query.settings()?;
            let mut warnings = vec![];
            let r = Provider::new(&s)?.check(&p, s.source, s.channel, &mut warnings)?;
            return Ok(if checked(&p, &s, &r, &warnings, machine)? {
                10
            } else {
                0
            });
        }
        Some(Command::Rollback {
            restore_config,
            yes,
        }) => actions::restore(&p, restore_config, Mode::command(machine, yes))?,
        Some(Command::Update {
            query,
            tag,
            asset,
            threads,
            yes,
        }) => {
            let mode = Mode::command(machine, yes);
            let mut s = query.settings()?;
            if tag.is_some() || asset.is_some() {
                if s.source == Source::Mirrorchyan {
                    return Err(Error::new(
                        2,
                        "--tag 和 --asset 不能与 MirrorChyan 同时使用",
                    ));
                }
                s.source = Source::Github;
            }
            if let Some(t) = threads {
                if s.source == Source::Mirrorchyan {
                    return Err(Error::new(2, "MirrorChyan 仅支持单连接"));
                }
                s.threads = t;
            }
            mode.authorize()?;
            p.require_entry()?;
            let provider = Provider::new(&s)?;
            let mut warnings = vec![];
            let release = if let Some(tag) = tag {
                provider.by_tag(&p, &tag)?
            } else {
                let r = provider.check_with_key(
                    &p,
                    s.source,
                    s.channel,
                    if yes { &key } else { "" },
                    &mut warnings,
                )?;
                if !version::newer(&r.tag, &p.current_version)? {
                    checked(&p, &s, &r, &warnings, machine)?;
                    return Ok(0);
                }
                r
            };
            if !machine {
                preview(&p, &release)
            }
            Session {
                settings: s,
                key,
                ..Default::default()
            }
            .install(&p, &provider, release, mode, asset.as_deref(), warnings)?;
        }
        Some(Command::Versions { net, page }) => {
            let rows = Provider::new(&net.settings()?)?.versions(&p, page)?;
            if machine {
                println!(
                    "{}",
                    json!({"status":"ok","page":page,"versions":rows,"error":null})
                )
            } else {
                versions(&p, &rows, page)
            }
        }
        Some(Command::Cdk(Cdk::Check { yes })) => {
            let provider = Provider::new(&Default::default())?;
            Mode::command(machine, yes).confirm("按 MirrorChyan 最新版本查询 CDK 状态，继续吗")?;
            if key.is_empty() && !machine && !yes {
                key = menu::read_key()?
            }
            let until = provider.check_cdk(&p, Channel::default(), &key)?;
            let (status, detail) = cdk_expiry(until);
            if until.is_some_and(|t| t > 0 && t <= chrono::Utc::now().timestamp()) {
                return Err(Error::new(11, detail));
            }
            if machine {
                println!(
                    "{}",
                    json!({"status":"ok","expires":until,"description":detail,"error":null})
                )
            } else {
                println!("CDK 状态      {status}\nCDK 有效期    {detail}")
            }
        }
    }
    Ok(0)
}

/// 双击启动失败时等一次按键，脚本和重定向输入不等待。
fn startup_error(error: &Error) {
    eprintln!("\n  MaaAshArmsUpdater {VERSION}  ·  启动失败\n\n错误：{error}");
    if error.code == 3 {
        eprintln!(
            "\n解决方案：\n\
             请使用 --project 命令指定项目目录。\n\n\
             或将更新器放入 MaaAshArms 安装目录。\n\
             确认以下三个文件在同一文件夹内，然后重新双击更新器。\n\n\
             MaaAshArms.exe\n\
             interface.json\n\
             MaaAshArmsUpdater.exe"
        );
    }
    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        println!("\n按任意键退出......");
        #[cfg(windows)]
        let pressed = startup_key::wait();
        #[cfg(not(windows))]
        let pressed = console::Term::stdout().read_key();
        if pressed.is_err() {
            let _ = menu::ask("无法读取按键，请按回车键退出");
        }
    }
}

/// 参数错误只输出本地提示，避免回显误传的密钥。
fn main() -> ExitCode {
    let key = take_key();
    let machine = env::args_os().any(|s| s == "--json");
    let result = match Args::try_parse() {
        Ok(a) => {
            // 中断时不删除事务文件，下一次启动先恢复现场。
            if ctrlc::set_handler(move || {
                if machine {
                    println!(
                        "{}",
                        json!({"status":"error","error":Error::new(130,"用户中断")})
                    )
                }
                std::process::exit(130);
            })
            .is_err()
            {
                Err(Error::new(1, "无法注册中断处理"))
            } else {
                run(a, key)
            }
        }
        Err(e) if e.exit_code() == 0 => {
            if !machine {
                e.exit()
            }
            println!(
                "{}",
                json!({"status":"ok","help":e.to_string(),"error":null})
            );
            Ok(0)
        }
        Err(_) => Err(Error::new(2, "命令参数错误，请查看 --help")),
    };
    match result {
        Ok(code) => code.into(),
        Err(e) => {
            if machine {
                println!("{}", json!({"status":"error","error":e}))
            } else if env::args_os().len() == 1 {
                startup_error(&e);
            } else {
                eprintln!("错误 · {e}")
            };
            e.code.into()
        }
    }
}
