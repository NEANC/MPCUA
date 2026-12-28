use super::*;
use crate::clean;

/// 保留 HTTP 和业务码，不回显授权响应中的隐私信息。
fn failure(status: u16, code: Option<i64>) -> Error {
    let hint = match code {
        Some(1) => "未分类业务错误",
        Some(1001) => "请求参数错误",
        Some(7001) => "CDK 已过期，请续费或更换",
        Some(7002) => "CDK 无效",
        Some(7003) => "今日下载额度已用完",
        Some(7004) => "CDK 不适用于此资源",
        Some(7005) => "CDK 已被封禁",
        Some(8001) => "当前资源、平台或频道无可用包",
        Some(8002) => "系统参数错误",
        Some(8003) => "架构参数错误",
        Some(8004) => "频道参数错误",
        Some(8009) => "测试 CDK 无下载权限",
        Some(n) if n < 0 => "服务内部异常",
        None | Some(0) => "HTTP 状态或响应数据异常",
        _ => "未知业务错误",
    };
    let detail = code.map(|c| format!("（{c}）")).unwrap_or_default();
    let mut e = Error::new(
        if matches!(code, Some(7001..=7005 | 8009)) {
            11
        } else {
            4
        },
        format!("MirrorChyan HTTP {status}{detail}，{hint}"),
    );
    e.business_code = code;
    e.http_status = Some(status);
    e
}

