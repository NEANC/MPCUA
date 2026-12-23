use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "MaaUpdater",
    version,
    about = "MaaFramework 项目更新器 · 无参数进入常驻菜单"
)]
pub struct Args {
    /// 项目根目录，默认使用更新器所在目录
    #[arg(short = 'p', long, global = true)]
    pub project: Option<PathBuf>,
    /// 仅输出单个 JSON 对象
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub enum Command {
    /// 查看本地项目和来源，不联网
    Info,
}
