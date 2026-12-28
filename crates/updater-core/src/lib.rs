//! MaaUpdater 项目更新核心。
use serde::Serialize;
pub mod compat;
pub mod download;
pub mod install;
pub mod package;
pub mod project;
pub mod provider;
pub mod rollback;
pub mod version;
pub use project::Project;

pub type Result<T> = std::result::Result<T, Error>;

/// 可安全交给终端或 GUI 的错误，不携带请求对象和远端原文。
#[derive(Debug, thiserror::Error, Serialize)]
#[error("{message}")]
pub struct Error {
    pub code: u8,
    pub category: &'static str,
    pub message: String,
    pub http_status: Option<u16>,
    pub business_code: Option<i64>,
    pub retry_after: Option<u64>,
}

impl Error {
    /// 按公开退出码生成错误类别。
    pub fn new(code: u8, message: impl Into<String>) -> Self {
        let category = match code {
            2 => "argument",
            3 => "project",
            4 => "provider",
            5 => "asset",
            6 => "download",
            7 => "integrity",
            8 => "install",
            9 => "rollback",
            11 => "cdk",
            130 => "interrupted",
            _ => "runtime",
        };
        Self {
            code,
            category,
            message: message.into(),
            http_status: None,
            business_code: None,
            retry_after: None,
        }
    }
}

/// 去除远端内容中的终端控制字符。
pub fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect()
}
