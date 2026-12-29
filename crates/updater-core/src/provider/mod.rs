//! 隔离下载授权与查询，错误数据和地址不会直接进入 UI。
mod github;
mod mirrorchyan;
#[cfg(test)]
pub(crate) mod tests;

use crate::{
    Error, Project, Result,
    compat::{Catalog, MirrorRoute, remote::RefreshMode},
    version,
};
use reqwest::{Url, blocking::Client, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{sync::Arc, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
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
    /// 首次启动、重置菜单和命令行共用默认设置。
    fn default() -> Self {
        Self {
            channel: Channel::Stable,
            source: Source::Auto,
            threads: 4,
            proxy: None,
        }
    }
}

#[derive(Clone, Serialize, PartialEq)]
pub struct Asset {
    pub repo: String,
    pub name: String,
    pub size: Option<u64>,
    pub sha256: Option<String>,
    pub client: Option<String>,
    pub architecture: Option<String>,
    pub incremental_from: Option<String>,
    pub reason: Option<String>,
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
    /// 未绑定的镜像元数据仅用于同标签摘要校验，不能直接进入安装。
    fn downloadable(&self) -> bool {
        (self.client.is_some() || self.repo == "MirrorChyan")
            && self.reason.is_none()
            && self.sha256.is_some()
            && valid_url(&self.url)
    }

    /// 开始下载前拒绝无有效摘要或非 HTTPS 的候选包。
    pub fn checked_hash(&self) -> Result<&str> {
        self.downloadable()
            .then_some(self.sha256.as_deref())
            .flatten()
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
                let mut found = self
                    .assets
                    .iter()
                    .filter(|a| a.name == name && a.downloadable());
                match (found.next(), found.next()) {
                    (Some(a), None) => Ok(a),
                    _ => Err(Error::new(5, "指定文件不在候选中或名称不唯一")),
                }
            }
            None => match &self.assets[..] {
                [a] if a.downloadable() => Ok(a),
                [_] => Err(Error::new(
                    7,
                    "发行包缺少安装所需的可信身份、架构或摘要证据",
                )),
                [] => Err(Error::new(
                    5,
                    "没有匹配当前客户端的 Windows x64 完整 ZIP 包",
                )),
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
        .user_agent(concat!("MaaUpdater/", env!("CARGO_PKG_VERSION")))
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

#[derive(Clone)]
pub struct Provider {
    settings: Settings,
    catalog: Arc<Catalog>,
    github_client: Client,
    mirror_client: Client,
    github: String,
    mirror: String,
    retry_delay: Duration,
}

impl Provider {
    /// 本地版本不可比较或所选来源未配置时，只读本地规则，避免无效请求写入缓存。
    pub fn for_project(p: &Project, settings: &Settings, mode: RefreshMode) -> Result<Self> {
        let has_source = match settings.source {
            Source::Github => !p.repo.is_empty(),
            Source::Mirrorchyan => p.mirror_enabled,
            Source::Auto => !p.repo.is_empty() || p.mirror_enabled,
        };
        let mode = if has_source && version::parse(&p.current_version).is_ok() {
            mode
        } else {
            RefreshMode::Offline
        };
        Self::with_catalog(settings, Arc::new(Catalog::load_for(p, settings, mode)?))
    }

    /// 保留检查时使用的规则，供当前菜单复用。
    pub fn catalog(&self) -> Arc<Catalog> {
        Arc::clone(&self.catalog)
    }

    /// 新鲜缓存未涵盖该项目时再刷新一次，绝不重发镜像授权或更换标签。
    pub fn refresh_missing(
        &mut self,
        p: &Project,
        release: &mut Release,
        writable: bool,
    ) -> Result<()> {
        if release.source != Source::Github
            || !release.assets.is_empty()
            || !self.catalog.from_cache
            || self.catalog.covers(p)
        {
            return Ok(());
        }
        let mode = if writable {
            RefreshMode::ForceWritable
        } else {
            RefreshMode::ForceReadOnly
        };
        let next = Catalog::load_for(p, &self.settings, mode)?;
        if next.revision > self.catalog.revision {
            self.catalog = Arc::new(next);
            *release = self.by_tag(p, &release.tag)?;
        }
        Ok(())
    }

    /// 安装与查询共用同一组代理和下载选项。
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// 在下载前检测过期和被其他会话更新的快照，不能沿用旧的客户端确认。
    pub fn ensure_current(&self, p: &Project) -> Result<()> {
        let current = Catalog::load_for(
            p,
            &self.settings,
            crate::compat::remote::RefreshMode::Offline,
        )?;
        if self.catalog.expires <= chrono::Utc::now()
            || (current.expires <= chrono::Utc::now() && current.revision >= self.catalog.revision)
            || current.revision > self.catalog.revision
            || (current.revision == self.catalog.revision && current.digest != self.catalog.digest)
        {
            return Err(Error::new(
                5,
                "兼容规则已变化或过期，请重新检查版本并选择包体",
            ));
        }
        Ok(())
    }

    /// 生产接口固定，项目声明只能提供仓库和资源标识。
    pub fn new(settings: &Settings) -> Result<Self> {
        Self::with_catalog(settings, Arc::new(Catalog::builtin()))
    }

    /// 同一次查询、手选、修复和旧包归属检查共用不可变的规则。
    pub fn with_catalog(settings: &Settings, catalog: Arc<Catalog>) -> Result<Self> {
        Ok(Self {
            settings: settings.clone(),
            catalog,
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
        version::parse(&p.current_version)?;
        if source == Source::Mirrorchyan
            || (source == Source::Auto
                && self.catalog.mirror_route(p, None) != MirrorRoute::GithubOnly)
        {
            match self.mirror_release(p, channel, "", false) {
                Ok(r) if self.catalog.mirror_route(p, Some(&r.tag)) != MirrorRoute::Allowed => {
                    return self.disabled_mirror(p, &r.tag, source, warnings);
                }
                Ok(r) => return Ok(r),
                Err(e) if source == Source::Auto => warnings.push(e),
                Err(e) => return Err(e),
            }
        }
        self.github_latest(p, channel)
            .map_err(|e| fallback_error(e, warnings))
    }

    /// 菜单优先复用启动授权，失败时先匿名检查镜像，再按来源规则回退。
    pub fn check_for_startup(
        &self,
        p: &Project,
        source: Source,
        channel: Channel,
        key: &str,
        warnings: &mut Vec<Error>,
    ) -> Result<Release> {
        self.startup(p, source, channel, key, warnings).0
    }

    /// 同一 RID 有多个历史客户端时先确定目标标签，只反馈实际发起过的 CDK 查询。
    pub fn startup(
        &self,
        p: &Project,
        source: Source,
        channel: Channel,
        key: &str,
        warnings: &mut Vec<Error>,
    ) -> (Result<Release>, bool) {
        let route = self.catalog.mirror_route(p, None);
        if key.is_empty() || source == Source::Github || route == MirrorRoute::GithubOnly {
            return (self.check(p, source, channel, warnings), false);
        }
        if let Err(e) = version::parse(&p.current_version) {
            return (Err(e), false);
        }
        let public = if route == MirrorRoute::CheckVersionFirst {
            match self.check(p, source, channel, warnings) {
                Ok(r) if r.source == Source::Mirrorchyan => Some(r),
                other => return (other, false),
            }
        } else {
            None
        };
        let result = match self.mirror_release(p, channel, key, true) {
            Ok(r) if public.as_ref().is_some_and(|initial| initial.tag != r.tag) => {
                Err(Error::new(5, "授权期间目标版本已变化，请重新检查"))
            }
            Ok(r) => Ok(r),
            Err(e) if e.code == 7 => Err(e),
            Err(e) => {
                warnings.push(e);
                public.map_or_else(|| self.check(p, source, channel, warnings), Ok)
            }
        };
        (result, true)
    }

    /// 规则禁用镜像时只允许自动模式转到同一标签，手选不得被替换。
    fn disabled_mirror(
        &self,
        p: &Project,
        tag: &str,
        source: Source,
        warnings: &mut Vec<Error>,
    ) -> Result<Release> {
        let error = Error::new(5, "目标版本的镜像资源与当前客户端不匹配");
        if source != Source::Auto {
            return Err(error);
        }
        warnings.push(error);
        self.by_tag(p, tag)
    }

    /// 复用已验证授权包或为所选版本授权，增量回退沿用原标签。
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
        self.ensure_current(p)?;
        if r.source == Source::Github {
            if source == Source::Mirrorchyan {
                return Err(Error::new(5, "指定的镜像不能改用 GitHub 包"));
            }
            return Ok(r);
        }
        if source == Source::Github {
            return self.by_tag(p, &r.tag);
        }
        if self.catalog.mirror_route(p, Some(&r.tag)) != MirrorRoute::Allowed {
            return self.disabled_mirror(p, &r.tag, source, warnings);
        }
        if !r.assets.is_empty() || !key.is_empty() {
            let expected_tag = r.tag.clone();
            let authorized = if r.assets.is_empty() {
                match self.mirror_release(p, channel, key, false) {
                    Ok(authorized) => authorized,
                    Err(error) if source == Source::Auto && error.code != 7 => {
                        warnings.push(error);
                        return self
                            .by_tag(p, &expected_tag)
                            .map_err(|error| fallback_error(error, warnings));
                    }
                    Err(error) => return Err(error),
                }
            } else {
                r
            };
            if expected_tag != authorized.tag {
                let error = Error::new(4, "镜像授权版本发生变化，改用原标签的 GitHub 全量包");
                if source != Source::Auto {
                    return Err(error);
                }
                warnings.push(error);
                return self
                    .by_tag(p, &expected_tag)
                    .map_err(|error| fallback_error(error, warnings));
            }
            if let Some(asset) = authorized.assets.first()
                && asset.incremental_from.is_some()
            {
                let baseline_ok = asset.reason.is_none()
                    && crate::install::incremental_ready(p)
                    && asset.incremental_from.as_deref() == Some(p.current_version.as_str());
                if baseline_ok {
                    return Ok(Self::bind_mirror_asset(p, authorized));
                }
                let error = Error::new(7, "增量包没有与当前安装匹配的可信基线");
                if source != Source::Auto {
                    return Err(error);
                }
                warnings.push(error);
                return self
                    .by_tag(p, &expected_tag)
                    .map_err(|error| fallback_error(error, warnings));
            }
            let hash = authorized.select(None)?.checked_hash()?.to_owned();
            if crate::install::trusted_mirror(p) {
                return Ok(Self::bind_mirror_asset(p, authorized));
            }
            let github = match self.by_tag(p, &authorized.tag) {
                Ok(github) => github,
                Err(e) if source == Source::Auto => {
                    warnings.push(Error::new(
                        7,
                        "无法核对同版本 GitHub 整包摘要，停止镜像安装",
                    ));
                    return Err(e);
                }
                Err(e) => return Err(e),
            };
            let github_hash = github
                .select(None)
                .and_then(Asset::checked_hash)
                .map(str::to_owned);
            if github_hash.is_ok_and(|value| value == hash) {
                return Ok(Self::bind_mirror_asset(p, authorized));
            }
            let error = Error::new(
                7,
                "MirrorChyan 与同版本 GitHub 整包摘要不一致或缺少核验依据",
            );
            if source != Source::Auto {
                return Err(error);
            }
            warnings.push(error);
            return Ok(github);
        }
        if source == Source::Mirrorchyan {
            return Err(Error::new(11, "使用 MirrorChyan 下载需要 CDK"));
        }
        self.by_tag(p, &r.tag)
            .map_err(|e| fallback_error(e, warnings))
    }

    /// 复用已经授权的镜像资产，不会重新请求签名下载链接。
    pub fn confirmed_mirror(&self, p: &Project, r: &Release) -> Result<Option<Asset>> {
        if r.source != Source::Mirrorchyan || r.assets.is_empty() {
            return Ok(None);
        }
        let confirmed = self.resolve(
            p,
            r.clone(),
            Source::Mirrorchyan,
            Channel::Stable,
            "",
            &mut Vec::new(),
        )?;
        Ok(Some(confirmed.select(None)?.clone()))
    }

    /// 将已通过同版核验的镜像包绑定到当前客户端和架构。
    fn bind_mirror_asset(p: &Project, mut release: Release) -> Release {
        if let Some(asset) = release.assets.first_mut() {
            asset.repo = "MirrorChyan".into();
            asset.client = p.client.clone();
            asset.architecture = p.architecture.clone();
        }
        release
    }

    /// 返回指定标签的全部 GitHub 包体，供手动选包页展示。
    pub fn manual_assets(&self, p: &Project, tag: &str) -> Result<Vec<Asset>> {
        let repos = if p.adapted && p.project.eq_ignore_ascii_case("m9a") {
            vec!["MAA1999/M9A".to_owned(), "MAA1999/m9a-cli".to_owned()]
        } else {
            vec![p.repo.clone()]
        };
        let mut assets = Vec::new();
        for repo in repos.into_iter().filter(|repo| !repo.is_empty()) {
            let mut project = p.clone();
            project.repo = repo;
            match self.github_by_tag(&project, tag) {
                Ok(mut release) => {
                    self.classify_assets(&project, &mut release);
                    assets.extend(release.assets);
                }
                Err(error) if error.http_status == Some(404) => {}
                Err(error) => return Err(error),
            }
        }
        for a in &mut assets {
            if a.reason.is_none() && a.sha256.is_none() {
                a.reason = Some("缺少 SHA-256".into());
            }
        }
        Ok(assets)
    }
}
