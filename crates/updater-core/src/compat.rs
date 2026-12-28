//! 离线兼容快照，集中处理附件身份、规则例外和镜像范围。
pub mod remote;

use crate::{Error, Project, Result, provider::Asset, version};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MirrorRoute {
    Allowed,
    CheckVersionFirst,
    GithubOnly,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    pub revision: u64,
    pub expires: DateTime<Utc>,
    pub digest: String,
    projects: Vec<ProjectRules>,
    builtin: bool,
    pub(crate) from_cache: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    schema: u8,
    revision: u64,
    expires: DateTime<Utc>,
    projects: Vec<ProjectRules>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectRules {
    repo: String,
    project: String,
    #[serde(default)]
    mirror: Option<Vec<MirrorRule>>,
    #[serde(default)]
    assets: Vec<AssetRule>,
    #[serde(default)]
    deny: Vec<DenyRule>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct AssetRule {
    file: String,
    #[serde(default)]
    rid: Option<String>,
    client: String,
    from: String,
    to: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct DenyRule {
    file: String,
    from: String,
    to: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct MirrorRule {
    rid: String,
    client: String,
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    to: Option<String>,
}

impl Catalog {
    /// 解析完整规则快照，拒绝未支持的版本、重复项目及非法模板。
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let snapshot: Snapshot =
            serde_json::from_slice(bytes).map_err(|_| Error::new(4, "兼容规则格式无效"))?;
        if snapshot.schema != 1 || snapshot.revision == 0 || snapshot.projects.is_empty() {
            return Err(Error::new(4, "兼容规则版本或项目列表无效"));
        }
        let mut keys = Vec::new();
        for project in &snapshot.projects {
            if !valid_repo(&project.repo)
                || project.project.trim().is_empty()
                || project.project.trim() != project.project
                || project.project.chars().any(char::is_control)
                || keys.iter().any(|(repo, id): &(String, String)| {
                    repo.eq_ignore_ascii_case(&project.repo)
                        && id.eq_ignore_ascii_case(&project.project)
                })
                || project.assets.iter().any(|rule| {
                    !valid_template(&rule.file)
                        || !valid_client(&rule.client)
                        || !valid_range(&rule.from, &rule.to)
                        || rule.rid.as_deref().is_some_and(|rid| !valid_rid(rid))
                })
                || project
                    .deny
                    .iter()
                    .any(|rule| !valid_template(&rule.file) || !valid_range(&rule.from, &rule.to))
                || conflicting_asset_rules(&project.assets)
                || project.mirror.as_ref().is_some_and(|rules| {
                    conflicting_mirrors(rules)
                        || rules.iter().any(|rule| {
                            !valid_rid(&rule.rid)
                                || !valid_client(&rule.client)
                                || (rule.from.is_some() != rule.to.is_some())
                                || rule
                                    .from
                                    .as_ref()
                                    .zip(rule.to.as_ref())
                                    .is_some_and(|(from, to)| !valid_range(from, to))
                        })
                })
            {
                return Err(Error::new(4, "兼容规则项目、范围或模板无效"));
            }
            keys.push((
                project.repo.to_ascii_lowercase(),
                project.project.to_ascii_lowercase(),
            ));
        }
        let digest = format!("{:x}", Sha256::digest(bytes));
        Ok(Self {
            revision: snapshot.revision,
            expires: snapshot.expires,
            digest,
            projects: snapshot.projects,
            builtin: false,
            from_cache: false,
        })
    }

    /// 返回随程序发布的基础规则快照。
    pub fn builtin() -> Self {
        let mut catalog =
            Self::parse(include_bytes!("compat/builtin.json")).expect("内置兼容规则必须有效");
        catalog.builtin = true;
        catalog
    }

    /// 判断规则是否来自当前程序内置快照。
    pub fn is_builtin(&self) -> bool {
        self.builtin
    }

    /// 根据已识别标签或严格匹配的项目例外设置附件客户端归属。
    pub fn classify(&self, project: &Project, tag: &str, asset: &mut Asset) {
        if self.expires <= Utc::now() {
            asset.reason = Some("兼容规则损坏或已过期，仅可查看版本".into());
            return;
        }
        if asset.reason.is_some() {
            return;
        }
        let Some(rules) = self.project_rules(project) else {
            return;
        };
        if rules.deny.iter().any(|rule| {
            version_in(tag, &rule.from, &rule.to) && template_matches(&rule.file, tag, &asset.name)
        }) {
            asset.reason = Some("兼容规则已禁用此附件".into());
            return;
        }
        let active = rules
            .assets
            .iter()
            .any(|rule| version_in(tag, &rule.from, &rule.to));
        let mut matching = rules
            .assets
            .iter()
            .filter(|rule| rule_matches(rule, project, tag, asset));
        if let Some(rule) = matching.next() {
            if matching.any(|other| other.client != rule.client)
                || asset
                    .client
                    .as_deref()
                    .is_some_and(|client| client != rule.client)
            {
                asset.reason = Some("附件客户端标记与兼容规则冲突".into());
            } else if asset.client.is_none() {
                asset.client = Some(rule.client.clone());
            }
        } else if active {
            asset.reason = Some("附件未命中此版本的兼容规则".into());
        }
    }

    /// 按项目身份、RID、客户端和目标版本限制镜像资格。
    pub fn mirror_route(&self, project: &Project, target: Option<&str>) -> MirrorRoute {
        if self.expires <= Utc::now()
            || !project.mirror_enabled
            || project.client.is_none()
            || project.rid.is_none()
        {
            return MirrorRoute::GithubOnly;
        }
        let Some(rules) = self.project_rules(project) else {
            return MirrorRoute::Allowed;
        };
        let Some(allow) = rules.mirror.as_ref() else {
            return MirrorRoute::Allowed;
        };
        if allow.is_empty() {
            return MirrorRoute::GithubOnly;
        }
        let matching = allow
            .iter()
            .filter(|rule| {
                rule.rid == project.rid.as_deref().unwrap_or_default()
                    && Some(rule.client.as_str()) == project.client.as_deref()
            })
            .collect::<Vec<_>>();
        if matching.is_empty() {
            return MirrorRoute::GithubOnly;
        }
        if let Some(tag) = target {
            return if matching.iter().any(|rule| {
                rule.from
                    .as_ref()
                    .zip(rule.to.as_ref())
                    .is_none_or(|(from, to)| version_in(tag, from, to))
            }) {
                MirrorRoute::Allowed
            } else {
                MirrorRoute::GithubOnly
            };
        }
        if matching.iter().any(|rule| rule.from.is_none()) {
            MirrorRoute::Allowed
        } else {
            MirrorRoute::CheckVersionFirst
        }
    }

    /// 仅未收录项目需要在缓存命中后额外刷新。
    pub(crate) fn covers(&self, project: &Project) -> bool {
        self.project_rules(project).is_some()
    }

    /// 只通过声明项目名和仓库同时定位规则。
    fn project_rules(&self, project: &Project) -> Option<&ProjectRules> {
        self.projects.iter().find(|rules| {
            rules.project.eq_ignore_ascii_case(&project.project)
                && rules.repo.eq_ignore_ascii_case(&project.declared_repo)
        })
    }
}

/// 校验文件模板只含受支持占位符且没有路径分隔符。
fn valid_template(file: &str) -> bool {
    !file.is_empty()
        && file.trim() == file
        && !file.chars().any(char::is_control)
        && !file.contains(['/', '\\', ':'])
        && file
            .replace("{tag}", "")
            .replace("{os}", "")
            .replace("{arch}", "")
            .find(['{', '}'])
            .is_none()
}

/// 校验声明仓库为合法的 GitHub owner/repository。
fn valid_repo(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let Some(owner) = parts.next() else {
        return false;
    };
    let Some(name) = parts.next() else {
        return false;
    };
    parts.next().is_none()
        && [owner, name].into_iter().all(|part| {
            !part.is_empty()
                && !matches!(part, "." | "..")
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-._".contains(&byte))
        })
}

/// 同一 RID 在同一版本上不能同时授权多个客户端。
fn conflicting_mirrors(rules: &[MirrorRule]) -> bool {
    rules.iter().enumerate().any(|(i, a)| {
        rules[i + 1..].iter().any(|b| {
            a.rid == b.rid
                && a.client != b.client
                && match (&a.from, &a.to, &b.from, &b.to) {
                    (Some(f), Some(t), Some(g), Some(u)) => ranges_overlap(f, t, g, u),
                    _ => true,
                }
        })
    })
}

/// 拒绝同一附件和重叠标签范围被声明给不同客户端。
fn conflicting_asset_rules(rules: &[AssetRule]) -> bool {
    rules.iter().enumerate().any(|(index, left)| {
        rules.iter().skip(index + 1).any(|right| {
            left.client != right.client
                && (left.rid.is_none() || right.rid.is_none() || left.rid == right.rid)
                && ranges_overlap(&left.from, &left.to, &right.from, &right.to)
                && expanded(&left.file).any(|a| expanded(&right.file).any(|b| a == b))
        })
    })
}

/// 判断两个闭区间是否相交。
fn ranges_overlap(a_from: &str, a_to: &str, b_from: &str, b_to: &str) -> bool {
    let Ok(a_from) = version::parse(a_from) else {
        return false;
    };
    let Ok(a_to) = version::parse(a_to) else {
        return false;
    };
    let Ok(b_from) = version::parse(b_from) else {
        return false;
    };
    let Ok(b_to) = version::parse(b_to) else {
        return false;
    };
    !a_to.cmp_precedence(&b_from).is_lt() && !b_to.cmp_precedence(&a_from).is_lt()
}

/// 校验规则支持的客户端名称。
fn valid_client(client: &str) -> bool {
    matches!(client, "MFAA" | "MXU" | "PiCLI" | "MWU" | "MFW-CFA")
}

/// 校验 PI 可表达的 RID 字符集。
fn valid_rid(rid: &str) -> bool {
    !rid.is_empty()
        && rid != "."
        && rid != ".."
        && rid
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

/// 校验版本范围两端可解析且按优先级递增。
fn valid_range(from: &str, to: &str) -> bool {
    match (version::parse(from), version::parse(to)) {
        (Ok(from_version), Ok(to_version)) => {
            let order = from_version.cmp_precedence(&to_version);
            !order.is_gt() && (!order.is_eq() || from == to)
        }
        _ => false,
    }
}

/// 判断标签位于包含端点的版本区间。
fn version_in(tag: &str, from: &str, to: &str) -> bool {
    if from == to {
        return tag == from;
    }
    let (Ok(tag), Ok(from), Ok(to)) = (
        version::parse(tag),
        version::parse(from),
        version::parse(to),
    ) else {
        return false;
    };
    !tag.cmp_precedence(&from).is_lt() && !tag.cmp_precedence(&to).is_gt()
}

/// 展开受支持的平台占位符并核对项目、RID、标签和完整文件名。
fn rule_matches(rule: &AssetRule, project: &Project, tag: &str, asset: &Asset) -> bool {
    rule.rid
        .as_ref()
        .is_none_or(|rid| project.rid.as_ref() == Some(rid))
        && version_in(tag, &rule.from, &rule.to)
        && template_matches(&rule.file, tag, &asset.name)
        && project.architecture.as_deref() == Some("x64")
        && asset
            .architecture
            .as_deref()
            .is_none_or(|arch| arch == "x64")
}

/// 冲突检查和实际匹配使用同一组平台与架构别名。
fn expanded(template: &str) -> impl Iterator<Item = String> + '_ {
    ["windows", "win"].into_iter().flat_map(move |os| {
        ["x86_64", "x64", "amd64"]
            .into_iter()
            .map(move |arch| template.replace("{os}", os).replace("{arch}", arch))
    })
}

/// 标签必须原样匹配发布记录。
fn template_matches(template: &str, tag: &str, name: &str) -> bool {
    expanded(template).any(|file| file.replace("{tag}", tag) == name)
}

#[cfg(test)]
mod tests;
