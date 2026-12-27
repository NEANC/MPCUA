use std::fs;
use updater_core::{Project, version::parse};

/// 生成包含 DOS 头、PE 签名和 COFF 机器类型的最小 PE 样本。
fn pe(machine: u16, subsystem: u16) -> Vec<u8> {
    let mut bytes = vec![0; 0xde];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[0x3c..0x40].copy_from_slice(&0x80_u32.to_le_bytes());
    bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
    bytes[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
    bytes[0x94..0x96].copy_from_slice(&70_u16.to_le_bytes());
    bytes[0x98..0x9a].copy_from_slice(&0x20b_u16.to_le_bytes());
    bytes[0xdc..0xde].copy_from_slice(&subsystem.to_le_bytes());
    bytes
}

/// 写入测试项目声明与给定架构的最小 PE。
fn project(root: &std::path::Path, name: &str, repo: &str) {
    fs::write(
        root.join("interface.json"),
        serde_json::json!({
            "interface_version": 2,
            "name": name,
            "version": "v1.2.3",
            "github": repo,
            "mirrorchyan_rid": if name.eq_ignore_ascii_case("m9a") { "M9A" } else { "Demo-PiCLI" },
            "mirrorchyan_multiplatform": true
        })
        .to_string(),
    )
    .unwrap();
}

/// 仅在入口和框架库均为有效 x64 PE 时识别 PiCLI。
#[test]
fn recognizes_cli_and_architecture() {
    let d = tempfile::tempdir().unwrap();
    project(d.path(), "Demo", "org/demo");
    fs::write(
        d.path().join("MaaPiCli.exe"),
        [pe(0x8664, 3), b"MaaPiCli".to_vec()].concat(),
    )
    .unwrap();
    fs::write(d.path().join("MaaFramework.dll"), pe(0x8664, 3)).unwrap();

    let p = Project::load(d.path()).unwrap();
    assert_eq!(p.entry.as_deref(), Some("MaaPiCli.exe"));
    assert_eq!(p.client.as_deref(), Some("PiCLI"));
    assert_eq!(p.architecture.as_deref(), Some("x64"));
    assert!(p.cli_paths.contains(&"MaaPiCli.exe".to_owned()));
}

/// 入口和依赖架构不一致时不得返回可安装入口。
#[test]
fn rejects_mixed_architecture_cli() {
    let d = tempfile::tempdir().unwrap();
    project(d.path(), "Demo", "org/demo");
    fs::write(
        d.path().join("MaaPiCli.exe"),
        [pe(0x8664, 3), b"MaaPiCli".to_vec()].concat(),
    )
    .unwrap();
    fs::write(d.path().join("MaaFramework.dll"), pe(0x014c, 3)).unwrap();

    let p = Project::load(d.path()).unwrap();
    assert!(p.entry.is_none());
    assert!(p.reason.is_some());
    assert!(!p.mirror_enabled);
}

/// M9A 按客户端身份选仓，纯 PiCLI 使用专用仓且不启用镜像。
#[test]
fn m9a_cli_repository_and_mirror() {
    let d = tempfile::tempdir().unwrap();
    project(d.path(), "M9A", "MAA1999/M9A");
    let mut exe = pe(0x8664, 3);
    exe.extend_from_slice(b"MaaPiCli");
    fs::write(d.path().join("M9A.exe"), exe).unwrap();
    fs::create_dir(d.path().join("maafw")).unwrap();
    fs::write(d.path().join("maafw/MaaFramework.dll"), pe(0x8664, 3)).unwrap();
    let p = Project::load(d.path()).unwrap();
    assert_eq!(p.client.as_deref(), Some("PiCLI"));
    assert_eq!(p.repo, "MAA1999/m9a-cli");
    assert!(!p.mirror_enabled);
}

/// 相同入口名的 M9A UI 通过 PE 子系统标识和发行布局分仓。
#[test]
fn m9a_ui_repository_and_cli_paths() {
    let mxu = tempfile::tempdir().unwrap();
    project(mxu.path(), "M9A", "MAA1999/M9A");
    let mut exe = pe(0x8664, 2);
    exe.extend_from_slice(b"mxu_lib::commands");
    fs::write(mxu.path().join("m9a.exe"), exe).unwrap();
    fs::create_dir(mxu.path().join("maafw")).unwrap();
    fs::write(mxu.path().join("maafw/MaaFramework.dll"), pe(0x8664, 3)).unwrap();
    let p = Project::load(mxu.path()).unwrap();
    assert_eq!(p.client.as_deref(), Some("MXU"));
    assert_eq!(p.repo, "MAA1999/M9A");
    assert!(p.mirror_enabled);
    assert!(p.cli_paths.is_empty());

    let mfaa = tempfile::tempdir().unwrap();
    project(mfaa.path(), "M9A", "MAA1999/M9A");
    let mut exe = pe(0x8664, 2);
    exe.extend_from_slice(b"MFAAvalonia.dll");
    fs::write(mfaa.path().join("m9a.exe"), exe).unwrap();
    fs::write(mfaa.path().join("MFAAvalonia.dll"), b"managed").unwrap();
    fs::write(mfaa.path().join("MFAAvalonia.runtimeconfig.json"), "{}").unwrap();
    fs::write(mfaa.path().join("MFAAvalonia.deps.json"), "{}").unwrap();
    fs::create_dir_all(mfaa.path().join("runtimes/win-x64/native")).unwrap();
    fs::write(
        mfaa.path().join("runtimes/win-x64/native/MaaFramework.dll"),
        pe(0x8664, 3),
    )
    .unwrap();
    let p = Project::load(mfaa.path()).unwrap();
    assert_eq!(p.client.as_deref(), Some("MFAA"));
    assert_eq!(p.repo, "MAA1999/M9A");
    assert!(p.mirror_enabled);
    assert!(p.cli_paths.is_empty());
}

/// 两个完整 UI 发行布局同时存在时拒绝自动选择入口。
#[test]
fn rejects_multiple_ui_clients() {
    let d = tempfile::tempdir().unwrap();
    project(d.path(), "Demo", "org/demo");
    let mut mxu = pe(0x8664, 2);
    mxu.extend_from_slice(b"mxu_lib::commands");
    fs::write(d.path().join("MXU.exe"), mxu).unwrap();
    fs::create_dir(d.path().join("maafw")).unwrap();
    fs::write(d.path().join("maafw/MaaFramework.dll"), pe(0x8664, 3)).unwrap();
    let mut mfaa = pe(0x8664, 2);
    mfaa.extend_from_slice(b"MFAAvalonia.dll");
    fs::write(d.path().join("MFAA.exe"), mfaa).unwrap();
    fs::write(d.path().join("MFAAvalonia.dll"), b"managed").unwrap();
    fs::write(d.path().join("MFAA.runtimeconfig.json"), "{}").unwrap();
    fs::write(d.path().join("MFAA.deps.json"), "{}").unwrap();
    fs::create_dir_all(d.path().join("runtimes/win-x64/native")).unwrap();
    fs::write(
        d.path().join("runtimes/win-x64/native/MaaFramework.dll"),
        pe(0x8664, 3),
    )
    .unwrap();
    let p = Project::load(d.path()).unwrap();
    assert!(p.entry.is_none());
    assert_eq!(
        p.reason.as_deref(),
        Some("发现多个 UI 入口，无法安全确定当前客户端")
    );
}

/// UI 与 CLI 共存时保留 UI 身份并列出旁边的 CLI 入口。
#[test]
fn prefers_ui_and_records_adjacent_cli() {
    let d = tempfile::tempdir().unwrap();
    project(d.path(), "Demo", "org/demo");
    let mut ui = pe(0x8664, 2);
    ui.extend_from_slice(b"mxu_lib::commands");
    fs::write(d.path().join("MXU.exe"), ui).unwrap();
    fs::create_dir(d.path().join("maafw")).unwrap();
    fs::write(d.path().join("maafw/MaaFramework.dll"), pe(0x8664, 3)).unwrap();
    fs::write(
        d.path().join("MaaPiCli.exe"),
        [pe(0x8664, 3), b"MaaPiCli".to_vec()].concat(),
    )
    .unwrap();
    fs::write(d.path().join("MaaFramework.dll"), pe(0x8664, 3)).unwrap();

    let p = Project::load(d.path()).unwrap();
    assert_eq!(p.entry.as_deref(), Some("MXU.exe"));
    assert_eq!(p.client.as_deref(), Some("MXU"));
    assert!(p.cli_paths.contains(&"MaaPiCli.exe".to_owned()));
    assert!(p.cli_paths.contains(&"MaaFramework.dll".to_owned()));
    assert!(!p.cli_paths.contains(&"maafw/MaaFramework.dll".to_owned()));
}

/// 未知 UI 痕迹与 PiCLI 并存时不把目录回退识别成纯 CLI。
#[test]
fn unknown_ui_blocks_cli_fallback() {
    let d = tempfile::tempdir().unwrap();
    project(d.path(), "Demo", "org/demo");
    fs::write(
        d.path().join("MaaPiCli.exe"),
        [pe(0x8664, 3), b"MaaPiCli".to_vec()].concat(),
    )
    .unwrap();
    fs::write(d.path().join("MaaFramework.dll"), pe(0x8664, 3)).unwrap();
    fs::write(d.path().join("Mystery.exe"), pe(0x8664, 2)).unwrap();

    let p = Project::load(d.path()).unwrap();
    assert!(p.entry.is_none());
    assert!(
        p.reason
            .as_deref()
            .is_some_and(|reason| reason.contains("无法识别"))
    );
}

/// 有效 RID 只表示可查版，不能作为可直接下载的依据。
#[test]
fn mirror_identity() {
    let d = tempfile::tempdir().unwrap();
    project(d.path(), "demo", "org/demo");
    fs::write(
        d.path().join("MaaPiCli.exe"),
        [pe(0x8664, 3), b"MaaPiCli".to_vec()].concat(),
    )
    .unwrap();
    fs::write(d.path().join("MaaFramework.dll"), pe(0x8664, 3)).unwrap();
    for (rid, enabled) in [
        ("Demo", true),
        ("Demo-MFAA", true),
        ("../unsafe", false),
        ("Demo-PiCLI", true),
        ("Demo_MaaPiCli", true),
    ] {
        let pi = serde_json::json!({"interface_version":2,"name":"demo","version":"1.2","github":"org/demo","mirrorchyan_rid":rid,"mirrorchyan_multiplatform":false});
        fs::write(d.path().join("interface.json"), pi.to_string()).unwrap();
        assert_eq!(
            Project::load(d.path()).unwrap().mirror_enabled,
            enabled,
            "{rid}"
        );
    }
}

/// 正式版优于同一版本的预发布，禁止把路径当版本号。
#[test]
fn version_order() {
    assert!(parse("v1.0.0-beta.2").unwrap() < parse("1.0-rc.1").unwrap());
    assert!(parse("V1.0.0-rc.1").unwrap() < parse("v1.0").unwrap());
    assert_eq!(parse("1").unwrap(), parse("v1.0.0").unwrap());
    assert!(parse("../1.0").is_err());
}

/// 声明了通用 RID 的 MXU 也可查版，下载时另行核验来源。
#[test]
fn general_gui_resource() {
    let d = tempfile::tempdir().unwrap();
    let pi = serde_json::json!({"interface_version":2,"name":"Demo","version":"v1","github":"org/demo","mirrorchyan_rid":"Demo","mirrorchyan_multiplatform":true});
    fs::write(d.path().join("interface.json"), pi.to_string()).unwrap();
    let mut ui = pe(0x8664, 2);
    ui.extend_from_slice(b"mxu_lib::commands");
    fs::write(d.path().join("Demo.exe"), ui).unwrap();
    fs::create_dir(d.path().join("maafw")).unwrap();
    fs::write(d.path().join("maafw/MaaFramework.dll"), pe(0x8664, 3)).unwrap();
    let p = Project::load(d.path()).unwrap();
    assert!(p.mirror_enabled);
}

/// MWU 部署必须带页面、更新器及同架构的原生库。
#[test]
fn webui_layout() {
    let d = tempfile::tempdir().unwrap();
    project(d.path(), "demo", "org/demo");
    fs::write(d.path().join("MWU.exe"), pe(0x8664, 2)).unwrap();
    fs::create_dir_all(d.path().join("page")).unwrap();
    fs::write(d.path().join("page/index.html"), "page").unwrap();
    fs::write(d.path().join("mwu-updater.exe"), pe(0x8664, 2)).unwrap();
    assert!(Project::load(d.path()).unwrap().entry.is_none());
    fs::create_dir_all(d.path().join("maa/bin")).unwrap();
    fs::write(d.path().join("maa/bin/MaaFramework.dll"), pe(0x8664, 3)).unwrap();
    assert_eq!(
        Project::load(d.path()).unwrap().client.as_deref(),
        Some("MWU")
    );
}

/// 仅改名为 MaaPiCli.exe 的普通控制台程序不能被当作项目入口。
#[test]
fn rejects_unrelated_console() {
    let d = tempfile::tempdir().unwrap();
    project(d.path(), "Demo", "org/demo");
    fs::write(d.path().join("MaaPiCli.exe"), pe(0x8664, 3)).unwrap();
    fs::write(d.path().join("MaaFramework.dll"), pe(0x8664, 3)).unwrap();
    assert!(Project::load(d.path()).unwrap().entry.is_none());
}
