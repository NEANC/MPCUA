//! 每次保存用随机 AES-256-GCM 密钥加密 CDK，由当前用户的 DPAPI 封装密钥。
#[cfg(test)]
mod tests;
use crate::{Error, Project, Result};
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Read,
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_NOT_FOUND, GetLastError, LocalFree},
    Security::{
        Credentials::{
            CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
            CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
        },
        Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
        GetLengthSid, GetTokenInformation, TOKEN_QUERY, TokenUser,
    },
    System::{
        SystemServices::SE_TOKEN_USER,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};
use zeroize::{Zeroize, Zeroizing};

const FILE: &str = "cdk.dat";
// 旧记录开头是小端 u16 长度，不可能达到 "CD" 对应的数值。
const MAGIC: &[u8] = b"CDK2";
const MAX_FILE: u64 = 1024 * 1024;
type Records = BTreeMap<String, Vec<u8>>;

/// 绑定规范化安装目录、项目和镜像资源，目标名同时用于 DPAPI 附加熵和 GCM 认证。
fn target(p: &Project) -> String {
    let digest = Sha256::new()
        .chain_update(p.root.as_os_str().as_encoded_bytes())
        .chain_update([0])
        .chain_update(&p.project)
        .chain_update([0])
        .chain_update(p.rid.as_deref().unwrap_or_default())
        .finalize();
    format!("MaaUpdater/MirrorChyan/v1/{digest:x}")
}

/// Windows 凭据接口使用以 NUL 结尾的目标名称。
fn wide(name: &str) -> Vec<u16> {
    name.encode_utf16().chain([0]).collect()
}

/// 只向 Windows 传递借用的输入缓冲区，超长数据不能截断后交给 DPAPI。
fn blob(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: bytes
            .len()
            .try_into()
            .map_err(|_| Error::new(11, "凭据过长"))?,
        pbData: bytes.as_ptr().cast_mut(),
    })
}

/// 仅使用当前用户作用域，禁止系统弹窗，复制结果后清零并释放系统缓冲区。
fn dpapi(data: &[u8], header: &[u8], protect: bool) -> Result<Zeroizing<Vec<u8>>> {
    let input = blob(data)?;
    let entropy = blob(header)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    let flags = CRYPTPROTECT_UI_FORBIDDEN;
    // SAFETY: 两个只读切片在调用期间有效，输出由 DPAPI 分配并由 LocalFree 释放。
    unsafe {
        let ok = if protect {
            CryptProtectData(&input, null(), &entropy, null(), null(), flags, &mut output)
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                &entropy,
                null(),
                null(),
                flags,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            return Err(Error::new(11, "Windows 无法处理当前用户的加密凭据"));
        }
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = Zeroizing::new(bytes.to_vec());
        bytes.zeroize();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

/// 随机数与密文、认证标签一起留在项目中，封装密钥只交给 WinCred。
fn seal(name: &str, cdk: &str) -> Result<(Vec<u8>, Vec<u8>)> {
    if cdk.is_empty()
        || cdk.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize
        || cdk.chars().any(char::is_control)
    {
        return Err(Error::new(11, "CDK 长度或格式无效"));
    }
    let mut key = Zeroizing::new([0u8; 32]);
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut *key)
        .and_then(|_| getrandom::fill(&mut nonce))
        .map_err(|_| Error::new(11, "无法生成凭据密钥"))?;
    let cipher = Aes256Gcm::new((&*key).into());
    let encrypted = cipher
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: cdk.as_bytes(),
                aad: name.as_bytes(),
            },
        )
        .map_err(|_| Error::new(11, "CDK 加密失败"))?;
    let wrapped = dpapi(&*key, name.as_bytes(), true)?;
    Ok((wrapped.to_vec(), [&nonce[..], &encrypted].concat()))
}

