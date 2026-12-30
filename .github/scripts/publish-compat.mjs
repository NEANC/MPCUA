import { createPrivateKey, createPublicKey, sign, verify } from 'node:crypto';
import { readFile, writeFile } from 'node:fs/promises';
import { pathToFileURL } from 'node:url';

export const { revision: baseline } = JSON.parse(await readFile(new URL('../../crates/updater-core/src/compat/builtin.json', import.meta.url), 'utf8'));
const spkiPrefix = Buffer.from('302a300506032b6570032100', 'hex');

/** 将程序内置的 32 字节 Ed25519 公钥转换为 Node.js 公钥对象。 */
export function publicKeyFromRaw(raw) {
  if (raw.length !== 32) throw new Error('兼容规则公钥长度无效');
  return createPublicKey({ key: Buffer.concat([spkiPrefix, raw]), format: 'der', type: 'spki' });
}

/** 验证签名和载荷修订号，允许读取已过期旧包以安全续签。 */
export function inspectEnvelope(bytes, publicKey) {
  if (bytes.length > 512 * 1024) throw new Error('兼容规则签名封装超过大小限制');
  const envelope = JSON.parse(bytes.toString('utf8'));
  if (Object.keys(envelope).sort().join(',') !== 'payload,signature' || typeof envelope.payload !== 'string' || typeof envelope.signature !== 'string') {
    throw new Error('兼容规则签名封装无效');
  }
  const payload = Buffer.from(envelope.payload, 'base64');
  const signature = Buffer.from(envelope.signature, 'base64');
  if (payload.length > 512 * 1024 || signature.length !== 64 || !verify(null, payload, publicKey, signature)) {
    throw new Error('兼容规则签名验证失败');
  }
  const snapshot = JSON.parse(payload.toString('utf8'));
  if (!Number.isSafeInteger(snapshot.revision) || snapshot.revision < 1) {
    throw new Error('兼容规则修订号无效');
  }
  return { payload, snapshot };
}

/** 为新规则生成封装并验证其修订号高于已发布版本。 */
export function createEnvelope(payload, privateKey, publicKey, current) {
  const snapshot = JSON.parse(payload.toString('utf8'));
  if (!Number.isSafeInteger(snapshot.revision) || snapshot.revision < 1) {
    throw new Error('兼容规则修订号无效');
  }
  if (typeof snapshot.expires !== 'string' || !Number.isFinite(Date.parse(snapshot.expires)) || Date.parse(snapshot.expires) <= Date.now()) {
    throw new Error('新兼容规则已过期或过期时间无效');
  }
  if (snapshot.revision <= Math.max(baseline, current?.snapshot.revision ?? 0)) {
    throw new Error('新兼容规则修订号必须高于当前版本');
  }
  const signature = sign(null, payload, privateKey);
  const result = Buffer.from(JSON.stringify({ payload: payload.toString('base64'), signature: signature.toString('base64') }) + '\n');
  const checked = inspectEnvelope(result, publicKey);
  if (!checked.payload.equals(payload)) throw new Error('签名正文复核失败');
  return result;
}

/** 本地签名入口读取固定路径参数，密钥只从受保护环境变量取得。 */
async function main(args) {
  if (args.length !== 5 || args[0] !== 'sign') throw new Error('用法：node publish-compat.mjs sign <source> <current> <public-key> <output>');
  const [, sourcePath, currentPath, publicPath, outputPath] = args;
  const der = Buffer.from(process.env.MPCUA_COMPAT_PRIVATE_KEY ?? '', 'base64');
  if (!der.length) throw new Error('缺少 MPCUA_COMPAT_PRIVATE_KEY');
  const privateKey = createPrivateKey({ key: der, format: 'der', type: 'pkcs8' });
  const publicKey = publicKeyFromRaw(await readFile(publicPath));
  const source = await readFile(sourcePath);
  const current = currentPath === '-' ? null : inspectEnvelope(await readFile(currentPath), publicKey);
  const result = createEnvelope(source, privateKey, publicKey, current);
  await writeFile(outputPath, result, { flag: 'wx' });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main(process.argv.slice(2)).catch((error) => {
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 1;
  });
}
