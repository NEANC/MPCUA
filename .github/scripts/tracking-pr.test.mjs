import assert from 'node:assert/strict';
import test from 'node:test';
import * as tracking from './tracking-pr.mjs';
import { policyAt, update } from './sync-compat.mjs';

const master = 'a'.repeat(40);
const commit = 'b'.repeat(40);
const tree = 'c'.repeat(40);
const baseTree = 'd'.repeat(40);
const repo = 'NEANC/MPCUA';
const url = 'https://github.com/' + repo + '/pull/42';
const identity = {
  repo: 'org/demo', id: 'R_demo', project: 'Demo', rid: 'Demo',
  file: 'Demo-win-x86_64-{tag}.zip', interface: 'assets/interface.json',
  files: {
    '.github/workflows/install.yml': 'e'.repeat(40),
    '.github/workflows/mirrorchyan_release.yml': 'f'.repeat(40),
    'tools/install.py': '1'.repeat(40),
  },
};
const policy = { ...identity, baseline: 'v1.2.3', client: 'MXU' };
const old = { ...policy, baseline: 'v1.2.2', client: 'MFAA' };
const other = { ...policy, repo: 'org/other', id: 'R_other', project: 'Other' };

/** 模拟固定提交、不可变 Git 对象及可变分支，记录实际写入。 */
function fixture(auto = [old, other]) {
  const sources = { watch: ['org/watch'], auto };
  const state = { writes: [], pulls: [] };
  state.api = (method, path, body) => {
    if (method === 'GET') {
      if (path === 'contents/.github/sources.json?ref=' + master) {
        return { encoding: 'base64', content: Buffer.from(JSON.stringify(sources, null, 2) + '\n').toString('base64') };
      }
      if (path === 'git/commits/' + master) return { tree: { sha: baseTree } };
      if (path === 'git/commits/' + commit) return state.commit;
      if (path.startsWith('git/ref/heads/')) {
        if (!state.ref) throw Object.assign(new Error('不存在'), { status: 404 });
        assert.equal(path, 'git/ref/' + state.ref.ref.slice(5));
        return state.ref;
      }
      if (path.startsWith('pulls?')) {
        const query = new URLSearchParams(path.slice(6));
        assert.equal(query.get('head'), 'NEANC:' + state.ref.ref.slice(11));
        assert.equal(query.get('base'), 'master');
        assert.equal(query.get('state'), 'open');
        return state.pulls;
      }
    }
    assert.equal(method, 'POST');
    state.writes.push(path);
    if (path === 'git/trees') {
      assert.equal(body.base_tree, baseTree);
      assert.equal(body.tree.length, 1);
      const [entry] = body.tree;
      assert.equal(entry.path, '.github/sources.json');
      assert.equal(entry.type, 'blob');
      assert.equal(entry.mode, '100644');
      state.sources = JSON.parse(entry.content);
      return { sha: tree };
    }
    if (path === 'git/commits') {
      assert.equal(body.tree, tree);
      assert.deepEqual(body.parents, [master]);
      state.commit = { message: body.message, parents: [{ sha: master }], tree: { sha: tree } };
      return { sha: commit };
    }
    if (path === 'git/refs') {
      assert.equal(state.ref, undefined);
      assert.match(body.ref, /^refs\/heads\/compat-track-13$/);
      assert.equal(body.sha, commit);
      return state.ref = { ref: body.ref, object: { sha: commit } };
    }
    if (path === 'pulls') {
      state.request = body;
      if (state.status && state.status !== 422) throw Object.assign(new Error('拒绝'), { status: state.status });
      assert.equal(body.base, 'master');
      assert.equal(body.head, state.ref.ref.slice(11));
      const pr = { html_url: url, head: { sha: commit, ref: body.head, repo: { full_name: repo } },
        base: { ref: 'master', repo: { full_name: repo } } };
      if (state.moved) pr.head.sha = master;
      state.pulls.push(pr);
      if (state.status === 422) throw Object.assign(new Error('并发创建'), { status: 422 });
      return pr;
    }
    assert.fail(path);
  };
  return state;
}

/** 以相同审批记录重复发起提议。 */
function propose(state) {
  return tracking.proposeTracking(state.api, policy, 13, master);
}

const start = { from: 'v1.2.2', client: 'MFAA' };
const current = { from: 'v1.2.3', client: 'MXU' };

