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
use std::{env, process::ExitCode};
use updater_core::{
    Error, Project, Result,
    compat::remote::RefreshMode,
    install,
    provider::{Channel, Provider, Source},
    rollback, version,
};
use zeroize::Zeroizing;

const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));

/// 提取一次环境凭据。只在 main 起始处、创建线程和子进程之前调用。
fn take_key() -> Zeroizing<String> {
    let mut key = Zeroizing::new(String::new());
    for name in [
        "MAA_UPDATER_MIRRORCHYAN_CDK",
        "M9A_UPDATE_ASSISTANT_MIRRORCHYAN_CDK",
    ] {
        if key.is_empty() {
            let value = Zeroizing::new(env::var(name).unwrap_or_default());
            key.push_str(value.trim());
        }
        // SAFETY: Windows 允许修改进程环境，此处也尚未启动任何工作线程。
        unsafe { env::remove_var(name) }
    }
    key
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
    let read_only = matches!(
        args.command.as_ref(),
        Some(Command::Info | Command::Check(_) | Command::Versions { .. } | Command::Cdk(_))
    );
    if args.command.is_some() && !read_only && install::recover(&root)? && !machine {
        eprintln!("已处理上次中断的安装事务");
    }
    let p = Project::load(&root)?;
    match args.command {
        None => menu::run(p, key)?,
        Some(Command::Info) => {
            if machine {
                let mut value = json!(p);
                value["backup"] = json!(rollback::info(&p.root)?);
                value["root"] = json!(directory(&p));
                value["status"] = json!("ok");
                value["error"] = json!(null);
                value["mirror_status"] = json!(p.mirror_status());
                value["pending"] = json!(install::pending(&p.root)?);
                value["selection"] = json!(null);
                value["protected_paths"] = json!(install::protected_paths(&p)?);
                println!("{value}");
            } else {
                menu::info(&p)?
            }
        }
        Some(Command::Check(query)) => {
            let s = query.settings()?;
            let mut warnings = vec![];
            let mut provider = Provider::for_project(&p, &s, RefreshMode::ReadOnly)?;
            let mut r = provider.check(&p, s.source, s.channel, &mut warnings)?;
            provider.refresh_missing(&p, &mut r, false)?;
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
            repair,
        }) => {
            let mode = Mode::command(machine, yes);
            let mut s = query.settings()?;
            if repair && (tag.is_some() || asset.is_some()) {
                return Err(Error::new(2, "--repair 不能与 --tag 或 --asset 同时使用"));
            }
            if tag.is_some() || asset.is_some() || repair {
                if s.source == Source::Mirrorchyan {
                    return Err(Error::new(
                        2,
                        "--tag、--asset 和 --repair 不能与 MirrorChyan 同时使用",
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
            let p = if repair {
                install::repair_project(&p)?
            } else {
                p
            };
            p.require_entry()?;
            let mut provider = Provider::for_project(&p, &s, RefreshMode::Writable)?;
            let mut warnings = vec![];
            let mut release = if repair {
                provider.by_tag(&p, &p.current_version)?
            } else if let Some(tag) = tag {
                provider.by_tag(&p, &tag)?
            } else {
                let r = provider.check(&p, s.source, s.channel, &mut warnings)?;
                if !version::newer(&r.tag, &p.current_version)? {
                    checked(&p, &s, &r, &warnings, machine)?;
                    return Ok(0);
                }
                r
            };
            provider.refresh_missing(&p, &mut release, true)?;
            if !machine {
                preview(&p, &release)
            }
            let mut session = Session {
                settings: s,
                key,
                ..Default::default()
            };
            if repair {
                session.repair(&p, &provider, release, mode)?;
            } else {
                session.install(&p, &provider, release, mode, asset.as_deref(), warnings)?;
            }
        }
        Some(Command::Versions { net, page }) => {
            let rows = Provider::for_project(&p, &net.settings()?, RefreshMode::ReadOnly)?
                .versions(&p, page)?;
            if machine {
                println!(
                    "{}",
                    json!({"status":"ok","page":page,"versions":rows,"client":p.client,
                    "architecture":p.architecture,"selection":null,"reason":p.reason,
                    "protected_paths":install::protected_paths(&p)?,"error":null})
                )
            } else {
                versions(&p, &rows, page)
            }
        }
        Some(Command::Cdk(Cdk::Check { net, yes })) => {
            let settings = net.settings()?;
            Mode::command(machine, yes).confirm("查询可能消耗一次当日下载额度，继续吗")?;
            if key.is_empty() && !machine && !yes {
                key = menu::read_key()?
            }
            let provider = Provider::for_project(&p, &settings, RefreshMode::ReadOnly)?;
            let until = provider.check_cdk(&p, Channel::Stable, &key)?;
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
    eprintln!("\n{}\n\n错误：{error}", menu::heading("启动失败"));
    if error.code == 3 {
        eprintln!(
            "\n解决方案：\n\
             请使用 --project 命令指定项目目录。\n\n\
             或将更新器放入项目安装目录。\n\
             确认以下三个文件在同一文件夹内，然后重新双击更新器。\n\n\
             客户端程序（例如 MaaPiCli.exe 或 M9A.exe）\n\
             interface.json\n\
             MaaUpdater.exe"
        );
    }
    menu::wait_for_key("退出");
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
