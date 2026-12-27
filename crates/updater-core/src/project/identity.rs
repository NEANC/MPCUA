use std::{path::Path, ptr};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};

/// 只读取 PE 版本资源中的产品名和文件描述，不加载目标代码。
pub(super) fn labels(path: &Path) -> Vec<String> {
    let Some(path) = path.to_str() else {
        return Vec::new();
    };
    let path = path.encode_utf16().chain([0]).collect::<Vec<_>>();
    let mut ignored = 0;
    let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), &mut ignored) };
    if size == 0 || size > 16 * 1024 * 1024 {
        return Vec::new();
    }
    let mut data = vec![0u8; size as usize];
    if unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return Vec::new();
    }
    let mut translations = ptr::null_mut();
    let mut length = 0;
    let translation_query = "\\VarFileInfo\\Translation"
        .encode_utf16()
        .chain([0])
        .collect::<Vec<_>>();
    if unsafe {
        VerQueryValueW(
            data.as_ptr().cast(),
            translation_query.as_ptr(),
            &mut translations,
            &mut length,
        )
    } == 0
        || translations.is_null()
    {
        return Vec::new();
    }
    let pairs =
        unsafe { std::slice::from_raw_parts(translations.cast::<u16>(), length as usize / 2) };
    let mut labels = Vec::new();
    for pair in pairs.as_chunks::<2>().0 {
        for key in ["ProductName", "FileDescription"] {
            let query = format!("\\StringFileInfo\\{:04x}{:04x}\\{key}", pair[0], pair[1])
                .encode_utf16()
                .chain([0])
                .collect::<Vec<_>>();
            let mut value = ptr::null_mut();
            let mut chars = 0;
            if unsafe {
                VerQueryValueW(data.as_ptr().cast(), query.as_ptr(), &mut value, &mut chars)
            } != 0
                && !value.is_null()
            {
                let text =
                    unsafe { std::slice::from_raw_parts(value.cast::<u16>(), chars as usize) };
                let label = String::from_utf16_lossy(text)
                    .trim_end_matches('\0')
                    .trim()
                    .to_owned();
                if !label.is_empty() {
                    labels.push(label);
                }
            }
        }
    }
    labels
}
