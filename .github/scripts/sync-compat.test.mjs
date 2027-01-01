import test from 'node:test';
import assert from 'node:assert/strict';
import { generateKeyPairSync } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createEnvelope } from './publish-compat.mjs';
import { scan, prepare, publishInput, request } from './compat-ci.mjs';
import { discover, candidates, changePoints, confirm, policyAt, update } from './sync-compat.mjs';

const policy = {
  repo: 'org/demo', id: 'R_123', project: 'Demo', rid: 'Demo', client: 'MXU',
  file: 'Demo-win-x86_64-{tag}.zip', baseline: 'v1.0.0-beta.5',
  interface: 'assets/interface.json',
  files: { '.github/workflows/build.yml': 'abc', 'tools/install.py': 'def' },
};
const now = Date.parse('2026-06-01T00:00:00Z');
const tag = 'v1.0.0-beta.10';
const snapshot = {
  schema: 1, revision: 2, expires: '2027-01-01T00:00:00Z',
  projects: [{
    repo: 'org/demo', project: 'Demo', deny: [],
    mirror: [{ rid: 'Demo', client: 'MXU', from: 'v1.0.0-beta.2', to: 'v1.0.0-beta.5' }],
    assets: [{ file: 'Demo-win-x86_64-{tag}.zip', rid: 'Demo', client: 'MXU', from: 'v1.0.0-beta.2', to: 'v1.0.0-beta.5' }],
  }],
};
const asset = { name: 'Demo-win-x86_64-v1.0.0-beta.10.zip', digest: 'sha256:' + '1'.repeat(64) };
const release = { tagName: tag, isDraft: false, tagCommit: { oid: 'a'.repeat(40) }, releaseAssets: { nodes: [asset], totalCount: 1 } };
const repo = { nameWithOwner: 'org/demo', id: 'R_123', isArchived: false, isPrivate: false, releases: { nodes: [release] } };
const evidence = {
  pi: { text: '{ // config\n "name":"Demo", "github":"https://github.com/org/demo", "mirrorchyan_rid":"Demo", "mirrorchyan_multiplatform":true, }' },
  f0: { oid: 'abc' }, f1: { oid: 'def' },
};

/** 用固定历史变化点校验旧客户端基线，后续跟踪 PR 可以独立添加新变化点。 */
function sharedRid() {
  const current = JSON.parse(readFileSync(new URL('../../crates/updater-core/src/compat/builtin.json', import.meta.url)));
  const source = {
    project: 'MaaAshArms', repo: 'melancholyFishAndWater/MaaAshArms', rid: 'MaaAshArms',
    file: 'MaaAshArms-win-x86_64-{tag}.zip',
    changes: [{ from: 'v1.0.0-beta.105', client: 'MFAA' }, { from: 'v1.0.0-beta.111', client: 'MXU' }],
  };
  return { current, source };
}

test('维护配置中的变化点按版本严格递增，最后一段使用当前 RID 和模板', () => {
  const config = JSON.parse(readFileSync(new URL('../sources.json', import.meta.url)));
  for (const source of config.auto) {
    assert.ok(source.changes?.length);
    const latest = changePoints(source).at(-1);
    const current = policyAt(source, latest.from);
    assert.equal(current.rid, source.rid);
    assert.equal(current.file, source.file);
  }
});

test('共享 RID 按数值版本选择最近的变化点，首个标记前不推断，发布物保持旧格式', () => {
  const { current, source } = sharedRid();
  assert.equal(policyAt(source, 'v1.0.0-beta.104'), undefined);
  assert.equal(policyAt(source, 'v1.0.0-beta.110').client, 'MFAA');
  assert.equal(policyAt(source, 'v1.0.0-beta.111').client, 'MXU');
  const tags = ['v1.0.0-beta.115', 'v1.0.0-beta.116', 'v1.0.0', 'v1.0.1'];
  const next = update(current, [source], tags.slice(1).reverse().map(t => [0, t]), now, new Map([[source.repo, tags]]));
  const expected = structuredClone(current);
  expected.revision++;
  const maa = expected.projects.find(p => p.repo === source.repo);
  for (const rules of [maa.assets, maa.mirror]) rules.find(r => r.from === 'v1.0.0-beta.111').to = 'v1.0.1';
  assert.deepEqual(next, expected);
});

