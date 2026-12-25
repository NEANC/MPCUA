//! 下载目标由事务目录提供，签名 URL 不进入错误和输出。
#[cfg(test)]
mod tests;
use crate::{
    Error, Result,
    provider::{Asset, Settings, Source, client},
};
use reqwest::{
    blocking::Client,
    header::{CONTENT_RANGE, RANGE},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    thread,
};

/// 输出增量字节数，固定长度响应不允许截断或超出预期。
fn part(
    client: &Client,
    asset: &Asset,
    source: Source,
    url: &str,
    path: &Path,
    range: Option<(u64, u64, u64)>,
    notify: &(impl Fn(u64) + Sync),
) -> Result<Option<reqwest::Url>> {
    let send = |address: &str| {
        let mut request = client
            .get(address)
            .header(reqwest::header::ACCEPT, "application/octet-stream");
        if let Some((start, end, _)) = range {
            request = request.header(RANGE, format!("bytes={start}-{end}"))
        }
        request.send()
    };
    let network = || Error::new(6, "下载连接中断或超时");
    let disk = || Error::new(6, "写入下载缓存失败，请检查磁盘空间");
    // 发布页无法连接时只尝试同一 GitHub 资产 ID，不重新选包或申请镜像授权。
    let mut response = match send(url) {
        Err(_)
            if url == asset.url
                && let Some(api) = &asset.api_url =>
        {
            send(api)
        }
        result => result,
    }
    .map_err(|_| network())?;
    let status = response.status().as_u16();
    if source == Source::Mirrorchyan
        && (status != 200
            || response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .is_some_and(|v| v.as_bytes().starts_with(b"application/json")))
    {
        let code = serde_json::from_reader::<_, serde_json::Value>(response.take(16384))
            .ok()
            .and_then(|body| body["code"].as_i64());
        let mut err = crate::provider::mirror_failure(status, code);
        if err.code != 11 {
            err.message.push_str("，请重新检查更新以获取新链接");
        }
        return Err(err);
    }
    let (start, limit, partial) = match (status, range) {
        (206, Some((a, b, n)))
            if response
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                == Some(&format!("bytes {a}-{b}/{n}")) =>
        {
            (a, Some(b - a + 1), true)
        }
        (200, None | Some((0, _, _))) => (0, asset.size.or(response.content_length()), false),
        (status, _) => {
            let mut e = Error::new(6, format!("下载响应异常，HTTP {status}"));
            e.http_status = Some(status);
            return Err(e);
        }
    };
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(|_| disk())?;
    file.seek(SeekFrom::Start(start)).map_err(|_| disk())?;
    let mut buf = [0; 65536];
    let mut received = 0;
    loop {
        let len = response.read(&mut buf).map_err(|_| network())?;
        if len == 0 {
            break;
        }
        received += len as u64;
        if limit.is_some_and(|n| received > n) {
            return Err(Error::new(7, "下载超出预期大小"));
        }
        file.write_all(&buf[..len]).map_err(|_| disk())?;
        notify(len as u64);
    }
    if limit.is_some_and(|n| n != received) {
        return Err(Error::new(7, "下载文件长度不符"));
    }
    Ok(partial.then(|| response.url().clone()))
}

/// 首段同时探测 Range 支持。服务器返回全量 200 时复用该响应。
fn transfer(
    client: &Client,
    asset: &Asset,
    source: Source,
    threads: u8,
    path: &Path,
    notify: &(impl Fn(u64) + Sync),
) -> Result<()> {
    File::create_new(path).map_err(|_| Error::new(6, "无法创建下载缓存"))?;
    let workers = u64::from(threads.clamp(1, 32));
    if let Some(n) = asset
        .size
        .filter(|n| source == Source::Github && workers > 1 && *n >= workers)
    {
        let width = n.div_ceil(workers);
        if let Some(resolved) = part(
            client,
            asset,
            source,
            &asset.url,
            path,
            Some((0, width - 1, n)),
            notify,
        )? {
            let url = resolved.as_str();
            thread::scope(|scope| {
                let mut handles = vec![];
                for i in 1..n.div_ceil(width) {
                    let range = Some((i * width, (i * width).saturating_add(width).min(n) - 1, n));
                    handles.push(
                        scope.spawn(move || part(client, asset, source, url, path, range, notify)),
                    );
                }
                for h in handles {
                    h.join().map_err(|_| Error::new(6, "下载线程意外退出"))??;
                }
                Ok::<_, Error>(())
            })?;
        }
    } else {
        part(client, asset, source, &asset.url, path, None, notify)?;
    }
    Ok(())
}

/// 流式计算摘要供安装、备份和恢复复用。
pub(crate) fn hash(path: &Path) -> io::Result<String> {
    let mut reader = File::open(path)?;
    let mut sha = Sha256::new();
    io::copy(&mut reader, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

/// 比较受信任的 SHA-256。
pub fn verify(path: &Path, expected: &str) -> Result<()> {
    if hash(path).is_ok_and(|actual| actual.eq_ignore_ascii_case(expected)) {
        Ok(())
    } else {
        Err(Error::new(7, "SHA-256 校验失败，安装已停止"))
    }
}

/// 执行一次已授权的下载，不重复获取下载链接。
pub fn fetch(
    asset: &Asset,
    source: Source,
    settings: &Settings,
    path: &Path,
    notify: &(impl Fn(u64) + Sync),
) -> Result<()> {
    asset.checked_hash()?;
    transfer(
        &client(settings, source, true)?,
        asset,
        source,
        settings.threads,
        path,
        notify,
    )
}
