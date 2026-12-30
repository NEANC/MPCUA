import test from 'node:test';
import assert from 'node:assert/strict';
import { reviewCandidate, applyReview, trackingPolicy } from './review-candidate.mjs';
import { eligible } from './sync-compat.mjs';

const now = Date.parse('2026-06-01T00:00:00Z');
const snapshot = { schema: 1, revision: 5, expires: '2026-06-10T00:00:00Z', projects: [] };
const repo = { id: 'R_123', nameWithOwner: 'org/demo', isArchived: false, isPrivate: false };
const tag = 'v1.2.3';
const oid = 'a'.repeat(40);
const digest = 'sha256:' + 'b'.repeat(64);
const name = 'Demo-win-x86_64-v1.2.3.zip';
const files = {
  '.github/workflows/install.yml': oid,
  '.github/workflows/mirrorchyan_release.yml': 'c'.repeat(40),
  'tools/install.py': 'd'.repeat(40),
};
const pi = {
  interface_version: 2, version: '0.0.0', name: 'Demo', github: 'https://github.com/org/demo',
  mirrorchyan_rid: 'Demo', mirrorchyan_multiplatform: true,
};
const proof = { path: 'assets/interface.json', text: '{ // PI\n' + JSON.stringify(pi).slice(1, -1) + ',}', files };
const old = {
  repo: 'org/demo', project: 'Demo', deny: [],
  assets: [{ file: 'Demo-win-x86_64-{tag}.zip', rid: 'Demo', client: 'MFAA', from: 'v1.0.0', to: 'v1.2.2' }],
  mirror: [{ rid: 'Demo', client: 'MFAA', from: 'v1.0.0', to: 'v1.2.2' }],
};
const current = { ...snapshot, projects: [old] };

/** 以完整发行附件列表模拟 GitHub 查询。 */
function release(...names) {
  return {
    tagName: tag, isDraft: false, tagCommit: { oid },
    releaseAssets: { nodes: names.map(name => ({ name, digest })), totalCount: names.length },
  };
}

test('新项目只授权已核实的单版，并在临期续签时只增加一次修订', () => {
  const candidate = reviewCandidate(snapshot, repo, release(name), proof);
  assert.deepEqual(candidate, {
    repo: 'org/demo', id: 'R_123', tag, oid, project: 'Demo', rid: 'Demo',
    assets: [{ name, digest, client: null }], clients: ['MFAA', 'MXU', 'PiCLI', 'MWU', 'MFW-CFA'],
    mirror: true, interface: proof.path, files,
  });
  const next = applyReview(snapshot, candidate, 'MXU', now);
  const rule = { rid: 'Demo', client: 'MXU', from: tag, to: tag };
  assert.deepEqual(next, {
    schema: 1, revision: 6, expires: '2027-06-01T00:00:00.000Z',
    projects: [{ repo: 'org/demo', project: 'Demo', assets: [{ file: old.assets[0].file, ...rule }], mirror: [rule], deny: [] }],
  });
  assert.deepEqual(snapshot.projects, []);
  assert.equal(reviewCandidate(next, repo, release(name), proof), null);
  assert.throws(() => applyReview(next, candidate, 'MXU', now));
});

test('换端时保留历史绑定，明确标记的附件只能选对应客户端', () => {
  const file = 'Demo-Windows-amd64-v1.2.3-MXU.zip';
  const candidate = reviewCandidate(current, repo, release(file), proof);
  assert.deepEqual(candidate.clients, ['MXU']);
  assert.throws(() => applyReview(current, candidate, 'MFAA', now));
  const next = applyReview(current, candidate, 'MXU', now);
  const rule = { rid: 'Demo', client: 'MXU', from: tag, to: tag };
  assert.deepEqual(next.projects[0].assets, [...old.assets, { file: 'Demo-Windows-amd64-{tag}-MXU.zip', ...rule }]);
  assert.deepEqual(next.projects[0].mirror, [...old.mirror, rule]);
  assert.equal(current.projects[0].assets.length, 1);
});

