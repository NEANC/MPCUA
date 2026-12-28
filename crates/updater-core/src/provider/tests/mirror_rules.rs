use super::*;

/// 只让目标 v2 的 PiCLI 使用镜像，其他版本应回到对应的完整 GitHub 包。
fn restricted(provider: &mut Provider, clients: Value) {
    let doc = json!({"schema":1,"revision":2,"expires":"2099-01-01T00:00:00Z",
        "projects":[{"repo":"org/demo","project":"Demo","mirror":clients}]});
    provider.catalog = Arc::new(Catalog::parse(&serde_json::to_vec(&doc).unwrap()).unwrap());
}

/// 镜像禁用时连首个启动请求都不能携带 CDK，显式镜像也不能绕过策略。
#[test]
fn blocked_route_sends_no_cdk() {
    let (mut api, requests) = server(vec![(200, "", json!({"tag_name":"v2"}))]);
    restricted(&mut api, json!([]));
    let got = api
        .check_for_startup(
            &demo(),
            Source::Auto,
            Channel::Stable,
            "secret",
            &mut vec![],
        )
        .unwrap();
    assert_eq!(got.source, Source::Github);
    assert!(api.check_cdk(&demo(), Channel::Stable, "secret").is_err());
    assert!(
        api.check(&demo(), Source::Mirrorchyan, Channel::Stable, &mut vec![])
            .is_err()
    );
    assert_eq!(
        *requests.lock().unwrap(),
        ["GET /repos/org/demo/releases/latest HTTP/1.1"]
    );
}

/// 版本受限时先查公开标签，再决定能否带密钥请求，同标签回退禁止查询 latest。
#[test]
fn ranged_route_checks_target_first() {
    for tag in ["v2", "v3"] {
        let (mut api, requests) = server(vec![
            (200, "", json!({"code":0,"data":{"version_name":tag}})),
            (
                200,
                "",
                if tag == "v2" {
                    json!({"code":0,"data":{"version_name":tag,"cdk_expired_time":1800000000}})
                } else {
                    json!({"tag_name":tag})
                },
            ),
        ]);
        restricted(
            &mut api,
            json!([{"rid":"Demo-picli","client":"PiCLI","from":"v2","to":"v2"}]),
        );
        let got = api
            .check_for_startup(
                &demo(),
                Source::Auto,
                Channel::Stable,
                "secret",
                &mut vec![],
            )
            .unwrap();
        assert_eq!(got.tag, tag);
        let sent = requests.lock().unwrap();
        assert_eq!(sent.len(), 2);
        assert!(sent[0].contains("cdk=&"));
        if tag == "v2" {
            assert!(sent[1].contains("cdk=secret&"));
            assert_eq!(got.expires, Some(1800000000));
        } else {
            assert_eq!(sent[1], "GET /repos/org/demo/releases/tags/v3 HTTP/1.1");
        }
    }
}

/// 已经取得的链接也必须服从新规则，手选镜像失效时不改源。
#[test]
fn new_rules_override_authorized_mirror() {
    let (mut api, requests) = server(vec![(
        200,
        "",
        json!({"code":0,"data":{"version_name":"v2","url":"https://cdn.example/test","sha256":"b".repeat(64),"update_type":"full"}}),
    )]);
    let release = api
        .check_for_startup(
            &demo(),
            Source::Auto,
            Channel::Stable,
            "secret",
            &mut vec![],
        )
        .unwrap();
    restricted(&mut api, json!([]));
    let error = api.confirmed_mirror(&demo(), &release).unwrap_err();
    assert_eq!(error.code, 5);
    assert_eq!(requests.lock().unwrap().len(), 1);
}

/// 验证 CDK 时遇到已切换客户端的标签应仅查公开版本。
#[test]
fn cdk_check_respects_target_version() {
    let (mut api, requests) = server(vec![
        (200, "", json!({"code":0,"data":{"version_name":"v3"}})),
        (200, "", json!({"code":0,"data":{"version_name":"v3"}})),
    ]);
    restricted(
        &mut api,
        json!([{"rid":"Demo-picli","client":"PiCLI","from":"v2","to":"v2"}]),
    );
    assert!(api.check_cdk(&demo(), Channel::Stable, "secret").is_err());
    assert_eq!(requests.lock().unwrap().len(), 1);
}