test('变化点缺少已签发依据、跨越已有 UI 或有歧义时不得续签该项目', () => {
  const { current, source } = sharedRid();
  const start = { from: 'v1.0.0-beta.105', client: 'MFAA' };
  const switchUi = { from: 'v1.0.0-beta.111', client: 'MXU' };
  for (const changes of [
    [], [switchUi, start], [start, start, switchUi], [{ ...start, client: 'unknown' }, switchUi],
    [start, switchUi, { ...switchUi, from: 'v1.0.0-beta.112' }],
    [start, { ...switchUi, from: 'v1.0.0-beta.110' }], [start, { ...switchUi, from: 'v1.0.0-beta.112' }],
    [start, switchUi, { from: 'v1.0.0-beta.116', client: 'MWU' }],
    [{ ...start, to: 'v1.0.0-beta.110' }, switchUi],
  ]) {
    assert.throws(() => update(current, [{ ...source, changes }], [[0, 'v1.0.0']], now), /变化点|范围/);
  }
});

test('更新器已签发新 UI 的首版后，只有跟踪配置确认该切换才可继续延伸', () => {
  const { current, source } = sharedRid();
  const p = current.projects.find(item => item.repo === source.repo);
  const next = { from: 'v1.0.0-beta.116', client: 'MWU' };
  const rule = { ...next, to: next.from, rid: source.rid };
  p.mirror.push(rule);
  p.assets.push({ file: source.file, ...rule });
  assert.throws(() => update(current, [source], [[0, 'v1.0.0']], now), /范围/);
  const tracked = { ...source, changes: [...source.changes, next] };
  const result = update(current, [tracked], [[0, 'v1.0.0']], now, new Map([[source.repo, [next.from, 'v1.0.0']]]));
  const published = result.projects.find(item => item.repo === source.repo);
  assert.deepEqual(published.mirror.at(-1), { ...rule, to: 'v1.0.0' });
  assert.equal(published.mirror.at(-2).to, 'v1.0.0-beta.115');
});

test('仅提取应用程序项目主链接，去重并保留未收录的存量仓库', () => {
  const doc = '### 工具\n- [t](https://github.com/not/here)\n### 应用程序\r\n- [A](https://github.com/app/one) [x](https://github.com/not/primary)\n- [a](https://github.com/App/One)\n- [y](https://evil.test/bad/repo)\n## 更多\n- [b](https://github.com/not/b)';
  assert.deepEqual(discover(doc, ['org/demo']), ['org/demo', 'app/one']);
  assert.throws(() => discover('### 应用程序\n', ['org/demo']));
});

test('Windows x64 唯一整包且版本更新才查询该标签的打包证据', () => {
  assert.deepEqual(candidates(snapshot, policy, repo).map(r => r.tagName), [tag]);
  for (const bad of [
    { isDraft: true }, { tagName: 'v1.0.0-beta.3' }, { tagName: 'v1.0.0-beta.5' },
    { tagName: 'v1.0.0-z\nx' }, { tagCommit: null },
    { releaseAssets: { nodes: [asset], totalCount: 2 } },
    { releaseAssets: { nodes: [{ ...asset, digest: null }], totalCount: 1 } },
    { releaseAssets: { nodes: [asset, { ...asset, name: 'Demo-win-x64-MFAA.zip' }], totalCount: 2 } },
  ]) {
    assert.deepEqual(candidates(snapshot, policy, { ...repo, releases: { nodes: [{ ...release, ...bad }] } }), []);
  }
  for (const change of [{ id: 'R_456' }, { nameWithOwner: 'other/demo' }, { isArchived: true }, { isPrivate: true }]) {
    assert.deepEqual(candidates(snapshot, policy, { ...repo, ...change }), []);
  }
});

test('标签中 PI、RID、安装脚本和工作流须同时匹配，缺失或冲突转人工', () => {
  assert.equal(confirm(policy, evidence), true);
  for (const change of [
    { pi: { text: '{' } }, { pi: null }, { f0: null }, { f1: { oid: 'changed' } },
    { pi: { text: evidence.pi.text.replace('org/demo', 'org/other') } },
    { pi: { text: evidence.pi.text.replace('"mirrorchyan_rid":"Demo"', '"mirrorchyan_rid":"New"') } },
    { pi: { text: evidence.pi.text.replace('true', 'false') } },
  ]) assert.equal(confirm(policy, { ...evidence, ...change }), false);
});