test('跟踪 PR 将旧的单基线升级为变化点，保留其他项目和观察清单', () => {
  const state = fixture();
  assert.deepEqual(propose(state), { url, created: true });
  assert.deepEqual(state.sources, { watch: ['org/watch'], auto: [{ ...identity, changes: [start, current] }, other] });
  assert.deepEqual(state.writes, ['git/trees', 'git/commits', 'git/refs', 'pulls']);
});

test('新增项目只追加一条策略', () => {
  const state = fixture([other]);
  propose(state);
  assert.deepEqual(state.sources, { watch: ['org/watch'], auto: [other, { ...identity, changes: [current] }] });
});

test('共享 RID 再次换回旧客户端，生成的配置只延伸最后一个已确认区间', () => {
  const state = fixture([{ ...identity, changes: [start, current] }]);
  tracking.proposeTracking(state.api, { ...old, baseline: 'v1.2.4' }, 13, master);
  const [source] = state.sources.auto;
  assert.deepEqual(source.changes, [start, current, { from: 'v1.2.4', client: 'MFAA' }]);
  const mirror = [start, current, { from: 'v1.2.4', client: 'MFAA' }].map(p => ({ ...p, rid: 'Demo', to: p.from }));
  const snapshot = { revision: 2, projects: [{ repo: policy.repo, project: policy.project, mirror,
    assets: mirror.map(r => ({ ...r, file: policy.file })) }] };
  const next = update(snapshot, [source], [[0, 'v1.2.5']], Date.now(), new Map([[policy.repo, ['v1.2.4', 'v1.2.5']]]));
  assert.deepEqual(next.projects[0].mirror.map(r => [r.client, r.from, r.to]), [
    ['MFAA', 'v1.2.2', 'v1.2.2'], ['MXU', 'v1.2.3', 'v1.2.3'], ['MFAA', 'v1.2.4', 'v1.2.5'],
  ]);
});

test('同一客户端重新确认打包文件只推进核实基线，不新增 UI 变化点', () => {
  const state = fixture([{ ...identity, changes: [start, current] }]);
  const files = { ...policy.files, 'tools/install.py': '8'.repeat(40) };
  tracking.proposeTracking(state.api, { ...policy, baseline: 'v1.2.5', files }, 13, master);
  const [source] = state.sources.auto;
  assert.deepEqual(source, { ...identity, changes: [start, current], baseline: 'v1.2.5', files });
  const stale = fixture([source]);
  assert.throws(() => tracking.proposeTracking(stale.api, { ...old, baseline: 'v1.2.4' }, 13, master), /基线/);
  assert.deepEqual(stale.writes, []);
});

test('更换 RID 和附件模板时历史版本仍使用此前的声明', () => {
  const state = fixture([{ ...identity, changes: [start, current] }]);
  tracking.proposeTracking(state.api, { ...policy, rid: 'New', file: 'New-{tag}.zip', baseline: 'v1.2.4' }, 13, master);
  const [source] = state.sources.auto;
  assert.equal(policyAt(source, 'v1.2.2').client, 'MFAA');
  assert.equal(policyAt(source, 'v1.2.3').rid, 'Demo');
  assert.equal(policyAt(source, 'v1.2.3').file, policy.file);
  assert.equal(policyAt(source, 'v1.2.4').rid, 'New');
  assert.equal(policyAt(source, 'v1.2.4').file, 'New-{tag}.zip');
});

test('单版换端只阻断旧策略，重新确认跟踪后可以在例外之后继续', () => {
  const original = { ...identity, changes: [start, current] };
  const mirror = [start, current, { from: 'v1.2.4', client: 'MFAA' }, { from: 'v1.2.5', client: 'MXU' }]
    .map(r => ({ ...r, to: r.from, rid: 'Demo' }));
  const snapshot = { revision: 4, projects: [{ repo: policy.repo, project: policy.project, mirror,
    assets: mirror.map(r => ({ ...r, file: policy.file })) }] };
  const tags = new Map([[policy.repo, ['v1.2.3', 'v1.2.4', 'v1.2.5', 'v1.2.6']]]);
  const extend = source => update(snapshot, [source], [[0, 'v1.2.6']], Date.now(), tags);
  assert.throws(() => extend(original), /范围/);
  const state = fixture([original]);
  tracking.proposeTracking(state.api, { ...policy, baseline: 'v1.2.5' }, 13, master);
  const next = extend(state.sources.auto[0]);
  assert.deepEqual(next.projects[0].mirror, [...mirror.slice(0, 3), { ...mirror[3], to: 'v1.2.6' }]);
  assert.deepEqual(next.projects[0].assets[2], snapshot.projects[0].assets[2]);
});

