//! 隔离下载授权与查询，错误数据和地址不会直接进入 UI。
mod github;
mod mirrorchyan;
pub(crate) use mirrorchyan::failure as mirror_failure;
#[cfg(test)]
mod tests;

use crate::{Error, Project, Result, version};
use reqwest::{Url, blocking::Client, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Stable,
    #[default]
    Beta,
    Alpha,
}

impl Channel {
    /// 镜像查询使用与打包约定一致的英文频道。
    pub fn name(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
            Self::Alpha => "alpha",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    Auto,
    Github,
    Mirrorchyan,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub channel: Channel,
    pub source: Source,
    pub threads: u8,
    /// 仅 GitHub 使用代理。None 跟随环境，空字符串显式直连。
    pub proxy: Option<String>,
}
impl Default for Settings {
    /// 菜单首次启动、重置和命令行共用的默认值。
    fn default() -> Self {
        Self {
            channel: Channel::default(),
            source: Source::Auto,
            threads: 4,
            proxy: None,
        }
    }
}

#[derive(Clone, Serialize)]
pub struct Asset {
    pub name: String,
    pub size: Option<u64>,
    pub sha256: Option<String>,
    /// 增量包绑定请求时的本地版本，不能用于另一份安装。
    #[serde(skip)]
    pub(crate) incremental_from: Option<String>,
    #[serde(skip)]
    pub(crate) url: String,
    #[serde(skip)]
    pub(crate) api_url: Option<String>,
}

impl std::fmt::Debug for Asset {
    /// 不输出签名 URL。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Asset")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Asset {
    /// GitHub 发行包始终为全量，镜像包型以授权响应为准。
    pub fn is_incremental(&self) -> bool {
        self.incremental_from.is_some()
    }

    /// 开始下载前拒绝无有效摘要或非 HTTPS 的候选包。
    pub fn checked_hash(&self) -> Result<&str> {
        self.sha256
            .as_deref()
            .filter(|_| valid_url(&self.url))
            .ok_or_else(|| Error::new(7, "缺少可信的 SHA-256 或 HTTPS 下载地址，禁止安装"))
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Release {
    pub tag: String,
    pub prerelease: bool,
    pub notes: String,
    pub source: Source,
    pub assets: Vec<Asset>,
    pub expires: Option<i64>,
}

impl Release {
    /// 兼顾 API 的预发布标记和版本号后缀，未知预发布仅在 Alpha 中展示。
    fn allowed(&self, channel: Channel) -> bool {
        !self.prerelease
            || channel == Channel::Alpha
            || (channel == Channel::Beta
                && version::parse(&self.tag)
                    .is_ok_and(|v| v.pre.starts_with("beta") || v.pre.starts_with("rc")))
    }

    /// 只允许在经过类型和平台筛选的候选中精确选择。
    pub fn select(&self, name: Option<&str>) -> Result<&Asset> {
        match name {
            Some(name) => {
                let mut found = self.assets.iter().filter(|a| a.name == name);
                match (found.next(), found.next()) {
                    (Some(a), None) => Ok(a),
                    _ => Err(Error::new(5, "指定文件不在候选中或名称不唯一")),
                }
            }
            None => match &self.assets[..] {
                [a] => Ok(a),
                [] => Err(Error::new(5, "没有匹配的 Windows x64 完整 ZIP 包")),
                _ => Err(Error::new(
                    5,
                    "存在多个候选发行包，请使用 --asset 指定完整文件名",
                )),
            },
        }
    }
}

/// 校验显式代理地址，拒绝 URL 中的用户信息。
pub fn validate_proxy(value: &str) -> Result<reqwest::Proxy> {
    let error = || Error::new(2, "需要不含凭据的 HTTP、HTTPS 或 SOCKS5 代理地址");
    let url = Url::parse(value).map_err(|_| error())?;
    if !matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.path(), "" | "/")
    {
        return Err(error());
    }
    reqwest::Proxy::all(url).map_err(|_| error())
}

/// 按实际来源选择代理，确保整包重定向和分段下载沿用同一代理。
pub(crate) fn client(settings: &Settings, source: Source, download: bool) -> Result<Client> {
    let policy = if download {
        Policy::custom(|a| {
            if a.previous().len() >= 8 || a.url().scheme() != "https" {
                a.stop()
            } else {
                a.follow()
            }
        })
    } else {
        Policy::none()
    };
    let builder = Client::builder()
        .redirect(policy)
        .gzip(!download)
        .user_agent(concat!("MaaAshArmsUpdater/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(if download { 1800 } else { 30 }));
    let builder = match (source, settings.proxy.as_deref()) {
        (Source::Github, None) => builder,
        (Source::Github, Some(proxy)) if !proxy.is_empty() => builder.proxy(validate_proxy(proxy)?),
        _ => builder.no_proxy(),
    };
    builder
        .build()
        .map_err(|_| Error::new(4, "无法初始化网络客户端"))
}

/// 仅处理合法的 SHA-256 文本。
pub(crate) fn digest(s: &str) -> Option<String> {
    (s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase())
}

/// 发布接口只允许指定 HTTPS 下载地址。
pub(crate) fn valid_url(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str().is_some()
            && u.username().is_empty()
            && u.password().is_none()
    })
}

/// 版本的可比较性由核心统一判定。
fn remote_tag(tag: &str) -> Result<String> {
    version::parse(tag).map_err(|_| Error::new(4, "发布接口没有返回有效的项目版本号"))?;
    Ok(tag.to_owned())
}

/// 双源都失败时保留镜像原因、业务码及最后一次 GitHub 请求的 HTTP 状态和等待时间。
fn fallback_error(mut error: Error, warnings: &[Error]) -> Error {
    if let Some(mirror) = warnings.last() {
        error.business_code = mirror.business_code;
        error.message = format!("{mirror}。回退失败，{error}");
    }
    error
}

pub struct Provider {
    github_client: Client,
    mirror_client: Client,
    github: String,
    mirror: String,
    retry_delay: Duration,
}

impl Provider {
    /// 生产接口固定，项目声明只能提供仓库和资源标识。
    pub fn new(settings: &Settings) -> Result<Self> {
        Ok(Self {
            github_client: client(settings, Source::Github, false)?,
            mirror_client: client(settings, Source::Mirrorchyan, false)?,
            github: "https://api.github.com".into(),
            mirror: "https://mirrorchyan.com".into(),
            retry_delay: Duration::from_secs(10),
        })
    }