test('只追加实际核实过的标签，规则和镜像同步，重跑保持静默', () => {
  const next = update(snapshot, [policy], [[0, tag]], now);
  assert.equal(next.revision, 3);
  assert.equal(next.expires, snapshot.expires);
  assert.equal(snapshot.projects[0].assets.length, 1);
  assert.deepEqual(next.projects[0].assets[1], { file: policy.file, rid: 'Demo', client: 'MXU', from: tag, to: tag });
  assert.deepEqual(next.projects[0].mirror[1], { rid: 'Demo', client: 'MXU', from: tag, to: tag });
  assert.deepEqual(candidates(next, policy, repo), []);
  assert.equal(update(next, [policy], [], now), null);
  assert.throws(() => update(next, [policy], [[0, tag]], now));
});

/** 模拟完整的 Git 标签列表，发行记录按 GitHub 默认的新到旧顺序到达。 */
function extend(confirmed, tags, current = snapshot) {
  return update(current, [policy], confirmed.map(t => [0, t]), now, new Map([[policy.repo, tags]]));
}

test('连续的预发布、正式版与补丁同步扩展附件和镜像，基线落在区间内仍能继续跟踪', () => {
  const tags = ['v1.0.0-beta.5', 'v1.0.0-beta.6', 'v1.0.0', 'v1.0.1'];
  const next = extend(['v1.0.1', 'v1.0.0', 'v1.0.0-beta.6'], tags);
  const rule = { rid: 'Demo', client: 'MXU', from: 'v1.0.0-beta.2', to: 'v1.0.1' };
  assert.deepEqual(next.projects[0].assets, [{ file: policy.file, ...rule }]);
  assert.deepEqual(next.projects[0].mirror, [rule]);
  assert.equal(next.revision, 3);
  assert.equal(snapshot.projects[0].mirror[0].to, 'v1.0.0-beta.5');
  const again = extend(['v1.0.2'], [...tags, 'v1.0.2'], next);
  assert.deepEqual(again.projects[0].mirror, [{ ...rule, to: 'v1.0.2' }]);
  assert.equal(again.revision, 4);
});

test('缺号、未确认标签、非标准同版本和缺失的标签证据都不能扩大范围', () => {
  const baseline = 'v1.0.0-beta.5';
  for (const [other, between] of [
    ['v1.0.0-beta.7', []], ['v1.0.0', ['v1.0.0-rc.1']], ['v1.0.0', ['v1.0.0-beta.6']],
    ['v1.0.0', ['v1.0.0-preview.1']], ['v1.0.0-beta.6', ['1.0.0-beta.6+private']],
  ]) {
    const next = extend([other], [baseline, other, ...between]);
    assert.deepEqual(next.projects[0].assets.map(r => r.to), [baseline, other]);
    assert.equal(next.projects[0].mirror[1].from, other);
  }
  assert.equal(extend(['v1.0.0-beta.6'], [baseline]).projects[0].assets.length, 2);
});

test('补齐缺口后可以连接已签发的同规则单版，但不能跨越待确认的中间版本', () => {
  const tags = ['v1.0.0-beta.5', 'v1.0.0-beta.6', 'v1.0.0-beta.7', 'v1.0.0-beta.8'];
  const first = extend([tags[3], tags[2]], tags);
  assert.deepEqual(first.projects[0].mirror.map(r => [r.from, r.to]),
    [['v1.0.0-beta.2', tags[0]], [tags[2], tags[3]]]);
  const complete = extend([tags[1]], tags, first);
  assert.deepEqual(complete.projects[0].assets.map(r => [r.from, r.to]), [['v1.0.0-beta.2', tags[3]]]);
});

test('同版有其他包或缺少成对镜像时不得合并，也不能让模板规则扩展到其他客户端', () => {
  const tags = ['v1.0.0-beta.5', 'v1.0.0-beta.6'];
  const multi = structuredClone(snapshot);
  multi.projects[0].assets.push({ file: 'Demo-{tag}-MFAA.zip', rid: 'Demo', client: 'MFAA', from: tags[0], to: tags[0] });
  const next = extend([tags[1]], tags, multi);
  assert.equal(next.projects[0].assets.length, 3);
  assert.equal(next.projects[0].mirror.length, 2);
  const split = structuredClone(snapshot);
  split.projects[0].mirror[0].from = tags[0];
  assert.equal(extend([tags[1]], tags, split).projects[0].assets.length, 2);
});

test('已纳入区间的中间版本不会再次提示人工确认', () => {
  const covered = structuredClone(snapshot);
  covered.projects[0].assets[0].to = covered.projects[0].mirror[0].to = 'v1.0.0-beta.11';
  const result = scan(covered, { auto: [policy] }, new Map([[policy.repo, repo]]),
    () => assert.fail('已覆盖标签不应重查'), now);
  assert.equal(result.changed, false);
  assert.doesNotMatch(result.summary, /人工确认/);
});