test('同版或逆序跟踪选择不能重写已生效的变化点', () => {
  for (const from of ['v1.2.3', 'v1.2.4']) {
    const state = fixture([{ ...identity, changes: [start, { from, client: 'PiCLI' }] }]);
    assert.throws(() => propose(state), /基线/);
    assert.deepEqual(state.writes, []);
  }
});

test('策略 PR 按更新器的 ASCII 规则区分非 ASCII 项目名', () => {
  const state = fixture([{ ...other, project: 'Équipe' }]);
  const result = tracking.proposeTracking(state.api, { ...policy, project: 'équipe' }, 13, master);
  assert.equal(result.created, true);
});

test('同名换仓、仓库身份变化或重复策略在写入前拒绝', () => {
  for (const auto of [
    [{ ...old, repo: 'org/new', project: 'DEMO' }],
    [{ ...old, id: 'R_new' }],
    [{ ...old, project: 'New' }],
    [old, old],
  ]) {
    const state = fixture(auto);
    assert.throws(() => propose(state), /冲突/);
    assert.deepEqual(state.writes, []);
  }
});

test('重复提议复用已核实的 PR，不再创建提交、分支或 PR', () => {
  const state = fixture();
  propose(state);
  state.writes.length = 0;
  assert.deepEqual(propose(state), { url, created: false });
  assert.deepEqual(state.writes, ['git/trees']);
});

test('已有分支的父提交、完整文件树或审批来源有异时拒绝复用', () => {
  for (const change of [
    { parents: [{ sha: commit }] }, { parents: [{ sha: master }, { sha: commit }] },
    { tree: { sha: baseTree } }, { message: '另一份提交' },
  ]) {
    const state = fixture();
    propose(state);
    Object.assign(state.commit, change);
    assert.throws(() => propose(state), /分支/);
  }
});

test('不返回同名 fork 分支或不同提交的 PR', () => {
  for (const change of [{ repo: { full_name: 'fork/MPCUA' } }, { sha: master }]) {
    const state = fixture();
    propose(state);
    Object.assign(state.pulls[0].head, change);
    assert.throws(() => propose(state), /PR/);
  }
});

test('创建 PR 时分支已推进则拒绝返回未经核实的链接', () => {
  const state = fixture();
  state.moved = true;
  assert.throws(() => propose(state), /PR/);
});

test('无 PR 权限时提供预填链接，重试沿用原分支', () => {
  const state = fixture();
  state.status = 403;
  const result = propose(state);
  assert.equal(result.created, false);
  const link = new URL(result.url);
  assert.equal(link.origin + link.pathname, 'https://github.com/NEANC/MPCUA/compare/master...compat-track-13');
  assert.equal(link.searchParams.get('expand'), '1');
  assert.equal(link.searchParams.get('title'), state.request.title);
  assert.equal(link.searchParams.get('body'), state.request.body);
  assert.match(state.request.body, /#13/);
  assert.match(state.request.body, /v1\.2\.3/);
  state.status = undefined;
  assert.deepEqual(propose(state), { url, created: true });
});

test('并发创建 PR 时复用同一提交上的开放 PR', () => {
  const state = fixture();
  state.status = 422;
  assert.deepEqual(propose(state), { url, created: false });
});

test('权限拒绝期间分支被替换时不提供过期链接', () => {
  const state = fixture();
  const api = state.api;
  state.api = (method, path, body) => {
    if (path === 'pulls') state.ref.object.sha = master;
    return api(method, path, body);
  };
  state.status = 403;
  assert.throws(() => propose(state), /分支/);
});

test('PR 服务故障向上抛出，避免伪装成权限错误', () => {
  const state = fixture();
  state.status = 500;
  assert.throws(() => propose(state), /拒绝/);
});

test('无效 Issue 或分支名不可充当审批提交', () => {
  const state = fixture();
  for (const [issue, sha] of [[0, master], ['13', master], [13, 'master'], [13, [master]]]) {
    assert.throws(() => tracking.proposeTracking(state.api, policy, issue, sha), /审批/);
  }
  assert.deepEqual(state.writes, []);
});
