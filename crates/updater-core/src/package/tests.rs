use super::*;
use std::io::Write;
use zip::write::SimpleFileOptions;

/// 按上游的桌面包布局生成项目，拒绝错误仓库、架构和无关的镜像资源。
#[test]
fn ash_arms_identity() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let pi = |repo: &str, rid: &str, multi: bool| {
        let data = serde_json::json!({
            "name": "MaaAshArms", "interface_version": 2, "version":"v1.0.0-beta.111",
            "github": format!("https://github.com/{repo}"),
            "mirrorchyan_rid": rid, "mirrorchyan_multiplatform": multi
        });
        fs::write(root.join("interface.json"), data.to_string()).unwrap();
        Project::load(root)
    };
    let repo = "melancholyFishAndWater/MaaAshArms";
    fs::write(root.join("MaaAshArms.exe"), pe(0x8664)).unwrap();
    let p = pi(repo, "MaaAshArms", true).unwrap();
    assert_eq!(p.require_entry().unwrap(), "MaaAshArms.exe");
    assert!(p.mirror_enabled);
    assert_eq!(p.repo, repo);
    assert!(!pi(repo, "other-PiCLI", true).unwrap().mirror_enabled);
    assert!(!pi(repo, "MaaAshArms", false).unwrap().mirror_enabled);
    assert!(pi("other/MaaAshArms", "MaaAshArms", true).is_err());
    fs::write(root.join("MaaAshArms.exe"), pe(0xaa64)).unwrap();
    assert!(pi(repo, "MaaAshArms", true).is_err());
    fs::remove_file(root.join("MaaAshArms.exe")).unwrap();
    assert!(pi(repo, "MaaAshArms", true).is_err());
}

/// 整包中必须含 MXU、框架、运行时和任务，用户配置、日志和更新器不参与覆盖。
#[test]
fn ash_arms_full_package() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let pi = br#"{"name":"MaaAshArms","version":"v1.0.0-beta.112","interface_version":2,"github":"melancholyFishAndWater/MaaAshArms"}"#;
    fs::write(root.join("interface.json"), pi).unwrap();
    fs::write(root.join("MaaAshArms.exe"), pe(0x8664)).unwrap();
    let p = Project::load(root).unwrap();
    let zip = root.join("package.zip");
    let mut writer = zip::ZipWriter::new(File::create(&zip).unwrap());
    for (name, data) in [
        ("MaaAshArms.exe", pe(0x8664)),
        ("interface.json", pi.to_vec()),
        ("maafw/MaaFramework.dll", pe(0x8664)),
        ("python/python.exe", pe(0x8664)),
        ("resource/pipeline/start.json", b"{}".to_vec()),
        ("agent/main.py", b"pass".to_vec()),
        ("config/settings.json", b"new".to_vec()),
        ("debug/mxu-tauri.log", b"new".to_vec()),
        ("MaaAshArmsUpdater.exe", b"bad".to_vec()),
    ] {
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&data).unwrap();
    }
    drop(writer.finish().unwrap());
    let dest = root.join("stage");
    let tag = "v1.0.0-beta.112";
    let names = unpack(&zip, &dest, &p, tag).unwrap();
    assert_eq!(names.len(), 6);
    assert!(!dest.join("config").exists());
    assert!(!dest.join("debug").exists());
    assert!(!dest.join("MaaAshArmsUpdater.exe").exists());
    for file in [
        "maafw/MaaFramework.dll",
        "python/python.exe",
        "agent/main.py",
        "resource",
    ] {
        fs::rename(dest.join(file), root.join("missing")).unwrap();
        assert_eq!(check_tree(&dest, &p, tag).unwrap_err().code, 7, "{file}");
        fs::rename(root.join("missing"), dest.join(file)).unwrap();
    }
}

/// 合成最小 PE 头，不运行测试程序。
pub(crate) fn pe(machine: u16) -> Vec<u8> {
    let mut b = vec![0u8; 128];
    b[0..2].copy_from_slice(b"MZ");
    b[60..64].copy_from_slice(&64u32.to_le_bytes());
    b[64..68].copy_from_slice(b"PE\0\0");
    b[68..70].copy_from_slice(&machine.to_le_bytes());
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
        fs::write(d.path().join("MaaPiCli.exe"), b"old").unwrap();
        let project = Project::load(d.path()).unwrap();
        let path = d.path().join("update.zip");
        let mut writer = zip::ZipWriter::new(File::create(&path).unwrap());
        for (name, bytes) in [
            ("interface.json", pi(id, ver).into_bytes()),
            ("MaaPiCli.exe", pe(machine)),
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
        assert!(!dest.join("config/keep.txt").exists());
    }
}