test('禁止跨客户端、扩大维护者授权或覆盖既有例外', () => {
  for (const rule of [{ ...policy, client: 'MFAA' }, { ...policy, rid: 'other' }, { ...policy, project: 'different' }]) {
    assert.throws(() => update(snapshot, [rule], [[0, tag]], now));
  }
  for (const section of ['deny', 'assets', 'mirror']) {
    const current = structuredClone(snapshot);
    current.projects[0][section].push({ from: tag, to: tag, client: 'MFAA', rid: 'Demo', file: policy.file });
    assert.throws(() => update(current, [policy], [[0, tag]], now));
  }
  assert.throws(() => update(snapshot, [policy], [[0, 'v1.0.0-beta.1']], now));
  assert.throws(() => update(snapshot, [policy], [[0, 'v1.0.0+unsafe']], now));
});

test('临近到期即使上游未发版也递增续签，避免每天重复签发', () => {
  const soon = { ...snapshot, expires: '2026-06-10T00:00:00Z' };
  const next = update(soon, [], [], now);
  assert.equal(next.revision, 3);
  assert.equal(next.expires, '2027-06-01T00:00:00.000Z');
  assert.deepEqual(next.projects, snapshot.projects);
  assert.equal(update(next, [], [], now), null);
});

test('相同版本按 alpha、beta、rc、正式版排序，遇到人工换端停止延续旧绑定', () => {
  assert.throws(() => update(snapshot, [policy], [[0, 'v1.0.0-alpha.100']], now));
  const next = update(snapshot, [policy], [[0, 'v1.0.0-rc.1'], [0, 'v1.0.0']], now);
  assert.equal(next.projects[0].assets.length, 3);
  next.projects[0].mirror[2].client = 'MFAA';
  assert.throws(() => update(next, [policy], [[0, 'v1.0.1']], now));
});

test('扫描只为新标签读取证据，首轮按签名源提议，重跑无需证据和发布', () => {
  const config = { auto: [policy], watch: [] };
  const reports = new Map([['org/demo', repo], ['new/app', { ...repo, nameWithOwner: 'new/app', id: 'R_999' }]]);
  const result = scan(snapshot, config, reports, () => [evidence], now);
  assert.deepEqual(result.changes, [[0, tag]]);
  assert.match(result.summary, /new\/app/);
  assert.match(result.summary, /人工/);
  const again = scan(update(snapshot, [policy], result.changes, now), config, reports, () => assert.fail('不应请求构建证据'), now);
  assert.deepEqual(again.changes, []);
  assert.equal(again.changed, false);
});

test('发布提议须绑定分支头和此前签名，拒绝签入尚未发布的手工改动', t => {
  t.mock.method(Date, 'now', () => now);
  const keys = generateKeyPairSync('ed25519');
  const payload = Buffer.from(JSON.stringify(snapshot));
  const envelope = createEnvelope(payload, keys.privateKey, keys.publicKey, null);
  const approved = { head: 'base', changes: [[0, tag]] };
  const args = [keys.publicKey, [policy], 'base', approved, now, () => new Map()];
  assert.equal(prepare(payload, envelope, ...args).revision, 3);
  assert.throws(() => prepare(Buffer.from(' ' + payload), envelope, ...args), /未签发/);
  assert.throws(() => prepare(payload, envelope, keys.publicKey, [policy], 'other', approved, now), /分支/);
  assert.throws(() => prepare(payload, envelope, keys.publicKey, [policy], 'base', { head: 'base', changes: [] }, now), /变更/);
});

test('签名前从上游复核标签，发布前新出现中间标签时不能照旧授权', t => {
  t.mock.method(Date, 'now', () => now);
  const { privateKey, publicKey } = generateKeyPairSync('ed25519');
  const payload = Buffer.from(JSON.stringify(snapshot));
  const envelope = createEnvelope(payload, privateKey, publicKey, null);
  const plan = { head: 'base', changes: [[0, 'v1.0.0']] };
  const rebuild = tags => prepare(payload, envelope, publicKey, [policy], 'base', plan, now,
    () => new Map([[policy.repo, tags]]));
  const approved = rebuild(['v1.0.0-beta.5', 'v1.0.0']);
  assert.deepEqual(approved.projects[0].assets.map(r => r.to), ['v1.0.0']);
  const changed = rebuild(['v1.0.0-beta.5', 'v1.0.0-rc.1', 'v1.0.0']);
  assert.deepEqual(changed.projects[0].assets.map(r => r.to), ['v1.0.0-beta.5', 'v1.0.0']);
  assert.throws(() => prepare(payload, envelope, publicKey, [policy], 'base', plan, now,
    () => { throw new Error('上游已变更'); }), /上游已变更/);
});

