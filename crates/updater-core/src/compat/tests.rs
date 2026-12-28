use super::*;
use crate::provider::Asset;
use std::path::PathBuf;

/// MaaAshArms 两个相邻版本端点分别绑定到 MFAA 与 MXU。
#[test]
fn tag_bounds_are_inclusive() {
    let catalog = Catalog::builtin();
    let mut first_mfaa = asset("MaaAshArms-win-x86_64-v1.0.0-beta.101.zip");
    catalog.classify(
        &project("MaaAshArms", "melancholyFishAndWater/MaaAshArms", None),
        "v1.0.0-beta.101",
        &mut first_mfaa,
    );
    assert_eq!(first_mfaa.client.as_deref(), Some("MFAA"));

    let mut first_mxu = asset("MaaAshArms-win-x86_64-v1.0.0-beta.101-MXU.zip");
    catalog.classify(
        &project("MaaAshArms", "melancholyFishAndWater/MaaAshArms", None),
        "v1.0.0-beta.101",
        &mut first_mxu,
    );
    assert_eq!(first_mxu.client.as_deref(), Some("MXU"));

    let mut mfaa = asset("MaaAshArms-win-x86_64-v1.0.0-beta.110.zip");
    catalog.classify(
        &project(
            "MaaAshArms",
            "melancholyFishAndWater/MaaAshArms",
            Some("MaaAshArms"),
        ),
        "v1.0.0-beta.110",
        &mut mfaa,
    );
    assert_eq!(mfaa.client.as_deref(), Some("MFAA"));

    let mut mxu = asset("MaaAshArms-win-x86_64-v1.0.0-beta.111.zip");
    catalog.classify(
        &project(
            "MaaAshArms",
            "melancholyFishAndWater/MaaAshArms",
            Some("MaaAshArms"),
        ),
        "v1.0.0-beta.111",
        &mut mxu,
    );
    assert_eq!(mxu.client.as_deref(), Some("MXU"));

    let mut last_mxu = asset("MaaAshArms-win-x86_64-v1.0.0-beta.115.zip");
    catalog.classify(
        &project(
            "MaaAshArms",
            "melancholyFishAndWater/MaaAshArms",
            Some("MaaAshArms"),
        ),
        "v1.0.0-beta.115",
        &mut last_mxu,
    );
    assert_eq!(last_mxu.client.as_deref(), Some("MXU"));

    let mut outside = asset("MaaAshArms-win-x86_64-v1.0.0-beta.116.zip");
    catalog.classify(
        &project(
            "MaaAshArms",
            "melancholyFishAndWater/MaaAshArms",
            Some("MaaAshArms"),
        ),
        "v1.0.0-beta.116",
        &mut outside,
    );
    assert_eq!(outside.client, None);
}

/// 相似项目名、仓库或 RID 不能继承其他项目的例外。
#[test]
fn fork_cannot_inherit_rules() {
    let catalog = Catalog::builtin();
    let mut fork = asset("MaaAshArms-win-x86_64-v1.0.0-beta.110.zip");
    catalog.classify(
        &project("MaaAshArmsFork", "someone/MaaAshArms", Some("MaaAshArms")),
        "v1.0.0-beta.110",
        &mut fork,
    );
    assert_eq!(fork.client, None);
    let mut wrong_repo = asset("MaaAshArms-win-x86_64-v1.0.0-beta.110.zip");
    catalog.classify(
        &project("MaaAshArms", "someone/MaaAshArms", Some("MaaAshArms")),
        "v1.0.0-beta.110",
        &mut wrong_repo,
    );
    assert_eq!(wrong_repo.client, None);
    let mut wrong_rid = asset("MaaAshArms-win-x86_64-v1.0.0-beta.110.zip");
    catalog.classify(
        &project(
            "MaaAshArms",
            "melancholyFishAndWater/MaaAshArms",
            Some("other"),
        ),
        "v1.0.0-beta.110",
        &mut wrong_rid,
    );
    assert_eq!(wrong_rid.client, None);
}

