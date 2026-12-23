use std::io::{self, Write};
use updater_core::{Error, Project, Result};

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

/// 凭据必须从可关闭回显的终端读取。
pub fn read_key() -> Result<String> {
    let key = rpassword::prompt_password("请输入本次使用的 CDK（留空取消） > ")
        .map_err(|_| Error::new(11, "无法隐藏输入"))?;
    if key.trim().is_empty() {
        return Err(Error::new(130, "已取消输入"));
    }
    Ok(key.trim().to_owned())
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
        p.root.display(),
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

/// 选择操作后再联网，返回时重新读取项目。
pub fn run(mut p: Project) -> Result<()> {
    loop {
        println!(
            "\n  MaaUpdater v{}   ·   Windows x86_64\n  {}   {}    {}\n  {}\n\n  [6] 项目信息\n  [0] 退出\n",
            env!("CARGO_PKG_VERSION"),
            p.label,
            p.current_version,
            p.entry.unwrap_or("客户端未知"),
            p.root.display()
        );
        match ask("请选择操作")?.as_str() {
            "6" => info(&p),
            "0" => return Ok(()),
            _ => println!("请输入菜单编号"),
        }
        p = Project::load(&p.root)?;
    }
}
