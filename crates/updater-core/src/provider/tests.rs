use super::*;

/// GitHub 在构建期间可能先上传其他架构，只自动选择已有 x64 整包的版本。
#[test]
fn ash_arms_pending_assets() {
    let mut project = demo();
    project.repo = "melancholyFishAndWater/MaaAshArms".into();
    let incomplete = json!({"tag_name":"v3","assets":[{"name":"MaaAshArms-win-aarch64-v3.zip","browser_download_url":"https://github.com/arm"}]});
    let previous = json!({"tag_name":"v2","assets":[{"name":"MaaAshArms-win-x86_64-v2.zip","browser_download_url":"https://github.com/x64"}]});
    let (api, _) = server(vec![
        (200, "", json!([incomplete, previous])),
        (200, "", incomplete.clone()),
        (200, "", json!([incomplete, previous])),
        (200, "", incomplete),
    ]);
    for channel in [Channel::Beta, Channel::Stable] {
        let r = api
            .check(&project, Source::Github, channel, &mut vec![])
            .unwrap();
        assert_eq!(r.tag, "v2");
        assert_eq!(r.select(None).unwrap().name, "MaaAshArms-win-x86_64-v2.zip");
    }
    assert!(api.by_tag(&project, "v3").unwrap().select(None).is_err());
}

/// 实测未压缩的发布列表会超过查询超时，验证客户端能协商并解析 gzip。
#[test]
fn compressed_releases() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut api = Provider::new(&Settings {
        proxy: Some(String::new()),
        ..Default::default()
    })
    .unwrap();
    api.github = format!("http://{}", listener.local_addr().unwrap());
    let request = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let headers = BufReader::new(&stream)
            .lines()
            .map_while(std::result::Result::ok)
            .take_while(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
            .to_lowercase();
        // gzip 压缩后的 [{"tag_name":"v3"}]。
        let bytes = [
            31, 139, 8, 0, 0, 0, 0, 0, 2, 10, 139, 174, 86, 42, 73, 76, 143, 207, 75, 204, 77, 85,
            178, 82, 42, 51, 86, 170, 141, 5, 0, 209, 26, 147, 104, 19, 0, 0, 0,
        ];
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",bytes.len()).unwrap();
        stream.write_all(&bytes).unwrap();
        headers
    });
    let rows = api.versions(&demo(), 1).unwrap();
    assert_eq!(rows[0].tag, "v3");
    assert!(request.join().unwrap().contains("accept-encoding: gzip"));
}

/// 检测时 CDK 为空。无密钥时只选原标签的 Windows x64 整包。
#[test]
fn ash_arms_sources() {
    let mut project = demo();
    project.repo = "melancholyFishAndWater/MaaAshArms".into();
    project.rid = Some("MaaAshArms".into());
    project.entry = Some("MaaAshArms.exe");
    let tag = "v1.0.0-beta.112";
    let name = "MaaAshArms-win-x86_64-v1.0.0-beta.112.zip";
    let assets = [
        name, "MaaAshArms-win-aarch64-v1.0.0-beta.112.zip",
        "MaaAshArms-win-x86_64-v1.0.0-beta.111.zip", "Other-win-x86_64-v1.0.0-beta.112.zip",
        "MaaAshArms-win-x86_64-v1.0.0-beta.112-PiCLI.zip",
        "MaaAshArms-win-x86_64-v1.0.0-beta.112-incremental.zip",
    ].map(|n| json!({"name":n,"browser_download_url":format!("https://github.com/{n}"),"digest":format!("sha256:{}","b".repeat(64))}));
    let (api, sent) = server(vec![
        (200, "", json!({"code":0,"data":{"version_name":tag}})),
        (
            200,
            "",
            json!({"tag_name":tag,"prerelease":true,"assets":assets}),
        ),
    ]);
    let mut warnings = vec![];
    let channel = Settings::default().channel;
    let r = api
        .check(&project, Source::Auto, channel, &mut warnings)
        .unwrap();
    assert_eq!(r.source, Source::Mirrorchyan);
    let r = api
        .resolve(&project, r, Source::Auto, channel, "", &mut warnings)
        .unwrap();
    assert_eq!(r.select(None).unwrap().name, name);
    assert_eq!(r.source, Source::Github);
    assert!(!r.select(None).unwrap().is_incremental());
    let requests = sent.lock().unwrap();
    assert_eq!(requests.len(), 2);
    for part in [
        "/api/resources/MaaAshArms/latest?",
        "cdk=&",
        "os=windows",
        "arch=amd64",
        "channel=beta",
        "current_version=v1.0",
    ] {
        assert!(requests[0].contains(part), "{part}");
    }
    assert!(
        requests[1]
            .contains("/repos/melancholyFishAndWater/MaaAshArms/releases/tags/v1.0.0-beta.112 ")
    );
}

