// 分发包用项目更新密钥做分离签名。此签名可离线核对来源与版本，
// 与 macOS 的 Developer ID / 公证和 Windows 的 Authenticode 分开处理。
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync, existsSync, mkdirSync } from 'node:fs';
import { basename, resolve, dirname, join } from 'node:path';
import { homedir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { createHash, createPublicKey, verify } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const cfg = JSON.parse(readFileSync(join(root, 'tauri.conf.json'), 'utf8'));
const version = cfg.version;
const prefix = 'PortShunt_' + version + '_';
const output = join(root, 'dist', 'v' + version);
const key = process.env.TAURI_SIGNING_PRIVATE_KEY_PATH || join(homedir(), '.tauri', 'portshunt-updater', 'release.key');
const args = process.argv.slice(2);
const verifyOnly = args[0] === '--verify';
const release = args[0] === '--release';
if (verifyOnly || release) args.shift();
const platforms = {};
// 每个平台只允许一个升级目标。Mac 的两个 DMG 可单独验证，但应用内安装仍然使用
// 完整的 .app.tar.gz，不能让同架构磁盘镜像覆盖 Tauri 的更新归档条目。
const targets = new Map([
  ['aarch64.app.tar.gz', 'darwin-aarch64'], ['x86_64.app.tar.gz', 'darwin-x86_64'],
  ['windows_x64_setup.exe', 'windows-x86_64'], ['windows_arm64_setup.exe', 'windows-aarch64'],
  ['linux_amd64.deb', 'linux-x86_64'], ['linux_arm64.deb', 'linux-aarch64'],
  ['arm64_adhoc.dmg', null], ['x86_64_adhoc.dmg', null]
]);
if (release && args.length) throw Error('--release 从 dist/v' + version + ' 读取全部预期产物');
const packages = release ? [...targets.keys()].map(suffix => join(output, prefix + suffix)) : args.map(p => resolve(p));
if (!packages.length) throw Error('请提供安装包，或使用 --release 检查完整发行目录');
const decode = value => Buffer.from(value, 'base64').toString('utf8').trim().split(/\r?\n/);
const pub = Buffer.from(decode(cfg.plugins.updater.pubkey)[1], 'base64');
const verifier = createPublicKey({
  type: 'spki', format: 'der', key: Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), pub.subarray(10)])
});

function verifyPackage(file) {
  const signature = readFileSync(file + '.sig', 'utf8').trim();
  const [,blob,comment,globalSig] = decode(signature);
  const record = Buffer.from(blob, 'base64');
  const trusted = comment.slice('trusted comment: '.length);
  const fields = trusted.split('\t');
  const bytes = readFileSync(file);
  const type = record.toString('ascii', 0, 2);
  const message = type === 'ED' ? createHash('blake2b512').update(bytes).digest() : bytes;
  // 同一版本的六个架构共用公钥。连同签名中的原始文件名一起核对，
  // 防止把一对有效的文件和签名改名后，误当作另一个架构的安装包发布。
  if (!['ED','Ed'].includes(type) || record.length !== 74 || !comment.startsWith('trusted comment: ') ||
      !pub.subarray(2,10).equals(record.subarray(2,10)) || !fields.includes('version:' + version) ||
      !fields.includes('file:' + basename(file)) ||
      !verify(null, message, verifier, record.subarray(10)) ||
      !verify(null, Buffer.concat([record.subarray(10),Buffer.from(trusted)]), verifier, Buffer.from(globalSig,'base64'))) {
    throw Error(basename(file) + ' 的签名与应用公钥、文件名或版本不符');
  }
  return signature;
}

// 签名前先核对所有文件名和各平台构建流程生成的摘要。缺少任何产物或文件变更，
// 整体发布模式就提前退出，避免在磁盘上留下看似完整但缺少平台的更新清单。
const names = new Set();
for (const file of packages) {
  const name = basename(file);
  if (!name.startsWith(prefix) || !targets.has(name.slice(prefix.length)) || names.has(name)) {
    throw Error('不支持的安装包名或重复目标 ' + name);
  }
  names.add(name);
  if (!existsSync(file)) throw Error('缺少文件 ' + name);
  if (release) {
    const actual = createHash('sha256').update(readFileSync(file)).digest('hex');
    if (readFileSync(file + '.sha256','utf8').trim() !== actual + '  ' + name) {
      throw Error(name + ' 与构建时的 SHA-256 不符');
    }
  }
}

if (!verifyOnly && !existsSync(key)) throw Error('缺少本机更新签名密钥');
for (const file of packages) {
  const name = basename(file);
  const target = targets.get(name.slice(prefix.length));
  if (!verifyOnly) {
    execFileSync('cargo', ['tauri','signer','sign','-f',key,'--app-version',version,file], {
      cwd:root, stdio:['ignore','ignore','inherit'],
      env:{...process.env, TAURI_SIGNING_PRIVATE_KEY_PASSWORD:process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ?? ''}
    });
  }
  const signature = verifyPackage(file);
  if (target) platforms[target] = {
    signature, url:'https://github.com/JumeiSama/PortShunt/releases/download/v' + version + '/' + name
  };
  console.log('已核对签名和版本', name);
}
const manifest = {version,platforms};
if (!verifyOnly && Object.keys(platforms).length) {
  mkdirSync(output,{recursive:true});
  writeFileSync(join(output,'latest.json'), JSON.stringify(manifest,null,2)+'\n');
}
if (verifyOnly && packages.length === targets.size) {
  // 完整下载后，可把清单和全部包放在同一个目录离线核对，无需接触签名私钥。
  const published = JSON.parse(readFileSync(join(dirname(packages[0]),'latest.json'),'utf8'));
  if (!isDeepStrictEqual(published,manifest)) throw Error('更新清单与已签名产物不一致');
  console.log('全部升级目标和签名已匹配', Object.keys(platforms).length);
}
