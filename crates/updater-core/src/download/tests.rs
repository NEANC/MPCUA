use super::*;

/// 发布页连接失败后，原资产 API 以二进制请求响应，分段仍验证偏移。
#[test]
fn github_asset_api() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        for i in 0..3 {
            let (mut c, _) = listener.accept().unwrap();
            let request = std::io::BufReader::new(&c)
                .lines()
                .map_while(std::result::Result::ok)
                .take_while(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
                .to_ascii_lowercase();
            if i == 0 {
                assert!(request.starts_with("get /browser "));
                continue;
            }
            assert!(request.starts_with("get /api "));
            assert!(request.contains("accept: application/octet-stream"));
            let n = i - 1;
            assert!(request.contains(&format!("range: bytes={n}-{n}")));
            write!(c,"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {n}-{n}/2\r\nConnection: close\r\nContent-Length: 1\r\n\r\n{i}").unwrap();
        }
    });
    let d = tempfile::tempdir().unwrap();
    let asset = Asset {
        name: "test.zip".into(),
        incremental_from: None,
        size: Some(2),
        sha256: None,
        url: format!("http://{addr}/browser"),
        api_url: Some(format!("http://{addr}/api")),
    };
    let path = d.path().join("file");
    let c = client(
        &Settings {
            proxy: Some(String::new()),
            ..Default::default()
        },
        Source::Github,
        true,
    )
    .unwrap();
    transfer(&c, &asset, Source::Github, 2, &path, &|_| {}).unwrap();
    server.join().unwrap();
    assert_eq!(fs::read(path).unwrap(), b"12");
}
use std::{io::BufRead, net::TcpListener, sync::Mutex};

/// 授权地址失效后不重复请求，不向用户回显服务端原文或签名。
#[test]
fn mirror_download_failure() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut c, _) = listener.accept().unwrap();
        let headers = std::io::BufReader::new(&c)
            .lines()
            .map_while(std::result::Result::ok)
            .take_while(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!headers.to_lowercase().contains("range:"));
        let body = r#"{"code":7003,"msg":"private"}"#;
        write!(
            c,
            "HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    let dir = tempfile::tempdir().unwrap();
    let asset = Asset {
        name: "MirrorChyan.zip".into(),
        incremental_from: Some("v1".into()),
        size: Some(100),
        sha256: None,
        url: format!("http://{addr}/private"),
        api_url: None,
    };
    let c = client(&Settings::default(), Source::Mirrorchyan, true).unwrap();
    let e = transfer(
        &c,
        &asset,
        Source::Mirrorchyan,
        32,
        &dir.path().join("x"),
        &|_| {},
    )
    .unwrap_err();
    server.join().unwrap();
    assert_eq!(e.http_status, Some(403));
    assert_eq!(e.business_code, Some(7003));
    assert!(!e.message.contains("private"));
}

/// 模拟 Range 请求与镜像单连接，检查实际输出数据和摘要错误。
#[test]
fn transfer_modes() {
    for single in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let local = format!("http://{}", listener.local_addr().unwrap());
        let (source, url, proxy) = if single {
            (
                Source::Mirrorchyan,
                format!("{local}/secret"),
                "http://127.0.0.1:1".into(),
            )
        } else {
            (Source::Github, "http://github.invalid/asset".into(), local)
        };
        let server = std::thread::spawn(move || {
            for _ in 0..if single { 1 } else { 2 } {
                let (mut c, _) = listener.accept().unwrap();
                let request: Vec<_> = std::io::BufReader::new(&c)
                    .lines()
                    .map_while(std::result::Result::ok)
                    .take_while(|l| !l.is_empty())
                    .collect();
                let headers = request.join("\n").to_ascii_lowercase();
                if !single {
                    assert!(headers.starts_with("get http://github.invalid/asset "));
                }
                let (status, body) = if single {
                    assert!(!headers.contains("range:"));
                    ("200 OK", "abcdefgh")
                } else if headers.contains("range: bytes=0-3") {
                    ("206 Partial Content\r\nContent-Range: bytes 0-3/8", "abcd")
                } else {
                    assert!(headers.contains("range: bytes=4-7"));
                    ("206 Partial Content\r\nContent-Range: bytes 4-7/8", "efgh")
                };
                write!(
                    c,
                    "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("one.zip");
        let client = client(
            &Settings {
                proxy: Some(proxy),
                ..Default::default()
            },
            source,
            true,
        )
        .unwrap();
        let read = Mutex::new(0);
        transfer(
            &client,
            &Asset {
                name: "test.zip".into(),
                incremental_from: None,
                size: Some(8),
                sha256: None,
                url,
                api_url: None,
            },
            source,
            2,
            &path,
            &|bytes| *read.lock().unwrap() += bytes,
        )
        .unwrap();
        server.join().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"abcdefgh");
        assert_eq!(*read.lock().unwrap(), 8);
        assert!(verify(&path, &format!("{:x}", Sha256::digest(b"abcdefgh"))).is_ok());
        assert_eq!(verify(&path, &"0".repeat(64)).unwrap_err().code, 7);
    }
}
