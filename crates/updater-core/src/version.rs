use crate::{Error, Result};
use semver::Version;

/// 兼容前导 v、短版本和常见的 Beta/RC 大小写，保留构建标识用于精确匹配。
pub fn parse(s: &str) -> Result<Version> {
    let s = s.trim().strip_prefix(['v', 'V']).unwrap_or(s.trim());
    // 上游先后发布过 .beta.112 和 -beta.112，保留独立身份供验包和指定版本使用。
    if let Some((base, n)) = s.split_once(".beta.")
        && !base.contains(['-', '+'])
        && n.bytes().all(|b| b.is_ascii_digit())
    {
        return Version::parse(&format!("{base}-beta.{n}+dotted"))
            .map_err(|_| Error::new(3, "无法识别版本号"));
    }
    let end = s.find(['-', '+']).unwrap_or(s.len());
    let suffix = match s[..end].matches('.').count() {
        0 => ".0.0",
        1 => ".0",
        _ => "",
    };
    Version::parse(&format!(
        "{}{}{}",
        &s[..end],
        suffix,
        s[end..].to_ascii_lowercase()
    ))
    .map_err(|_| Error::new(3, "无法识别版本号"))
}

/// 比较升级优先级，构建标识不参与排序。
pub fn newer(target: &str, current: &str) -> Result<bool> {
    let order = parse(target)?.cmp_precedence(&parse(current)?);
    Ok(order.is_gt() || (order.is_eq() && target.contains("-beta.") && current.contains(".beta.")))
}
