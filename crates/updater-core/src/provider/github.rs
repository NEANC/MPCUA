use super::*;
use crate::clean;
use reqwest::blocking::Response;
use std::time::{SystemTime, UNIX_EPOCH};

/// 按 GitHub 的剩余额度、等待头和二级限流标记解释错误。
fn failure(response: Response) -> Error {
    let status = response.status().as_u16();
    let header = |name: &str| {
        response
            .headers()
            .get(name)?
            .to_str()
            .ok()?
            .parse::<u64>()
            .ok()
    };
    let exhausted = header("x-ratelimit-remaining") == Some(0);
    let reset = header("x-ratelimit-reset");
    let delay = header("retry-after");
    let mut wait = None;
    let hint = match status {
        400 => "请求参数错误，请核对仓库和版本",
        401 => "身份验证失败",
        403 | 429 => {
            let message = response
                .json::<Value>()
                .ok()
                .and_then(|v| v["message"].as_str().map(str::to_ascii_lowercase))
                .unwrap_or_default();
            let secondary =
                message.contains("secondary rate limit") || message.contains("abuse detection");
            let primary = exhausted || message.contains("api rate limit exceeded");
            if primary || secondary || status == 429 || delay.is_some() {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                wait = Some(
                    delay
                        .or_else(|| reset.filter(|_| exhausted).map(|s| s.saturating_sub(now)))
                        .filter(|s| *s > 0)
                        .unwrap_or(60),
                );
                if primary {
                    "API 请求额度已用完"
                } else if secondary {
                    "触发二级限流"
                } else {
                    "请求受到限流"
                }
            } else {
                "访问被拒绝，请检查仓库访问权限"
            }
        }
        404 => "未找到仓库或发布版本，请核对标签和权限。若刚发布，请等待同步",
        408 => "请求超时",
        410 => "资源已不可用",
        422 => "请求参数校验失败",
        451 => "因法律限制无法访问",
        500 => "服务内部错误",
        502 => "网关错误",
        503 => "服务暂时不可用",
        504 => "网关等待超时",
        _ => "未知响应状态",
    };
    let mut e = Error::new(4, format!("GitHub API HTTP {status}，{hint}"));
    e.http_status = Some(status);
    if let Some(w) = wait {
        e.retry_after = Some(w);
        e.message += &format!("，请至少等待 {w} 秒后重试")
    }
    e
}

/// 平台和架构按完整词匹配，避免把其他客户端、增量包或源码列入候选。
fn candidate(name: &str) -> bool {
    if name.contains(['/', '\\', ':']) || name.chars().any(char::is_control) {
        return false;
    }
    let lower = name
        .to_ascii_lowercase()
        .replace("x86_64", "x64")
        .replace("x86-64", "x64");
    let words: Vec<_> = lower.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    let has = |choices: &[&str]| choices.iter().any(|w| words.contains(w));
    lower.ends_with(".zip")
        && has(&["win", "windows", "win64"])
        && has(&["x64", "amd64", "win64"])
        && !has(&[
            "arm64",
            "aarch64",
            "x86",
            "linux",
            "macos",
            "android",
            "mfa",
            "mfaa",
            "mfaavalonia",
            "mxu",
            "gui",
            "source",
            "patch",
            "incremental",
            "delta",
            "symbols",
        ])
}

/// 只接受同一行内精确匹配的文件名与唯一摘要。
fn checksum(body: &str, name: &str) -> Option<String> {
    let mut matches = body
        .lines()
        .filter(|line| {
            line.match_indices(name).any(|(i, _)| {
                let boundary = |c: char| !c.is_alphanumeric() && !"-._".contains(c);
                line[..i].chars().next_back().is_none_or(boundary)
                    && line[i + name.len()..].chars().next().is_none_or(boundary)
            })
        })
        .filter_map(|line| {
            let mut hashes = line
                .split(|c: char| !c.is_ascii_hexdigit())
                .filter_map(digest);
            let h = hashes.next()?;
            hashes.next().is_none().then_some(h)
        });
    let first = matches.next()?;
    matches.all(|s| s == first).then_some(first)
}

/// 解析一条 GitHub 发布记录。缺摘要的版本仍可查看。
fn release(value: &Value, repo: &str) -> Result<Release> {
    if value["draft"] == true {
        return Err(Error::new(4, "指定版本为草稿"));
    }
    let tag = remote_tag(value["tag_name"].as_str().unwrap_or_default())?;
    let body = value["body"].as_str().unwrap_or_default();
    let mut assets = vec![];
    for a in value["assets"].as_array().into_iter().flatten() {
        let name = a["name"].as_str().unwrap_or_default();
        let url = a["browser_download_url"].as_str().unwrap_or_default();
        let matches = if repo == crate::project::ASH_ARMS_REPO {
            name == format!("MaaAshArms-win-x86_64-{tag}.zip")
        } else {
            candidate(name)
        };
        if !matches || !valid_url(url) {
            continue;
        }
        let hash = match a["digest"].as_str() {
            Some(v) if !v.is_empty() => v.strip_prefix("sha256:").and_then(digest),
            _ => checksum(body, name),
        };
        assets.push(Asset {
            name: name.to_owned(),
            incremental_from: None,
            size: a["size"].as_u64(),
            sha256: hash,
            url: url.to_owned(),
            api_url: a["id"]
                .as_u64()
                .map(|id| format!("https://api.github.com/repos/{repo}/releases/assets/{id}")),
        });
    }
    Ok(Release {
        prerelease: value["prerelease"] == true || !version::parse(&tag)?.pre.is_empty(),
        tag,
        source: Source::Github,
        notes: clean(body),
        assets,
        expires: None,
    })
}

