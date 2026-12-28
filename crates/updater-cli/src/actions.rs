//! 菜单和一次性命令共享目标确认、授权、选包和安装流程。
use crate::{menu, output::*};
use serde_json::json;
use std::{
    io::{self, IsTerminal},
    sync::Arc,
};
use updater_core::{
    Error, Project, Result,
    compat::Catalog,
    install,
    provider::{Asset, Provider, Release, Settings, Source},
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
    pub catalog: Option<Arc<Catalog>>,
    pub target_tag: Option<String>,
    pub selection: Option<ManualSelection>,
    pub selection_stale: bool,
}

#[derive(Clone)]
pub struct ManualSelection {
    pub tag: String,
    pub asset: Asset,
    pub catalog_digest: String,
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
        let selected = r.select(None).ok();
        let reason = p.reason.clone().or_else(|| {
            if r.source == Source::Mirrorchyan && selected.is_none() {
                Some("MirrorChyan 仅返回版本信息，尚未取得下载包".to_owned())
            } else {
                r.select(None).err().map(|e| e.message)
            }
        });
        println!(
            "{}",
            json!({
                "status":if available{"update_available"}else{"up_to_date"},
                "project":p.project,"current_version":p.current_version,"target_version":r.tag,
                "channel":s.channel,"source":r.source,"asset":selected.map(|a|&a.name),
                "candidates":r.assets,"client":p.client,"architecture":p.architecture,
                "selection":selected.map(|a|json!({"name":a.name,"repo":a.repo,"client":a.client})),"reason":reason,"protected_paths":install::protected_paths(p)?,
                "pending":install::pending(&p.root)?,"warnings":warnings,"error":null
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
    /// 菜单操作始终使用查版时的规则，不用默认规则替代未完成的查询。
    pub fn provider(&self) -> Result<Provider> {
        let catalog = self
            .catalog
            .clone()
            .ok_or_else(|| Error::new(4, "尚未取得兼容规则，请按 [1] 检查更新"))?;
        Provider::with_catalog(&self.settings, catalog)
    }

    /// 快照摘要覆盖修订号和全部规则，任一变化都要求重选。
    pub fn set_catalog(&mut self, catalog: Option<Arc<Catalog>>) {
        if self.selection.as_ref().is_some_and(|s| {
            catalog
                .as_ref()
                .is_none_or(|c| s.catalog_digest != c.digest)
        }) {
            self.selection_stale = true;
        }
        self.catalog = catalog;
    }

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
        if mode.command && r.source == Source::Mirrorchyan && !key.is_empty() {
            mode.confirm(&format!(
                "向 MirrorChyan 申请 {} 的下载链接，可能消耗一次额度，继续吗",
                r.tag
            ))?;
        }
        let explicit_mirror = self
            .selection
            .as_ref()
            .is_some_and(|choice| choice.asset.repo == "MirrorChyan" && choice.tag == r.tag);
        let requested = if explicit_mirror {
            Source::Mirrorchyan
        } else {
            s.source
        };
        let resolved = provider.resolve(p, r, requested, s.channel, key, &mut warnings);
        if let Some(e) = warnings
            .iter()
            .chain(resolved.as_ref().err())
            .find(|e| e.code == 11)
        {
            self.cdk = CdkStatus::Failed(e.message.clone());
        }
        let r = resolved?;
        if explicit_mirror
            && self
                .selection
                .as_ref()
                .is_some_and(|selection| r.select(None).ok() != Some(&selection.asset))
        {
            return Err(Error::new(5, "所选镜像包已变化，请重新选择"));
        }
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
                eprintln!("未能确认 CDK 保存成功，按 C 可重试。{e}");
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
        let downgrade = version::newer(&p.current_version, &r.tag)?;
        if !mode.machine {
            if downgrade {
                eprintln!("警告 · 正在降级，当前配置可能不兼容旧版本。")
            }
            println!(
                "  安装目录    {}\n  更新来源    {}\n  发行包      {}\n  更新方式    {} · {}\n  保留本地配置。请先退出项目客户端。",
                directory(p),
                source(r.source),
                chosen.name,
                if chosen.incremental_from.is_some() {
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
        if let Err(e) = install::install_with_provider(
            p,
            &r.tag,
            chosen,
            r.source,
            &progress,
            install::Intent::Automatic,
            provider,
        ) {
            if signed_mirror_link {
                self.startup_link_failed = true;
            }
            return Err(e);
        }
        self.selection = None;
        self.selection_stale = false;
        let actual = Project::load(&p.root)?;
        if mode.machine {
            let selection = name.map(|_| json!({"repo":chosen.repo,"name":chosen.name}));
            println!(
                "{}",
                json!({"status":"updated","project":p.project,"current_version":actual.current_version,
                "target_version":r.tag,"backup_version":p.current_version,"downgrade":downgrade,
                "channel":self.settings.channel,"source":r.source,"asset":chosen.name,"expires":r.expires,
                "update_type":if chosen.incremental_from.is_some(){"incremental"}else{"full"},"incremental_from":chosen.incremental_from,
                "client":actual.client,"architecture":actual.architecture,"selection":selection,
                "reason":actual.reason,"protected_paths":install::protected_paths(&actual)?,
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

    /// 手选镜像只复用本次授权，GitHub 附件则在执行前按仓库、文件和摘要复查。
    pub fn install_manual(
        &mut self,
        p: &Project,
        selection: ManualSelection,
        mode: Mode,
    ) -> Result<()> {
        mode.authorize()?;
        p.require_entry()?;
        if self.selection_stale {
            return Err(Error::new(5, "所选包体已失效，请重新选择"));
        }
        let provider = self.provider()?;
        provider.ensure_current(p)?;
        if selection.catalog_digest != provider.catalog().digest {
            return Err(Error::new(5, "兼容规则已变化，请重新选择包体"));
        }
        if selection.asset.repo == "MirrorChyan" {
            if self.authorization_failed
                || self.key.is_empty()
                || self
                    .selection
                    .as_ref()
                    .is_none_or(|s| s.asset != selection.asset || s.tag != selection.tag)
            {
                return Err(Error::new(5, "镜像授权已失效，请重新选择包体"));
            }
            let expires = match self.cdk {
                CdkStatus::Checked(value) => value,
                _ => None,
            };
            let r = Release {
                tag: selection.tag,
                source: Source::Mirrorchyan,
                prerelease: false,
                notes: String::new(),
                assets: vec![selection.asset],
                expires,
            };
            return self.install(p, &provider, r, mode, None, vec![]);
        }
        let refreshed = provider
            .manual_assets(p, &selection.tag)?
            .into_iter()
            .filter(|asset| {
                asset.repo == selection.asset.repo && asset.name == selection.asset.name
            })
            .collect::<Vec<_>>();
        let [asset] = refreshed.as_slice() else {
            return Err(Error::new(5, "所选包体已失效或名称不唯一，请重新选择"));
        };
        if asset != &selection.asset {
            return Err(Error::new(5, "所选包体信息已变化，请重新选择"));
        }
        asset.checked_hash()?;
        let downgrade = version::newer(&p.current_version, &selection.tag)?;
        let mut confirm = |switch: &install::Switch| {
            let switching = switch.from != switch.to;
            menu::page(if switching {
                "确认切换客户端"
            } else {
                "确认安装"
            });
            println!(
                "  安装目录      {}\n  来源          GitHub · {}\n  发行包        {}\n  下载大小      {}",
                directory(p),
                asset.repo,
                asset.name,
                download_size(asset.size)
            );
            if downgrade {
                println!("  正在降级，当前配置可能不兼容旧版本。");
            }
            let question = if switching {
                println!(
                    "  原客户端版本  {} {}\n  目标客户端    {} {}\n  配置兼容      请确认目标客户端支持当前配置\n  回滚范围      保留可核实的切换前安装文件\n  旧版核验包    {}",
                    switch.from,
                    p.current_version,
                    switch.to,
                    selection.tag,
                    if switch.needs_original {
                        download_size(switch.original_size)
                    } else {
                        "已有可信清单，无需下载".into()
                    }
                );
                format!(
                    "确认从 {} 切换至 {} 并安装 {}",
                    switch.from, switch.to, selection.tag
                )
            } else {
                println!(
                    "  客户端        {}\n  当前版本      {}\n  目标版本      {}",
                    switch.to, p.current_version, selection.tag
                );
                format!("确认安装 {} 的 {}", selection.tag, asset.name)
            };
            mode.confirm(&question)
        };
        let progress = progress(asset.size, mode.machine);
        install::install_with_provider(
            p,
            &selection.tag,
            asset,
            Source::Github,
            &progress,
            install::Intent::Manual(&mut confirm),
            &provider,
        )?;
        self.selection = None;
        let actual = Project::load(&p.root)?;
        if mode.machine {
            println!(
                "{}",
                json!({"status":"updated","project":p.project,"current_version":actual.current_version,
                "target_version":selection.tag,"channel":self.settings.channel,"source":Source::Github,
                "asset":asset.name,"client":actual.client,"architecture":actual.architecture,
                "selection":{"repo":asset.repo,"name":asset.name},
                "reason":actual.reason,"protected_paths":install::protected_paths(&actual)?,"error":null})
            );
        } else {
            menu::result_page("更新完成", || {
                println!(
                    "  当前客户端  {}\n  当前版本    {}",
                    actual.client.as_deref().unwrap_or("未知"),
                    actual.current_version
                )
            });
        }
        Ok(())
    }

    /// 修复只使用安装记录确认的原客户端和同版本 GitHub 整包。
    pub fn repair(
        &mut self,
        p: &Project,
        provider: &Provider,
        r: Release,
        mode: Mode,
    ) -> Result<()> {
        mode.authorize()?;
        p.require_entry()?;
        let asset = r.select(None)?;
        asset.checked_hash()?;
        if !mode.machine {
            println!(
                "  客户端      {}\n  当前版本    {}\n  修复版本    {}\n  发行包      {}\n  来源        GitHub\n  下载大小    {}",
                p.client.as_deref().unwrap_or("未知"),
                p.current_version,
                r.tag,
                asset.name,
                download_size(asset.size)
            );
        }
        mode.confirm(&format!(
            "确认用 {} 全量修复 {}",
            r.tag,
            p.client.as_deref().unwrap_or("当前客户端")
        ))?;
        let progress = progress(asset.size, mode.machine);
        install::install_with_provider(
            p,
            &r.tag,
            asset,
            Source::Github,
            &progress,
            install::Intent::Repair,
            provider,
        )?;
        self.selection = None;
        let actual = Project::load(&p.root)?;
        if mode.machine {
            println!(
                "{}",
                json!({"status":"repaired","project":p.project,"current_version":actual.current_version,
                "target_version":r.tag,"source":Source::Github,"asset":asset.name,"client":actual.client,
                "architecture":actual.architecture,"selection":null,"reason":actual.reason,
                "protected_paths":install::protected_paths(&actual)?,"error":null})
            );
        } else if mode.command {
            println!(
                "✓ 已修复 {} {}",
                actual.client.as_deref().unwrap_or("当前客户端"),
                actual.current_version
            );
        } else {
            menu::result_page("修复完成", || {
                println!(
                    "  客户端      {}\n  当前版本    {}",
                    actual.client.as_deref().unwrap_or("未知"),
                    actual.current_version
                )
            });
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
            "确认在 {} 回滚 {} {} → {} {}，并{}",
            directory(p),
            p.client.as_deref().unwrap_or("未知客户端"),
            p.current_version,
            backup.client.as_deref().unwrap_or("未知客户端"),
            backup.version,
            action
        ))?;
    } else {
        menu::page("确认回滚");
        println!(
            "  项目目录    {}\n  当前客户端  {}\n  恢复客户端  {}\n  当前版本    {}\n  备份版本    {}\n  配置处理    {action}\n",
            directory(p),
            p.client.as_deref().unwrap_or("未知"),
            backup.client.as_deref().unwrap_or("未知"),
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
            "backup_version":p.current_version,"restored_config":config,"client":actual.client,
            "architecture":actual.architecture,"selection":null,"reason":actual.reason,
            "protected_paths":install::protected_paths(&actual)?,"error":null})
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
