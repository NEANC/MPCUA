import test from 'node:test';
import assert from 'node:assert/strict';
import * as ci from './compat-ci.mjs';
import { ticket } from './review-issues.mjs';

const head = 'b'.repeat(40);
const tag = 'v1.2.3';
const repoName = 'org/demo';
const base = { revision: 2, schema: 1, expires: '2030-01-01T00:00:00Z', projects: [] };
const release = {
  tagName: tag, tagCommit: { oid: 'a'.repeat(40) }, isDraft: false,
  releaseAssets: { nodes: [{ name: 'demo-win-x64-v1.2.3.zip', digest: 'sha256:' + 'c'.repeat(64) }], totalCount: 1 },
};
const repo = { id: 'R_demo', nameWithOwner: repoName, isArchived: false, isPrivate: false, releases: { nodes: [release] } };
const proof = {
  path: 'assets/interface.json', text: JSON.stringify({ name: 'demo', github: 'https://github.com/org/demo',
    interface_version: 2, version: tag, mirrorchyan_rid: 'Demo', mirrorchyan_multiplatform: true }),
  files: { '.github/workflows/install.yml': head, '.github/workflows/mirrorchyan_release.yml': head, 'tools/install.py': head },
};
const projects = new Map([[repoName, repo]]);

/** 使用扫描结果构造一次真实结构的标签事件。 */
function click(candidate, name) {
  const sender = { login: 'NEANC', id: 30574631, type: 'User' };
  const label = { id: 8, name };
  const issue = { ...ticket(candidate), id: 120, number: 7, state: 'open', user: { id: 41898282 }, labels: [label] };
  const event = { action: 'labeled', issue, sender, label, repository: { id: 1512075552, full_name: 'NEANC/MPCUA', owner: sender } };
  const history = [{ id: 440, event: 'labeled', actor: sender, label }];
  const api = (method, path) => {
    assert.equal(method, 'GET');
    if (path === 'issues/7') return issue;
    if (path === 'issues/7/events?per_page=100&page=1') return history;
    assert.equal(path, 'collaborators/NEANC/permission');
    return { user: sender, permission: 'admin' };
  };
  return { api, event, history };
}

test('新项目只生成待办，普通确认只签本版，跟踪必须另经策略 PR', () => {
  const [c] = ci.collectReviews(base, { auto: [] }, projects, [], () => [proof]);
  assert.equal(c.trackable, true);
  assert.equal(c.assets[0].client, null);
  for (const name of ['本版 · MXU', '跟踪 · MXU', '忽略本版']) {
    const { api, event } = click(c, name);
    const { next, review } = ci.decide(base, api, event, '1', () => c);
    if (name === '忽略本版') {
      assert.equal(next, null);
      assert.equal(review.policy, null);
      continue;
    }
    assert.equal(next.revision, 3);
    assert.equal(next.projects[0].mirror[0].client, 'MXU');
    assert.equal(review.policy?.baseline ?? null, name === '跟踪 · MXU' ? tag : null);
    assert.throws(() => ci.decide(base, api, event, '1', () => ({ ...c, oid: head })));
    assert.throws(() => ci.decide(base, api, event, '2', () => c));
    assert.equal(ci.collectReviews(next, { auto: [] }, projects, [], () => [proof]).length, 0);
  }
});

test('打包证据不足不能转长期跟踪，不能由标签指定任意客户端', () => {
  const [c] = ci.collectReviews(base, { auto: [] }, projects, [], () => [{ ...proof, files: {} }]);
  assert.equal(c.trackable, false);
  for (const name of ['跟踪 · MFAA', '本版 · 未知']) {
    const { api, event } = click(c, name);
    assert.throws(() => ci.decide(base, api, event, '1', () => c));
  }
});

test('忽略或待确认的版本不会由定时路径自动签发，其他已核实标签不再开待办', () => {
  const [c] = ci.collectReviews(base, { auto: [] }, projects, [], () => [proof]);
  const { api, event } = click(c, '跟踪 · MXU');
  const { next, review } = ci.decide(base, api, event, '1', () => c);
  const cfg = { auto: [review.policy] };
  const later = structuredClone(repo);
  const r = later.releases.nodes[0];
  r.tagName = 'v1.2.4';
  r.releaseAssets.nodes[0].name = 'demo-win-x64-v1.2.4.zip';
  const repos = new Map([[repoName, later]]);
  const proofs = () => [{ pi: { text: proof.text }, f0: { oid: head }, f1: { oid: head }, f2: { oid: head } }];
  const normal = ci.scan(next, cfg, repos, proofs);
  assert.deepEqual(normal.changes, [[0, 'v1.2.4']]);
  assert.deepEqual(ci.collectReviews(next, cfg, repos, normal.changes, () => assert.fail('无需重复核验')), []);
  const held = new Map([['org/demo@v1.2.4', {}]]);
  assert.deepEqual(ci.scan(next, cfg, repos, proofs, Date.now(), held).changes, []);
  assert.equal(ci.collectReviews(next, cfg, repos, [], () => [proof])[0].previous, 'MXU');
});

