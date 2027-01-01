import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { appendFileSync, existsSync, readFileSync, writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { baseline, inspectEnvelope, publicKeyFromRaw } from './publish-compat.mjs';
import { candidates, confirm, covers, discover, eligible, packages, policyAt, revise, update, versionKey } from './sync-compat.mjs';
import { applyReview, findProject, needsReview, requiredFiles, reviewCandidate, trackingPolicy } from './review-candidate.mjs';
import { authorize, checkTicket, closeTicket, loadTickets, requireOwner, syncTickets } from './review-issues.mjs';
import { proposeTracking } from './tracking-pr.mjs';

const releaseFields = 'tagName isDraft tagCommit{oid} releaseAssets(first:40){totalCount nodes{name digest}}';

/** 只在读取遇到连接中断时补一次。写入可能已到达 GitHub，不做重试。 */
export function request(run, readOnly) {
  let result = run();
  if (readOnly && !result.error && !result.stdout && /EOF|connection reset by peer/i.test(result.stderr)) {
    result = run();
  }
  if (result.error || !result.stdout || (result.status && !readOnly)) {
    const status = Number(/HTTP (\d{3})/.exec(result.stderr)?.[1]);
    throw Object.assign(new Error('GitHub 请求超时或不可用' + (status ? ' HTTP ' + status : '')), { status });
  }
  return result.stdout;
}

/** 限制写操作在本仓库，保留 REST 状态码供分支创建和 PR 降级判断使用。 */
function api(method, path, body) {
  const args = ['api', '--method', method, 'repos/NEANC/MPCUA/' + path];
  if (body) args.push('--input', '-');
  const result = request(() => {
    const res = spawnSync('gh', args, { input: JSON.stringify(body), encoding: 'utf8', timeout: 15000, maxBuffer: 8 * 1024 * 1024 });
    if (res.status) res.stdout = '';
    return res;
  }, method === 'GET');
  return JSON.parse(result);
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
        releaseFields + '}}}';
    });
    const data = graphql('query{' + fields.join(' ') + '}');
    batch.forEach((repo, i) => result.set(repo, data['r' + i]));
  }
  return result;
}

/** 只能从固定候选路径读 PI 和打包文件，不把上游文本当成脚本或 GraphQL 片段。 */
function readProofs(pending) {
  const paths = ['assets/interface.json', 'interface.json', ...requiredFiles];
  const proofs = [];
  for (let start = 0; start < pending.length; start += 15) {
    const batch = pending.slice(start, start + 15);
    const fields = batch.map(({ repo, release }, i) => {
      const blobs = paths.map((path, j) => 'f' + j + ':object(expression:' +
        JSON.stringify(release.tagCommit.oid + ':' + path) + '){...on Blob{' + (j < 2 ? 'text isTruncated' : 'oid') + '}}');
      return 'r' + i + ':node(id:' + JSON.stringify(repo.id) + '){...on Repository{' + blobs.join(' ') + '}}';
    });
    const data = graphql('query{' + fields.join(' ') + '}');
    batch.forEach((_, i) => {
      const p = data['r' + i];
      const ix = p?.f0 ? 0 : 1;
      const pi = p?.['f' + ix];
      const files = {};
      requiredFiles.forEach((path, j) => {
        const oid = p?.['f' + (j + 2)]?.oid;
        if (oid) files[path] = oid;
      });
      proofs.push({ path: paths[ix], text: pi?.isTruncated ? null : pi?.text, files });
    });
  }
  return proofs;
}