test('M9A 分仓、无范围镜像、同版规则及禁用项均阻止审批', () => {
  for (const nameWithOwner of ['MAA1999/M9A', 'MAA1999/m9a-cli']) {
    const text = JSON.stringify({ ...pi, name: 'm9a', github: 'https://github.com/' + nameWithOwner });
    assert.equal(reviewCandidate(snapshot, { ...repo, nameWithOwner }, release(name), { ...proof, text }), null);
  }
  const candidate = reviewCandidate(current, repo, release(name), proof);
  for (const changes of [
    { mirror: [{ rid: 'Demo', client: 'MFAA' }] },
    { mirror: [{ ...old.mirror[0], to: 'v1.3.0' }] },
    { assets: [{ ...old.assets[0], to: tag }] },
    { deny: [{ file: 'Demo-{os}-{arch}-{tag}.zip', from: 'v1.0.0', to: 'v1.3.0' }] },
  ]) {
    const blocked = { ...snapshot, projects: [{ ...old, ...changes }] };
    assert.equal(reviewCandidate(blocked, repo, release(name), proof), null);
    assert.throws(() => applyReview(blocked, candidate, 'MXU', now));
  }
});

test('同版多包保留明确客户端，未标记包只能选未占用客户端且不授权公共 RID', () => {
  const marked = 'Demo-win64-v1.2.3-MFAAvalonia.zip';
  const candidate = reviewCandidate(current, repo, release(name, marked, 'Demo-linux-x64.zip'), proof);
  assert.deepEqual(candidate.clients, ['MXU', 'PiCLI', 'MWU', 'MFW-CFA']);
  assert.equal(candidate.mirror, false);
  assert.throws(() => applyReview(current, candidate, 'MFAA', now));
  const next = applyReview(current, candidate, 'PiCLI', now);
  assert.deepEqual(next.projects[0].assets.slice(1), [
    { file: old.assets[0].file, rid: 'Demo', client: 'PiCLI', from: tag, to: tag },
    { file: 'Demo-win64-{tag}-MFAAvalonia.zip', rid: 'Demo', client: 'MFAA', from: tag, to: tag },
  ]);
  assert.deepEqual(next.projects[0].mirror, old.mirror);
  assert.equal(trackingPolicy(candidate, 'PiCLI'), null);
});

test('附件身份或平台冲突和多份未标记包均不进入审批', () => {
  for (const extra of [
    name, 'Other-win-x64.zip', 'Demo-win-x64-MXU-MFAA.zip', 'Demo-win-x64-linux.zip',
    'Demo-win-x64-arm64.zip', 'Demo-win-x64.7z',
  ]) {
    assert.equal(reviewCandidate(snapshot, repo, release(name, extra), proof), null, extra);
  }
  assert.equal(reviewCandidate(snapshot, repo, release('A-win-x64-MXU.zip', 'B-win-x64-MXU.zip'), proof), null);
  for (const file of ['Demo-win.zip', 'Demo-win-x64-patch.zip', 'Demo-x64.zip', 'Demo-win-x64-source.zip']) {
    assert.equal(reviewCandidate(snapshot, repo, release(file), proof), null, file);
  }
});

test('发行必须是公开仓库的完整标准标签和有效摘要', () => {
  const valid = release(name);
  for (const change of [
    { tagName: 'v1.2.3+build' }, { isDraft: true }, { tagCommit: null },
    { releaseAssets: { ...valid.releaseAssets, totalCount: 2 } },
    { releaseAssets: { nodes: [{ name, digest: null }], totalCount: 1 } },
  ]) assert.equal(reviewCandidate(snapshot, repo, { ...valid, ...change }, proof), null);
  for (const change of [{ isArchived: true }, { isPrivate: true }]) {
    assert.equal(reviewCandidate(snapshot, { ...repo, ...change }, valid, proof), null);
  }
});

test('PI 必须有合法项目名、仓库和 RID，源码允许未注入版本', () => {
  const valid = release(name);
  assert.equal(reviewCandidate(snapshot, repo, valid, { ...proof, text: '{' }), null);
  for (const change of [
    { name: ' Demo' }, { name: 'a\nb' }, { name: '' }, { name: 1 },
    { github: 'https://github.com/org/other' }, { mirrorchyan_rid: '..' }, { mirrorchyan_rid: '../demo' },
    { interface_version: 1 }, { version: 2 }, { mirrorchyan_multiplatform: 'true' },
  ]) {
    const text = JSON.stringify({ ...pi, ...change });
    assert.equal(reviewCandidate(snapshot, repo, valid, { ...proof, text }), null);
  }
  const text = JSON.stringify({ ...pi, version: undefined, mirrorchyan_multiplatform: undefined });
  const candidate = reviewCandidate(snapshot, repo, valid, { ...proof, text });
  assert.equal(candidate.mirror, false);
  assert.deepEqual(applyReview(snapshot, candidate, 'MWU', now).projects[0].mirror, []);
  assert.equal(trackingPolicy(candidate, 'MWU'), null);
});