test('GitHub 发布请求用预期提交同时写入源文件和签名文件', () => {
  const files = publishInput('org/updater', 'base', Buffer.from('data'), Buffer.from('signed'));
  assert.equal(files.expectedHeadOid, 'base');
  assert.deepEqual(files.branch, { repositoryNameWithOwner: 'org/updater', branchName: 'compat' });
  assert.deepEqual(files.fileChanges.additions.map(f => [f.path, Buffer.from(f.contents, 'base64').toString()]),
    [['projects.json', 'data'], ['v1/rules.json', 'signed']]);
});

test('同批发布中一个标签正常时，摘要仍须单列较早的异常附件', () => {
  const broken = { ...release, tagName: 'v1.0.0-beta.8', releaseAssets: { nodes: [], totalCount: 0 } };
  const upstream = { ...repo, releases: { nodes: [release, broken] } };
  const result = scan(snapshot, { auto: [policy] }, new Map([['org/demo', upstream]]), () => [evidence], now);
  assert.deepEqual(result.changes, [[0, tag]]);
  assert.match(result.summary, /v1\.0\.0-beta\.8.*人工确认/);
});

test('不明的第二份 ZIP 或修改过的客户端构建文件只生成报告', () => {
  const ambiguous = { ...release, releaseAssets: { nodes: [asset, { name: 'Demo-MFAA.zip' }], totalCount: 2 } };
  for (const item of [ambiguous, release]) {
    const upstream = { ...repo, releases: { nodes: [item] } };
    const result = scan(snapshot, { auto: [policy] }, new Map([['org/demo', upstream]]),
      () => [item === release ? { ...evidence, f1: null } : evidence], now);
    assert.deepEqual(result.changes, []);
    assert.equal(result.changed, false);
    assert.match(result.summary, /人工确认/);
  }
});

test('只读连接断开最多补一次，写入、限流和超时不重试', () => {
  const eof = { status: 1, stderr: 'Get "https://api.github.com": EOF\n', stdout: '' };
  const ok = { status: 0, stdout: 'data' };
  const limited = { status: 1, stderr: 'HTTP 403' };
  const timeout = { status: null, error: { code: 'ETIMEDOUT' } };
  const read = [eof, ok];
  assert.equal(request(() => read.shift(), true), 'data');
  for (const [first, second, retry] of [[eof, ok, false], [limited, ok, true], [timeout, ok, true], [eof, eof, true]]) {
    const replies = [first, second, ok];
    assert.throws(() => request(() => replies.shift(), retry), /GitHub/);
  }
});

test('自动同步忽略其他平台的整包，但拒绝混合平台或架构标记及不明确的第二包', () => {
  const releases = name => {
    const nodes = [asset, { ...asset, name }];
    return { ...repo, releases: { nodes: [{ ...release, releaseAssets: { nodes, totalCount: 2 } }] } };
  };
  for (const name of ['Demo-linux-x64.zip', 'Demo-win-arm64.zip', 'Demo-aarch64.zip']) {
    assert.equal(candidates(snapshot, policy, releases(name)).length, 1, name);
  }
  for (const name of ['Demo-win-x64-arm64-MFAA.zip', 'Demo-win-x64-linux.zip', 'Demo.zip']) {
    assert.deepEqual(candidates(snapshot, policy, releases(name)), [], name);
  }
});

test('只在文件名中的客户端与跟踪策略一致时自动签发', () => {
  for (const [suffix, count] of [['MXU', 1], ['MFAA', 0]]) {
    const file = 'Demo-win-x86_64-{tag}-' + suffix + '.zip';
    const project = snapshot.projects[0];
    const current = { ...snapshot, projects: [{ ...project, assets: [{ ...project.assets[0], file }] }] };
    const nodes = [{ ...asset, name: file.replace('{tag}', tag) }];
    const upstream = { ...repo, releases: { nodes: [{ ...release, releaseAssets: { nodes, totalCount: 1 } }] } };
    assert.equal(candidates(current, { ...policy, file }, upstream).length, count, suffix);
  }
});
