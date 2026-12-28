use super::Catalog;
use crate::{Error, Project, Result, install, provider::Settings};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Duration, Utc};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::Read,
    path::Path,
    time::{Duration as StdDuration, Instant},
};

const RAW: &str = "https://raw.githubusercontent.com/NEANC/MPCUA/compat/v1/rules.json";
const CDN: &str = "https://cdn.jsdelivr.net/gh/NEANC/MPCUA@compat/v1/rules.json";
const LIMIT: usize = 512 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshMode {
    Offline,
    ReadOnly,
    Writable,
    ForceReadOnly,
    ForceWritable,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signature: String,
}

/// 只缓存一份签名正文，只有正文一致的来源才能共享快照。
#[derive(Debug, Default, Deserialize, Serialize)]
struct Cache {
    envelope: String,
    etags: BTreeMap<String, String>,
    checked_at: Option<DateTime<Utc>>,
}

/// 先验签，再解析快照。过期记录仍可用来阻止回退。
fn authenticate(bytes: &[u8], key: &VerifyingKey) -> Result<Catalog> {
    if bytes.len() > LIMIT {
        return Err(Error::new(4, "兼容规则响应超过大小限制"));
    }
    let envelope: Envelope =
        serde_json::from_slice(bytes).map_err(|_| Error::new(4, "兼容规则签名封装无效"))?;
    let payload = STANDARD
        .decode(envelope.payload)
        .map_err(|_| Error::new(4, "兼容规则正文编码无效"))?;
    let signature = STANDARD
        .decode(envelope.signature)
        .map_err(|_| Error::new(4, "兼容规则签名编码无效"))?;
    let signature =
        Signature::from_slice(&signature).map_err(|_| Error::new(4, "兼容规则签名长度无效"))?;
    key.verify_strict(&payload, &signature)
        .map_err(|_| Error::new(4, "兼容规则签名验证失败"))?;
    Catalog::parse(&payload)
}

/// 仅供发布时比较旧修订，不能用来为下载授权。
pub fn verify_history(envelope: &[u8]) -> Result<Catalog> {
    authenticate(envelope, &production_key()?)
}

/// 验证签名、正文和有效期。
fn verify(envelope: &[u8], key: &VerifyingKey, now: DateTime<Utc>) -> Result<Catalog> {
    let catalog = authenticate(envelope, key)?;
    if catalog.expires <= now {
        return Err(Error::new(4, "兼容规则已过期，请发布更高修订"));
    }
    Ok(catalog)
}

/// 使用内置公钥复核发布物。
pub fn verify_published(envelope: &[u8]) -> Result<Catalog> {
    verify(envelope, &production_key()?, Utc::now())
}

/// 从程序资源解析固定的签名公钥。
fn production_key() -> Result<VerifyingKey> {
    VerifyingKey::from_bytes(include_bytes!("public-key.bin"))
        .map_err(|_| Error::new(4, "程序内置兼容规则公钥无效"))
}

/// 找到已确认安装状态目录中的兼容缓存。
fn cache_file(root: &Path) -> Result<Option<std::path::PathBuf>> {
    let Some(state) = install::state_dir(root)? else {
        return Ok(None);
    };
    let dir = state.join("cache");
    if !install::regular(&dir)? {
        return Ok(None);
    }
    let path = dir.join("compatibility.json");
    if install::regular(&path)? {
        Ok(Some(path))
    } else {
        Ok(None)
    }
}

/// 安全读取现存缓存，缺失时返回空状态。
fn read_cache(root: &Path) -> Result<Option<Cache>> {
    cache_file(root)?.map(|path| read_record(&path)).transpose()
}

