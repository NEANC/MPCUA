//! 离线回滚，切换成功后操作前的版本成为新备份。
use crate::{
    Error, Project, Result,
    install::{Snapshot, Store, read, regular, state_dir},
};
use std::path::Path;

#[derive(serde::Serialize)]
pub struct Backup {
    pub client: Option<String>,
    pub version: String,
    pub created: i64,
}

/// 不创建运行目录，检查备份目录及记录。
fn snapshot(root: &Path) -> Result<Option<Snapshot>> {
    let Some(state) = state_dir(root)? else {
        return Ok(None);
    };
    let backup = state.join("backup");
    if !regular(&backup)? {
        return Ok(None);
    }
    read(&backup.join("record.json"))
        .map(Some)
        .map_err(|_| Error::new(9, "无法读取备份记录"))
}

/// 展示回滚将恢复的客户端、版本和时间。
pub fn info(root: &Path) -> Result<Option<Backup>> {
    Ok(snapshot(root)?.map(|s| Backup {
        client: s.client(),
        version: s.version,
        created: s.created,
    }))
}

/// 在独占锁内重新读取备份，恢复时不调用任何更新源。
pub fn restore(p: &Project, restore_config: bool) -> Result<()> {
    p.require_entry()?;
    let missing = || Error::new(9, "没有可用备份");
    if state_dir(&p.root)?.is_none() {
        return Err(missing());
    }
    let store = Store::open(&p.root)?;
    let target = snapshot(&p.root)?.ok_or_else(missing)?;
    store
        .restore(p, target, restore_config)
        .map_err(|e| Error::new(9, format!("回滚失败。{e}")))
}
