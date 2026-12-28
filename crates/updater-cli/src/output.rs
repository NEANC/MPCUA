use chrono::{DateTime, Local, Utc};
use updater_core::{
    Error, Project,
    provider::{Release, Source},
};

/// 按包大小选择合适的二进制单位。
pub fn download_size(bytes: Option<u64>) -> String {
    match bytes {
        None => "大小未知".into(),
        Some(n) if n < 1024 => format!("{n} B"),
        Some(n) if n < 1048576 => format!("{:.2} KiB", n as f64 / 1024.),
        Some(n) => format!("{:.2} MiB", n as f64 / 1048576.),
    }
}

/// 小型发行包不能显示为零，缺少文件大小时不估算。
#[test]
fn download_size_labels() {
    assert_eq!(download_size(None), "大小未知");
    assert_eq!(download_size(Some(512)), "512 B");
    assert_eq!(download_size(Some(48_756)), "47.61 KiB");
    assert_eq!(download_size(Some(107_292_254)), "102.32 MiB");
}

/// 截取发布说明的预览内容，完整日志仍然保留。
fn short_notes(notes: &str) -> String {
    notes
        .lines()
        .map(str::trim)
        .take_while(|line| *line != "---")
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .take(6)
        .collect::<Vec<_>>()
        .join("\n")
}

/// 摘要应包含实际更新条目，空行和 Markdown 标题不占名额。
#[test]
fn summary_lines() {
    let notes = "## v1\n\n### 新功能\n\n- 新增任务\n\n### 修复\n\n- 修复启动\n---\n[下载](link)";
    assert_eq!(short_notes(notes), "- 新增任务\n- 修复启动");
    assert_eq!(short_notes("仅有一段说明"), "仅有一段说明");
    assert_eq!(short_notes("1\n2\n3\n4\n5\n6\n7").lines().count(), 6);
}

/// 显示目标版本、下载信息和短更新日志。
pub fn preview(p: &Project, r: &Release) {
    println!(
        "  当前客户端  {}\n  运行平台    Windows {}\n  当前版本    {}\n  目标版本    {}\n  版本来源    {}",
        p.client.as_deref().unwrap_or("未知"),
        p.architecture.as_deref().unwrap_or("未知"),
        p.current_version,
        r.tag,
        source(r.source)
    );
    for a in &r.assets {
        println!(
            "  {}    {}    {}    {}    {}    {}",
            a.name,
            a.repo,
            a.client.as_deref().unwrap_or("未标记"),
            if a.incremental_from.is_some() {
                "增量"
            } else {
                "全量"
            },
            download_size(a.size),
            if let Some(reason) = a.reason.as_deref() {
                reason
            } else if a.sha256.is_some() {
                "SHA-256"
            } else {
                "缺少 SHA-256，禁止安装"
            }
        )
    }
    if r.assets.is_empty() {
        if r.source == Source::Mirrorchyan {
            println!("  MirrorChyan 仅返回版本信息，尚未取得下载包")
        } else {
            println!("  未找到匹配当前客户端的 Windows x64 整包")
        }
    }
    let summary = short_notes(&r.notes);
    if !summary.is_empty() {
        println!("\n  更新日志\n{summary}\n")
    }
}

/// 输出菜单索引与本地版本标志。
pub fn versions(p: &Project, rows: &[Release], page: u32) {
    let current = updater_core::version::parse(&p.current_version).ok();
    let latest = rows
        .iter()
        .filter(|r| page == 1 && !r.prerelease)
        .filter_map(|r| updater_core::version::parse(&r.tag).ok())
        .max_by(|a, b| a.cmp_precedence(b));
    for (i, r) in rows.iter().enumerate() {
        let v = updater_core::version::parse(&r.tag).unwrap();
        let status = if Some(&v) == current.as_ref() {
            "当前版本"
        } else if Some(&v) == latest.as_ref() {
            "最新正式版"
        } else {
            ""
        };
        println!(
            "  [{:>2}]  {:24}  {}  {}",
            i + 1,
            r.tag,
            if !r.prerelease {
                "正式版"
            } else {
                "预发布"
            },
            status
        )
    }
    if rows.is_empty() {
        println!("没有更多发行记录")
    }
}

/// 中文来源名称。
pub fn source(s: Source) -> &'static str {
    match s {
        Source::Auto => "自动",
        Source::Github => "GitHub",
        Source::Mirrorchyan => "MirrorChyan",
    }
}

/// 同一时刻计算 CDK 状态和剩余天数，缺少有效时间戳时不推断有效性。
pub fn cdk_expiry(until: Option<i64>) -> (&'static str, String) {
    let Some(time) = until
        .filter(|t| *t > 0)
        .and_then(|t| DateTime::<Utc>::from_timestamp(t, 0))
    else {
        return ("已查询（有效期未知）", "未知".into());
    };
    let left = time - Utc::now();
    let (status, remaining) = if left <= chrono::Duration::zero() {
        ("已过期", "已过期".to_owned())
    } else if left.num_days() == 0 {
        ("有效", "不足 1 天".to_owned())
    } else {
        ("有效", format!("剩余 {} 天", left.num_days()))
    };
    let local = time.with_timezone(&Local);
    (
        status,
        format!("{}（{remaining}）", local.format("%Y-%m-%d %H:%M:%S")),
    )
}

/// 已查询但未返回有效期时，不误报有效或沿用上一次查询的时间。
#[test]
fn cdk_states() {
    let now = Utc::now().timestamp();
    let (status, until) = cdk_expiry(Some(now + 3600));
    assert_eq!(status, "有效");
    assert!(until.contains("不足 1 天"));
    assert_eq!(cdk_expiry(Some(now)).0, "已过期");
    for value in [None, Some(0), Some(-1), Some(i64::MAX)] {
        assert_eq!(cdk_expiry(value), ("已查询（有效期未知）", "未知".into()));
    }
}

/// 回退时保留上游错误供排查。
pub fn print_warnings(items: &[Error]) {
    for e in items {
        eprintln!("提示 · {e}，回退到 GitHub")
    }
}

/// 仅展示时去掉 Windows 本地路径的长路径前缀。
pub fn directory(p: &Project) -> String {
    let s = p.root.to_string_lossy();
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned()
    }
}

/// JSON 禁用进度输出。普通终端按阶段显示速度和进度。
pub fn progress(size: Option<u64>, machine: bool) -> impl Fn(updater_core::install::Event) + Sync {
    use indicatif::{ProgressBar, ProgressStyle};
    use updater_core::install::Event;
    let bar = if machine {
        ProgressBar::hidden()
    } else if let Some(n) = size {
        ProgressBar::new(n).with_style(
            ProgressStyle::with_template("      {bar:24} {percent:>3}%  {bytes_per_sec}").unwrap(),
        )
    } else {
        ProgressBar::new_spinner()
            .with_style(ProgressStyle::with_template("      {bytes}  {bytes_per_sec}").unwrap())
    };
    move |event| {
        if machine {
            return;
        }
        match event {
            Event::Step(i) => {
                if i == 2 {
                    bar.finish_and_clear()
                }
                let label = [
                    "下载发行包",
                    "验证文件完整性",
                    "验证项目与客户端",
                    "创建版本备份",
                    "安装更新",
                    "验证安装结果",
                ][usize::from(i) - 1];
                eprintln!("[{i}/6] {label}");
            }
            Event::Bytes(n) => bar.inc(n),
        }
    }
}