    /// 免密钥检测只确定目标版本，绝不主动申请下载链接。
    pub fn check(
        &self,
        p: &Project,
        source: Source,
        channel: Channel,
        warnings: &mut Vec<Error>,
    ) -> Result<Release> {
        self.check_with_key(p, source, channel, "", warnings)
    }

    /// 已明确授权的命令行更新复用一次响应中的版本和下载链接。
    pub fn check_with_key(
        &self,
        p: &Project,
        source: Source,
        channel: Channel,
        key: &str,
        warnings: &mut Vec<Error>,
    ) -> Result<Release> {
        version::parse(&p.current_version)?;
        if source == Source::Mirrorchyan || (source == Source::Auto && p.mirror_enabled) {
            match self.mirror_release(p, channel, key) {
                Ok(r)
                    if !key.is_empty()
                        && r.assets.is_empty()
                        && version::newer(&r.tag, &p.current_version)? =>
                {
                    return self.no_link(p, &r.tag, source, warnings);
                }
                Ok(r) => return Ok(r),
                Err(e) if source == Source::Auto && e.code != 7 => warnings.push(e),
                Err(e) => return Err(e),
            }
        }
        self.github_latest(p, channel)
            .map_err(|e| fallback_error(e, warnings))
    }

    /// 菜单启动时直接复用 CDK 签发的链接，失败后匿名重查再回退 GitHub。
    pub fn check_for_startup(
        &self,
        p: &Project,
        source: Source,
        channel: Channel,
        key: &str,
        warnings: &mut Vec<Error>,
    ) -> Result<Release> {
        version::parse(&p.current_version)?;
        if key.is_empty() {
            return self.check(p, source, channel, warnings);
        }
        if source == Source::Github || !p.mirror_enabled {
            return self
                .github_latest(p, channel)
                .map_err(|e| fallback_error(e, warnings));
        }
        match self.mirror_startup_release(p, channel, key) {
            Ok(r) => Ok(r),
            Err(e) if e.code == 7 => Err(e),
            Err(e) => {
                warnings.push(e);
                match self.mirror_startup_release(p, channel, "") {
                    Ok(r) => Ok(r),
                    Err(e) => {
                        warnings.push(e);
                        self.github_latest(p, channel)
                            .map_err(|e| fallback_error(e, warnings))
                    }
                }
            }
        }
    }

    /// 缺少可用链接时，自动模式仍锁定刚刚确认的版本。
    fn no_link(
        &self,
        p: &Project,
        tag: &str,
        source: Source,
        warnings: &mut Vec<Error>,
    ) -> Result<Release> {
        let e = Error::new(4, "MirrorChyan 未提供下载地址");
        if source != Source::Auto {
            return Err(e);
        }
        warnings.push(e);
        self.by_tag(p, tag).map_err(|e| fallback_error(e, warnings))
    }

    /// 用户决定安装后才授权。已选版本不可变，包验证错误不触发回退。
    pub fn resolve(
        &self,
        p: &Project,
        r: Release,
        source: Source,
        channel: Channel,
        key: &str,
        warnings: &mut Vec<Error>,
    ) -> Result<Release> {
        p.require_entry()?;
        if r.source == Source::Github || !r.assets.is_empty() {
            return Ok(r);
        }
        if !key.is_empty() {
            match self.mirror_release(p, channel, key) {
                Ok(a) if version::parse(&r.tag)? == version::parse(&a.tag)? => {
                    if a.assets.is_empty() {
                        return self.no_link(p, &r.tag, source, warnings);
                    }
                    return Ok(a);
                }
                Ok(_) => {
                    let e = Error::new(4, "镜像授权版本发生变化，停止使用该授权");
                    if source != Source::Auto {
                        return Err(e);
                    }
                    warnings.push(e)
                }
                Err(e) if source == Source::Auto && e.code != 7 => warnings.push(e),
                Err(e) => return Err(e),
            }
        } else if source == Source::Mirrorchyan {
            return Err(Error::new(11, "使用 MirrorChyan 下载需要 CDK"));
        }
        self.by_tag(p, &r.tag)
            .map_err(|e| fallback_error(e, warnings))
    }
}