/** 精确重取所点版本，即使上游已经发布了下一个版本也不改变审批对象。 */
export function readCandidate(snapshot, name, tag) {
  const [owner, repo] = name.split('/');
  const data = graphql('query($owner:String!,$repo:String!,$tag:String!){repository(owner:$owner,name:$repo){' +
    'id nameWithOwner isArchived isPrivate release(tagName:$tag){' + releaseFields + '}}}', { owner, repo, tag });
  const current = data.repository;
  const release = current?.release;
  if (!release?.tagCommit || current.nameWithOwner !== name || release.tagName !== tag) return null;
  const [proof] = readProofs([{ repo: current, release }]);
  return proposal(snapshot, current, release, proof);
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
export function scan(snapshot, config, repos, readEvidence, now = Date.now(), tickets = new Map()) {
  const pending = config.auto.flatMap((policy, index) =>
    candidates(snapshot, policy, repos.get(policy.repo))
      .filter(r => !tickets.has(policy.repo + '@' + r.tagName)).map(release => ({ policy, index, release })));
  const proofs = pending.length ? readEvidence(pending) : [];
  const changes = [];
  const lines = [];
  pending.forEach(({ policy, index, release }, i) => {
    const ok = confirm(policy, proofs[i]);
    if (ok) changes.push([index, release.tagName]);
    lines.push([policy.repo, release.tagName, ok ? '已核实 ' + policyAt(policy, release.tagName).client : '人工确认打包配置或 RID'].join(' '));
  });
  for (const [name, repo] of repos) {
    const latest = repo?.releases.nodes.find(r => !r.isDraft);
    const known = snapshot.projects.some(p => p.repo.toLowerCase() === name.toLowerCase());
    const policy = config.auto.find(p => p.repo === name);
    let state = '仅观察';
    if (!latest || repo.isArchived || repo.isPrivate) state = '无法核实，保留原规则';
    else if (repo.nameWithOwner.toLowerCase() !== name.toLowerCase() || (policy && repo.id !== policy.id)) {
      state = '人工确认仓库变更 ' + repo.nameWithOwner;
    } else if (!known) {
      const assets = packages(latest.releaseAssets);
      if (assets?.length) state = needsReview(false, assets) ? '新项目，人工确认' : '通用规则，跳过';
    } else if (policy) {
      state = '已跟踪';
      for (const release of repo.releases.nodes) {
        if (release.isDraft || pending.some(item => item.release === release)) continue;
        const covered = snapshot.projects.some(p => p.repo === name && p.assets?.some(a => covers(a, release.tagName)));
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

/** 只绑定已批准的精确标签及打包输入，后续发布的其他版本不影响本轮。 */
export function autoDigest(snapshot, policies, changes, repos) {
  const entries = changes.map(([i, tag]) => {
    const policy = policies[i];
    const release = candidates(snapshot, policy, repos.get(policy.repo)).find(r => r.tagName === tag);
    if (!release) throw new Error('上游发行版不再符合自动规则');
    return [policy.id, tag, release.tagCommit.oid, release.releaseAssets.nodes];
  });
  return createHash('sha256').update(JSON.stringify(entries)).digest('hex');
}

/** 发行列表只含最近几版。合并前读取涉及仓库的完整标签名，包括未发布的标签。 */
function readTags(name) {
  const body = request(() => {
    const result = spawnSync('gh', ['api', '--paginate', '--slurp', 'repos/' + name + '/git/matching-refs/tags/'],
      { encoding: 'utf8', timeout: 15000, maxBuffer: 8 * 1024 * 1024 });
    if (result.status) result.stdout = '';
    return result;
  }, true);
  return JSON.parse(body).flat().map(item => item.ref.slice('refs/tags/'.length));
}

/** 自动续签不访问上游。存在新增标签时只复查涉及的仓库。 */
function checkAuto(snapshot, policies, plan) {
  if (!plan.changes.length) return;
  const names = [...new Set(plan.changes.map(([i]) => policies[i].repo))];
  if (autoDigest(snapshot, policies, plan.changes, releases(names, policies)) !== plan.digest) {
    throw new Error('上游提交或发行附件已变化，请重新扫描');
  }
  return new Map(names.map(name => [name, readTags(name)]));
}

/** 上一次明确的客户端仅用作对照，不从旧规则推断新版本的归属。 */
function proposal(snapshot, repo, release, proof) {
  const c = reviewCandidate(snapshot, repo, release, proof);
  if (!c) return null;
  const earlier = findProject(snapshot, c.repo, c.project)?.assets?.filter(a => versionKey(a.to) < versionKey(c.tag)) ?? [];
  const last = earlier.map(a => versionKey(a.to)).sort().at(-1);
  const previous = [...new Set(earlier.filter(a => versionKey(a.to) === last).map(a => a.client))];
  c.previous = previous.join(' / ') || null;
  c.trackable = !!trackingPolicy(c, c.clients[0]);
  return c;
}

/** 仅补查未自动发布的 Windows 候选，已签发的分仓规则和更名仓库不跟随。 */
export function collectReviews(snapshot, config, repos, changes, readProofs) {
  const pending = [];
  for (const [name, repo] of repos) {
    if (!repo || repo.isArchived || repo.isPrivate || repo.nameWithOwner !== name || /^maa1999\/m9a(-cli)?$/i.test(name)) continue;
    const policy = config.auto.find(p => p.repo === name);
    if (policy && policy.id !== repo.id) continue;
    const known = snapshot.projects.some(p => p.repo.toLowerCase() === name.toLowerCase());
    for (const release of repo.releases.nodes) {
      const tag = release.tagName;
      if (release.isDraft || !release.tagCommit || !versionKey(tag)
        || (policy && versionKey(tag) <= versionKey(policy.baseline ?? policy.changes.at(-1).from))
        || changes.some(([i, t]) => config.auto[i].repo === name && t === tag)
        || !needsReview(known, packages(release.releaseAssets))) continue;
      pending.push({ repo, release });
    }
  }
  if (!pending.length) return [];
  const proofs = readProofs(pending);
  return pending.map(({ repo, release }, i) => proposal(snapshot, repo, release, proofs[i])).filter(Boolean);
}

/** 点击和签名分别运行同一核验逻辑，不接受由外部请求指定的 JSON。 */
export function decide(snapshot, api, event, attempt, readCandidate) {
  const { repo, tag, client, track, labelEvent } = authorize(api, event, attempt);
  const candidate = readCandidate(repo, tag);
  checkTicket(event.issue, candidate, client);
  const policy = track ? trackingPolicy(candidate, client) : null;
  if (track && !policy) throw new Error('缺少长期跟踪所需的构建证据');
  const next = client ? applyReview(snapshot, candidate, client) : null;
  return { next, review: { number: event.issue.number, labelEvent, client, policy } };
}

/** 拒绝过期选择后仅清理仍属于本次点击的标签，权限或事件失效时禁止写入。 */
export function handleClick(snapshot, api, event, attempt, readCandidate) {
  try {
    return decide(snapshot, api, event, attempt, readCandidate);
  } catch (error) {
    authorize(api, event, attempt);
    const path = 'issues/' + event.issue.number;
    api('DELETE', path + '/labels/' + encodeURIComponent(event.label.name));
    api('POST', path + '/comments', {
      body: '本次选择未发布。请核对候选客户端和打包证据。若上游已变更，请等下次扫描刷新待办后重新选择。',
    });
    throw error;
  }
}

/** 在受保护的任务重取批准对象，旧审批和预览都不能交给签名步骤。 */
export function prepareReview(snapshot, head, plan, api, event, attempt, readCandidate) {
  if (head !== plan.head) throw new Error('规则分支已变化，请重新确认');
  const { next, review } = decide(snapshot, api, event, attempt, readCandidate);
  if (!next || JSON.stringify(review) !== JSON.stringify(plan.review)) throw new Error('审批决定不匹配');
  return next;
}

/** 手工修改必须经过人工发布，自动任务从上次签名过的原始字节开始。 */
function verifiedSource(source, envelope, key) {
  const { payload, snapshot } = inspectEnvelope(envelope, key);
  if (!payload.equals(source)) throw new Error('projects.json 有未签发的手工修改，请先核对并手动发布');
  return snapshot;
}

/** 签名前重新核对分支、签名、策略与标签，不接受扫描任务直接传入整份规则。 */
export function prepare(source, envelope, key, policies, head, plan, now = Date.now(), recheck = checkAuto) {
  if (head !== plan.head) throw new Error('规则分支已变化，请重新扫描');
  const snapshot = verifiedSource(source, envelope, key);
  const tags = recheck(snapshot, policies, plan);
  const next = update(snapshot, policies, plan.changes, now, tags);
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

/** 只有发布成功才可提议长期跟踪。创建策略失败时保留单版成功的真实结果。 */
export function finish(api, review, sha) {
  let body = '本版 ' + review.client + ' 规则已发布，签名和 GitHub Raw 文件已验证。';
  let failure;
  if (review.policy) {
    try {
      const pr = proposeTracking(api, review.policy, review.number, sha);
      body += '\n\n[核对长期跟踪策略并提交或合并 PR](' + pr.url + ')。合并前不会启用新策略。';
    } catch (error) {
      failure = error;
      body += '\n\n长期跟踪提议创建失败，请查看 Actions 记录。本次单版规则不受影响。';
    }
  }
  closeTicket(api, review.number, body, false);
  if (failure) throw failure;
}

/** 已撤销的策略不得通过重跑或排队中的旧版工作流继续生效。 */
export function checkRun(api, attempt, sha) {
  if (attempt !== '1' || !sha || api('GET', 'git/ref/heads/master').object.sha !== sha) {
    throw new Error('请基于当前 master 重新发起操作，旧任务不可重跑');
  }
}

/** 仅为所有者直接选择的同修订正文分配新修订，不能把旧分支的低修订重新发布。 */
export function forceRevision(source, previous, key, now = Date.now()) {
  const current = previous ? inspectEnvelope(previous, key).snapshot.revision : 0;
  const minimum = Math.max(baseline, current);
  const snapshot = JSON.parse(source);
  if (!Number.isSafeInteger(snapshot.revision) || snapshot.revision < minimum) {
    throw new Error('强制签发也需要有效且不低于当前版本的修订号');
  }
  if (snapshot.revision > minimum) return source;
  return Buffer.from(JSON.stringify(revise(snapshot, now, true), null, 2) + '\n');
}

/** 由工作流传入固定的规则分支提交，预览模式只写报告。 */
function main(mode) {
  const { GITHUB_EVENT_NAME: trigger, GITHUB_RUN_ATTEMPT: attempt, GITHUB_OUTPUT: output } = process.env;
  const event = process.env.GITHUB_EVENT_PATH && JSON.parse(readFileSync(process.env.GITHUB_EVENT_PATH));
  const plan = process.env.PLAN && JSON.parse(process.env.PLAN);
  if (['schedule', 'issues', 'workflow_dispatch'].includes(trigger) && mode !== 'finish') {
    checkRun(api, attempt, process.env.GITHUB_SHA);
  }
  if (mode === 'finish') {
    if (trigger !== 'issues' || plan.review.number !== event.issue.number) throw new Error('缺少审批记录');
    requireOwner(api, event, attempt);
    finish(api, plan.review, process.env.GITHUB_SHA);
    return;
  }
  if (trigger === 'workflow_dispatch' && mode === 'prepare') requireOwner(api, event, attempt);
  const config = JSON.parse(readFileSync(new URL('../sources.json', import.meta.url)));
  const key = publicKeyFromRaw(readFileSync(new URL('../../crates/updater-core/src/compat/public-key.bin', import.meta.url)));
  const head = process.env.RULES_HEAD;
  if (!/^[0-9a-f]{40}$/.test(head)) throw new Error('缺少规则分支提交');
  const source = readFileSync('projects.json');
  if (mode === 'publish') {
    const signed = readFileSync('signed.json');
    const published = verifiedSource(source, signed, key);
    if (plan) {
      const previous = readFileSync('current.signed.json');
      const { snapshot, payload } = inspectEnvelope(previous, key);
      if (trigger === 'issues') {
        prepareReview(snapshot, head, plan, api, event, attempt, (name, tag) => readCandidate(snapshot, name, tag));
      } else {
        const fresh = prepare(payload, previous, key, config.auto, head, plan);
        if (JSON.stringify(fresh.projects) !== JSON.stringify(published.projects)) {
          throw new Error('签名后上游标签范围已变化，请重新扫描');
        }
      }
    }
    const input = publishInput(process.env.GITHUB_REPOSITORY, head, source, signed);
    const data = graphql('mutation($input:CreateCommitOnBranchInput!){createCommitOnBranch(input:$input){commit{oid}}}', { input });
    const commit = data.createCommitOnBranch.commit.oid;
    if (!/^[0-9a-f]{40}$/.test(commit)) throw new Error('未取得规则发布提交');
    if (output) appendFileSync(output, 'commit=' + commit + '\n');
    console.log('规则发布提交 ' + commit);
    return;
  }
  if (mode === 'prepare') {
    if (!plan && trigger === 'workflow_dispatch') {
      if (process.env.FORCE_PUBLISH === 'true') {
        const previous = existsSync('current.signed.json') ? readFileSync('current.signed.json') : null;
        const next = forceRevision(source, previous, key);
        writeFileSync('projects.json', next);
        console.log('手动强制签发 revision ' + JSON.parse(next).revision);
      }
      return;
    }
    const previous = readFileSync('current.signed.json');
    let next;
    if (trigger === 'issues') {
      const snapshot = verifiedSource(source, previous, key);
      next = prepareReview(snapshot, head, plan, api, event, attempt, (name, tag) => readCandidate(snapshot, name, tag));
    } else {
      next = prepare(source, previous, key, config.auto, head, plan);
    }
    writeFileSync('projects.json', JSON.stringify(next, null, 2) + '\n');
    return;
  }
  if (mode !== 'scan') throw new Error('未知操作');
  const snapshot = verifiedSource(source, readFileSync('current.signed.json'), key);
  if (trigger === 'issues') {
    const { next, review } = handleClick(snapshot, api, event, attempt, (name, tag) => readCandidate(snapshot, name, tag));
    if (next) appendFileSync(output, 'plan=' + JSON.stringify({ head, review }) + '\n');
    else closeTicket(api, review.number, '已忽略这个版本，保留原规则。后续版本仍会扫描。', true);
    return;
  }
  const doc = request(() => spawnSync('gh', ['api', 'repos/MaaXYZ/MaaFramework/readme', '-H', 'Accept: application/vnd.github.raw+json'],
    { encoding: 'utf8', timeout: 15000 }), true);
  const names = discover(doc, [...snapshot.projects.map(p => p.repo), ...config.watch]);
  if (names.length > 150) throw new Error('应用清单异常增长，等待人工核实');
  const repos = releases(names, config.auto);
  const tickets = loadTickets(api);
  const { summary: report, changed, changes } = scan(snapshot, config, repos, evidence, Date.now(), tickets);
  const reviews = collectReviews(snapshot, config, repos, changes, readProofs);
  const summary = report + '\n可由 Issue 确认的版本共 ' + reviews.length + ' 个。\n' +
    reviews.map(c => '    ' + c.repo + ' ' + c.tag + (c.trackable ? ' 可提议长期跟踪' : ' 仅本版')).join('\n') + '\n';
  console.log(summary);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
  if (trigger === 'schedule' || (trigger === 'workflow_dispatch' && process.env.PUBLISH === 'true')) {
    if (trigger === 'workflow_dispatch') requireOwner(api, event, attempt);
    syncTickets(api, tickets, reviews);
  }
  if (output && changed) {
    const digest = autoDigest(snapshot, config.auto, changes, repos);
    appendFileSync(output, 'plan=' + JSON.stringify({ head, changes, digest }) + '\n');
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main(process.argv[2]);