/// 授权响应决定包型，检查和下载各请求一次，拒绝错误平台和未知包型。
#[test]
fn mirror_zip_types() {
    let mut p = demo();
    p.entry = Some(crate::project::ASH_ARMS_ENTRY);
    p.rid = Some("MaaAshArms".into());
    p.current_version = "v1.0.0-beta.112".into();
    let tag = "v1.0.0-beta.113";
    for (kind, arch, accepted) in [
        ("incremental", "amd64", true),
        ("full", "amd64", true),
        ("incremental", "arm64", false),
        ("unknown", "amd64", false),
    ] {
        let (api, calls) = server(vec![
            (200, "", json!({"code":0,"data":{"version_name":tag}})),
            (
                200,
                "",
                json!({"code":0,"data":{
                    "version_name":tag,"os":"windows","arch":arch,"update_type":kind,
                    "url":"https://example.org/download?token=private","sha256":"a".repeat(64),"filesize":1024
                }}),
            ),
        ]);
        let mut warnings = vec![];
        let r = api
            .check(&p, Source::Auto, Channel::Beta, &mut warnings)
            .unwrap();
        let result = api.resolve(&p, r, Source::Auto, Channel::Beta, "private", &mut warnings);
        if accepted {
            let authorized = result.unwrap();
            assert_eq!(authorized.source, Source::Mirrorchyan);
            assert_eq!(authorized.select(None).unwrap().size, Some(1024));
            assert_eq!(
                authorized.select(None).unwrap().is_incremental(),
                kind == "incremental"
            );
            assert!(
                !serde_json::to_string(&authorized)
                    .unwrap()
                    .contains("private")
            );
        } else {
            assert_eq!(result.unwrap_err().code, 7);
        }
        assert!(warnings.is_empty());
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(
            calls
                .iter()
                .all(|c| c.contains("current_version=v1.0.0-beta.112"))
        );
        assert!(calls[0].contains("cdk=&") && calls[1].contains("cdk=private"));
    }
}

/// 未提供下载地址时，自动模式只取已选标签的 GitHub 发行包。
#[test]
fn authorized_without_url() {
    let (api, requests) = server(vec![
        (200, "", json!({"code":0,"data":{"version_name":"v2"}})),
        (200, "", json!({"code":0,"data":{"version_name":"v2"}})),
        (
            200,
            "",
            json!({"tag_name":"v2","assets":[{"name":"Demo-win-x64.zip","browser_download_url":"https://github.com/full"}]}),
        ),
    ]);
    let mut warnings = vec![];
    let r = api
        .check(&demo(), Source::Auto, Channel::Beta, &mut warnings)
        .unwrap();
    let ready = api
        .resolve(
            &demo(),
            r,
            Source::Auto,
            Channel::Beta,
            "private",
            &mut warnings,
        )
        .unwrap();
    assert_eq!(ready.source, Source::Github);
    assert_eq!(ready.select(None).unwrap().name, "Demo-win-x64.zip");
    assert!(requests.lock().unwrap()[2].contains("/tags/v2 "));
}

