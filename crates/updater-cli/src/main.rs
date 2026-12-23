mod args;
mod menu;
mod output;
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
    Error, Project, Result,
    provider::{Channel, Provider},
    version,
};

/// 提取一次环境凭据。只在 main 起始处、创建线程和子进程之前调用。
fn take_key() -> String {
    let mut key = String::new();
    for name in [
        "MAA_UPDATER_MIRRORCHYAN_CDK",
        "M9A_UPDATE_ASSISTANT_MIRRORCHYAN_CDK",
    ] {
        if key.is_empty() {
            key = env::var(name).unwrap_or_default().trim().to_owned()
        }
        // SAFETY: Windows 允许修改进程环境，此处也尚未启动任何工作线程。
        unsafe { env::remove_var(name) }
    }
    key
}

/// 在非交互终端和 JSON 模式下，写入或消耗额度前必须明确授权。
fn confirm(machine: bool, yes: bool, question: &str) -> Result<()> {
    if yes {
        return Ok(());
    }
    if machine || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(Error::new(2, "此操作需要 --yes 明确授权"));
    }
    menu::confirm(question)
}

/// 依据程序位置解析项目，路径参数优先。
fn run(args: Args, mut key: String) -> Result<u8> {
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
    let p = Project::load(&root)?;
    match args.command {
        None => menu::run(p)?,
        Some(Command::Info) => {
            if machine {
                let mut value = json!(p);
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
            let available = version::newer(&r.tag, &p.current_version)?;
            if machine {
                println!(
                    "{}",
                    json!({"status":if available{"update_available"}else{"up_to_date"},"project":p.project,"current_version":p.current_version,
                "target_version":r.tag,"channel":s.channel,"source":r.source,"asset":r.select(None).ok().map(|a|&a.name),"candidates":r.assets,"warnings":warnings,"error":null})
                );
            } else {
                print_warnings(&warnings);
                preview(&p, &r);
                if !available {
                    println!("无需更新")
                }
            }
            return Ok(if available { 10 } else { 0 });
        }
        Some(Command::Versions { net, page }) => {
            let rows = Provider::new(&net.settings()?)?.versions(&p, page)?;
            if machine {
                println!(
                    "{}",
                    json!({"status":"ok","page":page,"versions":rows,"error":null})
                )
            } else {
                versions(&p, &rows)
            }
        }
        Some(Command::Cdk(Cdk::Check { net, yes })) => {
            let provider = Provider::new(&net.settings()?)?;
            confirm(machine, yes, "查询可能消耗一次当日下载额度，继续吗")?;
            if key.is_empty() && !machine && !yes {
                key = menu::read_key()?
            }
            let until = provider.check_cdk(&p, Channel::Stable, &key)?;
            let detail = expiry(until);
            if until.is_some_and(|t| t > 0 && t <= chrono::Utc::now().timestamp()) {
                return Err(Error::new(11, detail));
            }
            if machine {
                println!(
                    "{}",
                    json!({"status":"ok","expires":until,"description":detail,"error":null})
                )
            } else {
                println!("CDK 有效期    {detail}")
            }
        }
    }
    Ok(0)
}

/// 参数错误只输出本地提示，避免回显误传的密钥。
fn main() -> ExitCode {
    let key = take_key();
    let machine = env::args_os().any(|s| s == "--json");
    let result = match Args::try_parse() {
        Ok(a) => run(a, key),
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
            } else {
                eprintln!("错误 · {e}")
            };
            e.code.into()
        }
    }
}
