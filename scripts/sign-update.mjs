// 在最终打包及苹果签名之后运行；只把公钥和签名交给客户端。可一起传入 Windows NSIS 安装包。
import { execFileSync } from 'node:child_process';
import { readFileSync,writeFileSync,existsSync,mkdirSync } from 'node:fs';
import { basename,resolve,dirname,join } from 'node:path';
import { homedir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { createHash,createPublicKey,verify } from 'node:crypto';

const root=dirname(dirname(fileURLToPath(import.meta.url)));
const cfg=JSON.parse(readFileSync(join(root,'tauri.conf.json'),'utf8'));
const key=process.env.TAURI_SIGNING_PRIVATE_KEY_PATH || join(homedir(),'.tauri','portshunt-updater','release.key');
const version=cfg.version, output=join(root,'dist','v'+version);
const packages=process.argv.slice(2).map(p=>resolve(p));
if(!packages.length || !existsSync(key))throw Error('请提供待签名的安装包及本机更新签名密钥');
mkdirSync(output,{recursive:true});
const platforms={};
const decode=s=>Buffer.from(s,'base64').toString('utf8').trim().split(/\r?\n/);
const pub=Buffer.from(decode(cfg.plugins.updater.pubkey)[1],'base64');
const verifier=createPublicKey({type:'spki',format:'der',key:Buffer.concat([Buffer.from('302a300506032b6570032100','hex'),pub.subarray(10)])});
for(const file of packages){
  const name=basename(file);
  const prefix='PortShunt_'+version+'_';
  const target=name.startsWith(prefix) && new Map([
    ['aarch64.app.tar.gz','darwin-aarch64'],['x86_64.app.tar.gz','darwin-x86_64'],
    ['windows_x64_setup.exe','windows-x86_64'],['windows_arm64_setup.exe','windows-aarch64'],
    ['linux_amd64.deb','linux-x86_64'],['linux_arm64.deb','linux-aarch64']
  ]).get(name.slice(prefix.length));
  if(!target || platforms[target])throw Error('不支持的更新包名或重复平台：'+name);
  execFileSync('cargo',['tauri','signer','sign','-f',key,'--app-version',version,file],{cwd:root,stdio:['ignore','ignore','inherit'],env:{...process.env,TAURI_SIGNING_PRIVATE_KEY_PASSWORD:process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD??''}});
  const signature=readFileSync(file+'.sig','utf8').trim();
  const [,blob,comment,globalSig]=decode(signature);
  const record=Buffer.from(blob,'base64');
  const trusted=comment.slice('trusted comment: '.length);
  const bytes=readFileSync(file);
  const message=record.toString('ascii',0,2)==='ED'?createHash('blake2b512').update(bytes).digest():bytes;
  // 同时验证文件和签名中的版本信息，避免生成指向错误发布版本或使用其他私钥的清单。
  if(!pub.subarray(2,10).equals(record.subarray(2,10)) || !trusted.split('\t').includes('version:'+version) ||
    !verify(null,message,verifier,record.subarray(10)) || !verify(null,Buffer.concat([record.subarray(10),Buffer.from(trusted)]),verifier,Buffer.from(globalSig,'base64'))) throw Error('更新签名与应用公钥或版本不符');
  platforms[target]={signature,url:'https://github.com/JumeiSama/PortShunt/releases/download/v'+version+'/'+name};
}
writeFileSync(join(output,'latest.json'),JSON.stringify({version,platforms},null,2)+'\n');
console.log('签名与版本验证通过:',Object.keys(platforms).join(', '));
