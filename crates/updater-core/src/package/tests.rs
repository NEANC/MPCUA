use super::*;
use std::io::Write;
use zip::write::SimpleFileOptions;

/// 合成最小 PE 头，不运行测试程序。
pub(crate) fn pe(machine: u16) -> Vec<u8> {
    let mut b = vec![0u8; 176];
    b[0..2].copy_from_slice(b"MZ");
    b[60..64].copy_from_slice(&64u32.to_le_bytes());
    b[64..68].copy_from_slice(b"PE\0\0");
    b[68..70].copy_from_slice(&machine.to_le_bytes());
    b[156..158].copy_from_slice(&3u16.to_le_bytes());
    b[160..168].copy_from_slice(b"MaaPiCli");
    b
}

/// 验证包成员不允许穿越、保留名、设备文件和替代数据流。
#[test]
fn windows_paths() {
    for name in [
        "../x",
        "a/../x",
        "/x",
        "foo\\..\\x",
        "C:/out",
        "NUL.txt",
        "com1",
        "foo.exe:ads",
        "a. /b",
        "x//b",
        ".maa-updater/backup/a",
        ".MPcUa/settings.json",
        "./f",
        "PROGRA~1/b",
        "data/CONFIG~1.JSO",
    ] {
        assert!(safe_path(name).is_err(), "{name}");
    }
    assert!(safe_path("资源 中文/test.json").is_ok());
    assert!(safe_path("resource/base/image/Limbo/LimboAwards1~4.png").is_ok());
}

/// 构造完整 ZIP，验证架构、项目、版本和重复文件名都受到约束。
#[test]
fn validate_package() {
    for (id, ver, machine, duplicate, ok) in [
        ("demo", "2", 0x8664, false, true),
        ("other", "2", 0x8664, false, false),
        ("demo", "1", 0x8664, false, false),
        ("demo", "2", 0xaa64, false, false),
        ("demo", "2", 0x8664, true, false),
    ] {
        let d = tempfile::tempdir().unwrap();
        let pi = |n: &str, v: &str| {
            format!(r#"{{"interface_version":2,"name":"{n}","version":"{v}","github":"x/demo"}}"#)
        };
        fs::write(d.path().join("interface.json"), pi("demo", "1")).unwrap();
        fs::write(d.path().join("MaaPiCli.exe"), pe(0x8664)).unwrap();
        fs::write(d.path().join("MaaFramework.dll"), pe(0x8664)).unwrap();
        let project = Project::load(d.path()).unwrap();
        let path = d.path().join("update.zip");
        let mut writer = zip::ZipWriter::new(File::create(&path).unwrap());
        for (name, bytes) in [
            ("interface.json", pi(id, ver).into_bytes()),
            ("MaaPiCli.exe", pe(machine)),
            ("MaaFramework.dll", pe(0x8664)),
            (
                if duplicate {
                    "INTERFACE.JSON"
                } else {
                    "config/keep.txt"
                },
                b"bad".to_vec(),
            ),
        ] {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(&bytes).unwrap();
        }
        drop(writer.finish().unwrap());
        let dest = d.path().join("stage");
        assert_eq!(unpack(&path, &dest, &project, "v2.0").is_ok(), ok);
        if ok {
            let mut other = project.clone();
            other.repo = "other/demo".into();
            assert!(unpack(&path, &d.path().join("wrong-repo"), &other, "v2.0").is_err());
        }
        assert!(!dest.join("config/keep.txt").exists());
    }
}

/// 安装后的完整包检查必须返回可与下载前预判比对的客户端身份。
#[test]
fn inspect_reports_package_client() {
    let d = tempfile::tempdir().unwrap();
    let pi = |version: &str| {
        format!(
            r#"{{"interface_version":2,"name":"demo","version":"{version}","github":"x/demo"}}"#
        )
    };
    fs::write(d.path().join("interface.json"), pi("v1")).unwrap();
    fs::write(d.path().join("MaaPiCli.exe"), pe(0x8664)).unwrap();
    fs::write(d.path().join("MaaFramework.dll"), pe(0x8664)).unwrap();
    let project = Project::load(d.path()).unwrap();

    let dest = d.path().join("stage");
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join("interface.json"), pi("v2")).unwrap();
    let mut entry = pe(0x8664);
    entry[156..158].copy_from_slice(&2u16.to_le_bytes());
    entry.extend_from_slice(b"mxu_lib::");
    fs::write(dest.join("MXU.exe"), entry).unwrap();
    fs::create_dir(dest.join("maafw")).unwrap();
    fs::write(dest.join("maafw/MaaFramework.dll"), pe(0x8664)).unwrap();

    let inspected = inspect(&dest, &project, "v2").unwrap();
    assert_eq!(inspected.client.as_deref(), Some("MXU"));
}

