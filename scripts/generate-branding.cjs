#!/usr/bin/env node
'use strict';
// 统一从选定的 D 方案几何生成各平台资源。所有图标只在此维护，避免官网、托盘与安装包漂移。
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const { execFileSync } = require('node:child_process');
const sharp = require('sharp');
const root = path.resolve(__dirname, '..');
const write = (name, data) => fs.writeFileSync(path.join(root, name), data);
const letter = color => `<path d="M76 190V69H145C172 69 187 83 187 105C187 127 172 141 145 141H118" fill="none" stroke="${color}" stroke-width="30" stroke-linecap="round" stroke-linejoin="round"/>`;
const outlet = color => `<path d="M124 190H178" fill="none" stroke="${color}" stroke-width="24" stroke-linecap="round"/><circle cx="185" cy="190" r="16" fill="${color}"/>`;
const mask = '<mask id="port-cutout" maskUnits="userSpaceOnUse" x="0" y="0" width="256" height="256"><rect width="256" height="256" fill="white"/><circle cx="185" cy="190" r="5" fill="black"/></mask>';
const svg = body => `<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 256 256">\n<title>PortShunt</title>\n${body}\n</svg>\n`;
const mark = svg(`<desc>流线 P：蓝色字母与独立绿色端口，采用已选定的第四款设计。</desc>
<defs>${mask}<linearGradient id="tile" x1="0" y1="0" x2=".75" y2="1"><stop stop-color="#FFFFFF"/><stop offset="1" stop-color="#EEF3FC"/></linearGradient></defs>
<rect x="12" y="12" width="232" height="232" rx="53" fill="url(#tile)"/>
<rect x="12.5" y="12.5" width="231" height="231" rx="52.5" fill="none" stroke="#657393" stroke-opacity=".12"/>
<!-- 字母与端口之间保留空隙；端口使用透明镂空，因此渐变背景连续。 -->
${letter('#3C55DA')}<g mask="url(#port-cutout)">${outlet('#0DBB97')}</g>`);
const mono = svg(`<defs>${mask}</defs><g mask="url(#port-cutout)">${letter('#000000')}${outlet('#000000')}</g>`);

async function main() {
  write('icons/mark.svg', mark);
  write('frontend/mark.svg', mark);
  write('docs/assets/mark.svg', mark);
  write('icons/tray-template.svg', mono.replace('width="1024" height="1024"', 'width="36" height="36"'));
  write('icons/PortShunt.icon/Assets/Ribbon.svg', svg(letter('#3C55DA')));
  write('icons/PortShunt.icon/Assets/Fork.svg', svg(`<defs>${mask}</defs><g mask="url(#port-cutout)">${outlet('#0DBB97')}</g>`));
  await sharp(Buffer.from(mark)).png().toFile(path.join(root, 'icons/icon.png'));
  // Tauri 读取无头 RGBA 字节，因此固定 36×36×4，不能把 PNG 直接写入 .rgba。
  write('icons/tray.rgba', await sharp(Buffer.from(mark)).resize(36, 36).ensureAlpha().raw().toBuffer());
  write('icons/tray-template.rgba', await sharp(Buffer.from(mono)).resize(36, 36).ensureAlpha().raw().toBuffer());
  // ICO 容器放入多个原生尺寸的 PNG，Windows 会按 DPI 选择，避免只用大图自动缩放。
  const sizes = [16, 24, 32, 48, 64, 128, 256];
  const images = await Promise.all(sizes.map(n => sharp(Buffer.from(mark)).resize(n, n).png().toBuffer()));
  const header = Buffer.alloc(6 + sizes.length * 16);
  header.writeUInt16LE(1, 2); header.writeUInt16LE(sizes.length, 4);
  let offset = header.length;
  sizes.forEach((n, i) => {
    const at = 6 + 16 * i;
    header[at] = header[at + 1] = n === 256 ? 0 : n;
    header.writeUInt16LE(1, at + 4); header.writeUInt16LE(32, at + 6);
    header.writeUInt32LE(images[i].length, at + 8); header.writeUInt32LE(offset, at + 12);
    offset += images[i].length;
  });
  write('icons/icon.ico', Buffer.concat([header, ...images]));
  // macOS 的回退图标由系统工具打包，包含 Retina 对应尺寸；现代分层资源使用上面的同一几何。
  if (process.platform !== 'darwin') throw Error('ICNS 生成需要 macOS iconutil，请在 Mac 上运行此脚本。');
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'portshunt-brand-'));
  try {
    const iconset = path.join(tmp, 'PortShunt.iconset'); fs.mkdirSync(iconset);
    for (const size of [16, 32, 128, 256, 512]) for (const scale of [1, 2]) {
      await sharp(Buffer.from(mark)).resize(size * scale, size * scale).png()
        .toFile(path.join(iconset, `icon_${size}x${size}${scale === 2 ? '@2x' : ''}.png`));
    }
    execFileSync('iconutil', ['-c', 'icns', iconset, '-o', path.join(root, 'icons/icon.icns')]);
  } finally { fs.rmSync(tmp, { recursive: true, force: true }); }
  console.log('已同步官网、应用、分层图标、ICO、ICNS 和托盘 RGBA。');
}
main().catch(e => { console.error(e); process.exit(1); });
