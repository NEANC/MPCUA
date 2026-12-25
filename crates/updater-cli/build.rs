use std::process::Command;

/// 源码压缩包或未安装 Git 的环境只显示包版本。
fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// 由 Git 解析工作树的 HEAD 和分支路径，切换分支或提交后刷新版本。
fn main() {
    let mut version = format!("v{}", env!("CARGO_PKG_VERSION"));
    if let Some(commit) = git(&["rev-parse", "--short=7", "HEAD"]) {
        version.push(' ');
        version.push_str(&commit);
        let branch = git(&["symbolic-ref", "-q", "HEAD"]);
        for name in std::iter::once("HEAD").chain(branch.as_deref()) {
            if let Some(path) = git(&["rev-parse", "--git-path", name]) {
                println!("cargo:rerun-if-changed={path}");
            }
        }
    }
    println!("cargo:rustc-env=UPDATER_VERSION={version}");
}