/// 带唯一外层目录的项目按 PI 所在层展开，保护配置和日志。
#[test]
fn wrapper_root() {
    let d = tempfile::tempdir().unwrap();
    let zip = d.path().join("test.zip");
    let mut writer = zip::ZipWriter::new(File::create(&zip).unwrap());
    for name in [
        "App/interface.json",
        "App/config/user.json",
        "App/resource/任务.json",
        "App/logs/history",
    ] {
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"{}").unwrap();
    }
    writer.finish().unwrap();
    let dest = d.path().join("out");
    let files = extract(&zip, &dest).unwrap();
    assert_eq!(files, ["interface.json", "resource/任务.json"]);
}

/// 文件名解码后须原样用于路径校验、写入和增量清单匹配。
#[test]
fn unicode_zip_names() {
    let d = tempfile::tempdir().unwrap();
    let zip = d.path().join("delta.zip");
    let mut writer = zip::ZipWriter::new(File::create(&zip).unwrap());
    let name = "资源/关卡 ①.json";
    writer
        .start_file("changes.json", SimpleFileOptions::default())
        .unwrap();
    writer
        .write_all(serde_json::json!({"added": [name]}).to_string().as_bytes())
        .unwrap();
    writer
        .start_file(name, SimpleFileOptions::default())
        .unwrap();
    writer.write_all(b"{}").unwrap();
    writer.finish().unwrap();
    let dest = d.path().join("out");
    let changes = unpack_incremental(&zip, &dest).unwrap();
    assert_eq!(changes.added, [name]);
    assert_eq!(fs::read(dest.join(name)).unwrap(), b"{}");
}

