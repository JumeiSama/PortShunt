// 交付预构建的离线文件，使 cargo build 和 GitHub Pages 都不依赖运行时 CDN。
// 两个入口只打入自己使用的组件。版本固定在 lockfile，上游组件按原样保留。
const { buildSync } = require('esbuild');
const { readFileSync, writeFileSync, copyFileSync } = require('node:fs');
const { execFileSync } = require('node:child_process');
const { join } = require('node:path');
process.chdir(join(__dirname, '..'));
const read = file => readFileSync(file, 'utf8');
const license = [
  'Liquid Glass UI\n' + read('ui/components/liquid-glass/LICENSE'),
  'React, React DOM, Scheduler\n' + read('node_modules/react/LICENSE'),
  'UI SDK Core and React\n' + read('node_modules/@ui-sdk/core/LICENSE'),
  'Tailwind CSS\n' + read('node_modules/tailwindcss/LICENSE'),
].join('\n');
for (const [target, dest] of [['desktop', 'frontend'], ['website', 'docs/assets']]) {
  buildSync({
    entryPoints: ['ui/' + target + '.jsx'], outfile: dest + '/glass.js',
    bundle: true, minify: true, jsx: 'automatic', target: 'es2021',
    alias: { '@': join(process.cwd(), 'ui') },
    banner: { js: '/*! npm run build:ui | See glass-licenses.txt */' }
  });
  writeFileSync(dest + '/glass-licenses.txt', license);
}
// npm run 会把本仓库锁定的 CLI 加入 PATH，避免调用全局不同版本的编译器。
execFileSync('tailwindcss', ['-i','ui/controls.css','-o','frontend/glass.css','--minify'],
  { stdio: 'inherit', shell: process.platform === 'win32' });
copyFileSync('frontend/glass.css', 'docs/assets/glass.css');
