use super::*;
use std::io::Write;
use zip::write::SimpleFileOptions;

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
