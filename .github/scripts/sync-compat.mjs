export const clients = ['MFAA', 'MXU', 'PiCLI', 'MWU', 'MFW-CFA'];
const aliases = {
  MFAA: ['mfa', 'mfaa', 'mfaavalonia'],
  MXU: ['mxu'],
  PiCLI: ['picli', 'maapicli'],
  MWU: ['mwu'],
  'MFW-CFA': ['mfw', 'mfwcfa'],
};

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

/** 区间扩展后原跟踪基线可能已落在区间内部。 */
export function covers(rule, tag) {
  const key = versionKey(tag);
  const from = versionKey(rule.from);
  const to = versionKey(rule.to);
  return !!(key && from && to && from <= key && key <= to);
}

/** 旧审批携带单个基线。维护配置只按版本递增记录变化，历史 RID 和模板可单独保留。 */
export function changePoints(policy) {
  const points = 'changes' in policy ? policy.changes : [{ from: policy.baseline, client: policy.client }];
  if (!Array.isArray(points) || !points.length || ('changes' in policy && 'client' in policy)) {
    throw new Error('客户端变化点格式无效');
  }
  const result = [];
  for (const point of points) {
    const prev = result.at(-1);
    const item = { rid: policy.rid, file: policy.file, ...point };
    if (!versionKey(item.from) || !clients.includes(item.client)
      || Object.keys(item).some(k => !['from', 'client', 'rid', 'file'].includes(k))
      || (prev && (versionKey(prev.from) >= versionKey(item.from)
        || (prev.client === item.client && prev.rid === item.rid && prev.file === item.file)))) {
      throw new Error('客户端变化点重复、顺序或格式无效');
    }
    result.push(item);
  }
  return result;
}

/** 只推断待核实的身份，不为指定版本授予镜像权限。 */
export function policyAt(policy, tag, points = changePoints(policy)) {
  const key = versionKey(tag);
  const point = key && points.findLast(p => versionKey(p.from) <= key);
  if (!point) return;
  return { ...policy, ...point, baseline: policy.baseline ?? point.from };
}

/** 每次换端都要有已签发的附件和镜像支持，不能用新策略改写已发布的历史。 */
function anchored(project, policy, tag) {
  const matches = r => r.rid === policy.rid && r.client === policy.client && covers(r, tag);
  return project.assets.some(r => r.file === policy.file && matches(r)) && project.mirror.some(matches);
}

/** 仅当前跟踪的打包证据能扩展最新一段。历史区间保持封闭。 */
export function eligible(snapshot, policy, tag) {
  const key = versionKey(tag);
  const points = changePoints(policy);
  const last = points.at(-1);
  const active = policyAt(policy, tag, points);
  const baseline = versionKey(active?.baseline);
  if (!key || !baseline || key <= baseline) return;
  if (active.from !== last.from || baseline < versionKey(last.from)
    || active.rid !== policy.rid || active.file !== policy.file) return;
  const p = snapshot.projects.find(item => item.repo === policy.repo && item.project === policy.project);
  if (!p?.assets || !p.mirror || p.deny?.length) return;
  if (points.some(point => !anchored(p, point, point.from))
    || (active.baseline !== last.from && !anchored(p, active, active.baseline))) return;
  for (const r of [...p.assets, ...p.mirror]) {
    const from = versionKey(r.from);
    const to = versionKey(r.to);
    if (!from || !to || (from <= key && key <= to)) return;
    // 在新基线之前结束的单版例外只保留原授权，不再阻断新一段。
    if (to < baseline) continue;
    if (to > baseline && (r.rid !== active.rid || r.client !== active.client || (r.file && r.file !== active.file))) return;
    const historical = policyAt(policy, r.from, points);
    if (historical && r.rid === historical.rid && (!r.file || r.file === historical.file)
      && r.client !== historical.client) return;
  }
  return { project: p, active };
}

/** 与 Rust provider 使用相同的词元和别名，排除补丁、源码与其他平台。 */
export function packages({ nodes, totalCount }) {
  if (nodes.length !== totalCount) return null;
  const assets = [];
  for (const { name, digest } of nodes) {
    if (!/\.(zip|7z)$/i.test(name)) continue;
    const words = name.toLowerCase().replace(/x86[_-]64/g, 'x64').split(/[^a-z0-9]+/);
    const has = options => options.some(word => words.includes(word));
    if (has(['source', 'patch', 'incremental', 'delta', 'symbols', 'resource', 'resources', 'online', 'installer'])) continue;
    const windows = has(['win', 'windows', 'win64']);
    const other = has(['linux', 'macos', 'osx', 'darwin', 'android', 'ios']);
    const x64 = has(['x64', 'amd64', 'win64']);
    const arm = has(['arm64', 'aarch64']);
    const otherArch = arm || has(['x86', 'i386', 'i686', 'win32']);
    if ((windows && other) || (x64 && otherArch)) return null;
    if (other || arm || (windows && otherArch)) continue;
    const marked = clients.filter(client => has(aliases[client]));
    if (!windows || !x64 || marked.length > 1 || !/\.zip$/i.test(name)
      || /[\/\\:{}\p{Cc}]/u.test(name) || name.trim() !== name || !/^sha256:[a-f0-9]{64}$/.test(digest)) return null;
    const client = marked[0] ?? null;
    if (assets.some(a => a.client === client)) return null;
    assets.push({ name, digest, client });
  }
  return assets;
}