/// 已授权的命令行更新只请求一次 latest，最新版本没有地址也能正常结束。
#[test]
fn authorized_check_once() {
    for tag in ["v1", "v2"] {
        let mut data = json!({"version_name":tag});
        if tag == "v2" {
            data["url"] = json!("https://example.org/package");
            data["sha256"] = json!("b".repeat(64));
            data["update_type"] = json!("full");
        }
        let (api, calls) = server(vec![(200, "", json!({"code":0, "data":data}))]);
        let mut w = vec![];
        let s = Source::Mirrorchyan;
        let c = Channel::Beta;
        let row = api
            .check_with_key(&demo(), s, c, "private", &mut w)
            .unwrap();
        assert_eq!(row.tag, tag);
        if tag == "v2" {
            let ready = api.resolve(&demo(), row, s, c, "private", &mut w).unwrap();
            assert!(!ready.select(None).unwrap().is_incremental());
        }
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].contains("cdk=private"));
    }
}

/// 镜像查询和 CDK 直连，按标签回退与手动浏览共用 GitHub 代理。
#[test]
fn github_proxy_routing() {
    let (mirror, mirror_calls) = server(vec![
        (200, "", json!({"code":0,"data":{"version_name":"v2"}})),
        (200, "", json!({"code":0,"data":{"version_name":"v2"}})),
        (
            200,
            "",
            json!({"code":0,"data":{"cdk_expired_time":2000000000}}),
        ),
    ]);
    let (github, github_calls) = server(vec![
        (200, "", json!({"tag_name":"v2"})),
        (200, "", json!([])),
    ]);
    let mut api = Provider::new(&Settings {
        proxy: Some(github.github),
        ..Settings::default()
    })
    .unwrap();
    api.mirror = mirror.mirror;
    api.github = "http://github.invalid".into();
    let mut warnings = vec![];
    let p = demo();
    let release = api
        .check(&p, Source::Auto, Channel::Beta, &mut warnings)
        .unwrap();
    api.resolve(&p, release, Source::Auto, Channel::Beta, "", &mut warnings)
        .unwrap();
    api.versions(&p, 1).unwrap();
    api.check_cdk(&p, Channel::Beta, "private").unwrap();
    let github = github_calls.lock().unwrap();
    let mirror = mirror_calls.lock().unwrap();
    assert_eq!((github.len(), mirror.len()), (2, 3));
    assert!(github[0].contains("github.invalid/repos/org/demo/releases/tags/v2"));
    assert!(github[1].contains("github.invalid/repos/org/demo/releases?"));
    assert!(mirror[1].contains("cdk=&"));
    assert!(mirror[2].starts_with("GET /api/resources/") && mirror[2].contains("cdk=private"));
    assert!(warnings.is_empty());
}

/// 终端按窗口高度翻页，命令行子命令仍使用原来的每页 30 条。
#[test]
fn menu_page_size() {
    let (api, requests) = server(vec![(200, "", json!([])), (200, "", json!([]))]);
    api.versions_with_limit(&demo(), 2, 8).unwrap();
    api.versions(&demo(), 1).unwrap();
    let requests = requests.lock().unwrap();
    assert!(requests[0].contains("per_page=8&page=2 "));
    assert!(requests[1].contains("per_page=30&page=1 "));
}

/// 大量 Alpha 记录挤满第一页时，Beta 检测仍应找到后续页的可用版本。
#[test]
fn release_after_first_page() {
    let rows = (0..100)
        .map(|i| json!({"tag_name":format!("v3-alpha.{i}")}))
        .collect::<Vec<_>>();
    let (p, requests) = server(vec![
        (200, "", json!(rows)),
        (200, "", json!([{"tag_name":"v1.8"},{"tag_name":"v2-rc.1"}])),
    ]);
    let r = p
        .check(&demo(), Source::Github, Channel::Beta, &mut vec![])
        .unwrap();
    assert_eq!(r.tag, "v2-rc.1");
    assert!(requests.lock().unwrap()[1].contains("page=2 "));
}

