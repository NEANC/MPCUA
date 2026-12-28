use super::*;
use crate::{Project, provider::Settings};
use chrono::Duration;
use ed25519_dalek::{Signer, SigningKey};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
};

/// 固定测试签名密钥，避免测试依赖随机数。
fn signing_key() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

/// 为指定正文构造标准 Base64 签名封装。
fn signed(payload: &[u8], key: &SigningKey) -> Vec<u8> {
    serde_json::to_vec(&Envelope {
        payload: STANDARD.encode(payload),
        signature: STANDARD.encode(key.sign(payload).to_bytes()),
    })
    .unwrap()
}

/// 构造最小合法目录正文并固定修订和期限。
fn catalog_payload(revision: u64, expires: chrono::DateTime<chrono::Utc>) -> Vec<u8> {
    serde_json::json!({
        "schema": 1,
        "revision": revision,
        "expires": expires,
        "projects": [{"repo":"org/demo","project":"Demo"}]
    })
    .to_string()
    .into_bytes()
}

/// 构造不需要磁盘安装内容的项目输入。
fn project(root: &std::path::Path) -> Project {
    Project {
        root: root.to_owned(),
        interface_version: 1,
        project: "test".into(),
        label: String::new(),
        current_version: "1.0.0".into(),
        declared_repo: "a/b".into(),
        repo: "a/b".into(),
        entry: None,
        client: None,
        architecture: None,
        reason: None,
        cli_paths: vec![],
        adapted: false,
        rid: None,
        multiplatform: None,
        mirror_enabled: false,
    }
}

/// 修改已签正文后应因签名不匹配而失败。
#[test]
fn tamper_is_rejected() {
    let now = chrono::Utc::now();
    let payload = catalog_payload(1, now + Duration::hours(1));
    let mut envelope: serde_json::Value =
        serde_json::from_slice(&signed(&payload, &signing_key())).unwrap();
    envelope["payload"] = STANDARD
        .encode(catalog_payload(2, now + Duration::hours(1)))
        .into();
    assert!(
        verify(
            &serde_json::to_vec(&envelope).unwrap(),
            &signing_key().verifying_key(),
            now
        )
        .is_err()
    );
}

/// 超过 512 KiB 的签名封装不应被接收。
#[test]
fn envelope_is_bounded() {
    let now = Utc::now();
    let key = signing_key();
    let mut bytes = signed(&catalog_payload(3, now + Duration::hours(1)), &key);
    bytes.resize(LIMIT + 1, b' ');
    assert!(verify(&bytes, &key.verifying_key(), now).is_err());
}

/// 后台单次 HTTP 响应，返回原始请求便于检查代理与条件头。
fn serve(status: u16, body: Vec<u8>) -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/rules", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut bytes = [0; 4096];
        let n = stream.read(&mut bytes).unwrap();
        write!(stream,"HTTP/1.1 {status} Test\r\nETag: tag{status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
        stream.write_all(&body).unwrap();
        String::from_utf8_lossy(&bytes[..n]).to_ascii_lowercase()
    });
    (url, handle)
}

/// 只向模拟来源加载，测试公钥不进入正式构建。
fn load(p: &Project, mode: RefreshMode, urls: &[&str]) -> Catalog {
    Catalog::load_from_sources(
        p,
        &Settings::default(),
        mode,
        urls,
        &signing_key().verifying_key(),
    )
    .unwrap()
}

/// 从缓存恢复后仍拒绝旧修订、同号异文以及无效签名。
#[test]
fn stale_cdn_cannot_downgrade() {
    let root = tempfile::tempdir().unwrap();
    let p = project(root.path());
    let key = signing_key();
    let future = Utc::now() + Duration::days(1);
    let (url, server) = serve(200, signed(&catalog_payload(5, future), &key));
    let first = load(&p, RefreshMode::Writable, &[&url]);
    assert_eq!(first.revision, 5);
    let request = server.join().unwrap();
    assert!(request.starts_with("get /rules http/1.1"));
    assert!(
        !request.contains("cdk") && !request.contains("authorization") && !request.contains("a/b")
    );
    let (raw, r) = serve(
        200,
        signed(&catalog_payload(5, future + Duration::days(1)), &key),
    );
    let (cdn, c) = serve(200, signed(&catalog_payload(4, future), &key));
    let latest = load(&p, RefreshMode::ForceWritable, &[&raw, &cdn]);
    r.join().unwrap();
    c.join().unwrap();
    assert_eq!(latest.digest, first.digest);
    assert!(load(&p, RefreshMode::ReadOnly, &[]).from_cache);
    assert_eq!(load(&p, RefreshMode::Offline, &[]).digest, first.digest);
}

