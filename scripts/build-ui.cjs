// 只构建客户端的离线控件。官网使用原生 HTML，不再重复打包 React 和玻璃渲染器。
// 版本固定在 lockfile，上游组件按原样保留。
const { buildSync } = require('esbuild');
const { readFileSync, readdirSync, writeFileSync } = require('node:fs');
const { execFileSync } = require('node:child_process');
const { join } = require('node:path');
process.chdir(join(__dirname, '..'));
const read = file => readFileSync(file, 'utf8');
// 二维码完全离线编解码，二维码内容不会提交给公共图片或识别服务。
buildSync({entryPoints:['ui/qr.js'],outfile:'frontend/qr.js',bundle:true,minify:true,
  target:['safari14','chrome100'],banner:{js:'/*! npm run build:ui | See qr-licenses.txt */'}});
writeFileSync('frontend/qr-licenses.txt', [
  ['jsQR','jsqr/LICENSE'],['qrcode','qrcode/license'],['dijkstrajs','dijkstrajs/LICENSE.md']
].map(([name,file])=>name+'\n'+read('node_modules/'+file)).join('\n'));

// 随应用提供代理组图形，样式共用一份路径，订阅名称从不参与构建。
const symbols = require('../ui/group-symbols.cjs')();
writeFileSync('frontend/group-symbols.js','/*! npm run build:ui | ui/group-symbols.cjs | See glass-licenses.txt */\n' +
  'window.psGroupSymbols='+JSON.stringify(symbols)+';\n');

// 每个模块可独立维护词典。构建时一次合并到随应用分发的脚本，启动无需额外
// 读取 JSON、连接翻译服务或提交任何页面内容。文件名排序保证 Windows/macOS/Linux
// 生成完全相同的包。共用词在短按钮和长错误里经常译法不同，优先采用桌面短标签。
const locales = readdirSync('frontend').filter(name => /^locale-[a-z0-9-]+\.json$/.test(name)).sort();
const priority = ['locale-errors.json', 'locale-desktop.json'];
const dictionary = Object.create(null);
const slots = value => [...new Set(value.match(/\{\d+\}/g) || [])].sort().join(',');
for (const file of [priority[0], ...locales.filter(f => !priority.includes(f)), priority[1]]) {
  const words = JSON.parse(read(join('frontend', file)));
  for (const [key, value] of Object.entries(words)) {
    // 例如把端口号 {0} 或组名 {1} 漏译会让确认提示失去关键信息，应在构建中发现。
    if (!key.trim() || typeof value !== 'string' || !value.trim() || slots(key) !== slots(value))
      throw new Error(file + ' 存在空文案或占位符不一致，检查 ' + key);
    dictionary[key] = value;
  }
}
writeFileSync('frontend/locales.js', '/*! npm run build:ui | frontend/locale-*.json */\n' +
  'window.__PORTSHUNT_WORDS__=' + JSON.stringify(dictionary) + ';\n');

const license = [
  'Liquid Glass UI\n' + read('ui/components/liquid-glass/LICENSE'),
  'React, React DOM, Scheduler\n' + read('node_modules/react/LICENSE'),
  'UI SDK Core and React\n' + read('node_modules/@ui-sdk/core/LICENSE'),
  'Tailwind CSS\n' + read('node_modules/tailwindcss/LICENSE'),
].join('\n');
const editorLicenses = ['js-yaml','lucide-react'].map(pkg =>
  pkg + '\n' + read('node_modules/' + pkg + '/LICENSE')).join('\n');
// 在构建期展开嵌套选择器，确保旧版 WebView 也能用同一作用域隔离弹窗样式。
const editorCss = require('esbuild').transformSync(read('ui/editor.css'), {
  loader: 'css', target: ['safari14', 'chrome100'], supported: { nesting: false }
});
writeFileSync('frontend/editor.css', '/* npm run build:ui | ui/editor.css */\n' + editorCss.code);
buildSync({
  entryPoints: ['ui/desktop.jsx'], outfile: 'frontend/glass.js',
  bundle: true, minify: true, jsx: 'automatic', target: 'es2021',
  alias: { '@': join(process.cwd(), 'ui') },
  banner: { js: '/*! npm run build:ui | See glass-licenses.txt */' }
});
writeFileSync('frontend/glass-licenses.txt', license + '\n' + editorLicenses);
// npm run 会把本仓库锁定的 CLI 加入 PATH，避免调用全局不同版本的编译器。
execFileSync('tailwindcss', ['-i','ui/controls.css','-o','frontend/glass.css','--minify'],
  { stdio: 'inherit', shell: process.platform === 'win32' });
