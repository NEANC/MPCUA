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
    /// 查询和授权共享接口，禁止重定向和重复申请签名链接。
    fn mirror_get(&self, p: &Project, channel: Channel, key: &str) -> Result<Value> {
        if !p.mirror_enabled {
            return Err(Error::new(4, p.mirror_status()));
        }
        let rid = p
            .rid
            .as_deref()
            .ok_or_else(|| Error::new(4, "项目未声明镜像资源"))?;
        let mut request = self
            .mirror_client
            .get(format!("{}/api/resources/{rid}/latest", self.mirror))
            .query(&[
                ("user_agent", "MaaAshArmsUpdater"),
                ("channel", channel.name()),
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

    /// 空 CDK 时只读取版本和更新说明，授权时必须是有 SHA-256 的 HTTPS 完整包。
    pub(super) fn mirror_release(
        &self,
        p: &Project,
        channel: Channel,
        key: &str,
    ) -> Result<Release> {
        let data = self.mirror_get(p, channel, key)?;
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
            let url = data["url"].as_str().unwrap_or_default();
            let hash = data["sha256"].as_str().and_then(digest);
            let size = data["filesize"].as_u64();
            if data["update_type"] != "full"
                || !valid_url(url)
                || hash.is_none()
                || (!data["filesize"].is_null() && size.unwrap_or_default() == 0)
            {
                return Err(Error::new(
                    7,
                    "MirrorChyan 需要有效的 HTTPS 整包、文件大小和 SHA-256",
                ));
            }
            r.expires = data["cdk_expired_time"].as_i64();
            r.assets.push(Asset {
                name: "MirrorChyan.zip".into(),
                size,
                sha256: hash,
                url: url.to_owned(),
                api_url: None,
            });
        }
        Ok(r)
    }

    /// 用户确认输入或手动刷新后查询一次有效期，丢弃返回的下载地址。
    pub fn check_cdk(&self, p: &Project, channel: Channel, key: &str) -> Result<Option<i64>> {
        if key.is_empty() {
            return Err(Error::new(11, "请先提供本次使用的 CDK"));
        }
        Ok(self.mirror_get(p, channel, key)?["cdk_expired_time"].as_i64())
    }
}