test('已跟踪项目换客户端、RID 或打包文件时，版本进入人工待办且不会自动写入', () => {
  const [candidate] = ci.collectReviews(base, { auto: [] }, projects, [], () => [proof]);
  const { api, event } = click(candidate, '跟踪 · MXU');
  const { next, review } = ci.decide(base, api, event, '1', () => candidate);
  const config = { auto: [review.policy] };
  const changed = { ...proof, files: { ...proof.files, 'tools/install.py': 'f'.repeat(40) } };
  for (const [suffix, data] of [
    ['-MFAA', proof],
    ['', { ...proof, text: proof.text.replace('"Demo"', '"NewRid"') }],
    ['', changed],
  ]) {
    const upstream = structuredClone(repo);
    const item = upstream.releases.nodes[0];
    item.tagName = 'v1.2.4';
    item.releaseAssets.nodes[0].name = 'demo-win-x64-v1.2.4' + suffix + '.zip';
    const repos = new Map([[repoName, upstream]]);
    const evidence = { pi: { text: data.text }, f0: { oid: head }, f1: { oid: head }, f2: { oid: data.files['tools/install.py'] } };
    const result = ci.scan(next, config, repos, () => [evidence]);
    assert.deepEqual(result.changes, []);
    const pending = ci.collectReviews(next, config, repos, result.changes, () => [data]);
    assert.deepEqual(pending.map(c => [c.tag, c.previous]), [['v1.2.4', 'MXU']]);
    if (suffix) assert.deepEqual(pending[0].clients, ['MFAA']);
  }
});

test('签名前重核批准事件、规则分支和长期策略，不能将忽略决定或伪造策略作为发布计划', () => {
  const [c] = ci.collectReviews(base, { auto: [] }, projects, [], () => [proof]);
  const { api, event } = click(c, '跟踪 · MXU');
  const { review } = ci.decide(base, api, event, '1', () => c);
  const verify = (plan, fresh, action = event) => ci.prepareReview(base, head, plan, api, action, '1', () => fresh);
  assert.equal(verify({ head, review }, c).projects[0].assets[0].client, 'MXU');
  assert.throws(() => verify({ head: 'other', review }, c));
  assert.throws(() => verify({ head, review }, { ...c, assets: [] }));
  assert.throws(() => verify({ head, review: { ...review, policy: null } }, c));
  const skip = click(c, '忽略本版');
  assert.throws(() => ci.prepareReview(base, head, { head, review }, skip.api, skip.event, '1', () => c));
  const replaced = click(c, '跟踪 · MXU');
  replaced.history[0].id++;
  assert.throws(() => ci.prepareReview(base, head, { head, review }, replaced.api, replaced.event, '1', () => c));
});

test('拒绝旧定时任务和排队期间已撤回的主线策略', () => {
  const latest = (method, path) => {
    assert.equal(method, 'GET');
    assert.equal(path, 'git/ref/heads/master');
    return { object: { sha: head } };
  };
  assert.throws(() => ci.checkRun(latest, '2', head));
  assert.throws(() => ci.checkRun(latest, '1', 'a'.repeat(40)));
  assert.doesNotThrow(() => ci.checkRun(latest, '1', head));
});

test('REST 失败保留状态码以区分缺少分支和没有创建 PR 的权限，写入只执行一次', () => {
  const errors = [{ stdout: '', stderr: 'gh: Resource not accessible by integration (HTTP 403)', status: 1 }];
  assert.throws(() => ci.request(() => errors.shift(), false), { status: 403 });
  assert.equal(errors.length, 0);
});

test('同版独立的 Windows 32 位包不影响 x64 审批，混合标记的包仍然拒绝', () => {
  const upstream = structuredClone(repo);
  const assets = upstream.releases.nodes[0].releaseAssets;
  assets.totalCount = 2;
  const check = name => {
    assets.nodes[1] = { ...assets.nodes[0], name };
    return ci.collectReviews(base, { auto: [] }, new Map([[repoName, upstream]]), [], () => [proof]);
  };
  assert.equal(check('Demo-win-x86.zip')[0]?.assets.length, 1);
  assert.equal(check('Demo-win-i686.zip')[0]?.assets.length, 1);
  assert.deepEqual(check('Demo-win-x64-x86.zip'), []);
});

