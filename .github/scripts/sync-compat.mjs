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

/** 只扩展已经签发的同一项目和同一客户端，旧范围、禁用条目和未知格式不动。 */
export function eligible(snapshot, policy, tag) {
  const key = versionKey(tag);
  const baseline = versionKey(policy.baseline);
  if (!key || !baseline || key <= baseline) return;
  const p = snapshot.projects.find(item => item.repo === policy.repo && item.project === policy.project);
  if (!p?.assets || !p.mirror || p.deny?.length) return;
  const same = r => r.client === policy.client && r.rid === policy.rid && covers(r, policy.baseline);
  if (!p.assets.some(r => same(r) && r.file === policy.file) || !p.mirror.some(same)) return;
  for (const r of [...p.assets, ...p.mirror]) {
    const from = versionKey(r.from);
    const to = versionKey(r.to);
    if (!from || !to || (from <= key && key <= to)) return;
    if (to > baseline && (r.rid !== policy.rid || r.client !== policy.client || (r.file && r.file !== policy.file))) return;
  }
  return p;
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
    if (r.isDraft || !r.tagCommit || !eligible(snapshot, policy, r.tagName)) return false;
    const assets = packages(r.releaseAssets);
    return assets?.length === 1 && assets[0].name === policy.file.replace('{tag}', r.tagName)
      && (assets[0].client === null || assets[0].client === policy.client);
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
    const p = policy && eligible(next, policy, tag);
    if (!p) throw new Error('提议超出已签发的规则范围或与现有规则冲突');
    const rule = { rid: policy.rid, client: policy.client, from: tag, to: tag };
    p.assets.push({ file: policy.file, ...rule });
    p.mirror.push(rule);
    touched.set(policy, p);
  }
  for (const [policy, project] of touched) {
    if (tags.has(policy.repo)) mergeRanges(project, policy, tags.get(policy.repo));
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