/// 验证增量清单与新增、修改、删除路径及显式目录一致。
#[test]
fn incremental_package() {
    let d = tempfile::tempdir().unwrap();
    let zip = d.path().join("delta.zip");
    let mut writer = zip::ZipWriter::new(File::create(&zip).unwrap());
    writer
        .start_file("changes.json", SimpleFileOptions::default())
        .unwrap();
    writer
        .write_all(br#"{"added":["new.bin"],"modified":["old.bin"],"deleted":["gone.bin"],"added_dir":["empty"],"deleted_dir":["stale"]}"#)
        .unwrap();
    for (name, value) in [("new.bin", b"new".as_slice()), ("old.bin", b"update")] {
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(value).unwrap();
    }
    writer
        .add_directory("empty/", SimpleFileOptions::default())
        .unwrap();
    writer.finish().unwrap();
    let dest = d.path().join("stage");
    let changes = unpack_incremental(&zip, &dest).unwrap();
    assert_eq!(changes.added, ["new.bin"]);
    assert_eq!(changes.modified, ["old.bin"]);
    assert_eq!(changes.deleted, ["gone.bin"]);
    assert_eq!(changes.added_dir, ["empty"]);
    assert_eq!(changes.deleted_dir, ["stale"]);
    assert_eq!(fs::read(dest.join("new.bin")).unwrap(), b"new");
    assert_eq!(fs::read(dest.join("old.bin")).unwrap(), b"update");
    assert!(dest.join("empty").is_dir());
    assert!(!dest.join("changes.json").exists());
}

/// 校验清单必须位于 ZIP 根目录且只接受已知字段和正确类型。
#[test]
fn incremental_manifest_shape() {
    for (manifest_name, json) in [
        ("changes.json", r#"{"added":["a"],"other":[]}"#),
        ("changes.json", r#"{"added":"a"}"#),
        ("changes.json", r#"{}"#),
        ("nested/changes.json", r#"{"added":["a"]}"#),
    ] {
        let d = tempfile::tempdir().unwrap();
        let zip = d.path().join("delta.zip");
        let mut writer = zip::ZipWriter::new(File::create(&zip).unwrap());
        writer
            .start_file(manifest_name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(json.as_bytes()).unwrap();
        if manifest_name == "changes.json" {
            writer
                .start_file("a", SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"a").unwrap();
        }
        writer.finish().unwrap();
        assert!(unpack_incremental(&zip, &d.path().join("stage")).is_err());
    }
}

/// 拒绝路径冲突、大小写别名、文件目录别名和 ZIP 内容不匹配。
#[test]
fn incremental_path_conflicts() {
    for (manifest, entries) in [
        (
            r#"{"added":["a"],"modified":["A"]}"#,
            vec![("a", false), ("A", false)],
        ),
        (
            r#"{"added":["a"],"added_dir":["a"]}"#,
            vec![("a", false), ("a/", true)],
        ),
        (
            r#"{"added":["a","a/b"]}"#,
            vec![("a", false), ("a/b", false)],
        ),
        (
            r#"{"added":["a/b"]}"#,
            vec![("unrelated/", true), ("a/b", false)],
        ),
        (
            r#"{"deleted_dir":["old"],"added":["old/new"]}"#,
            vec![("old/new", false)],
        ),
        (r#"{"added":["a"]}"#, vec![("a", false), ("extra", false)]),
        (r#"{"added":["missing"]}"#, vec![("a", false)]),
        (
            r#"{"added":["a"]}"#,
            vec![("a", false), ("unlisted/", true)],
        ),
    ] {
        let d = tempfile::tempdir().unwrap();
        let zip = d.path().join("delta.zip");
        let mut writer = zip::ZipWriter::new(File::create(&zip).unwrap());
        writer
            .start_file("changes.json", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(manifest.as_bytes()).unwrap();
        for (name, dir) in entries {
            if dir {
                writer
                    .add_directory(name, SimpleFileOptions::default())
                    .unwrap();
            } else {
                writer
                    .start_file(name, SimpleFileOptions::default())
                    .unwrap();
                writer.write_all(b"x").unwrap();
            }
        }
        writer.finish().unwrap();
        assert!(unpack_incremental(&zip, &d.path().join("stage")).is_err());
    }
}

/// 清单和 ZIP 都不能读写配置、日志、调试文件或更新器状态目录。
#[test]
fn incremental_protected_paths() {
    for name in [
        "config/user.json",
        "logs/current.log",
        "debug/state.json",
        ".mpcua/settings.json",
        ".maa-updater/backup/file",
    ] {
        let d = tempfile::tempdir().unwrap();
        let zip = d.path().join("delta.zip");
        let mut writer = zip::ZipWriter::new(File::create(&zip).unwrap());
        writer
            .start_file("changes.json", SimpleFileOptions::default())
            .unwrap();
        writer
            .write_all(format!(r#"{{"added":["{name}"]}}"#).as_bytes())
            .unwrap();
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"protected").unwrap();
        writer.finish().unwrap();
        assert!(unpack_incremental(&zip, &d.path().join("stage")).is_err());
    }

    let d = tempfile::tempdir().unwrap();
    let zip = d.path().join("delta.zip");
    let mut writer = zip::ZipWriter::new(File::create(&zip).unwrap());
    writer
        .start_file("changes.json", SimpleFileOptions::default())
        .unwrap();
    writer.write_all(br#"{"added":["safe.bin"]}"#).unwrap();
    writer
        .start_file("safe.bin", SimpleFileOptions::default())
        .unwrap();
    writer.write_all(b"safe").unwrap();
    writer
        .start_file("config/unlisted.json", SimpleFileOptions::default())
        .unwrap();
    writer.write_all(b"protected").unwrap();
    writer.finish().unwrap();
    assert!(unpack_incremental(&zip, &d.path().join("stage")).is_err());
}

/// 允许嵌套删除目录，并允许新增目录仅由清单声明而不写入 ZIP 目录项。
#[test]
fn incremental_nested_directories() {
    let d = tempfile::tempdir().unwrap();
    let zip = d.path().join("delta.zip");
    let mut writer = zip::ZipWriter::new(File::create(&zip).unwrap());
    writer
        .start_file("changes.json", SimpleFileOptions::default())
        .unwrap();
    writer
        .write_all(br#"{"added":["icons/light/logo"],"deleted":["old/sub/logo"],"added_dir":["icons","icons/light"],"deleted_dir":["old","old/sub"]}"#)
        .unwrap();
    writer
        .start_file("icons/light/logo", SimpleFileOptions::default())
        .unwrap();
    writer.write_all(b"logo").unwrap();
    writer.finish().unwrap();
    let dest = d.path().join("stage");
    let changes = unpack_incremental(&zip, &dest).unwrap();
    assert_eq!(changes.added_dir, ["icons", "icons/light"]);
    assert_eq!(changes.deleted_dir, ["old", "old/sub"]);
    assert!(dest.join("icons/light/logo").is_file());
    assert!(dest.join("icons/light").is_dir());
}