/// 仅在迁移旧版时解析同一条凭据内的两个部分。
fn legacy_cdk(name: &str, data: &[u8]) -> Result<Zeroizing<String>> {
    let invalid = || Error::new(11, "无法验证本项目的加密凭据");
    let (length, rest) = data.split_first_chunk::<2>().ok_or_else(invalid)?;
    let (wrapped, rest) = rest
        .split_at_checked(u16::from_le_bytes(*length) as usize)
        .ok_or_else(invalid)?;
    unseal(name, wrapped, rest)
}

/// 校验外部凭据的长度、项目绑定和认证标签，解密失败时保留原记录。
fn unseal(name: &str, wrapped: &[u8], data: &[u8]) -> Result<Zeroizing<String>> {
    let invalid = || Error::new(11, "无法验证本项目的加密凭据");
    let (nonce, encrypted) = data.split_first_chunk::<12>().ok_or_else(invalid)?;
    let key = dpapi(wrapped, name.as_bytes(), false)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| invalid())?;
    let data = cipher
        .decrypt(
            &Nonce::from(*nonce),
            Payload {
                msg: encrypted,
                aad: name.as_bytes(),
            },
        )
        .map_err(|_| invalid())?;
    let plain = Zeroizing::new(data);
    let cdk = std::str::from_utf8(&plain).map_err(|_| invalid())?;
    if cdk.is_empty() || cdk.chars().any(char::is_control) {
        return Err(invalid());
    }
    Ok(Zeroizing::new(cdk.to_owned()))
}

/// 用同一个目标名一次性切换记录，调用失败不预先删除旧值。
fn write_record(name: &str, data: &[u8]) -> Result<()> {
    if data.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
        return Err(Error::new(11, "CDK 超过 Windows 凭据容量"));
    }
    let mut target = wide(name);
    let record = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: windows_sys::w!("MirrorChyan").cast_mut(),
        CredentialBlobSize: data.len() as u32,
        CredentialBlob: data.as_ptr().cast_mut(),
        ..Default::default()
    };
    // SAFETY: 名称和二进制数据在同步调用期间有效，写入大小已限制在系统上限内。
    if unsafe { CredWriteW(&record, 0) } == 0 {
        return Err(Error::new(11, "无法写入 Windows 凭据管理器"));
    }
    Ok(())
}

/// 只有系统明确报告目标不存在时，才将凭据视为未配置。
fn read_record(name: &str) -> Result<Option<Vec<u8>>> {
    let mut record = null_mut();
    // SAFETY: 目标名称在调用期间有效，成功时将返回缓冲区的所有权交给 take_record。
    unsafe {
        if CredReadW(wide(name).as_ptr(), CRED_TYPE_GENERIC, 0, &mut record) == 0 {
            return if GetLastError() == ERROR_NOT_FOUND {
                Ok(None)
            } else {
                Err(Error::new(11, "无法读取 Windows 凭据管理器"))
            };
        }
        take_record(record).map(Some)
    }
}

/// 复制加密记录并释放 WinCred 缓冲区。
///
/// # Safety
/// 非空指针必须来自成功的 CredReadW 调用，且尚未释放，调用后不得再使用。
unsafe fn take_record(record: *mut CREDENTIALW) -> Result<Vec<u8>> {
    let invalid = || Error::new(11, "Windows 凭据格式无效");
    // SAFETY: as_ref 拒绝空指针，记录及其数据在 CredFree 前由同一块系统缓冲区持有。
    unsafe {
        let credential = record.as_ref().ok_or_else(invalid)?;
        let data = credential.CredentialBlob;
        let size = credential.CredentialBlobSize;
        let result = if data.is_null() || size > CRED_MAX_CREDENTIAL_BLOB_SIZE {
            Err(invalid())
        } else {
            Ok(std::slice::from_raw_parts(data, size as usize).to_vec())
        };
        CredFree(record.cast());
        result
    }
}

/// WinCred 返回成功后仍可能读到旧值。仅在不一致时重试，不能确认时不清理密文。
fn confirm_record(
    name: &str,
    expected: Option<&[u8]>,
    mut retry: impl FnMut() -> Result<()>,
) -> Result<()> {
    for delay in [0, 10, 40] {
        if delay != 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay));
            retry()?;
        }
        if read_record(name)?.as_deref() == expected {
            return Ok(());
        }
    }
    Err(Error::new(
        11,
        "Windows 凭据管理器回读不一致，已保留本地密文，请重试",
    ))
}

