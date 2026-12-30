import test from 'node:test';
import assert from 'node:assert/strict';
import { generateKeyPairSync } from 'node:crypto';
import { createEnvelope } from './publish-compat.mjs';
import { scan, prepare, publishInput, request } from './compat-ci.mjs';
import { discover, candidates, confirm, update } from './sync-compat.mjs';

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

test('发布提议须绑定分支头和此前签名，拒绝签入尚未发布的手工改动', () => {
  const keys = generateKeyPairSync('ed25519');
  const payload = Buffer.from(JSON.stringify(snapshot));
  const envelope = createEnvelope(payload, keys.privateKey, keys.publicKey, null);
  const approved = { head: 'base', changes: [[0, tag]] };
  const args = [keys.publicKey, [policy], 'base', approved, now];
  assert.equal(prepare(payload, envelope, ...args).revision, 3);
  assert.throws(() => prepare(Buffer.from(' ' + payload), envelope, ...args), /未签发/);
  assert.throws(() => prepare(payload, envelope, keys.publicKey, [policy], 'other', approved, now), /分支/);
  assert.throws(() => prepare(payload, envelope, keys.publicKey, [policy], 'base', { head: 'base', changes: [] }, now), /变更/);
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
