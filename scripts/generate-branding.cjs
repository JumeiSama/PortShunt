#!/usr/bin/env node
'use strict';
// 统一从同一矢量母版生成各平台资源。所有图标只在此维护，避免官网、托盘与安装包漂移。
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const { execFileSync } = require('node:child_process');
const sharp = require('sharp');
const root = path.resolve(__dirname, '..');
const write = (name, data) => fs.writeFileSync(path.join(root, name), data);
// F「交汇」的两条路线均取自原稿。交叉处用透明遮罩，单色时加大间隙，避免菜单栏缩小后粘连。
const svg = body => `<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 256 256">\n<title>PortShunt</title>\n${body}\n</svg>\n`;
const rising = 'M56 174H76C126 174 130 82 180 82H200';
const falling = 'M56 82H76C126 82 130 174 180 174H200';
const line = (d,color,width=30) => `<path d="${d}" fill="none" stroke="${color}" stroke-width="${width}" stroke-linejoin="round" stroke-linecap="round"/>`;
const terminal = (y,color) => `<circle cx="200" cy="${y}" r="21" fill="${color}"/>`;
const back = mono => `<defs><mask id="under" maskUnits="userSpaceOnUse" x="0" y="0" width="256" height="256"><rect width="256" height="256" fill="white"/>${line(rising,'black',mono ? 60 : 51)}</mask></defs><g mask="url(#under)">${line(falling,mono||'#ffffff')}${terminal(174,mono||'#ffffff')}</g>`;
const front = mono => `<defs><linearGradient id="aqua" x2="1" y2="0"><stop offset="0" stop-color="#40f3dd"/><stop offset="1" stop-color="#adffde"/></linearGradient></defs>${line(rising,mono||'url(#aqua)')}${terminal(82,mono||'#adffde')}`;
const mark = svg(`<desc>交汇 · 两路交叉通过，入口和出口各自独立。</desc>
<defs>
  <linearGradient id="tile" x1=".2" y1="0" x2=".72" y2="1">
    <stop stop-color="#409efa"/><stop offset=".47" stop-color="#1059e4"/><stop offset="1" stop-color="#3032d0"/>
  </linearGradient>
  <linearGradient id="edge" x2="0" y2="1"><stop stop-color="white" stop-opacity=".62"/><stop offset="1" stop-color="#041583" stop-opacity=".32"/></linearGradient>
</defs>
<rect x="10" y="10" width="236" height="236" rx="56" fill="url(#tile)" stroke="url(#edge)" stroke-width="3"/>
${back()}${front()}`);
// 菜单栏没有应用底板。把交汇线放大到 22 pt 画布的 17 pt 宽，顶部和底部留给状态标记。
const mono = svg(`<g transform="translate(128 128) scale(1.1) translate(-131 -128)">${back('black')}${front('black')}</g>`);
// 由 Icon Composer 绘制同一套 macOS 分层资源。保留透明圆角和线路的高光、阴影，
// 避免在 Windows 侧再维护一套渐变。生成结果签入仓库，Windows 构建不需要 Xcode。
function renderDesktopIcon() {
  const xcode = execFileSync('xcode-select', ['-p'], {encoding:'utf8'}).trim();
  const tool = path.resolve(xcode, '../Applications/Icon Composer.app/Contents/Executables/ictool');
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'portshunt-desktop-'));
  try {
    const output = path.join(tmp, 'PortShunt.png');
    execFileSync(tool, [path.join(root, 'icons/PortShunt.icon'), '--export-image',
      '--output-file', output, '--platform', 'macOS', '--rendition', 'Default',
      '--width', '1024', '--height', '1024', '--scale', '1']);
    return sharp(fs.readFileSync(output)).toColourspace('srgb').ensureAlpha().png().toBuffer();
  } finally { fs.rmSync(tmp, {recursive:true, force:true}); }
}
async function main() {
  if (process.platform !== 'darwin') throw Error('请在安装了 Xcode 和 Icon Composer 的 Mac 上生成应用图标。');
  write('icons/mark.svg', mark);
  write('frontend/mark.svg', mark);
  write('docs/assets/mark.svg', mark);
  write('icons/tray-template.svg', mono.replace('width="1024" height="1024"', 'width="44" height="44"'));
  write('icons/PortShunt.icon/Assets/Ribbon.svg', svg(back()));
  write('icons/PortShunt.icon/Assets/Fork.svg', svg(front()));
  const desktop = await renderDesktopIcon();
  write('icons/icon.png', desktop);
  const size = n => sharp(desktop).resize(n, n);
  // 标题栏和侧栏复用 ICO 中的 96px 图像。原生托盘使用裸 RGBA，Mac 模板按 22pt @2x 输出。
  await size(96).png().toFile(path.join(root, 'frontend/app-icon.png'));
  write('icons/tray.rgba', await size(36).raw().toBuffer());
  write('icons/tray-template.rgba', await sharp(Buffer.from(mono)).resize(44, 44).ensureAlpha().raw().toBuffer());
  // ICO 容器放入多个原生尺寸的 PNG，Windows 会按 DPI 选择，避免只用大图自动缩放。
  const sizes = [16, 20, 24, 32, 40, 48, 64, 80, 96, 128, 256];
  const images = await Promise.all(sizes.map(n => size(n).png().toBuffer()));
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
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'portshunt-brand-'));
  try {
    const iconset = path.join(tmp, 'PortShunt.iconset'); fs.mkdirSync(iconset);
    for (const size of [16, 32, 128, 256, 512]) for (const scale of [1, 2]) {
      await sharp(desktop).resize(size * scale, size * scale).png()
        .toFile(path.join(iconset, `icon_${size}x${size}${scale === 2 ? '@2x' : ''}.png`));
    }
    execFileSync('iconutil', ['-c', 'icns', iconset, '-o', path.join(root, 'icons/icon.icns')]);
  } finally { fs.rmSync(tmp, { recursive: true, force: true }); }
  console.log('已同步官网、应用、分层图标、ICO、ICNS 和托盘 RGBA。');
}
main().catch(e => { console.error(e); process.exit(1); });
