import assert from 'node:assert/strict';
import test from 'node:test';
import * as review from './review-issues.mjs';

const candidate = {
  repo: 'org/demo', id: 'R_demo', tag: 'v1.2.1', oid: 'a'.repeat(40), project: 'Demo', rid: 'Demo',
  interface: 'assets/interface.json', files: { 'tools/install.py': 'c'.repeat(40) },
  assets: [{ name: 'Demo-win-x86_64-v1.2.1.zip', digest: 'sha256:' + 'b'.repeat(64), client: null }],
  clients: ['MXU', 'MFAA'], mirror: true,
};
const owner = { id: 30574631, login: 'NEANC', type: 'User' };
const bot = { id: 41898282, type: 'Bot' };

/** 使用 GitHub 实际字段模拟点击时的事件与随后读取到的在线状态。 */
function fixture(name = '本版 · MXU') {
  const label = { id: 12, name };
  const issue = { id: 1234, number: 13, user: bot, state: 'open', labels: [label],
    updated_at: '2026-12-31T03:00:00Z', ...review.ticket(candidate) };
  const event = { repository: { id: 1512075552, full_name: 'NEANC/MPCUA', owner },
    action: 'labeled', sender: owner, label, issue };
  const current = structuredClone(issue);
  const permission = { permission: 'admin', user: owner };
  const history = [{ id: 555, event: 'labeled', label, actor: owner }];
  const api = (method, path) => {
    assert.equal(method, 'GET');
    if (path === 'collaborators/NEANC/permission') return permission;
    if (path === 'issues/13/events?per_page=100&page=1') return history;
    assert.equal(path, 'issues/13');
    return current;
  };
  return { api, event, current, permission, history };
}

test('审批只接受所有者亲自选择的唯一标签，忽略与长期跟踪各有独立操作', () => {
  for (const [name, client, track] of [['本版 · MXU', 'MXU', false], ['跟踪 · MFAA', 'MFAA', true], ['忽略本版', null, false]]) {
    const { api, event } = fixture(name);
    const choice = review.authorize(api, event, '1');
    assert.deepEqual(choice, { repo: 'org/demo', tag: 'v1.2.1', client, track, labelEvent: 555 });
    assert.doesNotThrow(() => review.checkTicket(event.issue, candidate, client));
  }
});

test('核对最新贴标人的数字身份，拒绝同秒换人重贴、已撤销或已由机器人办结的待办', () => {
  for (const change of [
    { id: 556, event: 'labeled', actor: { ...owner, id: 3 } },
    { id: 557, event: 'unlabeled', actor: owner },
    { id: 558, event: 'closed', actor: bot },
  ]) {
    const { api, event, history } = fixture();
    history.push({ label: event.label, ...change });
    assert.throws(() => review.authorize(api, event, '1'));
  }
  const { api, event, history } = fixture();
  history.length = 0;
  assert.throws(() => review.authorize(api, event, '1'));
});

test('拒绝伪造仓库、点击人、机器人待办、越权及重跑，无法查询实时权限时终止', () => {
  for (const change of [
    f => f.event.repository.id++, f => f.event.repository.owner = { ...owner, id: 1 },
    f => f.event.sender = { ...owner, id: 1 }, f => f.event.sender = { ...owner, type: 'Bot' },
    f => f.event.action = 'edited', f => f.event.issue.user = owner, f => f.current.user = owner,
    f => f.permission.permission = 'write', f => f.permission.user = { ...owner, id: 2 },
    f => f.current.labels = [], f => f.current.labels.push({ id: 13, name: '忽略本版' }),
    f => f.current.state = 'closed', f => f.current.updated_at = 'later', f => f.current.body += 'x',
    f => f.current.id++, f => f.current.labels[0].id++,
  ]) {
    const f = fixture();
    change(f);
    assert.throws(() => review.authorize(f.api, f.event, '1'), error => error.code !== 'ERR_ASSERTION');
  }
  const { api, event } = fixture();
  assert.throws(() => review.authorize(api, event, '2'));
  assert.throws(() => review.authorize(() => { throw Error('offline'); }, event, '1'), /offline/);
  const other = fixture('本版 · 任意');
  assert.throws(() => review.authorize(other.api, other.event, '1'));
});

