//! 菜单和一次性命令共享目标确认、授权、选包和安装流程。
use crate::{menu, output::*};
use serde_json::json;
use std::io::{self, IsTerminal};
use updater_core::{
    Error, Project, Result, install,
    provider::{Provider, Release, Settings, Source},
    rollback, version,
};
use zeroize::Zeroizing;

#[derive(Default)]
pub struct Session {
    pub settings: Settings,
    pub key: Zeroizing<String>,
    pub storage: CdkStorage,
    pub cdk: CdkStatus,
    pub authorization_failed: bool,
    pub startup_link_failed: bool,
}

#[derive(Default)]
pub enum CdkStorage {
    #[default]
    Temporary,
    Entered,
    #[cfg(windows)]
    Saved,
}

#[derive(Default)]
pub enum CdkStatus {
    #[default]
    Unchecked,
    Checked(Option<i64>),
    Failed(String),
}

#[derive(Default, Clone, Copy)]
pub struct Mode {
    machine: bool,
    yes: bool,
    command: bool,
}

impl Mode {
    /// 一次性子命令保留调用终端的输出，只有菜单切换页面时清屏。
    pub fn command(machine: bool, yes: bool) -> Self {
        Self {
            machine,
            yes,
            command: true,
        }
    }

    /// 让选包和最终确认使用同一种交互方式。
    fn prompt(self, question: &str) -> Result<String> {
        if self.command {
            menu::ask(question)
        } else {
            menu::submenu(question)
        }
    }

    /// 拒绝用重定向输入代替脚本的显式授权。
    pub fn authorize(self) -> Result<()> {
        if !self.yes && (self.machine || !io::stdin().is_terminal() || !io::stdout().is_terminal())
        {
            Err(Error::new(2, "此操作需要 --yes 明确授权"))
        } else {
            Ok(())
        }
    }

    /// 未传 --yes 时，只有真实终端才能确认。
    pub fn confirm(self, question: &str) -> Result<()> {
        self.authorize()?;
        if self.yes
            || matches!(
                self.prompt(&format!("{question}？[y/N]"))?
                    .to_ascii_lowercase()
                    .as_str(),
                "y" | "yes"
            )
        {
            Ok(())
        } else {
            Err(Error::new(130, "操作已取消"))
        }
    }
}

/// 将相同的检查结果用于只读检查和无需更新的安装请求。
pub fn checked(
    p: &Project,
    s: &Settings,
    r: &Release,
    warnings: &[Error],
    machine: bool,
) -> Result<bool> {
    let available = version::newer(&r.tag, &p.current_version)?;
    if machine {
        println!(
            "{}",
            json!({
                "status":if available{"update_available"}else{"up_to_date"},
                "project":p.project,"current_version":p.current_version,"target_version":r.tag,
                "channel":s.channel,"source":r.source,"asset":r.select(None).ok().map(|a|&a.name),
                "candidates":r.assets,"warnings":warnings,"error":null
            })
        );
    } else {
        print_warnings(warnings);
        preview(p, r);
        if !available {
            println!("无需更新")
        }
    }
    Ok(available)
}

impl Session {
    /// 只保存用户在菜单中输入并验证成功的值，失败后仍可在本次会话使用。
    pub fn checked_cdk(&mut self, project: &Project, until: Option<i64>) -> Result<()> {
        self.cdk = CdkStatus::Checked(until);
        self.authorization_failed =
            until.is_some_and(|t| t > 0 && t <= chrono::Utc::now().timestamp());
        #[cfg(windows)]
        if matches!(self.storage, CdkStorage::Entered) && !self.authorization_failed {
            install::credentials::save(project, &self.key)?;
            self.storage = CdkStorage::Saved;
        }
        Ok(())
    }

    /// 每次显示时重新判断时间，查询失败后不再展示旧 CDK 的有效期。
    pub fn cdk_info(&self) -> (&str, String) {
        match &self.cdk {
            _ if self.key.is_empty() => ("未设置", "—".into()),
            #[cfg(windows)]
            CdkStatus::Unchecked if matches!(self.storage, CdkStorage::Saved) => {
                ("已从本机加载", "按 C 查询".into())
            }
            CdkStatus::Unchecked => ("已设置（未验证）", "尚未查询".into()),
            CdkStatus::Failed(reason) => (reason, "未知".into()),
            CdkStatus::Checked(until) => cdk_expiry(*until),
        }
    }

