//! 每次保存用随机 AES-256-GCM 密钥加密 CDK，由当前用户的 DPAPI 封装密钥。
use crate::{Error, Project, Result};
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use sha2::{Digest, Sha256};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{ERROR_NOT_FOUND, GetLastError, LocalFree},
    Security::{
        Credentials::{
            CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
            CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
        },
        Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    },
};
use zeroize::{Zeroize, Zeroizing};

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

/// 一条通用凭据保存密钥封装长度、封装密钥、96 位随机数及带认证标签的密文。
fn seal(name: &str, cdk: &str) -> Result<Vec<u8>> {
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
    if 2 + wrapped.len() + nonce.len() + encrypted.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
        return Err(Error::new(11, "CDK 超过 Windows 凭据容量"));
    }
    Ok([
        &(wrapped.len() as u16).to_le_bytes()[..],
        &wrapped,
        &nonce,
        &encrypted,
    ]
    .concat())
}

/// 校验外部凭据的长度、项目绑定和认证标签，解密失败时保留原记录。
fn unseal(name: &str, data: &[u8]) -> Result<Zeroizing<String>> {
    let invalid = || Error::new(11, "无法验证本项目的加密凭据");
    let (length, rest) = data.split_first_chunk::<2>().ok_or_else(invalid)?;
    let (wrapped, rest) = rest
        .split_at_checked(u16::from_le_bytes(*length) as usize)
        .ok_or_else(invalid)?;
    let (nonce, encrypted) = rest.split_first_chunk::<12>().ok_or_else(invalid)?;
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

/// 单次写入替换本项目的记录，不创建本地凭据文件，也不先删除旧值。
pub fn save(p: &Project, cdk: &str) -> Result<()> {
    let name = target(p);
    let mut data = seal(&name, cdk)?;
    let mut target = wide(&name);
    let record = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: windows_sys::w!("MirrorChyan").cast_mut(),
        CredentialBlobSize: data.len() as u32,
        CredentialBlob: data.as_mut_ptr(),
        ..Default::default()
    };
    // SAFETY: 名称和二进制数据在同步调用期间有效，写入大小已限制在系统上限内。
    if unsafe { CredWriteW(&record, 0) } == 0 {
        return Err(Error::new(11, "无法写入 Windows 凭据管理器"));
    }
    Ok(())
}

/// 精确读取当前项目，凭据不存在视为未设置，其他错误不能当作空值覆盖。
pub fn load(p: &Project) -> Result<Option<Zeroizing<String>>> {
    let name = target(p);
    let mut record = null_mut();
    // SAFETY: 成功时记录及其数据由系统一次分配，读取完成后仅调用一次 CredFree。
    unsafe {
        if CredReadW(wide(&name).as_ptr(), CRED_TYPE_GENERIC, 0, &mut record) == 0 {
            return if GetLastError() == ERROR_NOT_FOUND {
                Ok(None)
            } else {
                Err(Error::new(11, "无法读取 Windows 凭据管理器"))
            };
        }
        let data = (*record).CredentialBlob;
        let size = (*record).CredentialBlobSize;
        let result = if data.is_null() || size > CRED_MAX_CREDENTIAL_BLOB_SIZE {
            Err(Error::new(11, "Windows 凭据格式无效"))
        } else {
            unseal(&name, std::slice::from_raw_parts(data, size as usize)).map(Some)
        };
        CredFree(record.cast());
        result
    }
}

/// 只删除当前项目的通用凭据，多次清除结果相同。
pub fn clear(p: &Project) -> Result<()> {
    let name = wide(&target(p));
    // SAFETY: 目标名称以 NUL 结尾且在调用期间有效。
    unsafe {
        if CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) == 0
            && GetLastError() != ERROR_NOT_FOUND
        {
            return Err(Error::new(11, "无法从 Windows 凭据管理器删除 CDK"));
        }
    }
    Ok(())
}

/// 检查随机密钥和随机数、项目绑定及 GCM 认证，不向磁盘写入测试密钥。
#[test]
fn authenticated_credential() {
    let cdk = "private-dummy-credential";
    let mut packed = seal("demo", cdk).unwrap();
    assert_ne!(packed, seal("demo", cdk).unwrap());
    assert!(!packed.windows(cdk.len()).any(|w| w == cdk.as_bytes()));
    assert_eq!(unseal("demo", &packed).unwrap().as_str(), cdk);
    assert!(unseal("other", &packed).is_err());
    assert!(unseal("demo", &packed[..6]).is_err());
    *packed.last_mut().unwrap() ^= 1;
    assert!(unseal("demo", &packed).is_err());
}
