//! Windows 当前用户的 CDK。文件头包含固定用途标识与公开随机数，整体作为 DPAPI 附加熵。
use super::{disk, lock_state, regular, state_dir, write_atomic};
use crate::{Error, Project, Result};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};
use zeroize::{Zeroize, Zeroizing};

const FILE: &str = "credentials.dat";
const LABEL: &[u8] = b"MaaAshArmsUpdater/MirrorChyan/CDK/v1\0";
pub(super) const HEADER_LEN: usize = LABEL.len() + 32;
const MAX_FILE: usize = 64 * 1024;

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

/// 每次重新生成随机数，临时文件和最终文件都只写入文件头与密文。
pub fn save(p: &Project, key: &str) -> Result<()> {
    if key.is_empty() || key.len() > MAX_FILE {
        return Err(Error::new(11, "CDK 长度无效"));
    }
    let mut header = [0; HEADER_LEN];
    header[..LABEL.len()].copy_from_slice(LABEL);
    getrandom::fill(&mut header[LABEL.len()..]).map_err(|_| Error::new(11, "无法生成随机数"))?;
    let encrypted = dpapi(key.as_bytes(), &header, true)?;
    if HEADER_LEN + encrypted.len() > MAX_FILE {
        return Err(Error::new(11, "凭据过长"));
    }
    let (state, _lock) = lock_state(&p.root)?;
    write_atomic(&state.join(FILE), |file| {
        file.write_all(&header)
            .and_then(|_| file.write_all(&encrypted))
            .map_err(disk)
    })
}

/// 启动时只读解密。文件损坏或换过账户时保留原件，交由用户决定是否覆盖。
pub fn load(root: &Path) -> Result<Option<Zeroizing<String>>> {
    let Some(state) = state_dir(root)? else {
        return Ok(None);
    };
    let path = state.join(FILE);
    if !regular(&path)? {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(disk)?
        .take(MAX_FILE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(disk)?;
    let invalid = || Error::new(11, "凭据文件无效");
    if bytes.len() <= HEADER_LEN || bytes.len() > MAX_FILE || !bytes.starts_with(LABEL) {
        return Err(invalid());
    }
    let (header, encrypted) = bytes.split_at(HEADER_LEN);
    let plain = dpapi(encrypted, header, false)?;
    let key = std::str::from_utf8(&plain).map_err(|_| invalid())?;
    if key.is_empty() || key.chars().any(char::is_control) {
        return Err(invalid());
    }
    Ok(Some(Zeroizing::new(key.to_owned())))
}

/// 只清除此项目的凭据，不创建空状态目录，不影响设置、备份或暂存文件。
pub fn clear(root: &Path) -> Result<()> {
    if state_dir(root)?.is_none() {
        return Ok(());
    }
    let (state, _lock) = lock_state(root)?;
    let path = state.join(FILE);
    if regular(&path)? {
        fs::remove_file(path).map_err(disk)?;
    }
    Ok(())
}