/// 正式频道和 Beta 均拒绝无标识的预发布，Alpha 可见。
#[test]
fn prerelease_flag() {
    let rows = json!([{"tag_name":"v5","prerelease":true},{"tag_name":"v4-alpha.2"},{"tag_name":"v3-rc.1"},{"tag_name":"v2"}]);
    let (p, _) = server(vec![
        (200, "", json!({"tag_name":"v4-alpha.2"})),
        (200, "", rows.clone()),
        (200, "", rows.clone()),
        (200, "", rows),
    ]);
    for (channel, tag) in [
        (Channel::Stable, "v2"),
        (Channel::Beta, "v3-rc.1"),
        (Channel::Alpha, "v5"),
    ] {
        let r = p
            .check(&demo(), Source::Github, channel, &mut vec![])
            .unwrap();
        assert_eq!(r.tag, tag);
    }
}

/// 带签名的响应只保留可展示的授权信息。
#[test]
fn authorized_metadata() {
    let (p, sent) = server(vec![
        (200, "", json!({"code":0,"data":{"version_name":"v2"}})),
        (
            200,
            "",
            json!({"code":0,"data":{"version_name":"v2","release_note":"private","url":"https://example.org/file?key=private","sha256":"a".repeat(64),"update_type":"full","filesize":100,"cdk_expired_time":2000000000}}),
        ),
    ]);
    let mut w = vec![];
    let r = p
        .check(&demo(), Source::Auto, Channel::Stable, &mut w)
        .unwrap();
    let ready = p
        .resolve(&demo(), r, Source::Auto, Channel::Stable, "private", &mut w)
        .unwrap();
    assert_eq!(ready.expires, Some(2000000000));
    assert_eq!(ready.select(None).unwrap().size, Some(100));
    assert_eq!(sent.lock().unwrap().len(), 2);
    assert!(!serde_json::to_string(&ready).unwrap().contains("private"));
    assert!(!format!("{ready:?}").contains("private"));
}

/// 启动时的有效 CDK 直接按真实本地版本授权一次并缓存下载地址。
#[test]
fn startup_authorized_release_is_reused() {
    let mut project = demo();
    project.entry = Some(crate::project::ASH_ARMS_ENTRY);
    project.current_version = "v1.0.0-beta.110".into();
    let (api, sent) = server(vec![(
        200,
        "",
        json!({"code":0,"data":{
            "version_name":"v1.0.0-beta.113",
            "release_note":"普通摘要\n私密 CDK hidden-key\n下载 https://cdn.example/package?token=signed",
            "cdk_expired_time":2000000000,
            "url":"https://cdn.example/package?token=signed",
            "sha256":"a".repeat(64),"update_type":"incremental","filesize":100
        }}),
    )]);
    let mut warnings = Vec::new();
    let release = api
        .check_for_startup(
            &project,
            Source::Auto,
            Channel::Beta,
            "hidden-key",
            &mut warnings,
        )
        .unwrap();
    assert_eq!(release.tag, "v1.0.0-beta.113");
    assert_eq!(release.expires, Some(2000000000));
    assert_eq!(release.notes, "普通摘要");
    assert!(release.select(None).unwrap().is_incremental());
    let ready = api
        .resolve(
            &project,
            release,
            Source::Auto,
            Channel::Beta,
            "hidden-key",
            &mut warnings,
        )
        .unwrap();
    assert_eq!(ready.source, Source::Mirrorchyan);
    assert_eq!(sent.lock().unwrap().len(), 1);
    assert!(!serde_json::to_string(&ready).unwrap().contains("signed"));
    assert!(!format!("{ready:?}").contains("signed"));
}

/// 启动时本地已是最新版本也应保留有效期，但不申请更新地址。
#[test]
fn startup_latest_still_has_cdk_expiry() {
    let mut project = demo();
    project.entry = Some(crate::project::ASH_ARMS_ENTRY);
    project.current_version = "v1.0.0-beta.113".into();
    let (api, sent) = server(vec![(
        200,
        "",
        json!({"code":0,"data":{"version_name":"v1.0.0-beta.113","cdk_expired_time":2000000000}}),
    )]);
    let release = api
        .check_for_startup(
            &project,
            Source::Auto,
            Channel::Beta,
            "hidden-key",
            &mut Vec::new(),
        )
        .unwrap();
    assert_eq!(release.expires, Some(2000000000));
    assert!(release.assets.is_empty());
    assert_eq!(sent.lock().unwrap().len(), 1);
    assert!(sent.lock().unwrap()[0].contains("current_version=v1.0.0-beta.113&cdk=hidden-key"));
}

