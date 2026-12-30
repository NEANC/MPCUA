import { spawnSync } from 'node:child_process';
import { appendFileSync, readFileSync, writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { inspectEnvelope, publicKeyFromRaw } from './publish-compat.mjs';
import { candidates, confirm, discover, eligible, update } from './sync-compat.mjs';

/** 只在读取遇到连接中断时补一次。写入可能已到达 GitHub，不做重试。 */
export function request(run, readOnly) {
  let result = run();
  if (readOnly && !result.error && !result.stdout && /EOF|connection reset by peer/i.test(result.stderr)) {
    result = run();
  }
  if (result.error || !result.stdout || (result.status && !readOnly)) throw new Error('GitHub 请求超时或不可用');
  return result.stdout;
}

/** 只使用预设 GitHub API，查询中的外部字段均按 JSON 字符串编码。 */
function graphql(query, variables = {}) {
  const body = request(() => spawnSync('gh', ['api', 'graphql', '--input', '-'], {
    input: JSON.stringify({ query, variables }), encoding: 'utf8', timeout: 25000, maxBuffer: 4 * 1024 * 1024,
  }), query.startsWith('query'));
  const { data, errors } = JSON.parse(body);
  // 单个社区仓库下架时保留其规则，其他 API 错误终止本轮。
  if (!data || errors?.some(e => e.type !== 'NOT_FOUND')) {
    throw new Error('GitHub 查询失败，检查令牌权限、限流或查询字段');
  }
  return data;
}

/** 每批查询多个仓库，避免为社区项目逐个启动任务。 */
function releases(names, policies) {
  const result = new Map();
  for (let start = 0; start < names.length; start += 50) {
    const batch = names.slice(start, start + 50);
    const fields = batch.map((repo, i) => {
      const [owner, name] = repo.split('/').map(s => JSON.stringify(s));
      const approved = policies.some(p => p.repo === repo);
      return 'r' + i + ':repository(owner:' + owner + ',name:' + name + '){id nameWithOwner isArchived isPrivate ' +
        'releases(first:' + (approved ? 12 : 1) + ',orderBy:{field:CREATED_AT,direction:DESC}){nodes{' +
        'tagName isDraft ' + (approved ? 'tagCommit{oid} ' : '') +
        'releaseAssets(first:40){totalCount nodes{name' + (approved ? ' digest' : '') + '}}}}}';
    });
    const data = graphql('query{' + fields.join(' ') + '}');
    batch.forEach((repo, i) => result.set(repo, data['r' + i]));
  }
  return result;
}

/** 从发行记录固定的提交读取 PI 和构建文件对象，禁止跟随默认分支。 */
function evidence(pending) {
  const fields = pending.map(({ policy, release }, i) => {
    const blob = (path, fields) => 'object(expression:' + JSON.stringify(release.tagCommit.oid + ':' + path) +
      '){...on Blob{' + fields + '}}';
    const files = Object.keys(policy.files).map((path, j) => 'f' + j + ':' + blob(path, 'oid'));
    return 'r' + i + ':node(id:' + JSON.stringify(policy.id) + '){...on Repository{pi:' +
      blob(policy.interface, 'text') + ' ' + files.join(' ') + '}}';
  });
  const data = graphql('query{' + fields.join(' ') + '}');
  return pending.map((_, i) => data['r' + i]);
}

/** 生成纯文本摘要，不将上游标签、文件名作为工作流指令或 Markdown 执行。 */
export function scan(snapshot, config, repos, readEvidence, now = Date.now()) {
  const pending = config.auto.flatMap((policy, index) =>
    candidates(snapshot, policy, repos.get(policy.repo)).map(release => ({ policy, index, release })));
  const proofs = pending.length ? readEvidence(pending) : [];
  const changes = [];
  const lines = [];
  pending.forEach(({ policy, index, release }, i) => {
    const ok = confirm(policy, proofs[i]);
    if (ok) changes.push([index, release.tagName]);
    lines.push([policy.repo, release.tagName, ok ? '已核实 ' + policy.client : '人工确认打包配置或 RID'].join(' '));
  });
  for (const [name, repo] of repos) {
    const latest = repo?.releases.nodes.find(r => !r.isDraft);
    const known = snapshot.projects.some(p => p.repo.toLowerCase() === name.toLowerCase());
    const policy = config.auto.find(p => p.repo === name);
    let state = known ? '仅观察' : '新项目，人工确认';
    if (!latest || repo.isArchived || repo.isPrivate) state = '无法核实，保留原规则';
    else if (repo.nameWithOwner.toLowerCase() !== name.toLowerCase() || (policy && repo.id !== policy.id)) {
      state = '人工确认仓库变更 ' + repo.nameWithOwner;
    } else if (policy) {
      state = '已跟踪';
      for (const release of repo.releases.nodes) {
        if (release.isDraft || pending.some(item => item.release === release)) continue;
        const covered = snapshot.projects.some(p => p.repo === name && p.assets?.some(a => a.to === release.tagName));
        if (eligible(snapshot, policy, release.tagName) || (release === latest && !covered)) {
          lines.push([name, release.tagName, '人工确认附件、标签或授权范围'].join(' '));
        }
      }
    }
    const names = latest?.releaseAssets.nodes.filter(a => /win.*\.zip$/i.test(a.name)).map(a => a.name) ?? [];
    lines.push([name, latest?.tagName, state, ...names].join(' '));
  }
  const next = update(snapshot, config.auto, changes, now);
  const title = '检查 ' + repos.size + ' 个仓库地址，核实 ' + changes.length + ' 个标签，' +
    (next ? '待发布 revision ' + next.revision : '无需签发');
  const summary = '## ' + title + '\n\n' + lines.map(s => '    ' + s.replace(/[^\w\u4e00-\u9fff .+，/-]/g, '_').slice(0, 400)).join('\n') + '\n';
  return { changes, changed: !!next, summary };
}

/** 手工修改必须经过人工发布，自动任务从上次签名过的原始字节开始。 */
function verifiedSource(source, envelope, key) {
  const { payload, snapshot } = inspectEnvelope(envelope, key);
  if (!payload.equals(source)) throw new Error('projects.json 有未签发的手工修改，请先核对并手动发布');
  return snapshot;
}

/** 签名前重新核对分支、签名、策略与标签，不接受扫描任务直接传入整份规则。 */
export function prepare(source, envelope, key, policies, head, plan, now = Date.now()) {
  if (head !== plan.head) throw new Error('规则分支已变化，请重新扫描');
  const next = update(verifiedSource(source, envelope, key), policies, plan.changes, now);
  if (!next) throw new Error('无可发布变更');
  return next;
}

/** 在同一次原子提交中发布规则和签名，分支推进后 GitHub 将拒绝写入。 */
export function publishInput(repo, head, source, signed) {
  return {
    branch: { repositoryNameWithOwner: repo, branchName: 'compat' },
    expectedHeadOid: head,
    message: { headline: 'chore(compat): 发布签名兼容规则' },
    fileChanges: { additions: [
      { path: 'projects.json', contents: source.toString('base64') },
      { path: 'v1/rules.json', contents: signed.toString('base64') },
    ] },
  };
}

/** 由工作流传入固定的规则分支提交，预览模式只写报告。 */
function main(mode) {
  const config = JSON.parse(readFileSync(new URL('../sources.json', import.meta.url)));
  const key = publicKeyFromRaw(readFileSync(new URL('../../crates/updater-core/src/compat/public-key.bin', import.meta.url)));
  const head = process.env.RULES_HEAD;
  if (!/^[0-9a-f]{40}$/.test(head)) throw new Error('缺少规则分支提交');
  const source = readFileSync('projects.json');
  if (mode === 'publish') {
    const signed = readFileSync('signed.json');
    verifiedSource(source, signed, key);
    const input = publishInput(process.env.GITHUB_REPOSITORY, head, source, signed);
    const data = graphql('mutation($input:CreateCommitOnBranchInput!){createCommitOnBranch(input:$input){commit{oid}}}', { input });
    console.log('规则发布提交 ' + data.createCommitOnBranch.commit.oid);
    return;
  }
  const previous = readFileSync('current.signed.json');
  if (mode === 'prepare') {
    const next = prepare(source, previous, key, config.auto, head, JSON.parse(process.env.PLAN));
    writeFileSync('projects.json', JSON.stringify(next, null, 2) + '\n');
    return;
  }
  if (mode !== 'scan') throw new Error('未知操作');
  const snapshot = verifiedSource(source, previous, key);
  const doc = request(() => spawnSync('gh', ['api', 'repos/MaaXYZ/MaaFramework/readme', '-H', 'Accept: application/vnd.github.raw+json'],
    { encoding: 'utf8', timeout: 15000 }), true);
  const names = discover(doc, [...snapshot.projects.map(p => p.repo), ...config.watch]);
  if (names.length > 150) throw new Error('应用清单异常增长，等待人工核实');
  const { summary, changed, changes } = scan(snapshot, config, releases(names, config.auto), evidence);
  console.log(summary);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
  if (process.env.GITHUB_OUTPUT && changed) {
    appendFileSync(process.env.GITHUB_OUTPUT, 'plan=' + JSON.stringify({ head, changes }) + '\n');
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main(process.argv[2]);