test('普通项目的单包和多包都能按文件名识别时跳过审批和源码查询', () => {
  for (const labels of [['MXU'], ['MFAA', 'MXU']]) {
    const normal = structuredClone(repo);
    const assets = normal.releases.nodes[0].releaseAssets;
    assets.nodes = labels.map(c => ({ ...assets.nodes[0], name: 'demo-win-x64-v1.2.3-' + c + '.zip' }));
    assets.totalCount = labels.length;
    const repos = new Map([[repoName, normal]]);
    const unused = () => assert.fail('通用包无需读取构建证据');
    const report = ci.scan(base, { auto: [] }, repos, unused);
    assert.deepEqual(report.changes, []);
    assert.doesNotMatch(report.summary, /人工确认/);
    assert.deepEqual(ci.collectReviews(base, { auto: [] }, repos, [], unused), []);
  }
});

test('已收录的特殊项目转为全明确多包时继续确认，不开放公共 RID', () => {
  const known = { ...base, projects: [{ repo: repoName, project: 'demo', assets: [], mirror: [], deny: [] }] };
  const many = structuredClone(repo);
  const assets = many.releases.nodes[0].releaseAssets;
  assets.nodes = ['MFAA', 'MXU'].map(client => ({ ...assets.nodes[0], name: 'demo-win-x64-v1.2.3-' + client + '.zip' }));
  assets.totalCount = 2;
  const [c] = ci.collectReviews(known, { auto: [] }, new Map([[repoName, many]]), [], () => [proof]);
  const { api, event } = click(c, '本版 · 按文件名');
  assert.match(event.issue.body, /本版 · 按文件名/);
  const { next } = ci.decide(known, api, event, '1', () => c);
  assert.deepEqual(next.projects[0].assets.map(a => a.client), ['MFAA', 'MXU']);
  assert.deepEqual(next.projects[0].mirror, []);
  const wrong = click(c, '本版 · MXU');
  assert.throws(() => ci.decide(known, wrong.api, wrong.event, '1', () => c));
});

test('审批对象过期会回填待办并移除失效标签，不能发布，越权事件不会写入', () => {
  const [c] = ci.collectReviews(base, { auto: [] }, projects, [], () => [proof]);
  const { api, event } = click(c, '本版 · MXU');
  const writes = [];
  const handle = (method, path, data) => method === 'GET' ? api(method, path) : writes.push({ method, path, data });
  assert.throws(() => ci.handleClick(base, handle, event, '2', () => c));
  assert.deepEqual(writes, []);
  assert.throws(() => ci.handleClick(base, handle, event, '1', () => ({ ...c, oid: head })));
  assert.ok(writes.some(w => w.method === 'DELETE' && w.path.startsWith('issues/7/labels/')));
  assert.ok(writes.some(w => w.path === 'issues/7/comments' && w.data.body.includes('未发布')));
});

test('签发成功后单版直接结单，策略失败仍如实说明已生效的范围', () => {
  const writes = [];
  function api(method, path, data) {
    if (path.startsWith('contents/')) throw Error('offline');
    writes.push({ method, path, data });
  }
  const review = { number: 7, client: 'MXU', policy: null };
  ci.finish(api, review, head);
  assert.deepEqual(writes.map(w => w.path), ['issues/7/comments', 'issues/7']);
  assert.equal(writes[1].data.state, 'closed');
  assert.throws(() => ci.finish(api, { ...review, policy: {} }, head), /offline/);
  assert.match(writes[2].data.body, /本版.*已发布.*\n\n.*失败/);
});

test('自动签发也绑定扫描时的仓库、标签提交和附件摘要，不能静默替换同名文件', () => {
  const [c] = ci.collectReviews(base, { auto: [] }, projects, [], () => [proof]);
  const { api, event } = click(c, '跟踪 · MXU');
  const { next, review } = ci.decide(base, api, event, '1', () => c);
  const later = structuredClone(repo);
  const r = later.releases.nodes[0];
  r.tagName = 'v1.2.4';
  r.releaseAssets.nodes[0].name = 'demo-win-x64-v1.2.4.zip';
  const lock = item => ci.autoDigest(next, [review.policy], [[0, 'v1.2.4']], new Map([[repoName, item]]));
  const digest = lock(later);
  assert.equal(lock(structuredClone(later)), digest);
  assert.throws(() => lock({ ...later, id: 'R_new' }));
  r.tagCommit.oid = head;
  assert.notEqual(lock(later), digest);
  r.tagCommit.oid = release.tagCommit.oid;
  r.releaseAssets.nodes[0].digest = 'sha256:' + 'd'.repeat(64);
  assert.notEqual(lock(later), digest);
});