/// 无效 CDK 后先匿名重查相同频道和平台，成功时保留错误并返回公开摘要。
#[test]
fn startup_invalid_key_rechecks_anonymously() {
    let mut project = demo();
    project.entry = Some(crate::project::ASH_ARMS_ENTRY);
    project.current_version = "v1.0.0-beta.110".into();
    let (api, sent) = server(vec![
        (403, "", json!({"code":7002,"msg":"hidden-key"})),
        (
            200,
            "",
            json!({"code":0,"data":{"version_name":"v2","release_note":"公开摘要"}}),
        ),
    ]);
    let mut warnings = Vec::new();
    let release = api
        .check_for_startup(
            &project,
            Source::Auto,
            Channel::Beta,
            "hidden-key",
            &mut warnings,
        )
        .unwrap();
    assert_eq!(release.tag, "v2");
    assert_eq!(release.notes, "公开摘要");
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].business_code, Some(7002));
    let requests = sent.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].contains("current_version=v1.0.0-beta.110&cdk=hidden-key"));
    assert!(requests[1].contains("current_version=v1.0.0-beta.110&cdk=&"));
}

/// 过期 CDK 返回 7001 后不再携带密钥，并可回退到匿名镜像检查。
#[test]
fn startup_expired_key_rechecks_anonymously() {
    let (api, sent) = server(vec![
        (403, "", json!({"code":7001,"msg":"hidden-key"})),
        (
            200,
            "",
            json!({"code":0,"data":{"version_name":"v2","release_note":"公开摘要"}}),
        ),
    ]);
    let mut warnings = Vec::new();
    let release = api
        .check_for_startup(
            &demo(),
            Source::Auto,
            Channel::Beta,
            "hidden-key",
            &mut warnings,
        )
        .unwrap();
    assert_eq!(release.tag, "v2");
    assert_eq!(warnings[0].business_code, Some(7001));
    assert_eq!(warnings[0].code, 11);
    assert!(warnings.iter().all(|e| !e.message.contains("hidden-key")));
    let requests = sent.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].contains("cdk=hidden-key"));
    assert!(requests[1].contains("cdk=&"));
}

/// 无法解析 HTTP 响应时不回显 body，仍匿名重查再回退。
#[test]
fn startup_non_json_failure_rechecks_anonymously() {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", socket.local_addr().unwrap());
    let sent = Arc::new(Mutex::new(Vec::new()));
    let captured = sent.clone();
    thread::spawn(move || {
        for (status, body) in [
            (403, "private response hidden-key"),
            (200, r#"{"code":0,"data":{"version_name":"v2"}}"#),
        ] {
            let (mut conn, _) = socket.accept().unwrap();
            let mut lines = BufReader::new(&conn).lines();
            captured
                .lock()
                .unwrap()
                .push(lines.next().unwrap().unwrap());
            for line in lines {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 {status} Status\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            conn.write_all(response.as_bytes()).unwrap();
        }
    });
    let mut api = Provider::new(&Settings {
        proxy: Some(String::new()),
        ..Settings::default()
    })
    .unwrap();
    api.github = base.clone();
    api.mirror = base;
    api.retry_delay = Duration::ZERO;
    let mut warnings = Vec::new();
    let release = api
        .check_for_startup(
            &demo(),
            Source::Auto,
            Channel::Beta,
            "hidden-key",
            &mut warnings,
        )
        .unwrap();
    assert_eq!(release.tag, "v2");
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].http_status, Some(403));
    assert!(!warnings[0].message.contains("hidden-key"));
    let requests = sent.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].contains("cdk=hidden-key"));
    assert!(requests[1].contains("cdk=&"));
}