/** 要求仓库身份、Windows x64 文件名、完整的资产列表和 GitHub 摘要一致。 */
export function candidates(snapshot, policy, repo) {
  if (!repo || repo.isArchived || repo.isPrivate || repo.id !== policy.id || repo.nameWithOwner !== policy.repo) return [];
  return repo.releases.nodes.filter(r => {
    if (r.isDraft || !r.tagCommit) return false;
    const match = eligible(snapshot, policy, r.tagName);
    if (!match) return false;
    const assets = packages(r.releaseAssets);
    return assets?.length === 1 && assets[0].name === policy.file.replace('{tag}', r.tagName)
      && (assets[0].client === null || assets[0].client === match.active.client);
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

/** 只连接同一小版本内的相邻序号、已核实的转正和相邻补丁。 */
function adjacent(left, right, tags) {
  const lo = versionKey(left);
  const hi = versionKey(right);
  const [major, minor, patch, stage, serial] = lo.split('.').map(Number);
  const [nextMajor, nextMinor, nextPatch, nextStage, nextSerial] = hi.split('.').map(Number);
  if (lo >= hi || major !== nextMajor || minor !== nextMinor || !tags.has(left) || !tags.has(right)) return false;
  if (patch !== nextPatch && (nextPatch !== patch + 1 || left.includes('-'))) return false;
  const sameSeries = patch === nextPatch && stage === nextStage;
  if (sameSeries ? nextSerial !== serial + 1 : nextSerial > 1) return false;
  for (const tag of tags) {
    if (tag === left || tag === right) continue;
    const key = versionKey(tag);
    if (key && lo < key && key < hi) return false;
    // Rust 也接受短版本、构建标识和其他预发布名，无法精确排序时保留原边界。
    if (!key) {
      const core = /^v?(\d+)(?:\.(\d+))?(?:\.(\d+))?(?:[-+]|$)/i.exec(tag);
      if (core && +core[1] === major && +(core[2] ?? 0) === minor
        && [patch, nextPatch].includes(+(core[3] ?? 0))) return false;
    }
  }
  return true;
}

/** 附件与镜像必须一一对应。按标签顺序合并，保留历史例外和多包边界。 */
function mergeRanges(project, policy, names) {
  const tags = new Set(names);
  const baseline = versionKey(policy.baseline);
  const pairs = project.assets.filter(r => versionKey(r.to) >= baseline && r.file === policy.file
    && r.rid === policy.rid && r.client === policy.client)
    .sort((a, b) => versionKey(a.from).localeCompare(versionKey(b.from)));
  const merged = new Set();
  let last;
  for (const asset of pairs) {
    const overlaps = r => versionKey(r.to) >= versionKey(asset.from) && versionKey(r.from) <= versionKey(asset.to);
    const mirrors = project.mirror.filter(overlaps);
    const [mirror] = mirrors;
    if (mirrors.length !== 1 || mirror.from !== asset.from || mirror.to !== asset.to
      || mirror.rid !== asset.rid || mirror.client !== asset.client || project.assets.some(r => r !== asset && overlaps(r))) {
      last = null;
    } else if (last && adjacent(last.asset.to, asset.from, tags)) {
      last.asset.to = last.mirror.to = asset.to;
      merged.add(asset);
      merged.add(mirror);
    } else {
      last = { asset, mirror };
    }
  }
  project.assets = project.assets.filter(r => !merged.has(r));
  project.mirror = project.mirror.filter(r => !merged.has(r));
}

/** 先逐一授权标签，再据完整标签清单合并。没有清单时只保留精确例外。 */
export function update(snapshot, policies, changes, now = Date.now(), tags = new Map()) {
  const next = revise(snapshot, now, changes.length);
  const touched = new Map();
  for (const [index, tag] of changes) {
    const policy = policies[index];
    const match = policy && eligible(next, policy, tag);
    if (!match) throw new Error('提议超出已签发的规则范围或与现有规则冲突');
    const { project, active } = match;
    const rule = { rid: active.rid, client: active.client, from: tag, to: tag };
    project.assets.push({ file: active.file, ...rule });
    project.mirror.push(rule);
    touched.set(policy, match);
  }
  for (const { project, active } of touched.values()) {
    if (tags.has(active.repo)) mergeRanges(project, active, tags.get(active.repo));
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