/// 对本地 JSON 也限长，额外空间只供转义字符及两站的条件请求头使用。
fn read_record(path: &Path) -> Result<Cache> {
    let mut bytes = Vec::new();
    let limit = LIMIT * 2;
    std::fs::File::open(path)
        .and_then(|f| f.take(limit as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| Error::new(4, "兼容规则缓存读取失败"))?;
    if bytes.len() > limit {
        return Err(Error::new(4, "兼容规则缓存过大"));
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::new(4, "兼容规则缓存损坏"))
}

/// 只比较可信正文，忽略未签名的本地修订号声明。
fn compatible(current: &Catalog, candidate: &Catalog) -> bool {
    candidate.revision > current.revision
        || (candidate.revision == current.revision && candidate.digest == current.digest)
}

impl Catalog {
    /// 按操作类型加载规则，内置公钥和来源不接受项目覆盖。
    pub fn load_for(p: &Project, settings: &Settings, mode: RefreshMode) -> Result<Self> {
        Self::load_from_sources(p, settings, mode, &[RAW, CDN], &production_key()?)
    }

    /// 缓存损坏时仍可查版，但只有新验签的快照才可恢复选包。
    fn load_from_sources(
        p: &Project,
        settings: &Settings,
        mode: RefreshMode,
        sources: &[&str],
        key: &VerifyingKey,
    ) -> Result<Self> {
        let now = Utc::now();
        let mut current = Self::builtin();
        let mut cache = Cache::default();
        let mut damaged = false;
        match read_cache(&p.root) {
            Ok(Some(record)) => match authenticate(record.envelope.as_bytes(), key) {
                Ok(snapshot) if compatible(&current, &snapshot) => {
                    current = snapshot;
                    cache = record;
                }
                Ok(snapshot) if snapshot.revision < current.revision => (),
                _ => damaged = true,
            },
            Ok(None) => (),
            Err(_) => damaged = true,
        }
        if damaged {
            current.expires = DateTime::<Utc>::MIN_UTC;
        }
        let fresh = cache
            .checked_at
            .is_some_and(|t| t <= now && now - t < Duration::hours(6))
            && current.expires - now > Duration::hours(6);
        if mode == RefreshMode::Offline
            || (fresh && matches!(mode, RefreshMode::ReadOnly | RefreshMode::Writable))
        {
            current.from_cache = fresh;
            return Ok(current);
        }

        // 仅已过期的更高修订也提高最低版本，避免从滞后的备用站恢复旧许可。
        let deadline = Instant::now() + StdDuration::from_secs(3);
        let mut updated = false;
        for &origin in sources {
            let Some((body, etag)) = fetch(origin, settings, &cache, deadline) else {
                continue;
            };
            let Ok(next) = authenticate(body.as_bytes(), key) else {
                continue;
            };
            if !compatible(&current, &next) {
                continue;
            }
            if next.digest != current.digest {
                cache.etags.clear();
            }
            cache.etags.remove(origin);
            if let Some(etag) = etag {
                cache.etags.insert(origin.into(), etag);
            }
            cache.envelope = body;
            cache.checked_at = Some(now);
            current = next;
            updated = true;
            if current.expires > Utc::now() {
                break;
            }
        }
        if updated && matches!(mode, RefreshMode::Writable | RefreshMode::ForceWritable) {
            // 网络完成后再拿锁，禁止覆盖等待期间写入的更新修订。
            let mut concurrent = None;
            let _ = install::save_compat_cache(&p.root, &cache, |path| {
                if let Ok(record) = read_record(path)
                    && let Ok(newer) = authenticate(record.envelope.as_bytes(), key)
                    && !compatible(&newer, &current)
                {
                    concurrent = Some(newer);
                    return Err(Error::new(4, "其他会话已刷新兼容规则"));
                }
                Ok(())
            });
            if let Some(newer) = concurrent {
                return Ok(newer);
            }
        }
        Ok(current)
    }
}

/// 规则只访问固定站点，不跟随跳转。仅 Raw 复用 GitHub 代理。
fn fetch(
    origin: &str,
    settings: &Settings,
    cache: &Cache,
    deadline: Instant,
) -> Option<(String, Option<String>)> {
    let mut builder = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("MaaUpdater/", env!("CARGO_PKG_VERSION")));
    builder = match (origin, settings.proxy.as_deref()) {
        (RAW, None) => builder,
        (RAW, Some(proxy)) if !proxy.is_empty() => {
            builder.proxy(crate::provider::validate_proxy(proxy).ok()?)
        }
        _ => builder.no_proxy(),
    };
    let client = builder.build().ok()?;
    let remaining = deadline.checked_duration_since(Instant::now())?;
    let mut request = client
        .get(origin)
        .timeout(remaining.min(StdDuration::from_millis(1450)));
    let etag = cache.etags.get(origin);
    if let Some(etag) = etag {
        request = request.header(reqwest::header::IF_NONE_MATCH, etag);
    }
    let response = request.send().ok()?;
    if response.status() == reqwest::StatusCode::NOT_MODIFIED {
        return Some((cache.envelope.clone(), Some(etag?.clone())));
    }
    if response.status() != reqwest::StatusCode::OK
        || response.content_length().is_some_and(|n| n > LIMIT as u64)
    {
        return None;
    }
    let etag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.len() <= 512)
        .map(str::to_owned);
    let mut body = String::new();
    response
        .take(LIMIT as u64 + 1)
        .read_to_string(&mut body)
        .ok()?;
    (body.len() <= LIMIT).then_some((body, etag))
}

#[cfg(test)]
mod tests;
