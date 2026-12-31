use super::*;
use crate::install::{
    self,
    tests::{credential_guard, fixture},
};
use std::{collections::BTreeMap, fs, os::windows::fs::OpenOptionsExt};

/// WinCred 报告成功却没有返回记录时，不能当作未配置 CDK。
#[test]
fn missing_record_after_success_is_an_error() {
    // SAFETY: 空指针是允许的异常输入，不涉及任何真实凭据。
    let error = unsafe { take_record(null_mut()) }.unwrap_err();
    assert_eq!(error.code, 11);
}

/// 即使断言失败，也只删除这个临时项目对应的模拟凭据。
struct TestRecord(String);

impl Drop for TestRecord {
    /// 临时目录由 TempDir 清理，系统记录必须单独释放。
    fn drop(&mut self) {
        delete_record(&self.0).unwrap();
    }
}

/// 按旧版布局独立构造测试记录，不依赖新版写入逻辑。
fn legacy(name: &str) -> Vec<u8> {
    let key = [7; 32];
    let nonce = [3; 12];
    let encrypted = Aes256Gcm::new((&key).into())
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: b"private-old",
                aad: name.as_bytes(),
            },
        )
        .unwrap();
    let wrapped = dpapi(&key, name.as_bytes(), true).unwrap();
    [
        &(wrapped.len() as u16).to_le_bytes()[..],
        &wrapped,
        &nonce,
        &encrypted,
    ]
    .concat()
}

/// 迁移写入被拒时保留旧记录，重试成功后 WinCred 只剩封装密钥。
#[test]
fn cdk_migration() {
    let _credential_guard = credential_guard();
    let dir = fixture();
    let p = Project::load(dir.path()).unwrap();
    let name = TestRecord(target(&p));
    let old = legacy(&name.0);
    write_record(&name.0, &old).unwrap();
    let (state, lock) = install::lock_state(&p.root).unwrap();
    drop(lock);
    let file = state.join("cdk.dat");
    fs::write(&file, b"{}").unwrap();
    let held = fs::File::options()
        .read(true)
        .share_mode(1)
        .open(&file)
        .unwrap();
    assert!(load(&p).is_err());
    assert_eq!(read_record(&name.0).unwrap().unwrap(), old);
    drop(held);
    assert_eq!(load(&p).unwrap().unwrap().as_str(), "private-old");
    let new = read_record(&name.0).unwrap().unwrap();
    let wrapped = new.strip_prefix(b"CDK2").unwrap();
    assert_eq!(dpapi(wrapped, name.0.as_bytes(), false).unwrap().len(), 32);
    let records: BTreeMap<String, Vec<u8>> = install::read(&file).unwrap();
    assert_eq!(records.len(), 1);
    let local = records.values().next().unwrap();
    assert_eq!(local.len(), 12 + b"private-old".len() + 16);
    assert!(!local.windows(11).any(|w| w == b"private-old"));
    assert!(!new.windows(local.len()).any(|w| w == local));
    assert_eq!(load(&p).unwrap().unwrap().as_str(), "private-old");
    assert_eq!(read_record(&name.0).unwrap().unwrap(), new);
}

/// 缺少任意一侧都要报错，篡改密文不回退、不覆盖，清除可重复。
#[test]
fn cdk_requires_both_parts() {
    let _credential_guard = credential_guard();
    let dir = fixture();
    let p = Project::load(dir.path()).unwrap();
    let name = TestRecord(target(&p));
    save(&p, "private-demo").unwrap();
    let file = p.root.join(".mpcua/cdk.dat");
    let original = fs::read(&file).unwrap();
    let mut records: BTreeMap<String, Vec<u8>> = install::read(&file).unwrap();
    *records.values_mut().next().unwrap().last_mut().unwrap() ^= 1;
    install::save(&file, &records).unwrap();
    assert!(load(&p).is_err());
    assert_eq!(
        install::read::<BTreeMap<String, Vec<u8>>>(&file).unwrap(),
        records
    );
    fs::remove_file(&file).unwrap();
    assert!(load(&p).is_err());
    assert!(!file.exists());
    fs::write(&file, &original).unwrap();
    delete_record(&name.0).unwrap();
    assert!(load(&p).is_err());
    clear(&p).unwrap();
    clear(&p).unwrap();
    assert!(!file.exists());
    assert!(load(&p).unwrap().is_none());
}

/// 同一份双版本文件模拟切换 WinCred 前后中断，恢复时只认系统记录指定的版本。
#[test]
fn cdk_interrupted_switch() {
    let _credential_guard = credential_guard();
    let dir = fixture();
    let p = Project::load(dir.path()).unwrap();
    let name = TestRecord(target(&p));
    let file = p.root.join(".mpcua/cdk.dat");
    save(&p, "private-old").unwrap();
    let previous = read_record(&name.0).unwrap().unwrap();
    let mut both = read_local(&file).unwrap();
    save(&p, "private-new").unwrap();
    let current = read_local(&file).unwrap();
    assert_eq!(current.len(), 1);
    both.extend(current);
    assert_eq!(both.len(), 2);
    install::save(&file, &both).unwrap();
    assert_eq!(load(&p).unwrap().unwrap().as_str(), "private-new");
    write_record(&name.0, &previous).unwrap();
    assert_eq!(load(&p).unwrap().unwrap().as_str(), "private-old");
    clear(&p).unwrap();
    assert!(!file.exists());
    assert!(read_record(&name.0).unwrap().is_none());
}

/// 模拟系统返回写入成功却仍读到旧值，只有真正切换密钥才可删除上一版密文。
#[test]
fn cdk_stale_write() {
    let _credential_guard = credential_guard();
    let dir = fixture();
    let p = Project::load(dir.path()).unwrap();
    let name = TestRecord(target(&p));
    save(&p, "private-first").unwrap();
    let (state, lock) = install::lock_state(&p.root).unwrap();
    let file = state.join("cdk.dat");
    let missed = replace(&file, &name.0, "private-lost", |_, _| Ok(()));
    drop(lock);
    assert!(missed.is_err());
    assert_eq!(load(&p).unwrap().unwrap().as_str(), "private-first");
    let (_, lock) = install::lock_state(&p.root).unwrap();
    let mut first = true;
    replace(&file, &name.0, "private-retried", |name, data| {
        if first {
            first = false;
            Ok(())
        } else {
            write_record(name, data)
        }
    })
    .unwrap();
    drop(lock);
    assert_eq!(load(&p).unwrap().unwrap().as_str(), "private-retried");
    assert_eq!(read_local(&file).unwrap().len(), 1);
}

/// 本地文件不可信，损坏时仍可撤销密钥，不能误删其他用户的内容。
#[test]
fn cdk_damaged_file() {
    let _credential_guard = credential_guard();
    let dir = fixture();
    let p = Project::load(dir.path()).unwrap();
    let name = TestRecord(target(&p));
    save(&p, "private-demo").unwrap();
    let file = p.root.join(".mpcua/cdk.dat");
    let key = read_record(&name.0).unwrap().unwrap();
    for bad in [b"{".to_vec(), vec![b' '; MAX_FILE as usize + 1]] {
        fs::write(&file, &bad).unwrap();
        assert!(load(&p).is_err());
        assert!(save(&p, "private-other").is_err());
        assert_eq!(read_record(&name.0).unwrap().unwrap(), key);
        assert_eq!(fs::read(&file).unwrap(), bad);
    }
    assert!(clear(&p).is_err());
    assert!(read_record(&name.0).unwrap().is_none());
    assert!(file.exists());
}
