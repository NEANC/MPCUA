use clap::{Parser, Subcommand};
use std::path::PathBuf;
use updater_core::{
    Result,
    provider::{Channel, Settings, Source, validate_proxy},
};

#[derive(Parser)]
#[command(
    name = "MaaAshArmsUpdater",
    version = crate::VERSION,
    about = "灰烬战线小助手 Windows x64 更新器 · MirrorChyan 支持增量和全量，GitHub 使用全量包"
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
    /// 仅为 GitHub API 和下载设置 HTTP、HTTPS 或 SOCKS5 代理，不接受凭据
    #[arg(long, conflicts_with = "no_proxy")]
    proxy: Option<String>,
    /// GitHub 忽略系统和环境代理，直接连接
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
    #[arg(long,default_value=Channel::default().name(),value_parser=["stable","beta","alpha"])]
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
    /// 安装更新。指定版本或文件名时使用 GitHub
    Update {
        #[command(flatten)]
        query: Query,
        /// 指定发行标签，可降级
        #[arg(long)]
        tag: Option<String>,
        /// 从符合要求的候选中选择完整文件名
        #[arg(long)]
        asset: Option<String>,
        /// GitHub 下载线程，默认 4，镜像固定单连接
        #[arg(short='t',long,value_parser=clap::value_parser!(u8).range(1..=32))]
        threads: Option<u8>,
        /// 授权下载和安装
        #[arg(short = 'y', long)]
        yes: bool,
    },
    /// 从本地备份离线恢复项目
    Rollback {
        /// 同时恢复备份时的配置
        #[arg(long)]
        restore_config: bool,
        /// 授权回滚
        #[arg(short = 'y', long)]
        yes: bool,
    },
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
    /// 直连 MirrorChyan 查询有效期，可能消耗一次下载额度
    Check {
        /// 授权本次查询
        #[arg(short = 'y', long)]
        yes: bool,
    },
}

/// 无参数菜单与一次性命令均应找到内测版，显式正式频道仍有效。
#[test]
fn query_channels() {
    for command in ["check", "update"] {
        for (args, channel) in [
            (vec![], Channel::Beta),
            (vec!["--channel", "stable"], Channel::Stable),
        ] {
            let a = Args::try_parse_from(["updater", command].into_iter().chain(args)).unwrap();
            let Some(Command::Check(q) | Command::Update { query: q, .. }) = a.command else {
                panic!("expected check or update");
            };
            assert_eq!(q.settings().unwrap().channel, channel);
        }
    }
}