test('审批绑定扫描快照，仓库、提交、附件、打包证据、标签和显示内容变化均拒绝', () => {
  const { event } = fixture();
  for (const change of [
    { id: 'R_other' }, { oid: 'e'.repeat(40) }, { files: {} }, { rid: 'Other' },
    { assets: [{ ...candidate.assets[0], digest: 'sha256:' + 'f'.repeat(64) }] },
    { tag: 'v1.2.2' }, { clients: ['MFAA'] },
  ]) assert.throws(() => review.checkTicket(event.issue, { ...candidate, ...change }, 'MXU'));
  assert.throws(() => review.checkTicket({ ...event.issue, body: event.issue.body + '额外内容' }, candidate, 'MXU'));
  assert.throws(() => review.checkTicket(event.issue, candidate, 'MWU'));
  assert.throws(() => review.checkTicket(event.issue, null, 'MXU'));
  assert.match(event.issue.body, /Demo-win-x86_64-v1\.2\.1\.zip/);
  assert.match(event.issue.body, /tools\/install\.py/);
  assert.match(event.issue.body, /RID/);
  assert.doesNotMatch(review.ticket({ ...candidate, project: 'x\n@someone <tag>' }).body, /@someone|<tag>/);
});

/** 用固定的 GitHub 读响应收集实际产生的写请求。 */
function board(issues) {
  const writes = [];
  function api(method, path, body) {
    if (method === 'GET') {
      if (path.startsWith('issues?')) return issues;
      if (path.startsWith('labels?')) return [];
      if (path.includes('/events?')) return issues[0].history ?? [];
      if (path.startsWith('issues/')) return issues.find(i => path === 'issues/' + i.number);
      assert.fail(path);
    }
    writes.push({ method, path, body });
    return { number: 100 + writes.length };
  }
  return { api, writes };
}

test('首次最多新增三条，初始化处理标签，重复扫描和用户仿冒待办不影响结果', () => {
  const { current } = fixture();
  const { api, writes } = board([{ ...current, user: owner }]);
  const candidates = Array.from({ length: 5 }, (_, i) => ({ ...candidate, tag: 'v1.2.' + (i + 1) }));
  review.syncTickets(api, review.loadTickets(api), candidates);
  const created = writes.filter(w => w.path === 'issues');
  assert.equal(created.length, 3);
  assert.match(created[0].body.title, /v1.2.1/);
  assert.ok(writes.some(w => w.path === 'labels' && w.body.name === '本版 · MXU'));
  const known = board([current]);
  review.syncTickets(known.api, review.loadTickets(known.api), [candidate]);
  assert.deepEqual(known.writes, []);
});

test('同版本证据变化时更新原待办、清除旧选择，已由机器人忽略的版本不再打扰', () => {
  const { current } = fixture();
  const { api, writes } = board([current]);
  review.syncTickets(api, review.loadTickets(api), [{ ...candidate, oid: 'b'.repeat(40) }]);
  assert.ok(writes.some(w => w.path === 'issues/13' && w.method === 'PATCH' && w.body.body !== current.body));
  assert.ok(writes.some(w => w.method === 'DELETE' && w.path.startsWith('issues/13/labels/')));
  const done = board([{ ...current, state: 'closed', state_reason: 'not_planned', closed_by: bot }]);
  review.syncTickets(done.api, review.loadTickets(done.api), [candidate]);
  assert.deepEqual(done.writes, []);
  const manual = board([{ ...current, state: 'closed', state_reason: 'not_planned', closed_by: owner }]);
  review.syncTickets(manual.api, review.loadTickets(manual.api), [candidate]);
  assert.ok(manual.writes.some(w => w.body?.state === 'open'));
  const reopened = board([{ ...current, history: [{ event: 'closed', actor: bot }, { event: 'reopened', actor: owner }] }]);
  review.syncTickets(reopened.api, review.loadTickets(reopened.api), [{ ...candidate, oid: 'b'.repeat(40) }]);
  assert.deepEqual(reopened.writes, []);
});

test('发布成功或忽略才关闭对应待办，同时回填结果', () => {
  const { api, writes } = board([]);
  review.closeTicket(api, 13, '已忽略本版', true);
  review.closeTicket(api, 42, '签名验证通过', false);
  assert.deepEqual(writes.map(w => [w.method, w.path, w.body.state_reason ?? w.body.body]), [
    ['POST', 'issues/13/comments', '已忽略本版'], ['PATCH', 'issues/13', 'not_planned'],
    ['POST', 'issues/42/comments', '签名验证通过'], ['PATCH', 'issues/42', 'completed'],
  ]);
});