impl Provider {
    /// 保留未包含 CDK 或下载链接的更新日志行。
    fn startup_notes(note: &str, key: &str) -> String {
        note.lines()
            .filter(|line| {
                !line.contains(key) && !line.contains("http://") && !line.contains("https://")
            })
            .map(clean)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// 查询和授权共享接口，禁止重定向和重复申请签名链接。
    fn mirror_get(&self, p: &Project, channel: Channel, current: &str, key: &str) -> Result<Value> {
        if !p.mirror_enabled {
            return Err(Error::new(4, p.mirror_status()));
        }
        if self.catalog.mirror_route(p, None) == MirrorRoute::GithubOnly {
            return Err(Error::new(5, "当前客户端不适用此 MirrorChyan 资源"));
        }
        let rid = p
            .rid
            .as_deref()
            .ok_or_else(|| Error::new(4, "项目未声明镜像资源"))?;
        let mut request = self
            .mirror_client
            .get(format!("{}/api/resources/{rid}/latest", self.mirror))
            .query(&[
                ("user_agent", "MaaUpdater"),
                ("channel", channel.name()),
                ("current_version", current),
                ("cdk", key),
            ]);
        if p.multiplatform == Some(true) {
            request = request.query(&[("os", "windows"), ("arch", "amd64")])
        }
        let response = request.send().map_err(|e| {
            Error::new(
                4,
                if e.is_timeout() {
                    "MirrorChyan 请求超时"
                } else {
                    "MirrorChyan 网络请求失败"
                },
            )
        })?;
        let status = response.status().as_u16();
        let mut body: Value = response.json().map_err(|_| failure(status, None))?;
        let code = body["code"].as_i64();
        if !(200..300).contains(&status) || code != Some(0) || !body["data"].is_object() {
            return Err(failure(status, code));
        }
        Ok(body["data"].take())
    }

    /// 空 CDK 时只读取版本和更新说明，授权响应必须符合整包或增量包约定。
    pub(super) fn mirror_release(
        &self,
        p: &Project,
        channel: Channel,
        key: &str,
        startup: bool,
    ) -> Result<Release> {
        // 启动授权继续报告实际版本，普通授权仅在本地基线可信时请求增量。
        let current = if startup || key.is_empty() || crate::install::incremental_ready(p) {
            &p.current_version
        } else {
            ""
        };
        let data = self.mirror_get(p, channel, current, key)?;
        let tag = remote_tag(data["version_name"].as_str().unwrap_or_default())?;
        let mut r = Release {
            prerelease: !version::parse(&tag)?.pre.is_empty(),
            tag,
            source: Source::Mirrorchyan,
            notes: String::new(),
            assets: vec![],
            expires: None,
        };
        if !r.allowed(channel) {
            return Err(Error::new(4, "镜像返回了不属于当前频道的版本"));
        }
        if key.is_empty() {
            r.notes = clean(data["release_note"].as_str().unwrap_or_default());
        } else {
            r.expires = data["cdk_expired_time"].as_i64();
            let url = data["url"].as_str().unwrap_or_default();
            if startup {
                r.notes =
                    Self::startup_notes(data["release_note"].as_str().unwrap_or_default(), key);
                if !version::newer(&r.tag, &p.current_version)? {
                    return Ok(r);
                }
                if data["update_type"] != "incremental" && url.is_empty() {
                    return Ok(r);
                }
            }
            let hash = data["sha256"].as_str().and_then(digest);
            let size = data["filesize"].as_u64();
            let platform_ok = p.multiplatform != Some(true)
                || (data["os"]
                    .as_str()
                    .is_none_or(|v| matches!(v, "windows" | "win"))
                    && data["arch"]
                        .as_str()
                        .is_none_or(|v| matches!(v, "amd64" | "x64" | "x86_64")));
            let valid = platform_ok
                && valid_url(url)
                && hash.is_some()
                && (data["filesize"].is_null() || size.unwrap_or_default() > 0);
            if !valid || !matches!(data["update_type"].as_str(), Some("full" | "incremental")) {
                return Err(Error::new(
                    7,
                    "MirrorChyan 包型、平台、HTTPS 地址、文件大小或 SHA-256 无效",
                ));
            }
            // 标准响应不含起点，必须绑定到本次实际发送的 current_version。
            let incremental_from = if data["update_type"] == "incremental" {
                let from = match data.get("incremental_from") {
                    None => current,
                    Some(value) => value
                        .as_str()
                        .ok_or_else(|| Error::new(7, "镜像返回了无效的增量起始版本"))?,
                };
                Some(from.to_owned())
            } else {
                None
            };
            let reason = incremental_from.as_ref().and_then(|from| {
                (current.is_empty() || from != current || !crate::install::incremental_ready(p))
                    .then(|| "增量包缺少匹配的可信本地基线".into())
            });
            r.assets.push(Asset {
                repo: "MirrorChyan".into(),
                name: if incremental_from.is_some() {
                    "MirrorChyan.incremental.zip"
                } else {
                    "MirrorChyan.zip"
                }
                .into(),
                size,
                sha256: hash,
                client: None,
                architecture: Some("x64".into()),
                incremental_from,
                reason,
                url: url.to_owned(),
                api_url: None,
            });
        }
        Ok(r)
    }

    /// 先匿名取最新标签，再按同版本查有效期，避免旧版用户顺带申请下载地址。
    pub fn check_cdk(&self, p: &Project, channel: Channel, key: &str) -> Result<Option<i64>> {
        if key.is_empty() {
            return Err(Error::new(11, "请先提供本次使用的 CDK"));
        }
        let latest = self.mirror_release(p, channel, "", false)?;
        if self.catalog.mirror_route(p, Some(&latest.tag)) != MirrorRoute::Allowed {
            return Err(Error::new(
                5,
                "最新版本的镜像不适用于当前客户端，未发送 CDK",
            ));
        }
        let data = self.mirror_get(p, channel, &latest.tag, key)?;
        // 成功的查版响应必须含有可识别的版本，过期时间本身可以缺省。
        let tag = remote_tag(data["version_name"].as_str().unwrap_or_default())?;
        if self.catalog.mirror_route(p, Some(&tag)) != MirrorRoute::Allowed {
            return Err(Error::new(5, "查询期间镜像适用范围发生变化，请重新检查"));
        }
        Ok(data["cdk_expired_time"].as_i64())
    }
}
