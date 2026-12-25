use std::{os::windows::ffi::OsStrExt, path::Path, ptr::null_mut};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};

/// 只显示已知产品，避免把其他程序或自由文本当作 UI 名称。
fn label(product: &str) -> Option<&'static str> {
    ["MXU", "MFAAvalonia"]
        .into_iter()
        .find(|ui| product.trim_end_matches('\0').eq_ignore_ascii_case(ui))
}

/// 按版本资源的语言和代码页查询产品名，缺失时参考文件描述，不执行客户端。
pub(super) fn detect(path: &Path) -> Option<&'static str> {
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: 路径以 NUL 结尾，版本缓冲区按系统返回的字节数向上取整。
    let data = unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), null_mut());
        let mut data = vec![0u16; (size as usize).div_ceil(2)];
        if size == 0 || GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        data
    };
    // Translation 的长度单位是字节，字符串的长度单位是 UTF-16 码元。
    let query = |key: &str| {
        let key: Vec<_> = key.encode_utf16().chain([0]).collect();
        let mut ptr = null_mut();
        let mut len = 0;
        // SAFETY: 只用返回指针计算偏移，实际读取限制在版本缓冲区内。
        if unsafe { VerQueryValueW(data.as_ptr().cast(), key.as_ptr(), &mut ptr, &mut len) } == 0 {
            return None;
        }
        let offset = (ptr as usize).checked_sub(data.as_ptr() as usize)? / 2;
        Some((data.get(offset..)?, len as usize))
    };
    let (translations, bytes) = query(r"\VarFileInfo\Translation")?;
    let (pairs, _) = translations.get(..bytes / 2)?.as_chunks::<2>();
    pairs.iter().find_map(|[language, codepage]| {
        ["ProductName", "FileDescription"].iter().find_map(|field| {
            let key = format!(r"\StringFileInfo\{language:04x}{codepage:04x}\{field}");
            let (value, len) = query(&key)?;
            label(&String::from_utf16_lossy(value.get(..len)?))
        })
    })
}

/// 两种官方入口都叫 MaaAshArms.exe，显示时使用产品名的规范拼写。
#[test]
fn official_products() {
    assert_eq!(label("mxu\0"), Some("MXU"));
    assert_eq!(label("MFAAvalonia\0"), Some("MFAAvalonia"));
    assert_eq!(label("MaaAshArms"), None);
    assert_eq!(label("MXU Helper"), None);
}
