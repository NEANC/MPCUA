import { parsePi, revise, versionKey } from './sync-compat.mjs';

export const clients = ['MFAA', 'MXU', 'PiCLI', 'MWU', 'MFW-CFA'];
const aliases = {
  MFAA: ['mfa', 'mfaa', 'mfaavalonia'],
  MXU: ['mxu'],
  PiCLI: ['picli', 'maapicli'],
  MWU: ['mwu'],
  'MFW-CFA': ['mfw', 'mfwcfa'],
};
export const requiredFiles = ['.github/workflows/install.yml', '.github/workflows/mirrorchyan_release.yml', 'tools/install.py'];
const oidPattern = /^[0-9a-f]{40}$/;

/** 对齐 Rust 的 ASCII 大小写比较，保留非 ASCII 字母的原始形式。 */
export function asciiLower(value) {
  return value.replace(/[A-Z]/g, letter => letter.toLowerCase());
}

/** 按仓库和项目名定位现有规则。 */
export function findProject(snapshot, repo, project) {
  return snapshot.projects.find(p => asciiLower(p.repo) === asciiLower(repo)
    && asciiLower(p.project) === asciiLower(project));
}

/** 拒绝已覆盖版本和不能安全比较的范围。 */
function available(snapshot, repo, project, tag) {
  const key = versionKey(tag);
  if (!key || /^maa1999\/m9a(-cli)?$/i.test(repo)) return false;
  const existing = findProject(snapshot, repo, project);
  if (!existing) return true;
  // 缺失镜像列表时 Rust 默认允许全部版本，单版审批无法限定此行为。
  if (existing.mirror == null) return false;
  return [...(existing.assets ?? []), ...existing.mirror, ...(existing.deny ?? [])].every(rule => {
    const from = versionKey(rule.from);
    const to = versionKey(rule.to);
    return from && to && (key < from || key > to);
  });
}

/** 与 Rust provider 使用相同的词元和别名，排除补丁、源码与其他平台。 */
function packages({ nodes, totalCount }) {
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
    const otherArch = has(['x86', 'i386', 'i686', 'win32', 'arm64', 'aarch64']);
    if ((!windows && other) || (windows && !x64 && otherArch)) continue;
    const marked = clients.filter(client => has(aliases[client]));
    if (!windows || !x64 || other || otherArch || marked.length > 1 || !/\.zip$/i.test(name)
      || /[\/\\:{}\p{Cc}]/u.test(name) || name.trim() !== name || !/^sha256:[a-f0-9]{64}$/.test(digest)) return null;
    const client = marked[0] ?? null;
    if (assets.some(a => a.client === client)) return null;
    assets.push({ name, digest, client });
  }
  return assets;
}

/** 同一发行的明确包保留原客户端，未标记包只能占用一个空闲客户端。 */
function choices(assets) {
  const marked = assets.map(asset => asset.client);
  if (marked.length > 1 && !marked.includes(null)) return ['按文件名'];
  return marked.includes(null) ? clients.filter(client => !marked.includes(client)) : marked;
}

/** 核对固定提交的 PI 和完整附件列表，仅生成可由维护者确认的候选。 */
export function reviewCandidate(snapshot, repo, release, proof) {
  const oid = release?.tagCommit?.oid;
  if (!repo?.id || repo.isArchived || repo.isPrivate || release?.isDraft || !oidPattern.test(oid)) return null;
  const pi = parsePi(proof?.text);
  const project = pi?.name;
  const rid = pi?.mirrorchyan_rid;
  const name = repo.nameWithOwner;
  const tag = release.tagName;
  if (pi?.interface_version !== 2 || (pi.version !== undefined && typeof pi.version !== 'string')
    || typeof project !== 'string' || !project || project.trim() !== project || /\p{Cc}/u.test(project)
    || typeof rid !== 'string' || !/^[\w.-]+$/.test(rid) || ['.', '..'].includes(rid)
    || typeof pi.github !== 'string' || !/^[\w.-]+\/[\w.-]+$/.test(name)
    || name.split('/').some(part => ['.', '..'].includes(part))
    || pi.github.trim().replace(/\/+$/, '').replace(/^https:\/\/github\.com\//, '').replace(/\.git$/, '').toLowerCase() !== name.toLowerCase()
    || (pi.mirrorchyan_multiplatform != null && typeof pi.mirrorchyan_multiplatform !== 'boolean')
    || !available(snapshot, name, project, tag)) return null;
  const assets = packages(release.releaseAssets);
  if (!assets?.length) return null;
  const allowed = choices(assets);
  if (!allowed.length) return null;
  return {
    repo: name, id: repo.id, tag, oid, project, rid, assets, clients: allowed,
    mirror: assets.length === 1 && pi.mirrorchyan_multiplatform === true,
    interface: proof.path, files: proof.files ?? {},
  };
}

/** 只替换一次完整标签，无法提取稳定模板时保留精确文件名。 */
function template(name, tag) {
  const parts = name.split(tag);
  if (parts.length !== 2 || /[a-z0-9]$/i.test(parts[0]) || /^[a-z0-9]/i.test(parts[1])) return name;
  return parts.join('{tag}');
}

/** 重新核对客户端和快照，原子追加本次发行的全部规则。 */
export function applyReview(snapshot, candidate, client, now = Date.now()) {
  const { repo, project, rid, tag, assets, mirror } = candidate;
  if (!candidate.clients.includes(client) || !choices(assets).includes(client)
    || !available(snapshot, repo, project, tag)) throw new Error('客户端或版本与现有规则冲突');
  const next = revise(snapshot, now, true);
  let entry = findProject(next, repo, project);
  if (!entry) {
    entry = { repo, project, assets: [], mirror: [], deny: [] };
    next.projects.push(entry);
  }
  entry.assets ??= [];
  for (const asset of assets) {
    entry.assets.push({ file: template(asset.name, tag), rid, client: asset.client ?? client, from: tag, to: tag });
  }
  if (mirror && assets.length === 1) entry.mirror.push({ rid, client, from: tag, to: tag });
  return next;
}

/** 仅为具有可核验构建证据的单包生成另行审核的自动跟踪基线。 */
export function trackingPolicy(candidate, client) {
  const { repo, id, project, rid, tag, assets, files, mirror } = candidate;
  if (!mirror || assets.length !== 1 || !candidate.clients.includes(client) || !choices(assets).includes(client)
    || !requiredFiles.every(path => oidPattern.test(files?.[path]))) return null;
  const file = template(assets[0].name, tag);
  if (file === assets[0].name) return null;
  return { repo, id, project, rid, client, file, baseline: tag, interface: candidate.interface, files };
}