/// 已删除的目标可再次清除，不触及其他项目。
fn delete_record(name: &str) -> Result<()> {
    let target = wide(name);
    let delete = || {
        // SAFETY: 目标名称以 NUL 结尾且在调用期间有效。
        if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0
            && unsafe { GetLastError() } != ERROR_NOT_FOUND
        {
            return Err(Error::new(11, "无法从 Windows 凭据管理器删除 CDK"));
        }
        Ok(())
    };
    delete()?;
    confirm_record(name, None, delete)
}

/// 共享安装目录内按用户和项目隔离，文件中不保存明文 SID 或安装路径。
fn scope(name: &str) -> Result<String> {
    let error = || Error::new(11, "无法识别当前 Windows 用户");
    let mut token = null_mut();
    let mut user = SE_TOKEN_USER::default();
    let mut size = 0;
    // SAFETY: SE_TOKEN_USER 包含对齐的 TOKEN_USER 与最大长度 SID 的缓冲区。
    // 仅在成功时借用其中的 SID，哈希在缓冲区离开作用域前完成。
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(error());
        }
        let ok = GetTokenInformation(
            token,
            TokenUser,
            (&raw mut user).cast(),
            size_of::<SE_TOKEN_USER>() as u32,
            &mut size,
        );
        CloseHandle(token);
        if ok == 0 {
            return Err(error());
        }
        let sid = user.Anonymous1.User.Sid;
        let bytes = std::slice::from_raw_parts(sid.cast::<u8>(), GetLengthSid(sid) as usize);
        let digest = Sha256::new()
            .chain_update(bytes)
            .chain_update(name)
            .finalize();
        Ok(format!("{digest:x}/"))
    }
}

/// 仅在同时拿到当前封装密钥时才能定位生效的那一版密文。
fn record_id(prefix: &str, wrapped: &[u8]) -> String {
    format!("{prefix}{:x}", Sha256::digest(wrapped))
}

/// 共享文件来自安装目录，拒绝链接、超大文件和无法安全合并的内容。
fn read_local(path: &Path) -> Result<Records> {
    if !super::regular(path)? {
        return Ok(Records::new());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_FILE + 1).read_to_end(&mut bytes))
        .map_err(super::disk)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(Error::new(11, "cdk.dat 超出容量限制"));
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::new(11, "cdk.dat 格式损坏，已保留原文件"))
}

/// 复用设置的原子写入，最后一份密文清除后移除空文件。
fn write_local(path: &Path, records: &Records) -> Result<()> {
    if records.is_empty() {
        if super::regular(path)? {
            fs::remove_file(path).map_err(super::disk)?;
        }
        return Ok(());
    }
    if serde_json::to_vec(records)
        .map_err(|_| Error::new(11, "无法编码 CDK 密文"))?
        .len() as u64
        > MAX_FILE
    {
        return Err(Error::new(11, "cdk.dat 超出容量限制"));
    }
    super::save(path, records)
}

/// 只读凭据指定的密文，不能用中断留下的旧版本代替。
fn decrypt_local(
    path: &Path,
    name: &str,
    prefix: &str,
    wrapped: &[u8],
) -> Result<Zeroizing<String>> {
    let records = read_local(path)?;
    let data = records
        .get(&record_id(prefix, wrapped))
        .ok_or_else(|| Error::new(11, "找不到与 Windows 凭据匹配的本地 CDK 密文"))?;
    unseal(name, wrapped, data)
}

