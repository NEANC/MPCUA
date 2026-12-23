use clap::{Parser, Subcommand};
use std::path::PathBuf;
use updater_core::{
    Result,
    provider::{Channel, Settings, Source, validate_proxy},
};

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

#[derive(clap::Args)]
pub struct Network {
    /// 代理 URL，不接受凭据
    #[arg(long, conflicts_with = "no_proxy")]
    proxy: Option<String>,
    /// 忽略环境代理并直连
    #[arg(long)]
    no_proxy: bool,
}

impl Network {
    /// 校验设置后交给网络层。
    pub fn settings(self) -> Result<Settings> {
        if let Some(ref value) = self.proxy {
            validate_proxy(value)?;
        }
        Ok(Settings {
            proxy: if self.no_proxy {
                Some(String::new())
            } else {
                self.proxy
            },
            ..Default::default()
        })
    }
}

#[derive(clap::Args)]
pub struct Query {
    #[command(flatten)]
    net: Network,
    /// 更新频道
    #[arg(long,default_value="stable",value_parser=["stable","beta","alpha"])]
    channel: String,
    /// 更新来源
    #[arg(long,default_value="auto",value_parser=["auto","github","mirrorchyan"])]
    source: String,
}
impl Query {
    /// 将命令行枚举转为核心设置。
    pub fn settings(self) -> Result<Settings> {
        Ok(Settings {
            source: match self.source.as_str() {
                "github" => Source::Github,
                "mirrorchyan" => Source::Mirrorchyan,
                _ => Source::Auto,
            },
            channel: match self.channel.as_str() {
                "beta" => Channel::Beta,
                "alpha" => Channel::Alpha,
                _ => Channel::Stable,
            },
            ..self.net.settings()?
        })
    }
}
#[derive(Subcommand)]
pub enum Command {
    /// 查看本地项目信息，不联网
    Info,
    /// 免 CDK 检测项目版本，有更新时退出码为 10
    Check(Query),
    /// 查看 GitHub 发布记录
    Versions {
        #[command(flatten)]
        net: Network,
        /// 页码，每页最多 30 条
        #[arg(long,default_value_t=1,value_parser=clap::value_parser!(u32).range(1..))]
        page: u32,
    },
    /// 管理 MirrorChyan 密钥
    #[command(subcommand)]
    Cdk(Cdk),
}
#[derive(Subcommand)]
pub enum Cdk {
    /// 查询有效期，可能消耗一次下载额度
    Check {
        #[command(flatten)]
        net: Network,
        /// 授权本次查询
        #[arg(short = 'y', long)]
        yes: bool,
    },
}