    /// 解析发行包后确认实际更新，再校验并安装文件。
    pub fn install(
        &mut self,
        p: &Project,
        provider: &Provider,
        r: Release,
        mode: Mode,
        name: Option<&str>,
        mut warnings: Vec<Error>,
    ) -> Result<()> {
        mode.authorize()?;
        p.require_entry()?;
        let s = &self.settings;
        let key = if self.authorization_failed {
            ""
        } else {
            self.key.as_str()
        };
        let resolved = provider.resolve(p, r, s.source, s.channel, key, &mut warnings);
        if let Some(e) = warnings
            .iter()
            .chain(resolved.as_ref().err())
            .find(|e| e.code == 11)
        {
            self.cdk = CdkStatus::Failed(e.message.clone());
        }
        let r = resolved?;
        let select_package = !mode.yes && name.is_none() && r.assets.len() > 1;
        if !mode.command {
            if select_package {
                menu::page("选择发行包");
                println!(
                    "  目标版本    {}\n  更新来源    {}\n",
                    r.tag,
                    source(r.source)
                );
            } else {
                menu::page("确认安装");
            }
        }
        if !mode.machine {
            print_warnings(&warnings)
        }
        if r.source == Source::Mirrorchyan {
            if let Err(e) = self.checked_cdk(p, r.expires) {
                eprintln!("本次 CDK 未保存，按 C 重新查询后可重试。{e}");
            }
            if !mode.machine {
                println!("  CDK 有效期  {}", cdk_expiry(r.expires).1)
            }
        }
        let chosen = if select_package {
            for (i, a) in r.assets.iter().enumerate() {
                println!(
                    "  [{}] {}    {}",
                    i + 1,
                    a.name,
                    if a.sha256.is_some() {
                        "SHA-256"
                    } else {
                        "缺少摘要"
                    }
                )
            }
            let n = mode.prompt(if mode.command {
                "请选择发行包，0 返回"
            } else {
                "\n  [0] 返回\n\n  请选择发行包"
            })?;
            if n == "0" {
                return if mode.command {
                    Err(Error::new(130, "操作已取消"))
                } else {
                    Ok(())
                };
            }
            let a = n
                .parse::<usize>()
                .ok()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| r.assets.get(i))
                .ok_or_else(|| Error::new(5, "无效的候选编号"))?;
            if !mode.command {
                menu::page("确认安装");
            }
            r.select(Some(&a.name))?
        } else {
            r.select(name)?
        };
        chosen.checked_hash()?;
        let incremental = chosen.is_incremental();
        let downgrade = version::newer(&p.current_version, &r.tag)?;
        if !mode.machine {
            if downgrade {
                eprintln!("警告 · 正在降级，当前配置可能不兼容旧版本。")
            }
            let scope = if incremental {
                "按清单增删和替换文件，保留未变更的资源。"
            } else {
                "替换客户端和整套 agent、resource，这两个目录的自定义文件会移除。"
            };
            println!(
                "  安装目录    {}\n  更新来源    {}\n  发行包      {}\n  更新方式    {} · {}\n  {scope}\n  保留配置与日志。请先退出 MaaAshArms。",
                directory(p),
                source(r.source),
                chosen.name,
                if incremental {
                    "增量更新"
                } else {
                    "全量更新"
                },
                download_size(chosen.size)
            );
        }
        mode.confirm(&format!(
            "  确认{} {} → {}",
            if downgrade { "降级" } else { "更新" },
            p.current_version,
            r.tag
        ))?;
        if !mode.command {
            menu::page("正在更新");
            println!(
                "  更新版本    {} → {}\n  发行包      {}\n",
                p.current_version, r.tag, chosen.name
            );
        }
        let progress = progress(chosen.size, mode.machine);
        let signed_mirror_link = r.source == Source::Mirrorchyan && !r.assets.is_empty();
        if let Err(e) = install::install(p, &r.tag, chosen, r.source, &self.settings, &progress) {
            if signed_mirror_link {
                self.startup_link_failed = true;
            }
            return Err(e);
        }
        let actual = Project::load(&p.root)?;
        if mode.machine {
            println!(
                "{}",
                json!({"status":"updated","project":p.project,"current_version":actual.current_version,
                "target_version":r.tag,"backup_version":p.current_version,"downgrade":downgrade,
                "channel":self.settings.channel,"source":r.source,"asset":chosen.name,"expires":r.expires,
                "update_type":if incremental {"incremental"}else{"full"},"filesize":chosen.size,
                "expiry":r.expires.map(|t|cdk_expiry(Some(t)).1),"warnings":warnings,"error":null})
            );
        } else {
            let versions = format!(
                "  当前版本    {}\n  可回滚版本  {}",
                actual.current_version, p.current_version
            );
            if mode.command {
                println!("✓ 更新完成\n{versions}");
            } else {
                menu::result_page("更新完成", || println!("{versions}"));
            }
        }
        Ok(())
    }
}

/// 统一两种回滚模式的确认与结果。
pub fn restore(p: &Project, config: bool, mode: Mode) -> Result<()> {
    mode.authorize()?;
    let backup = rollback::info(&p.root)?.ok_or_else(|| Error::new(9, "没有可用备份"))?;
    let action = if config {
        "覆盖当前配置，恢复备份配置"
    } else {
        "保留当前配置"
    };
    if mode.command {
        mode.confirm(&format!(
            "确认在 {} 回滚 {} → {}，并{}",
            directory(p),
            p.current_version,
            backup.version,
            action
        ))?;
    } else {
        menu::page("确认回滚");
        println!(
            "  项目目录    {}\n  当前版本    {}\n  备份版本    {}\n  配置处理    {action}\n",
            directory(p),
            p.current_version,
            backup.version
        );
        mode.confirm("  确认回滚")?;
        menu::page("正在回滚");
        println!("  回滚版本    {} → {}", p.current_version, backup.version);
    }
    rollback::restore(p, config)?;
    let actual = Project::load(&p.root)?;
    if mode.machine {
        println!(
            "{}",
            json!({"status":"rolled_back","project":p.project,"current_version":actual.current_version,
            "backup_version":p.current_version,"restored_config":config,"error":null})
        )
    } else if mode.command {
        println!("✓ 已恢复 {}，{}", actual.current_version, action)
    } else {
        menu::result_page("回滚完成", || {
            println!("已恢复 {}，{}。", actual.current_version, action)
        });
    }
    Ok(())
}
