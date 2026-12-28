use super::*;
mod mirror_rules;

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
        (
            200,
            "",
            json!({"tag_name":"v2","assets":[{"name":"Demo-win-x64-v2-PiCLI.zip","browser_download_url":"https://github.com/full","digest":format!("sha256:{}", "a".repeat(64))}]}),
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
    assert_eq!(sent.lock().unwrap().len(), 3);
    assert!(!serde_json::to_string(&ready).unwrap().contains("private"));
    assert!(!format!("{ready:?}").contains("private"));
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
pub(crate) fn server(
    replies: Vec<(u16, &'static str, Value)>,
) -> (Provider, Arc<Mutex<Vec<String>>>) {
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
        entry: Some("MaaPiCli.exe".into()),
        root: ".".into(),
        adapted: false,
        declared_repo: "org/demo".into(),
        repo: "org/demo".into(),
        interface_version: 2,
        rid: Some("Demo-picli".into()),
        multiplatform: Some(true),
        mirror_enabled: true,
        client: Some("PiCLI".into()),
        architecture: Some("x64".into()),
        reason: None,
        cli_paths: Vec::new(),
    }
}

/// 已识别 MWU 的项目可以看到 7z 包及原因，但自动和手动选包都不能安装它。
#[test]
fn mwu_7z_is_visible_but_not_installable() {
    let tag = "v0.23.0";
    let name = "MWU-win-x86_64-v0.23.0.7z";
    let release = json!({"tag_name":tag, "assets":[{
        "name": name,
        "browser_download_url": format!("https://github.com/ravizhan/MWU/releases/download/{tag}/{name}"),
        "digest": format!("sha256:{}", "a".repeat(64))
    }]});
    let (api, _) = server(vec![(200, "", release.clone()), (200, "", release)]);
    let mut p = demo();
    p.client = Some("MWU".into());
    p.entry = Some("MWU.exe".into());

    let items = api.manual_assets(&p, tag).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].client.as_deref(), Some("MWU"));
    assert_eq!(items[0].reason.as_deref(), Some("当前仅支持 ZIP 完整包"));
    assert!(items[0].checked_hash().is_err());
    let auto = api.by_tag(&p, tag).unwrap();
    assert_eq!(auto.select(None).unwrap_err().code, 5);
    assert_eq!(auto.select(Some(name)).unwrap_err().code, 5);
}

/// M9A 手动列表合并两个官方仓库，保留客户端和不可安装原因。
#[test]
fn manual_assets_lists_both_m9a_repositories() {
    let names = [
        "M9A-win-x64-v2-MXU.zip",
        "M9A-win-x64-v2-MFAA.zip",
        "M9A-win-x64-v2-PiCLI.zip",
        "M9A-linux-x64-v2-MXU.zip",
        "M9A-win-x64-v2.zip",
        "M9A-win-x64-v2-MXU-MFAA.zip",
        "M9A-win-linux-x64-v2-MXU.zip",
        "M9A-win-x64-arm64-v2-MXU.zip",
    ];
    let assets = names
        .map(|name| json!({"name":name,"browser_download_url":format!("https://github.com/{name}"),"digest":format!("sha256:{}", "a".repeat(64))}));
    let (api, requests) = server(vec![
        (
            200,
            "",
            json!({"tag_name":"v2","assets":[assets[0].clone(),assets[1].clone()]}),
        ),
        (
            200,
            "",
            json!({"tag_name":"v2","assets":[assets[2].clone(),assets[3].clone(),assets[4].clone(),assets[5].clone(),assets[6].clone(),assets[7].clone()]}),
        ),
    ]);
    let mut p = demo();
    p.project = "M9A".into();
    p.adapted = true;
    p.declared_repo = "MAA1999/M9A".into();
    p.repo = "MAA1999/m9a-cli".into();

    let found = api.manual_assets(&p, "v2").unwrap();
    assert_eq!(requests.lock().unwrap().len(), 2);
    assert_eq!(found.len(), 8);
    assert_eq!(found[0].client.as_deref(), Some("MXU"));
    assert_eq!(found[1].client.as_deref(), Some("MFAA"));
    assert_eq!(found[2].client.as_deref(), Some("PiCLI"));
    assert_eq!(found[0].repo, "MAA1999/M9A");
    assert_eq!(found[2].repo, "MAA1999/m9a-cli");
    assert_eq!(
        found[3].reason.as_deref(),
        Some("当前仅支持 Windows x64 整包")
    );
    assert_eq!(found[4].client, None);
    assert!(found[4].reason.is_some());
    assert_eq!(found[5].client, None);
    assert_eq!(found[5].reason.as_deref(), Some("文件名包含多个客户端标记"));
    assert_eq!(found[6].reason.as_deref(), Some("文件名包含多个平台标记"));
    assert_eq!(found[7].reason.as_deref(), Some("文件名包含多个架构标记"));
    assert!(found[4].checked_hash().is_err());
    assert!(found.iter().all(|asset| asset.incremental_from.is_none()));
}