/// 启动授权超时后仍匿名重查，不会把有 CDK 的请求重放到镜像。
#[test]
fn startup_timeout_rechecks_anonymously() {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", socket.local_addr().unwrap());
    let sent = Arc::new(Mutex::new(Vec::new()));
    let captured = sent.clone();
    let server = thread::spawn(move || {
        for (index, body) in [
            r#"{"code":0,"data":{"version_name":"v2"}}"#,
            r#"{"code":0,"data":{"version_name":"v2","release_note":"公开摘要"}}"#,
        ]
        .into_iter()
        .enumerate()
        {
            let (mut conn, _) = socket.accept().unwrap();
            let mut lines = BufReader::new(&conn).lines();
            captured
                .lock()
                .unwrap()
                .push(lines.next().unwrap().unwrap());
            for line in lines {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 200 Status\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            if index == 0 {
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(600));
                    let _ = conn.write_all(response.as_bytes());
                });
            } else {
                let _ = conn.write_all(response.as_bytes());
            }
        }
    });
    let mut api = Provider::new(&Settings {
        proxy: Some(String::new()),
        ..Settings::default()
    })
    .unwrap();
    api.mirror = base;
    api.github = "http://github.invalid".into();
    api.retry_delay = Duration::ZERO;
    api.mirror_client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(300))
        .build()
        .unwrap();
    let mut warnings = Vec::new();
    let release = api
        .check_for_startup(
            &demo(),
            Source::Auto,
            Channel::Beta,
            "hidden-key",
            &mut warnings,
        )
        .unwrap();
    server.join().unwrap();
    assert_eq!(release.tag, "v2");
    assert_eq!(release.source, Source::Mirrorchyan);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].message.contains("请求超时"));
    let requests = sent.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].contains("cdk=hidden-key"));
    assert!(requests[1].contains("cdk=&"));
}

/// MirrorChyan 认证和匿名查询都失败时回退到 GitHub 同一版本。
#[test]
fn startup_mirror_failures_fall_back_to_github() {
    let asset = json!({"name":"Demo-win-x64.zip","browser_download_url":"https://github.com/demo.zip","digest":format!("sha256:{}", "a".repeat(64))});
    let (api, sent) = server(vec![
        (200, "", json!({"code":8001,"msg":"hidden-key"})),
        (503, "", json!({"code":1})),
        (200, "", json!({"tag_name":"v2","assets":[asset]})),
    ]);
    let mut warnings = Vec::new();
    let release = api
        .check_for_startup(
            &demo(),
            Source::Auto,
            Channel::Stable,
            "hidden-key",
            &mut warnings,
        )
        .unwrap();
    assert_eq!(release.tag, "v2");
    assert_eq!(release.source, Source::Github);
    assert_eq!(sent.lock().unwrap().len(), 3);
    assert!(sent.lock().unwrap()[0].contains("cdk=hidden-key"));
    assert!(sent.lock().unwrap()[1].contains("cdk=&"));
    assert!(warnings.iter().any(|e| e.business_code == Some(8001)));
    assert!(warnings.iter().all(|e| !e.message.contains("hidden-key")));
}

/// 旧版查询状态先匿名获取镜像原标签，带密钥的请求只检查同版本。
#[test]
fn cdk_lookup() {
    let mut project = demo();
    project.entry = Some(crate::project::ASH_ARMS_ENTRY);
    project.current_version = "v1.0.0-beta.110".into();
    let latest = json!({"code":0,"data":{"version_name":"v1.0.0-beta.113"}});
    let (api, sent) = server(vec![
        (200, "", latest.clone()),
        (
            200,
            "",
            json!({"code":0,"data":{"version_name":"v1.0.0-beta.113","cdk_expired_time":2000000000}}),
        ),
        (200, "", latest.clone()),
        (200, "", latest.clone()),
        (200, "", latest),
        (403, "", json!({"code":7002,"msg":"private"})),
    ]);
    let check = || api.check_cdk(&project, Channel::Beta, "private");
    assert_eq!(check().unwrap(), Some(2000000000));
    assert_eq!(check().unwrap(), None);
    let err = check().unwrap_err();
    assert!(err.message.contains("CDK 无效") && !err.message.contains("private"));
    let sent = sent.lock().unwrap();
    assert_eq!(sent.len(), 6);
    let (pairs, remainder) = sent.as_chunks::<2>();
    assert!(remainder.is_empty());
    for pair in pairs {
        assert!(pair[0].contains("current_version=v1.0.0-beta.110&cdk=&"));
        assert!(pair[1].contains("current_version=v1.0.0-beta.113&cdk=private&"));
        assert!(pair.iter().all(|line| line.contains("channel=beta")
            && line.contains("os=windows&arch=amd64")
            && line.contains("/latest?")));
    }
}

