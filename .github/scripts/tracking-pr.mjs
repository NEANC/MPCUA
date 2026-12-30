import { asciiLower } from './review-candidate.mjs';
import { changePoints, versionKey } from './sync-compat.mjs';

const repo = 'NEANC/MPCUA';
const path = '.github/sources.json';

/** 新的跟踪审批只能向前推进。打包证据变化时保留起点和旧 RID 的归属。 */
function extendPolicy(previous, policy) {
  const { baseline, client, ...source } = policy;
  const points = previous ? changePoints(previous) : [];
  const last = points.at(-1);
  if (last && versionKey(baseline) <= versionKey(previous.baseline ?? last.from)) {
    throw new Error('跟踪基线必须比已核实的起点更新');
  }
  if (last && last.client === client && last.rid === policy.rid && last.file === policy.file) {
    source.baseline = baseline;
  } else {
    points.push({ from: baseline, client, rid: policy.rid, file: policy.file });
  }
  source.changes = points.map(({ from, client, rid, file }) => ({
    from, client, ...(rid !== source.rid && { rid }), ...(file !== source.file && { file }),
  }));
  changePoints(source);
  return source;
}

/** 同名项目、仓库地址和稳定 ID 必须指向唯一的原策略。 */
function updateSources(source, policy) {
  const config = JSON.parse(source);
  const matches = config.auto.filter(p => p.repo.toLowerCase() === policy.repo.toLowerCase()
    || asciiLower(p.project) === asciiLower(policy.project) || p.id === policy.id);
  const [previous] = matches;
  if (matches.length > 1 || (previous && (previous.repo !== policy.repo || previous.id !== policy.id
    || previous.project !== policy.project))) throw new Error('跟踪策略身份冲突');
  const next = extendPolicy(previous, policy);
  if (previous) config.auto[config.auto.indexOf(previous)] = next;
  else config.auto.push(next);
  return JSON.stringify(config, null, 2) + '\n';
}

/** 以审批提交为唯一父节点，原子创建分支或核实已有分支的完整文件树。 */
function trackingHead(api, branch, masterSha, tree, message) {
  let ref;
  try {
    ref = api('GET', 'git/ref/heads/' + branch);
  } catch (error) {
    if (error.status !== 404) throw error;
    const { sha } = api('POST', 'git/commits', { message, tree, parents: [masterSha] });
    api('POST', 'git/refs', { ref: 'refs/heads/' + branch, sha });
    return sha;
  }
  const { sha } = ref.object;
  const commit = api('GET', 'git/commits/' + sha);
  if (commit.parents.length !== 1 || commit.parents[0].sha !== masterSha
    || commit.tree.sha !== tree || commit.message !== message) throw new Error('跟踪分支与审批内容不符');
  return sha;
}

/** 核实新建或已存在的 PR 指向审批分支及提交，避免同名 fork。 */
function checkedPull(pr, branch, sha, created) {
  if (pr.head.sha !== sha || pr.head.ref !== branch || pr.head.repo?.full_name !== repo
    || pr.base.ref !== 'master' || pr.base.repo?.full_name !== repo) throw new Error('跟踪 PR 与审批分支不符');
  return { url: pr.html_url, created };
}

/** 仅复用本仓的同一条开放 PR。 */
function existingPull(api, branch, sha) {
  const pulls = api('GET', 'pulls?state=open&base=master&head=NEANC:' + branch);
  if (pulls.length > 1) throw new Error('跟踪 PR 重复');
  if (pulls.length) return checkedPull(pulls[0], branch, sha, false);
}

/** 为已确认的单版基线创建独立提议，交由维护者合并。 */
export function proposeTracking(api, policy, issue, masterSha) {
  if (!Number.isSafeInteger(issue) || issue <= 0 || typeof masterSha !== 'string' || !/^[a-f0-9]{40}$/.test(masterSha)) {
    throw new Error('无效的审批记录');
  }
  const file = api('GET', 'contents/' + path + '?ref=' + masterSha);
  if (file.encoding !== 'base64') throw new Error('无法读取跟踪配置');
  const content = updateSources(Buffer.from(file.content, 'base64').toString('utf8'), policy);
  const base = api('GET', 'git/commits/' + masterSha);
  const tree = api('POST', 'git/trees', {
    base_tree: base.tree.sha,
    tree: [{ path, mode: '100644', type: 'blob', content }],
  });
  const branch = 'compat-track-' + issue;
  const title = 'chore(compat): 跟踪 ' + policy.repo;
  const body = '关联 #' + issue + '，基线为 `' + policy.baseline + '`，客户端为 `' + policy.client + '`。合并后启用长期跟踪。';
  const sha = trackingHead(api, branch, masterSha, tree.sha, title + '\n\n' + body);
  const existing = existingPull(api, branch, sha);
  if (existing) return existing;

  try {
    const pr = api('POST', 'pulls', { title, body, head: branch, base: 'master' });
    return checkedPull(pr, branch, sha, true);
  } catch (error) {
    if (error.status === 422) {
      const duplicate = existingPull(api, branch, sha);
      if (duplicate) return duplicate;
    }
    if (error.status !== 403) throw error;
    if (api('GET', 'git/ref/heads/' + branch).object.sha !== sha) throw new Error('跟踪分支已变化');
    const query = new URLSearchParams({ expand: '1', title, body });
    return { url: 'https://github.com/' + repo + '/compare/master...' + branch + '?' + query, created: false };
  }
}