/// 未建立镜像绑定时仅复用摘要与同标签 GitHub 整包一致的授权包。
#[test]
fn mirror_full_requires_same_tag_github_hash() {
    let digest = "a".repeat(64);
    let (api, requests) = server(vec![
        (200, "", json!({"code":0,"data":{"version_name":"v2"}})),
        (
            200,
            "",
            json!({"code":0,"data":{"version_name":"v2","url":"https://mirror.example/full","sha256":"b".repeat(64),"update_type":"full","filesize":100}}),
        ),
        (
            200,
            "",
            json!({"tag_name":"v2","assets":[{"name":"Demo-win-x64-v2-PiCLI.zip","browser_download_url":"https://github.com/full","digest":format!("sha256:{digest}")}]}),
        ),
    ]);
    let mut warnings = Vec::new();
    let release = api
        .check(&demo(), Source::Auto, Channel::Stable, &mut warnings)
        .unwrap();
    let resolved = api
        .resolve(
            &demo(),
            release,
            Source::Auto,
            Channel::Stable,
            "key",
            &mut warnings,
        )
        .unwrap();
    assert_eq!(resolved.source, Source::Github);
    assert_eq!(
        resolved.select(None).unwrap().sha256.as_deref(),
        Some(digest.as_str())
    );
    assert_eq!(requests.lock().unwrap().len(), 3);
    assert!(
        warnings
            .iter()
            .any(|warning| warning.message.contains("摘要不一致"))
    );
}

/// 无标记的附件即使是唯一候选，也不能通过精确名称绕过客户端检查。
#[test]
fn unmarked_asset_selection_requires_no_client_conflict() {
    let make = |name: &str| json!({"name":name,"browser_download_url":format!("https://github.com/{name}"),"digest":format!("sha256:{}", "a".repeat(64))});
    let (api, _) = server(vec![(
        200,
        "",
        json!({"tag_name":"v2","assets":[make("Demo-win-x64-v2.zip")]}),
    )]);
    let release = api.by_tag(&demo(), "v2").unwrap();
    assert_eq!(release.select(None).unwrap_err().code, 5);
    assert_eq!(
        release
            .select(Some("Demo-win-x64-v2.zip"))
            .unwrap_err()
            .code,
        5
    );

    let (api, _) = server(vec![(
        200,
        "",
        json!({"tag_name":"v2","assets":[make("Demo-win-x64-v2.zip"),make("Demo-win-x64-v2-MXU.zip")]}),
    )]);
    let release = api.by_tag(&demo(), "v2").unwrap();
    assert_eq!(release.select(None).unwrap_err().code, 5);
}

