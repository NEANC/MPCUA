import test from 'node:test';
import assert from 'node:assert/strict';
import { generateKeyPairSync, sign } from 'node:crypto';
import { createEnvelope, inspectEnvelope, publicKeyFromRaw } from './publish-compat.mjs';
import { forceRevision } from './compat-ci.mjs';

const { publicKey, privateKey } = generateKeyPairSync('ed25519');
const raw = publicKey.export({ format: 'der', type: 'spki' }).subarray(-32);
const verifyKey = publicKeyFromRaw(raw);
/** 生成测试用快照，签名和签发环境完全隔离。 */
const snapshot = (revision, expires = '2099-01-01T00:00:00Z') => Buffer.from(JSON.stringify({
  schema: 1,
  revision,
  expires,
  projects: [{ repo: 'example/project', project: 'project', assets: [], deny: [] }],
}));

test('round trips a signed snapshot and accepts a higher revision over expired data', () => {
  const expiredPayload = snapshot(3, '2000-01-01T00:00:00Z');
  const old = Buffer.from(JSON.stringify({ payload: expiredPayload.toString('base64'), signature: sign(null, expiredPayload, privateKey).toString('base64') }));
  const next = createEnvelope(snapshot(4), privateKey, verifyKey, inspectEnvelope(old, verifyKey));
  assert.equal(inspectEnvelope(next, verifyKey).snapshot.revision, 4);
});

test('rejects tampering and a signature from another key', () => {
  const signed = createEnvelope(snapshot(2), privateKey, verifyKey);
  const envelope = JSON.parse(signed.toString());
  envelope.signature = `${envelope.signature[0] === 'A' ? 'B' : 'A'}${envelope.signature.slice(1)}`;
  const damaged = Buffer.from(JSON.stringify(envelope));
  assert.throws(() => inspectEnvelope(damaged, verifyKey));
  const other = generateKeyPairSync('ed25519');
  assert.throws(() => inspectEnvelope(signed, other.publicKey));
});

test('rejects same or lower revision', () => {
  const current = inspectEnvelope(createEnvelope(snapshot(8), privateKey, verifyKey), verifyKey);
  assert.throws(() => createEnvelope(snapshot(8), privateKey, verifyKey, current), /必须高于/);
  assert.throws(() => createEnvelope(snapshot(7), privateKey, verifyKey, current), /必须高于/);
});

test('手动强制签发在内容不变时推进一次修订，生成正文可通过原签名校验', () => {
  const source = snapshot(8);
  const signed = createEnvelope(source, privateKey, verifyKey);
  const payload = forceRevision(source, signed, verifyKey);
  const current = inspectEnvelope(signed, verifyKey);
  const next = inspectEnvelope(createEnvelope(payload, privateKey, verifyKey, current), verifyKey);
  assert.deepEqual(next.snapshot, { ...current.snapshot, revision: 9 });
  assert.ok(next.payload.equals(payload));
  assert.equal(current.snapshot.revision, 8);
});

test('强制签发可处理同修订的手工编辑，已有更高修订时不重复加一', () => {
  const signed = createEnvelope(snapshot(8), privateKey, verifyKey);
  const changed = JSON.parse(snapshot(8));
  changed.projects[0].project = 'updated';
  const payload = forceRevision(Buffer.from(JSON.stringify(changed)), signed, verifyKey);
  assert.deepEqual(JSON.parse(payload), { ...changed, revision: 9 });
  assert.deepEqual(forceRevision(snapshot(10), signed, verifyKey), snapshot(10));
  assert.deepEqual(JSON.parse(forceRevision(snapshot(1), null, verifyKey)), JSON.parse(snapshot(2)));
});

test('强制签发拒绝回退和损坏的签名，临期时按已有规则续期', () => {
  const signed = createEnvelope(snapshot(8), privateKey, verifyKey);
  assert.throws(() => forceRevision(snapshot(7), signed, verifyKey), /修订/);
  assert.throws(() => forceRevision(snapshot(8), Buffer.from('{}'), verifyKey), /签名/);
  const now = Date.parse('2026-01-01T00:00:00Z');
  const fresh = forceRevision(snapshot(8, '2026-01-05T00:00:00Z'), signed, verifyKey, now);
  assert.equal(JSON.parse(fresh).expires, '2027-01-01T00:00:00.000Z');
});

test('首次签发也必须高于程序基线并且未过期', () => {
  assert.throws(() => createEnvelope(snapshot(1), privateKey, verifyKey), /必须高于/);
  assert.throws(() => createEnvelope(snapshot(2, '2000-01-01T00:00:00Z'), privateKey, verifyKey), /已过期/);
});

test('签名封装遵守客户端的响应大小限制', () => {
  const tooLarge = Buffer.concat([snapshot(2),Buffer.alloc(394000,32)]);
  assert.throws(() => createEnvelope(tooLarge, privateKey, verifyKey), /大小限制/);
});