/// 明确禁用项覆盖同文件名的允许规则。
#[test]
fn deny_beats_label() {
    let catalog = Catalog::parse(br#"{"schema":1,"revision":2,"expires":"2099-01-01T00:00:00Z","projects":[{"repo":"org/demo","project":"Demo","assets":[{"file":"Demo-win-x86_64-{tag}.zip","client":"MFAA","from":"v1.0.0","to":"v2.0.0"}],"deny":[{"file":"Demo-win-x86_64-v2.0.0.zip","from":"v2.0.0","to":"v2.0.0"}]}]}"#).unwrap();
    let mut denied = asset("Demo-win-x86_64-v2.0.0.zip");
    denied.client = Some("MFAA".into());
    catalog.classify(&project("Demo", "org/demo", None), "v2.0.0", &mut denied);
    assert_eq!(denied.client.as_deref(), Some("MFAA"));
    assert!(denied.reason.is_some());
}

/// 当前版本已有允许模板时，其他名称和客户端标记都被禁用。
#[test]
fn allowlist_rejects_nonmatching_asset_without_overwriting_client() {
    let catalog = Catalog::builtin();
    let mut marked = asset("MaaAshArms-win-x86_64-v1.0.0-beta.110-MXU.zip");
    marked.client = Some("MXU".into());
    catalog.classify(
        &project(
            "MaaAshArms",
            "melancholyFishAndWater/MaaAshArms",
            Some("MaaAshArms"),
        ),
        "v1.0.0-beta.110",
        &mut marked,
    );
    assert_eq!(marked.client.as_deref(), Some("MXU"));
    assert!(marked.reason.is_some());
}

/// beta.101 到 beta.104 的附件例外不要求尚未声明的 RID。
#[test]
fn early_rule_does_not_require_rid() {
    let catalog = Catalog::builtin();
    let mut candidate = asset("MaaAshArms-win-x86_64-v1.0.0-beta.101.zip");
    let p = project("MaaAshArms", "melancholyFishAndWater/MaaAshArms", None);
    catalog.classify(&p, "v1.0.0-beta.101", &mut candidate);
    assert_eq!(candidate.client.as_deref(), Some("MFAA"));
    assert_eq!(
        catalog.mirror_route(&p, Some("v1.0.0-beta.101")),
        MirrorRoute::GithubOnly
    );
}

/// MaaAshArms 镜像只在 .105 起按已启用的 RID 与客户端范围开放。
#[test]
fn maaasharms_mirror_uses_rid_and_client_ranges() {
    let catalog = Catalog::builtin();
    let mut p = project(
        "MaaAshArms",
        "melancholyFishAndWater/MaaAshArms",
        Some("MaaAshArms"),
    );
    assert_eq!(
        catalog.mirror_route(&p, Some("v1.0.0-beta.104")),
        MirrorRoute::GithubOnly
    );
    assert_eq!(
        catalog.mirror_route(&p, Some("v1.0.0-beta.105")),
        MirrorRoute::Allowed
    );
    p.client = Some("MXU".into());
    assert_eq!(
        catalog.mirror_route(&p, Some("v1.0.0-beta.110")),
        MirrorRoute::GithubOnly
    );
    assert_eq!(
        catalog.mirror_route(&p, Some("v1.0.0-beta.111")),
        MirrorRoute::Allowed
    );
}

/// 重叠版本区间将同一模板分配给不同客户端时整份规则无效。
#[test]
fn conflicting_rules_are_rejected() {
    let bytes = br#"{"schema":1,"revision":2,"expires":"2099-01-01T00:00:00Z","projects":[{"repo":"org/demo","project":"Demo","assets":[{"file":"Demo-{tag}.zip","client":"MFAA","from":"v1.0.0","to":"v2.0.0"},{"file":"Demo-{tag}.zip","client":"MXU","from":"v2.0.0","to":"v3.0.0"}]}]}"#;
    assert!(Catalog::parse(bytes).is_err());
}

/// 同一发行包和同一镜像的归属不能由 JSON 的排列顺序决定。
#[test]
fn overlapping_ui_routes_are_rejected() {
    for rules in [
        serde_json::json!({"assets":[
            {"file":"Demo-{os}-{arch}-{tag}.zip","client":"MFAA","from":"v1","to":"v3"},
            {"file":"Demo-win-x64-{tag}.zip","client":"MXU","from":"v2","to":"v4"}
        ]}),
        serde_json::json!({"mirror":[
            {"rid":"Demo","client":"MFAA"},
            {"rid":"Demo","client":"MXU","from":"v2","to":"v4"}
        ]}),
    ] {
        let mut project = rules;
        project["repo"] = "org/demo".into();
        project["project"] = "Demo".into();
        let snapshot = serde_json::json!({"schema":1,"revision":2,"expires":"2099-01-01T00:00:00Z","projects":[project]});
        assert!(Catalog::parse(&serde_json::to_vec(&snapshot).unwrap()).is_err());
    }
}

/// 仓库定位符必须是合法的两段式 GitHub 项目路径。
#[test]
fn invalid_repository_is_rejected() {
    let bytes = br#"{"schema":1,"revision":2,"expires":"2099-01-01T00:00:00Z","projects":[{"repo":"https://github.com/org/demo","project":"Demo","assets":[]}]}"#;
    assert!(Catalog::parse(bytes).is_err());
}

/// 同一 RID 可服务多个 UI 时，只有对应客户端的镜像白名单可通过。
#[test]
fn shared_rid_requires_client() {
    let catalog = Catalog::parse(br#"{"schema":1,"revision":2,"expires":"2099-01-01T00:00:00Z","projects":[{"repo":"melancholyFishAndWater/MaaAshArms","project":"MaaAshArms","mirror":[{"rid":"MaaAshArms","client":"MFAA","from":"v1.0.0-beta.101","to":"v1.0.0-beta.110"},{"rid":"MaaAshArms","client":"MXU","from":"v1.0.0-beta.111","to":"v1.0.0-beta.115"}],"assets":[],"deny":[]}]}"#).unwrap();
    let p = project(
        "MaaAshArms",
        "melancholyFishAndWater/MaaAshArms",
        Some("MaaAshArms"),
    );
    assert_eq!(
        catalog.mirror_route(&p, Some("v1.0.0-beta.110")),
        MirrorRoute::Allowed
    );
    assert_eq!(
        catalog.mirror_route(&p, Some("v1.0.0-beta.111")),
        MirrorRoute::GithubOnly
    );
    let mut other = p.clone();
    other.client = Some("MXU".into());
    assert_eq!(
        catalog.mirror_route(&other, Some("v1.0.0-beta.111")),
        MirrorRoute::Allowed
    );
}

/// M9A 的两个已确认 RID 分别绑定 UI，PiCLI 发行仓库不启用镜像。
#[test]
fn m9a_rid_is_bound_to_client() {
    let catalog = Catalog::builtin();
    let mut mfaa = project("m9a", "MAA1999/M9A", Some("M9A"));
    assert_eq!(catalog.mirror_route(&mfaa, None), MirrorRoute::Allowed);
    mfaa.rid = Some("M9A-MXU".into());
    assert_eq!(catalog.mirror_route(&mfaa, None), MirrorRoute::GithubOnly);
    let mut mxu = mfaa.clone();
    mxu.client = Some("MXU".into());
    assert_eq!(catalog.mirror_route(&mxu, None), MirrorRoute::Allowed);
    let picli = project("m9a", "MAA1999/m9a-cli", Some("M9A"));
    assert_eq!(catalog.mirror_route(&picli, None), MirrorRoute::GithubOnly);
}

/// 构造最小项目身份供纯规则测试使用。
fn project(project: &str, repo: &str, rid: Option<&str>) -> Project {
    Project {
        root: PathBuf::new(),
        interface_version: 2,
        project: project.into(),
        label: project.into(),
        current_version: "v1.0.0".into(),
        declared_repo: repo.into(),
        repo: repo.into(),
        entry: Some("app.exe".into()),
        client: Some("MFAA".into()),
        architecture: Some("x64".into()),
        reason: None,
        cli_paths: vec![],
        adapted: false,
        rid: rid.map(str::to_owned),
        multiplatform: Some(true),
        mirror_enabled: rid.is_some(),
    }
}

/// 构造没有预先归属的 Windows x64 ZIP 附件。
fn asset(name: &str) -> Asset {
    Asset {
        repo: "melancholyFishAndWater/MaaAshArms".into(),
        name: name.into(),
        size: Some(1),
        sha256: Some("a".repeat(64)),
        client: None,
        architecture: Some("x64".into()),
        incremental_from: None,
        reason: None,
        url: "https://example.invalid/file".into(),
        api_url: None,
    }
}