test('只有可模板化的单包且具备三份构建文件时才建议跟踪', () => {
  const candidate = reviewCandidate(snapshot, repo, release(name), proof);
  assert.deepEqual(trackingPolicy(candidate, 'MXU'), {
    repo: 'org/demo', id: 'R_123', project: 'Demo', rid: 'Demo', client: 'MXU',
    file: 'Demo-win-x86_64-{tag}.zip', baseline: tag, interface: proof.path, files,
  });
  const next = applyReview(snapshot, candidate, 'MXU', now);
  assert.ok(eligible(next, trackingPolicy(candidate, 'MXU'), 'v1.2.4'));
  assert.equal(trackingPolicy(candidate, 'Other'), null);
  for (const path of Object.keys(files)) {
    const missing = { ...files };
    delete missing[path];
    const partial = reviewCandidate(snapshot, repo, release(name), { ...proof, files: missing });
    assert.equal(trackingPolicy(partial, 'MXU'), null);
  }
  const badFiles = { ...files, 'tools/install.py': 'invalid' };
  const bad = reviewCandidate(snapshot, repo, release(name), { ...proof, files: badFiles });
  assert.equal(trackingPolicy(bad, 'MXU'), null);
  for (const file of ['Demo-win-x64.zip', 'Demo-win-x64-v1.2.3-v1.2.3.zip']) {
    assert.equal(trackingPolicy(reviewCandidate(snapshot, repo, release(file), proof), 'MXU'), null);
  }
});

test('允许 BOM 和注释，拒绝项目名中不可见的控制字符', () => {
  const bom = { ...proof, text: '\uFEFF' + proof.text };
  assert.equal(reviewCandidate(snapshot, repo, release(name), bom)?.project, 'Demo');
});

test('普通项目已有客户端标记时无需新增规则，过期的审批也不能写入', () => {
  const asset = release('Demo-win-x64-MXU.zip');
  const previous = reviewCandidate(current, repo, asset, proof);
  assert.equal(reviewCandidate(snapshot, repo, asset, proof), null);
  assert.throws(() => applyReview(snapshot, previous, 'MXU', now));
});

test('已收录项目的明确客户端别名使用 Rust 规则，不能被审批为其他客户端', () => {
  for (const [alias, client] of [['MFA', 'MFAA'], ['MAAPiCLI', 'PiCLI'], ['MFW', 'MFW-CFA'], ['MWU', 'MWU']]) {
    const item = release('Demo-win-x64-' + alias + '.zip');
    assert.equal(reviewCandidate(snapshot, repo, item, proof), null);
    const candidate = reviewCandidate(current, repo, item, proof);
    assert.deepEqual(candidate.clients, [client]);
    assert.throws(() => applyReview(current, candidate, 'MXU', now));
  }
});

test('已有项目缺失镜像范围时，单包和多包均不能生成候选或执行旧审批', () => {
  const { mirror, ...legacy } = old;
  for (const project of [legacy, { ...legacy, mirror: null }]) {
    const blocked = { ...snapshot, projects: [project] };
    for (const item of [release(name), release(name, 'Demo-win-x64-MFAA.zip')]) {
      const candidate = reviewCandidate(current, repo, item, proof);
      assert.equal(reviewCandidate(blocked, repo, item, proof), null);
      assert.throws(() => applyReview(blocked, candidate, 'MXU', now));
    }
  }
});

test('同仓库项目名仅忽略 ASCII 大小写，保留非 ASCII 字母差异', () => {
  const upper = { ...structuredClone(old), project: 'Équipe' };
  const lower = { ...structuredClone(old), project: 'équipe', repo: 'ORG/Demo' };
  const existing = { ...snapshot, projects: [upper, lower] };
  const text = JSON.stringify({ ...pi, name: 'éQUIPE' });
  const candidate = reviewCandidate(existing, repo, release(name), { ...proof, text });
  const next = applyReview(existing, candidate, 'MXU', now);
  assert.equal(next.projects.length, 2);
  assert.deepEqual(next.projects[0], upper);
  assert.equal(next.projects[1].assets.at(-1).to, tag);
});

test('纯 ARM 和 Linux 包不影响单包镜像，混合平台或架构标记阻止审批', () => {
  const mixed = release(name, 'Demo-aarch64.zip', 'Demo-win-arm64.zip', 'Demo-linux-x64.zip');
  assert.equal(reviewCandidate(snapshot, repo, mixed, proof)?.mirror, true);
  for (const conflict of ['Demo-win-x64-arm64-MFAA.zip', 'Demo-win-x64-linux.zip']) {
    assert.equal(reviewCandidate(snapshot, repo, release(name, conflict), proof), null);
  }
});
