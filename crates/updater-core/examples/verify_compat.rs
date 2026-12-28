use std::{env, fs, process};
use updater_core::{compat::Catalog, compat::remote::verify_published};

/// 通过更新器相同的规则解析器和内置公钥检查维护者输入。
fn main() {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let result = match args.as_slice() {
        [flag, path] if flag == "--source" => fs::read(path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                Catalog::parse(&bytes)
                    .map(|catalog| format!("revision {}", catalog.revision))
                    .map_err(|error| error.to_string())
            }),
        [flag, path] if flag == "--signed" => fs::read(path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                verify_published(&bytes)
                    .map(|catalog| format!("revision {}", catalog.revision))
                    .map_err(|error| error.to_string())
            }),
        _ => Err("用法：verify_compat --source <path> 或 --signed <path>".to_owned()),
    };
    match result {
        Ok(message) => println!("兼容规则有效：{message}"),
        Err(message) => {
            eprintln!("兼容规则无效：{message}");
            process::exit(1);
        }
    }
}