/// 同 UI 标记与平台一致才可选，不依赖 API 顺序、文件大小和客户端名子串。
#[test]
fn same_assets_in_reverse_order() {
    let mut p = demo();
    p.client = Some("MFAA".into());
    p.rid = None;
    p.mirror_enabled = false;
    for suffix in ["MFAA", "MFA", "MFAAvalonia"] {
        let name = format!("Demo-win-x86_64-{suffix}-v2.zip");
        let mut rows = vec![
            ("Demo-win-x64-v2-MXU.zip", 500),
            ("Demo-win-x64-v2.zip", 400),
            ("MyMXUTool-win-amd64-v2.zip", 300),
            ("Demo-win-arm64-v2-MFAA.zip", 200),
            (&name, 10)
        ].into_iter().map(|(n,size)|json!({"name":n,"size":size,"browser_download_url":"https://github.com/file","digest":format!("sha256:{}","a".repeat(64))})).collect::<Vec<_>>();
        for _ in 0..2 {
            let (api, requests) = server(vec![(200, "", json!({"tag_name":"v2","assets":rows}))]);
            let r = api.by_tag(&p, "v2").unwrap();
            assert_eq!(r.select(None).unwrap().name, name);
            assert!(r.select(Some("Demo-win-x64-v2-MXU.zip")).is_err());
            assert_eq!(requests.lock().unwrap().len(), 1);
            rows.reverse();
        }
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
    assert_eq!(r.assets.len(), 1);
    assert_eq!(r.select(None).unwrap().name, names[0]);
    assert!(r.select(Some(names[0])).unwrap().sha256.is_some());
    assert_eq!(r.select(Some(names[1])).unwrap_err().code, 5);
    assert_eq!(r.select(Some(names[2])).unwrap_err().code, 5);
}

/// 同名的官方仓库也必须按客户端分仓，摘要缺失的附件不占用有效候选名额。
#[test]
fn eligible_assets_respect_repository_and_digest() {
    let mut p = demo();
    p.project = "m9a".into();
    p.adapted = true;
    p.declared_repo = "MAA1999/M9A".into();
    p.repo = "MAA1999/m9a-cli".into();
    let good = json!({"name":"M9A-win-x64-v2-PiCLI.zip","browser_download_url":"https://github.com/demo","digest":format!("sha256:{}","a".repeat(64))});
    let mut other = good.clone();
    other["name"] = "M9A-win-x64-v2-MXU.zip".into();
    let mut missing = good.clone();
    missing["name"] = "M9A-win-x64-v2-MaaPiCli.zip".into();
    missing["digest"] = Value::Null;
    let (api, _) = server(vec![
        (200, "", json!({"tag_name":"v2","assets":[good]})),
        (200, "", json!({"tag_name":"v2","assets":[other]})),
        (200, "", json!({"tag_name":"v2","assets":[good,missing]})),
    ]);
    assert!(
        api.manual_assets(&p, "v2")
            .unwrap()
            .iter()
            .all(|a| a.reason.is_some())
    );
    assert_eq!(
        api.by_tag(&p, "v2").unwrap().select(None).unwrap().name,
        good["name"]
    );
}

/// 同一客户端的两个有效包仍然要求精确选择。
#[test]
fn several_eligible_assets_need_a_choice() {
    let names = [
        "Demo-win-x64-v2-PiCLI.zip",
        "Demo-windows-amd64-v2-MaaPiCli.zip",
    ];
    let assets=names.map(|name| json!({"name":name,"browser_download_url":"https://github.com/demo","digest":format!("sha256:{}","a".repeat(64))}));
    let (api, _) = server(vec![(200, "", json!({"tag_name":"v2","assets":assets}))]);
    let r = api.by_tag(&demo(), "v2").unwrap();
    assert_eq!(r.select(None).unwrap_err().code, 5);
    assert_eq!(r.select(Some(names[1])).unwrap().name, names[1]);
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

/// 镜像查询和 CDK 直连，按标签回退与手动浏览共用 GitHub 代理。
#[test]
fn github_proxy_routing() {
    let (mirror, mirror_calls) = server(vec![
        (200, "", json!({"code":0,"data":{"version_name":"v2"}})),
        (200, "", json!({"code":0,"data":{"version_name":"v2"}})),
        (
            200,
            "",
            json!({"code":0,"data":{"version_name":"v2","cdk_expired_time":2000000000}}),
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

/// 启动时的有效 CDK 直接按真实本地版本授权一次并缓存下载地址。
#[test]
fn startup_authorized_release_is_reused() {
    let mut project = demo();
    project.current_version = "v1".into();
    let (api, sent) = server(vec![
        (
            200,
            "",
            json!({"code":0,"data":{
                "version_name":"v2",
                "release_note":"普通摘要\n私密 CDK hidden-key\n下载 https://cdn.example/package?token=signed",
                "cdk_expired_time":2000000000,
                "url":"https://cdn.example/package?token=signed",
                "sha256":"a".repeat(64),"update_type":"full","filesize":100
            }}),
        ),
        (
            200,
            "",
            json!({"tag_name":"v2","assets":[{"name":"Demo-win-x64-v2-PiCLI.zip","browser_download_url":"https://github.com/full","digest":format!("sha256:{}", "a".repeat(64))}]}),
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
    assert_eq!(release.expires, Some(2000000000));
    assert_eq!(release.notes, "普通摘要");
    assert_eq!(release.select(None).unwrap().size, Some(100));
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
    assert_eq!(sent.lock().unwrap().len(), 2);
    assert!(!serde_json::to_string(&ready).unwrap().contains("signed"));
    assert!(!format!("{ready:?}").contains("signed"));
}

/// 启动时本地已是最新版本也应保留有效期，但不申请更新地址。
#[test]
fn startup_latest_still_has_cdk_expiry() {
    let mut project = demo();
    project.current_version = "v2".into();
    let (api, sent) = server(vec![(
        200,
        "",
        json!({"code":0,"data":{"version_name":"v2","cdk_expired_time":2000000000}}),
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
    assert!(sent.lock().unwrap()[0].contains("current_version=v2&cdk=hidden-key"));
}

/// 无效 CDK 后先匿名重查相同频道和平台，成功时保留错误并返回公开摘要。
#[test]
fn startup_invalid_key_rechecks_anonymously() {
    let mut project = demo();
    project.current_version = "v1".into();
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
    assert!(requests[0].contains("current_version=v1&cdk=hidden-key"));
    assert!(requests[1].contains("current_version=v1&cdk=&"));
}

/// MirrorChyan 认证和匿名查询都失败时改用 GitHub 查询最新版本。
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
    project.current_version = "v1".into();
    let latest = json!({"code":0,"data":{"version_name":"v2"}});
    let (api, sent) = server(vec![
        (200, "", latest.clone()),
        (
            200,
            "",
            json!({"code":0,"data":{"version_name":"v2","cdk_expired_time":2000000000}}),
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
        assert!(pair[0].contains("current_version=v1&cdk=&"));
        assert!(pair[1].contains("current_version=v2&cdk=private&"));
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

/// 禁用镜像的项目直接查询 GitHub，环境变量中的密钥不能出现在请求里。
#[test]
fn startup_without_mirror() {
    let mut project = demo();
    project.mirror_enabled = false;
    project.adapted = true;
    project.repo = "MAA1999/m9a-cli".into();
    let (api, sent) = server(vec![(200, "", json!({"tag_name":"v2"}))]);
    let release = api
        .check_for_startup(
            &project,
            Source::Auto,
            Channel::Stable,
            "secret",
            &mut vec![],
        )
        .unwrap();
    assert_eq!(release.source, Source::Github);
    assert!(api.check_cdk(&project, Channel::Stable, "secret").is_err());
    assert_eq!(
        *sent.lock().unwrap(),
        ["GET /repos/MAA1999/m9a-cli/releases/latest HTTP/1.1"]
    );
}

/// 启动收到没有可信基线的增量时，自动模式回退同标签 GitHub 且不重复授权。
#[test]
fn startup_patch_without_baseline_falls_back_without_reauthorization() {
    let (api, sent) = server(vec![
        (
            200,
            "",
            json!({"code":0,"data":{"version_name":"v2","update_type":"incremental","url":"https://cdn.example/patch","sha256":"b".repeat(64)}}),
        ),
        (
            200,
            "",
            json!({"tag_name":"v2","assets":[{"name":"Demo-win-x64-v2-PiCLI.zip","browser_download_url":"https://github.com/full","digest":format!("sha256:{}", "a".repeat(64))}]}),
        ),
    ]);
    let mut warnings = vec![];
    let release = api
        .check_for_startup(
            &demo(),
            Source::Auto,
            Channel::Stable,
            "secret",
            &mut warnings,
        )
        .unwrap();
    assert!(!release.assets[0].downloadable());
    let ready = api
        .resolve(
            &demo(),
            release,
            Source::Auto,
            Channel::Stable,
            "secret",
            &mut warnings,
        )
        .unwrap();
    assert_eq!(ready.source, Source::Github);
    assert_eq!(ready.select(None).unwrap().url, "https://github.com/full");
    let requests = sent.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].contains("current_version=v1.0&cdk=secret"));
    assert!(requests[1].contains("/releases/tags/v2 "));
    assert_eq!(warnings.len(), 1);
}

/// 显式镜像模式拒绝没有可信基线的增量授权。
#[test]
fn startup_patch_without_baseline_rejected_in_mirror_mode() {
    let (api, sent) = server(vec![(
        200,
        "",
        json!({"code":0,"data":{"version_name":"v2","update_type":"incremental","incremental_from":"v1.0","url":"https://cdn.example/patch","sha256":"b".repeat(64),"filesize":100}}),
    )]);
    let mut warnings = vec![];
    let release = api
        .check_for_startup(
            &demo(),
            Source::Mirrorchyan,
            Channel::Stable,
            "secret",
            &mut warnings,
        )
        .unwrap();
    assert!(
        api.resolve(
            &demo(),
            release,
            Source::Mirrorchyan,
            Channel::Stable,
            "secret",
            &mut warnings,
        )
        .is_err()
    );
    assert_eq!(sent.lock().unwrap().len(), 1);
}

/// 可信镜像基线只授权一次，并且增量来源必须精确匹配当前版本。
#[test]
fn startup_patch_uses_matching_trusted_baseline() {
    let fixture = crate::install::tests::mirror_fixture();
    let project = Project::load(fixture.path()).unwrap();
    let (api, sent) = server(vec![(
        200,
        "",
        json!({"code":0,"data":{"version_name":"v2","update_type":"incremental","url":"https://cdn.example/patch","sha256":"b".repeat(64),"filesize":100}}),
    )]);
    let release = api
        .check_for_startup(
            &project,
            Source::Mirrorchyan,
            Channel::Stable,
            "secret",
            &mut vec![],
        )
        .unwrap();
    assert_eq!(release.assets[0].incremental_from.as_deref(), Some("v1"));
    let confirmed = api.confirmed_mirror(&project, &release).unwrap().unwrap();
    assert_eq!(confirmed.incremental_from.as_deref(), Some("v1"));
    let ready = api
        .resolve(
            &project,
            release,
            Source::Mirrorchyan,
            Channel::Stable,
            "secret",
            &mut vec![],
        )
        .unwrap();
    assert_eq!(
        ready.select(None).unwrap().incremental_from.as_deref(),
        Some("v1")
    );
    let requests = sent.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].contains("current_version=v1&cdk=secret"));
}

/// 基线不匹配的增量包不得成为可安装候选。
#[test]
fn startup_patch_rejects_mismatched_baseline() {
    let fixture = crate::install::tests::mirror_fixture();
    let project = Project::load(fixture.path()).unwrap();
    let (api, _) = server(vec![(
        200,
        "",
        json!({"code":0,"data":{"version_name":"v2","update_type":"incremental","incremental_from":"v0","url":"https://cdn.example/patch","sha256":"b".repeat(64),"filesize":100}}),
    )]);
    let release = api
        .check_for_startup(
            &project,
            Source::Mirrorchyan,
            Channel::Stable,
            "secret",
            &mut vec![],
        )
        .unwrap();
    assert!(
        api.resolve(
            &project,
            release,
            Source::Mirrorchyan,
            Channel::Stable,
            "secret",
            &mut vec![],
        )
        .is_err()
    );
}

/// 启动返回的异常整包与正常授权路径一样必须停止，不能触发来源回退。
#[test]
fn startup_bad_platform() {
    let (api, sent) = server(vec![(
        200,
        "",
        json!({"code":0,"data":{"version_name":"v2","update_type":"full","os":"linux","url":"https://cdn.example/full","sha256":"a".repeat(64)}}),
    )]);
    let err = api
        .check_for_startup(
            &demo(),
            Source::Auto,
            Channel::Stable,
            "secret",
            &mut vec![],
        )
        .unwrap_err();
    assert_eq!(err.code, 7);
    assert_eq!(sent.lock().unwrap().len(), 1);
}

/// 即使业务码为零，空数据也不能作为保存新凭据的依据。
#[test]
fn cdk_rejects_missing_version() {
    let (api, _) = server(vec![
        (200, "", json!({"code":0, "data":{"version_name":"v2"}})),
        (200, "", json!({"code":0, "data":{}})),
    ]);
    assert!(api.check_cdk(&demo(), Channel::Stable, "test-key").is_err());
}

/// 同一客户端的 ARM64 和 Linux 资产不得挤掉唯一可用的 Windows x64 整包。
#[test]
fn same_client_other_platforms() {
    for suffix in ["-PiCLI", "-MaaPiCli"] {
        let rows=["win-x86_64","win-aarch64","linux-x64"].map(|os|json!({"name":format!("Demo-{os}-v2{suffix}.zip"),"browser_download_url":"https://github.com/file","digest":format!("sha256:{}","f".repeat(64))}));
        let (api, _) = server(vec![(200, "", json!({"tag_name":"v2","assets":rows}))]);
        let r = api.by_tag(&demo(), "v2").unwrap();
        assert_eq!(
            r.select(None).unwrap().name,
            format!("Demo-win-x86_64-v2{suffix}.zip")
        );
    }
}
