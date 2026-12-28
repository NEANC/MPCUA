import test from 'node:test';
import assert from 'node:assert/strict';
import { generateKeyPairSync, sign } from 'node:crypto';
import { createEnvelope, inspectEnvelope, publicKeyFromRaw } from './publish-compat.mjs';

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

test('首次签发也必须高于程序基线并且未过期', () => {
  assert.throws(() => createEnvelope(snapshot(1), privateKey, verifyKey), /必须高于/);
  assert.throws(() => createEnvelope(snapshot(2, '2000-01-01T00:00:00Z'), privateKey, verifyKey), /已过期/);
});

test('签名封装遵守客户端的响应大小限制', () => {
  const tooLarge = Buffer.concat([snapshot(2),Buffer.alloc(394000,32)]);
  assert.throws(() => createEnvelope(tooLarge, privateKey, verifyKey), /大小限制/);
});