impl Provider {
    /// 仅重试网络错误和临时状态，服务端消息不进入日志。
    fn github_get(&self, p: &Project, suffix: &str) -> Result<Value> {
        if p.repo.is_empty() {
            return Err(Error::new(4, "项目没有有效的 GitHub 仓库"));
        }
        let url = format!("{}/repos/{}/releases{suffix}", self.github, p.repo);
        for attempt in 1..=3 {
            match self.github_client.get(&url).send() {
                Ok(r) if r.status() == 200 => match r.bytes() {
                    Ok(data) => {
                        return serde_json::from_slice(&data)
                            .map_err(|_| Error::new(4, "GitHub API HTTP 200，响应不是有效 JSON"));
                    }
                    Err(_) if attempt == 3 => {
                        return Err(Error::new(4, "GitHub 响应读取超时或中断"));
                    }
                    Err(_) => std::thread::sleep(self.retry_delay),
                },
                Ok(r)
                    if attempt == 3
                        || !matches!(r.status().as_u16(), 408 | 500 | 502 | 503 | 504) =>
                {
                    return Err(failure(r));
                }
                Err(e) if attempt == 3 => {
                    return Err(Error::new(
                        4,
                        if e.is_timeout() {
                            "GitHub 请求超时"
                        } else {
                            "GitHub 网络请求失败，请检查代理"
                        },
                    ));
                }
                _ => std::thread::sleep(self.retry_delay),
            }
        }
        unreachable!()
    }

    /// 按原始记录计数判断是否翻页，过滤草稿或无效标签不会提前截断结果。
    fn github_page(&self, p: &Project, page: u32, limit: usize) -> Result<(Vec<Release>, bool)> {
        let value = self.github_get(p, &format!("?per_page={limit}&page={page}"))?;
        let rows = value
            .as_array()
            .ok_or_else(|| Error::new(4, "GitHub API HTTP 200，发布列表格式错误"))?;
        let releases = rows
            .iter()
            .filter_map(|row| release(row, &p.repo).ok())
            .collect();
        Ok((releases, rows.len() == limit))
    }

    /// 手动浏览每页最多显示 30 条记录。
    pub fn versions(&self, p: &Project, page: u32) -> Result<Vec<Release>> {
        self.versions_with_limit(p, page, 30)
    }

    /// 菜单按终端高度请求整页，前后翻页使用同一页长。
    pub fn versions_with_limit(
        &self,
        p: &Project,
        page: u32,
        limit: usize,
    ) -> Result<Vec<Release>> {
        Ok(self.github_page(p, page, limit.clamp(1, 30))?.0)
    }

    /// 正式频道优先使用 latest，预发布频道按版本优先级跨页比较。
    pub(super) fn github_latest(&self, p: &Project, channel: Channel) -> Result<Release> {
        let available = |r: &Release| {
            r.allowed(channel) && (p.repo != crate::project::ASH_ARMS_REPO || !r.assets.is_empty())
        };
        if channel == Channel::Stable {
            let r = release(&self.github_get(p, "/latest")?, &p.repo)?;
            if available(&r) {
                return Ok(r);
            }
        }
        let mut best: Option<Release> = None;
        for page in 1.. {
            let (releases, more) = self.github_page(p, page, 100)?;
            for r in releases.into_iter().filter(available) {
                if let Some(b) = &best
                    && !version::newer(&r.tag, &b.tag)?
                {
                    continue;
                }
                best = Some(r);
            }
            if !more {
                break;
            }
        }
        best.ok_or_else(|| Error::new(4, "GitHub 发布列表中没有该频道的有效版本"))
    }

    /// 指定标签必须与返回标签一致，不用最新版代替。
    pub fn by_tag(&self, p: &Project, tag: &str) -> Result<Release> {
        let expected = version::parse(tag).map_err(|_| Error::new(2, "无效的版本标签"))?;
        let row = match self.github_get(p, &format!("/tags/{tag}")) {
            Err(e) if e.http_status == Some(404) && !tag.starts_with(['v', 'V']) => {
                self.github_get(p, &format!("/tags/v{tag}"))?
            }
            result => result?,
        };
        let r = release(&row, &p.repo)?;
        if version::parse(&r.tag)? != expected {
            return Err(Error::new(7, "GitHub 返回的版本与指定标签不符"));
        }
        Ok(r)
    }
}