/// 每个来源只发送自身的 ETag，304 只复用与该来源绑定的正文。
#[test]
fn etag_is_per_origin() {
    let (raw, r) = serve(503, vec![]);
    let (cdn, c) = serve(304, vec![]);
    let cache = Cache {
        etags: BTreeMap::from([
            (raw.clone(), "raw-tag".into()),
            (cdn.clone(), "cdn-tag".into()),
        ]),
        envelope: "envelope".into(),
        checked_at: None,
    };
    let deadline = Instant::now() + StdDuration::from_secs(3);
    assert!(fetch(&raw, &Settings::default(), &cache, deadline).is_none());
    assert_eq!(
        fetch(&cdn, &Settings::default(), &cache, deadline)
            .unwrap()
            .0,
        "envelope"
    );
    assert!(r.join().unwrap().contains("if-none-match: raw-tag"));
    assert!(c.join().unwrap().contains("if-none-match: cdn-tag"));
}

/// 过期修订继续限制较旧的许可，304 和降级响应都不能恢复下载。
#[test]
fn expired_304_is_unusable() {
    let root = tempfile::tempdir().unwrap();
    let p = project(root.path());
    let key = signing_key();
    let (raw, r) = serve(
        200,
        signed(&catalog_payload(6, Utc::now() - Duration::hours(1)), &key),
    );
    let (cdn, c) = serve(
        200,
        signed(&catalog_payload(5, Utc::now() + Duration::days(1)), &key),
    );
    let rules = load(&p, RefreshMode::Writable, &[&raw, &cdn]);
    r.join().unwrap();
    c.join().unwrap();
    assert!(rules.expires <= Utc::now());
    assert_eq!(rules.revision, 6);
    let mut cache = read_cache(&p.root).unwrap().unwrap();
    let (url, server) = serve(304, vec![]);
    cache.etags.insert(url.clone(), "same".into());
    install::save_compat_cache(&p.root, &cache, |_| Ok(())).unwrap();
    let refreshed = load(&p, RefreshMode::Writable, &[&url]);
    assert!(server.join().unwrap().contains("if-none-match: same"));
    assert!(refreshed.expires <= Utc::now());
    assert_eq!(load(&p, RefreshMode::Offline, &[]).revision, 6);
}

/// 只读模式验证新规则但不创建状态目录，旧状态目录也不会被刷新迁移。
#[test]
fn readonly_does_not_migrate() {
    let root = tempfile::tempdir().unwrap();
    let p = project(root.path());
    let bytes = signed(
        &catalog_payload(3, Utc::now() + Duration::days(2)),
        &signing_key(),
    );
    let (url, server) = serve(200, bytes.clone());
    assert_eq!(load(&p, RefreshMode::ReadOnly, &[&url]).revision, 3);
    server.join().unwrap();
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    let legacy = p.root.join(".maa-updater");
    std::fs::create_dir(&legacy).unwrap();
    std::fs::write(legacy.join("v3.lock"), b"").unwrap();
    let (url, server) = serve(200, bytes);
    assert_eq!(load(&p, RefreshMode::Writable, &[&url]).revision, 3);
    server.join().unwrap();
    assert!(!p.root.join(".mpcua").exists());
    assert!(!legacy.join("cache").exists());
}

/// 本地损坏不会静默恢复内置授权，成功刷新后可正常使用。
#[test]
fn damaged_cache_requires_refresh() {
    let root = tempfile::tempdir().unwrap();
    let p = project(root.path());
    assert!(load(&p, RefreshMode::Offline, &[]).is_builtin());
    install::save_compat_cache(&p.root, &Cache::default(), |_| Ok(())).unwrap();
    assert!(load(&p, RefreshMode::Offline, &[]).expires < Utc::now());
    let (url, server) = serve(
        200,
        signed(
            &catalog_payload(4, Utc::now() + Duration::days(1)),
            &signing_key(),
        ),
    );
    assert_eq!(load(&p, RefreshMode::Writable, &[&url]).revision, 4);
    server.join().unwrap();
    assert_eq!(load(&p, RefreshMode::Offline, &[]).revision, 4);
}

/// 本地封装即使 JSON 结构正确也不能绕过读取大小上限。
#[test]
fn oversized_cache_is_damaged() {
    let root = tempfile::tempdir().unwrap();
    let p = project(root.path());
    let cache = Cache {
        envelope: "x".repeat(LIMIT * 3),
        ..Default::default()
    };
    install::save_compat_cache(&p.root, &cache, |_| Ok(())).unwrap();
    assert!(read_cache(&p.root).is_err());
}