/// 无法确认最新版本时不发送密钥，也不回退到本地旧版本申请下载。
#[test]
fn cdk_requires_latest() {
    for data in [json!({}), json!({"version_name":"v2-alpha.1"})] {
        let (api, sent) = server(vec![(200, "", json!({"code":0,"data":data}))]);
        assert!(api.check_cdk(&demo(), Channel::Beta, "private").is_err());
        let calls = sent.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].contains("cdk=&") && !calls[0].contains("private"));
    }
}

/// 手动省略 v 前缀时，仅在原标签不存在后尝试同版本前缀。
#[test]
fn short_tag() {
    let (p, calls) = server(vec![
        (404, "", json!({})),
        (200, "", json!({"tag_name":"v2.1"})),
    ]);
    assert_eq!(p.by_tag(&demo(), "2.1").unwrap().tag, "v2.1");
    assert!(calls.lock().unwrap()[1].contains("/tags/v2.1 "));
}
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
};

/// 在本地模拟双源，保留请求行用于断言授权次数及目标标签。
fn server(replies: Vec<(u16, &'static str, Value)>) -> (Provider, Arc<Mutex<Vec<String>>>) {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", socket.local_addr().unwrap());
    let sent = Arc::new(Mutex::new(Vec::new()));
    let captured = sent.clone();
    thread::spawn(move || {
        for (status, headers, data) in replies {
            let (mut conn, _) = socket.accept().unwrap();
            let mut lines = BufReader::new(&conn).lines();
            captured
                .lock()
                .unwrap()
                .push(lines.next().unwrap().unwrap());
            for line in lines {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            let body = data.to_string();
            write!(conn,"HTTP/1.1 {status} Status\r\n{headers}Connection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let mut p = Provider::new(&Settings {
        proxy: Some(String::new()),
        ..Default::default()
    })
    .unwrap();
    p.github = base.clone();
    p.mirror = base;
    p.retry_delay = Duration::ZERO;
    (p, sent)
}

/// 模拟标准项目的 PI 声明。
fn demo() -> Project {
    Project {
        project: "Demo".into(),
        label: "Demo".into(),
        current_version: "v1.0".into(),
        entry: Some("MaaPiCli.exe"),
        root: ".".into(),
        adapted: false,
        declared_repo: "org/demo".into(),
        repo: "org/demo".into(),
        interface_version: 2,
        rid: Some("Demo-picli".into()),
        multiplatform: Some(true),
        mirror_enabled: true,
    }
}

/// 免 CDK 检测和授权只各发一次，失败后锁定原标签。
#[test]
fn mirror_fallback() {
    let (provider, sent) = server(vec![
        (
            200,
            "",
            json!({"code":0,"data":{"version_name":"2.0","release_note":"News"}}),
        ),
        (403, "", json!({"code":7003,"msg":"private"})),
        (404, "", json!({"message":"sensitive"})),
        (404, "", json!({"message":"sensitive"})),
    ]);
    let mut warnings = vec![];
    let rel = provider
        .check(&demo(), Source::Auto, Channel::Stable, &mut warnings)
        .unwrap();
    assert_eq!(rel.tag, "2.0");
    assert_eq!(sent.lock().unwrap().len(), 1);
    let err = provider
        .resolve(
            &demo(),
            rel,
            Source::Auto,
            Channel::Stable,
            "private",
            &mut warnings,
        )
        .err()
        .unwrap();
    assert_eq!(err.http_status, Some(404));
    assert_eq!(err.business_code, Some(7003));
    assert!(err.message.contains("7003") && err.message.contains("404"));
    assert_eq!(warnings[0].business_code, Some(7003));
    assert!(!format!("{warnings:?} {err:?}").contains("private"));
    let calls = sent.lock().unwrap();
    assert!(
        calls[0].contains("cdk=")
            && !calls[0].contains("private")
            && calls[0].contains("arch=amd64")
    );
    assert!(calls[1].contains("cdk=private"));
    assert!(calls[2].contains("/tags/2.0 "));
    assert!(calls[3].contains("/tags/v2.0 "));
}

/// 镜像提供无前缀标签时，优先使用 GitHub 上的原标签，不查询最新版本。
#[test]
fn original_mirror_tag() {
    let (provider, sent) = server(vec![
        (200, "", json!({"code":0,"data":{"version_name":"2.0"}})),
        (200, "", json!({"tag_name":"2.0"})),
    ]);
    let mut w = vec![];
    let r = provider
        .check(&demo(), Source::Auto, Channel::Stable, &mut w)
        .unwrap();
    let github = provider
        .resolve(&demo(), r, Source::Auto, Channel::Stable, "", &mut w)
        .unwrap();
    assert_eq!(github.tag, "2.0");
    assert!(sent.lock().unwrap()[1].contains("/tags/2.0 "));
}

/// 普通拒绝和限流要区分，限流等待提示不可丢失。
#[test]
fn rate_limit() {
    for (headers, wait) in [
        ("", None),
        ("Retry-After: 45\r\n", Some(45)),
        ("X-RateLimit-Remaining: 0\r\n", Some(60)),
    ] {
        let (p, sent) = server(vec![(403, headers, json!({"message":"secret"}))]);
        let e = p.versions(&demo(), 1).err().unwrap();
        assert_eq!(e.retry_after, wait);
        assert_eq!(sent.lock().unwrap().len(), 1);
        assert!(!e.message.contains("secret"));
    }
}

/// 过滤草稿、非目标架构和其他客户端，明确处理多候选包。
#[test]
fn channel_and_assets() {
    let names = [
        "Demo-win-x86_64-v2-PiCLI.zip",
        "Demo-win-x64-v2-MaaPiCli.zip",
        "Demo-win-x86_64-MXU.zip",
        "Demo-linux-amd64.zip",
        "Demo-win-arm64.zip",
    ];
    let assets=names.map(|name|json!({"name":name,"browser_download_url":format!("https://github.com/{name}"),"size":35}));
    let (p, sent) = server(vec![
        (503, "", json!({})),
        (
            200,
            "",
            json!([
                {"tag_name":"v5","draft":true},{"tag_name":"v3-alpha.1","prerelease":true},{"tag_name":"v2-rc.2","assets":assets,"body":format!("{}: SHA256 {}",names[0],"a".repeat(64))},{"tag_name":"v1.1"}
            ]),
        ),
    ]);
    let r = p
        .check(&demo(), Source::Github, Channel::Beta, &mut vec![])
        .unwrap();
    assert_eq!(sent.lock().unwrap().len(), 2);
    assert_eq!(r.tag, "v2-rc.2");
    assert_eq!(r.assets.len(), 2);
    assert_eq!(r.select(None).unwrap_err().code, 5);
    assert!(r.select(Some(names[0])).unwrap().sha256.is_some());
    assert!(r.select(Some(names[1])).unwrap().sha256.is_none());
    assert_eq!(r.select(Some(names[2])).unwrap_err().code, 5);
}

/// 授权包不完整时不得回退，更不能输出签名下载链接。
#[test]
fn invalid_mirror_package() {
    let (p, sent) = server(vec![
        (200, "", json!({"code":0,"data":{"version_name":"v2"}})),
        (
            200,
            "",
            json!({"code":0,"data":{"version_name":"v2","update_type":"incremental","url":"https://example.org/secret"}}),
        ),
    ]);
    let mut warnings = vec![];
    let rel = p
        .check(&demo(), Source::Auto, Channel::Stable, &mut warnings)
        .unwrap();
    let err = p
        .resolve(
            &demo(),
            rel,
            Source::Auto,
            Channel::Stable,
            "key",
            &mut warnings,
        )
        .err()
        .unwrap();
    assert_eq!(err.code, 7);
    assert_eq!(sent.lock().unwrap().len(), 2);
    assert!(warnings.is_empty());
}
