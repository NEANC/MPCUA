use super::*;
use std::{io::BufRead, net::TcpListener, sync::Mutex};

/// 模拟 Range 请求与镜像单连接，检查实际输出数据和摘要错误。
#[test]
fn transfer_modes() {
    for single in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/secret", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for _ in 0..if single { 1 } else { 2 } {
                let (mut c, _) = listener.accept().unwrap();
                let request: Vec<_> = std::io::BufReader::new(&c)
                    .lines()
                    .map_while(std::result::Result::ok)
                    .take_while(|l| !l.is_empty())
                    .collect();
                let headers = request.join("\n").to_ascii_lowercase();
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
                proxy: Some(String::new()),
                ..Default::default()
            },
            true,
        )
        .unwrap();
        let read = Mutex::new(0);
        transfer(
            &client,
            &url,
            Some(8),
            if single { 1 } else { 2 },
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