/// 项目锁内先保留旧密文并写入新密文，回读通过后切换系统密钥。
fn replace(
    path: &Path,
    name: &str,
    cdk: &str,
    mut write: impl FnMut(&str, &[u8]) -> Result<()>,
) -> Result<()> {
    let (wrapped, data) = seal(name, cdk)?;
    let prefix = scope(name)?;
    let id = record_id(&prefix, &wrapped);
    let mut records = read_local(path)?;
    records.insert(id.clone(), data);
    write_local(path, &records)?;
    let key = [MAGIC, &wrapped].concat();
    let committed = decrypt_local(path, name, &prefix, &wrapped).and_then(|actual| {
        if actual.as_str() != cdk {
            return Err(Error::new(11, "本地 CDK 回读校验失败"));
        }
        write(name, &key)
    });
    let count = records.len();
    if committed.is_ok() {
        confirm_record(name, Some(&key), || write(name, &key))?;
        records.retain(|key, _| !key.starts_with(&prefix) || key == &id);
    } else {
        records.remove(&id);
    }
    // 清理失败仅留下无配套密钥的密文。不能将已提交的更换误报为失败，下一次保存或清除再清理。
    if records.len() != count {
        let _ = write_local(path, &records);
    }
    committed
}

/// 只保存已经验证的菜单输入，和更新、回滚共用项目锁。
pub fn save(p: &Project, cdk: &str) -> Result<()> {
    let (state, _lock) = super::lock_state(&p.root)?;
    replace(&state.join(FILE), &target(p), cdk, write_record)
}

/// 首次读取旧记录时自动迁移。没有凭据的首次启动不创建目录。
pub fn load(p: &Project) -> Result<Option<Zeroizing<String>>> {
    let name = target(p);
    if super::state_dir(&p.root)?.is_none() && read_record(&name)?.is_none() {
        return Ok(None);
    }
    let (state, _lock) = super::lock_state(&p.root)?;
    let path = state.join(FILE);
    let Some(record) = read_record(&name)? else {
        let prefix = scope(&name)?;
        if read_local(&path)?
            .keys()
            .any(|key| key.starts_with(&prefix))
        {
            return Err(Error::new(
                11,
                "本地存在 CDK 密文，但 Windows 凭据管理器中缺少密钥",
            ));
        }
        return Ok(None);
    };
    if let Some(wrapped) = record.strip_prefix(MAGIC) {
        return decrypt_local(&path, &name, &scope(&name)?, wrapped).map(Some);
    }
    let cdk = legacy_cdk(&name, &record)?;
    replace(&path, &name, &cdk, write_record)
        .map_err(|e| Error::new(11, format!("旧版凭据迁移未完成，下次启动将重试。{e}")))?;
    Ok(Some(cdk))
}

/// 先撤掉解密能力，再删除本用户本项目的所有密文，包括中断残留。
pub fn clear(p: &Project) -> Result<()> {
    let name = target(p);
    if super::state_dir(&p.root)?.is_none() {
        return delete_record(&name);
    }
    let (state, _lock) = super::lock_state(&p.root)?;
    let path = state.join(FILE);
    let prefix = scope(&name)?;
    delete_record(&name)?;
    let mut records = read_local(&path)?;
    let count = records.len();
    records.retain(|key, _| !key.starts_with(&prefix));
    if count != records.len() {
        write_local(&path, &records)?;
    }
    Ok(())
}

/// 检查随机密钥和随机数、项目绑定及 GCM 认证，不向磁盘写入测试密钥。
#[test]
fn authenticated_credential() {
    let cdk = "private-dummy-credential";
    let (wrapped, mut packed) = seal("demo", cdk).unwrap();
    let (second_key, second_data) = seal("demo", cdk).unwrap();
    assert_ne!(wrapped, second_key);
    assert_ne!(packed[..12], second_data[..12]);
    assert!(!packed.windows(cdk.len()).any(|w| w == cdk.as_bytes()));
    assert_eq!(unseal("demo", &wrapped, &packed).unwrap().as_str(), cdk);
    assert!(unseal("other", &wrapped, &packed).is_err());
    assert!(unseal("demo", &second_key, &packed).is_err());
    assert!(unseal("demo", &wrapped, &packed[..6]).is_err());
    *packed.last_mut().unwrap() ^= 1;
    assert!(unseal("demo", &wrapped, &packed).is_err());
}
