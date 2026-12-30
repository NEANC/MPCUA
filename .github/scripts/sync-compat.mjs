/** 只读应用程序段落的首个项目链接，保留清单外的已知项目。 */
export function discover(doc, known) {
  const section = doc.split(/^### 应用程序[ \t]*\r?$/m)[1]?.split(/^#{1,3} /m)[0] ?? '';
  const links = [...section.matchAll(/^[-*] \[[^\]\n]+\]\(https:\/\/github\.com\/([a-z0-9-]+\/[\w.-]+)\/?\)/gim)];
  if (!links.length) throw new Error('未找到应用程序列表，检查上游 README 格式');
  const names = new Map(known.map(name => [name.toLowerCase(), name]));
  for (const [, repo] of links) {
    if (!names.has(repo.toLowerCase())) names.set(repo.toLowerCase(), repo);
  }
  return [...names.values()];
}

/** 仅自动处理标准三段版本及有序预发布，特殊标签留给人工核实。 */
export function versionKey(tag) {
  const match = /^v(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})(?:-(alpha|beta|rc)\.(0|[1-9]\d{0,8}))?$/.exec(tag);
  if (!match) return null;
  const [, major, minor, patch, channel = 'stable', serial = '0'] = match;
  const order = ['alpha', 'beta', 'rc', 'stable'].indexOf(channel);
  return [major, minor, patch, String(order), serial].map(part => part.padStart(9, '0')).join('.');
}

/** 只扩展已经签发的同一项目和同一客户端，旧范围、禁用条目和未知格式不动。 */
export function eligible(snapshot, policy, tag) {
  const key = versionKey(tag);
  const baseline = versionKey(policy.baseline);
  if (!key || !baseline || key <= baseline) return;
  const p = snapshot.projects.find(item => item.repo === policy.repo && item.project === policy.project);
  if (!p?.assets || !p.mirror || p.deny?.length) return;
  const same = r => r.client === policy.client && r.rid === policy.rid && r.to === policy.baseline;
  if (!p.assets.some(r => same(r) && r.file === policy.file) || !p.mirror.some(same)) return;
  for (const r of [...p.assets, ...p.mirror]) {
    const from = versionKey(r.from);
    const to = versionKey(r.to);
    if (!from || !to || (from <= key && key <= to)) return;
    if (to > baseline && (r.rid !== policy.rid || r.client !== policy.client || (r.file && r.file !== policy.file))) return;
  }
  return p;
}

/** 要求仓库身份、Windows x64 文件名、完整的资产列表和 GitHub 摘要一致。 */
export function candidates(snapshot, policy, repo) {
  if (!repo || repo.isArchived || repo.isPrivate || repo.id !== policy.id || repo.nameWithOwner !== policy.repo) return [];
  return repo.releases.nodes.filter(r => {
    if (r.isDraft || !r.tagCommit || !eligible(snapshot, policy, r.tagName)) return false;
    const { nodes, totalCount } = r.releaseAssets;
    if (nodes.length !== totalCount) return false;
    const packages = nodes.filter(a => /\.(zip|7z)$/i.test(a.name)
      && !/(?:^|[^a-z0-9])(?:linux|macos|osx|android|darwin|arm64|aarch64)(?:[^a-z0-9]|$)/i.test(a.name));
    return packages.length === 1 && packages[0].name === policy.file.replace('{tag}', r.tagName)
      && /^sha256:[\da-f]{64}$/.test(packages[0].digest);
  });
}

/** 对照已审核的构建文件 Git 对象和标签内的 PI，只解析数据，不执行上游代码。 */
export function confirm(policy, evidence) {
  const ids = Object.values(policy.files);
  if (!ids.length || !ids.every((oid, i) => evidence?.['f' + i]?.oid === oid)) return false;
  const pi = parsePi(evidence.pi?.text);
  return pi?.name === policy.project && pi.mirrorchyan_rid === policy.rid
    && pi.github === 'https://github.com/' + policy.repo && pi.mirrorchyan_multiplatform === true;
}

/** 按 JSONC 读取项目声明，限制标签中的声明大小。 */
export function parsePi(text) {
  if (!text || text.length > 256 * 1024) return null;
  try {
    // 跳过字符串中的注释符，保留 GitHub URL 和带引号的项目名。
    const json = text.replace(/^\uFEFF+/, '').replace(/"(?:[^"\\]|\\.)*"|\/\/[^\r\n]*|\/\*[\s\S]*?\*\//g, s => s.startsWith('"') ? s : ' ')
      .replace(/"(?:[^"\\]|\\.)*"|,(?=\s*[}\]])/g, s => s === ',' ? '' : s);
    return JSON.parse(json);
  } catch {
    return null;
  }
}

/** 用受信配置重建增量，只向快照追加单标签规则。临期续签和内容变更共用一次修订。 */
export function update(snapshot, policies, changes, now = Date.now()) {
  const next = revise(snapshot, now, changes.length);
  for (const [index, tag] of changes) {
    const policy = policies[index];
    const p = policy && eligible(next, policy, tag);
    if (!p) throw new Error('提议超出已签发的规则范围或与现有规则冲突');
    const rule = { rid: policy.rid, client: policy.client, from: tag, to: tag };
    p.assets.push({ file: policy.file, ...rule });
    p.mirror.push(rule);
  }
  return next;
}

/** 单版审批和自动同步沿用同一份修订与续签规则。 */
export function revise(snapshot, now, hasChanges) {
  const day = 86400000;
  const renew = Date.parse(snapshot.expires) <= now + 30 * day;
  if (!renew && !hasChanges) return null;
  const next = structuredClone(snapshot);
  if (renew) next.expires = new Date(now + 365 * day).toISOString();
  next.revision++;
  return next;
}
