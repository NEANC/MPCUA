mod args;
mod menu;
use args::{Args, Command};
use clap::Parser;
use serde_json::json;
use std::{env, process::ExitCode};
use updater_core::{Error, Project, Result};

/// 依据可执行文件位置解析默认项目，路径参数优先。
fn run(args: Args) -> Result<u8> {
    let root = match args.project {
        Some(path) => path,
        None => env::current_exe()
            .map_err(|_| Error::new(3, "无法确定程序位置"))?
            .parent()
            .unwrap()
            .to_owned(),
    };
    let p = Project::load(&root)?;
    match args.command {
        None if args.json => return Err(Error::new(2, "--json 需要配合子命令")),
        None => menu::run(p)?,
        Some(Command::Info) => {
            if args.json {
                let mut value = json!(p);
                value["status"] = json!("ok");
                value["error"] = json!(null);
                println!("{value}");
            } else {
                menu::info(&p)
            }
        }
    }
    Ok(0)
}

/// 所有脚本结果只从这里输出错误，避免回显敏感参数。
fn main() -> ExitCode {
    let machine = env::args_os().any(|s| s == "--json");
    let args = match Args::try_parse() {
        Ok(a) => a,
        Err(e) if !machine || e.exit_code() == 0 => e.exit(),
        Err(_) => {
            let err = Error::new(2, "命令参数错误，请查看 --help");
            println!("{}", json!({"status":"error","error":err}));
            return 2.into();
        }
    };
    match run(args) {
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
