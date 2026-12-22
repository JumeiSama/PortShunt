#!/usr/bin/env node
'use strict';
// 直接加载产品的 frontend 文件，通过本地示例 API 截图；不复制页面，不修改截图里的 DOM 布局。
// 示例 API 独立于实际应用，默认拒绝外部请求，确保截图不会访问真实订阅或改变系统代理。
const fs = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const crypto = require('node:crypto');
const { chromium } = require('playwright');
const checkAppearance = require('./check-appearance.cjs');
const fixture = require('./site-fixture.cjs');
const root = path.resolve(__dirname, '..');
const assets = path.join(root, 'docs/assets');
const artifacts = path.join(root, 'target/site-preview');
const mime = { '.html': 'text/html', '.css': 'text/css', '.js': 'text/javascript', '.svg': 'image/svg+xml', '.png': 'image/png' };

async function main() {
  fs.mkdirSync(artifacts, { recursive: true });
  const errors = [], requests = [], captured = [];
  // 只监听回环接口。路径检查避免静态预览服务器向上访问其他文件。
  const server = http.createServer((req, res) => {
    const url = new URL(req.url, 'http://localhost');
    const site = url.pathname.startsWith('/PortShunt/');
    const base = path.join(root, site ? 'docs' : 'frontend');
    let relative = site ? url.pathname.slice('/PortShunt/'.length) : url.pathname.slice(1);
    if (!relative || relative.endsWith('/')) relative += 'index.html';
    const file = path.resolve(base, relative);
    if (!file.startsWith(base + path.sep) || !fs.existsSync(file) || !fs.statSync(file).isFile()) {
      res.writeHead(404); res.end('Not found'); return;
    }
    res.writeHead(200, { 'Content-Type': mime[path.extname(file)] || 'application/octet-stream', 'Cache-Control': 'no-store' });
    fs.createReadStream(file).pipe(res);
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const origin = `http://127.0.0.1:${server.address().port}`;
  const fallback = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
  let browser;
  try {
    browser = await chromium.launch({ headless: true, ...(fs.existsSync(chromium.executablePath()) ? {} : { executablePath: process.env.PORTSHUNT_BROWSER || fallback }) });
    const context = await browser.newContext({ viewport: { width: 1300, height: 1000 }, deviceScaleFactor: 1, locale: 'zh-CN', timezoneId: 'Asia/Shanghai', colorScheme: 'light', reducedMotion: 'reduce', serviceWorkers: 'block' });
    let platform = 'macos', savedTheme = 'system';
    await context.route('**/*', async route => {
      const req = route.request(), url = new URL(req.url());
      if (url.origin !== origin) { errors.push(`外部请求：${url.origin}`); return route.abort(); }
      if (url.pathname === '/window') return route.fulfill({ json: { maximized: false, fullscreen: false } });
      if (url.pathname.startsWith('/api/')) {
        requests.push(url.pathname);
        try {
          const body = req.postDataJSON() || {};
          const result = fixture.response(url.pathname, body, platform);
          // 模拟用户保存后的外观，定时刷新与首次读取保持一致，避免截图出现未保存提示。
          if (url.pathname === '/api/state') result.settings.theme = savedTheme;
          return route.fulfill({ json: result });
        } catch (e) { errors.push(e.message); return route.fulfill({ status: 500, json: { error: e.message } }); }
      }
      return route.continue();
    });
    const page = await context.newPage();
    page.on('pageerror', e => errors.push(e.message));
    page.on('response', r => { if (r.status() >= 400) errors.push(`${r.status()} ${r.url()}`); });
    await page.clock.setFixedTime(new Date(fixture.capturedAt));
    await page.goto(origin);
    await page.waitForFunction(v => document.getElementById('sideVersion').textContent === v && document.querySelectorAll('.service-line').length === 6, fixture.version);
    // 图表也调用产品现有绘制函数；仅输入可重复的示例采样，不把虚构测速解释为实测数据。
    await page.evaluate(data => {
      // 模拟网卡数据延迟到达，确保它不会抢走系统代理默认范围。
      showTraffic(data);
      if ($('trafficScope').value !== 'system' || !$('usageRanking').textContent.includes('Safari'))
        throw Error('仪表盘默认范围或系统代理应用排行异常');
      historyPoints = [];
      const now = performance.now();
      for (let i = 0; i < 60; i++) {
        const sample = structuredClone(data);
        sample.system.down = 4200000 + Math.sin(i / 3) * 1100000 + Math.cos(i / 7) * 600000;
        sample.system.up = 165000 + Math.sin(i / 5) * 50000;
        showTraffic(sample, now - (59-i)*1000);
      }
    }, fixture.traffic());
    const appearances = {};
    async function inspect(name) {
      const report = await page.evaluate(checkAppearance);
      appearances[name] = report;
      if (report.overflow) errors.push('页面横向溢出 ' + name);
      if (report.small.length) errors.push('触控尺寸不足 ' + name + ' ' + report.small.join(','));
      for (const [pair, info] of Object.entries(report.pairs)) {
        if (info.ratio < 4.5) errors.push([name, info.element, pair, info.ratio].join(' '));
      }
    }
    async function save(name) {
      await inspect(name);
      await page.evaluate(() => Promise.all([...document.images].map(img => img.decode())));
      await page.screenshot({ path: path.join(assets, `${name}.png`), animations: 'disabled' });
      captured.push({ file: `${name}.png`, width: 1300, height: 1000, platform, version: await page.locator('#sideVersion').innerText() });
      console.log(`已重截 ${name} · ${platform} · ${fixture.version}`);
    }
    await page.locator('.rail .flip [role=switch]').first().waitFor();
    await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
    await save('dashboard');
    // 用系统配色切换真实前端，深色预览与浅色图共享同一批采样。
    await page.emulateMedia({ colorScheme: 'dark' });
    await page.waitForFunction(() => document.documentElement.dataset.theme === 'black');
    await save('dashboard-dark');
    savedTheme = 'pure-black';
    await page.evaluate(() => refresh());
    await page.locator('html[data-theme=pure-black] .switch-tile [data-theme=dark]').first().waitFor();
    await save('dashboard-black');
    savedTheme = 'system';
    await page.evaluate(() => refresh());
    await page.emulateMedia({ colorScheme: 'light' });
    await page.waitForFunction(() => document.documentElement.dataset.theme === 'white');
    await page.locator('[data-view="nodes"]').click();
    await page.waitForFunction(() => document.querySelector('[data-meter]')?.textContent.includes('活跃') && document.querySelector('[data-meter] i')?.style.width === '100%');
    await save('fixed-ports');
    await page.getByRole('radio', {name:/全部节点/}).click();
    await page.locator('[data-fold="personal"]').click();
    await page.locator('[data-fold="office"]').click();
    await page.locator('input.node-select[value="personal-0"]').check();
    await page.locator('[data-fold="personal"]').click();
    await page.locator('input.node-select[value="office-1"]').check();
    await save('ports');
    await page.locator('[data-view="subscriptions"]').click();
    await save('subscriptions');
    // 从订阅卡片打开实际弹窗，和应用使用相同的按页读取路径。导出、保存均不触发。
    await page.locator('[data-sub-id=personal][data-sub-action=edit]').click();
    const dialog = page.locator('#renameDialog');
    await dialog.locator('#renameInput').waitFor();
    await save('subscription-info');
    for (const [tab, ready, name] of [
      ['配置文件', '#subText', 'subscription-file'],
      ['规则', '.ruleWork', 'subscription-rules'],
      ['代理组', '.groupWork', 'subscription-groups'],
    ]) {
      await dialog.getByRole('radio', { name: tab, exact: true }).click();
      await dialog.locator(ready).waitFor();
      if (tab === '代理组') await dialog.locator('button.item').filter({hasText:'自动选择'}).click();
      await page.mouse.move(12, 12);
      await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
      await save(name);
    }
    await dialog.locator('#renameCancel').click();
    await dialog.waitFor({state:'detached'});
    await page.getByRole('radio', {name:'资源与检查'}).click();
    await save('resources');
    await page.locator('[data-view="routing"]').click();
    await page.waitForFunction(() => document.querySelectorAll('#importedRules .asset').length > 0);
    await save('rules');
    await page.locator('[data-view="connections"]').click();
    await page.waitForFunction(() => document.querySelectorAll('#connectionRows .connection').length > 0);
    await page.locator('#pauseLive').click();
    await save('connections');
    await page.locator('.live-row').first().click();
    await page.mouse.move(0,0);
    await save('connection-detail');
    await page.keyboard.press('Escape');
    await page.locator('[data-view=history]').click();
    await page.getByRole('radio',{name:'本周',exact:true}).click();
    await page.locator('.daily-series>div').nth(4).waitFor({timeout:5000});
    await save('history');
    await require('./check-monitor.cjs')(page);
    await page.locator('[data-view="logs"]').click();
    await page.waitForFunction(() => document.getElementById('logOutput').textContent.includes('[连接]'));
    await save('logs');
    // 截取已就绪状态，只使用示例接口，避免截图流程触发本机服务安装。
    await page.locator('[data-view="settings"]').click();
    await page.getByText('服务已就绪', { exact: true }).waitFor();
    await page.getByRole('button', {name:'保存设置'}).waitFor();
    savedTheme = 'pure-black';
    await page.evaluate(() => refresh());
    await page.locator('[data-pick-theme=pure-black][aria-pressed=true]').waitFor();
    await page.mouse.move(2,2);
    await save('settings');
    await page.locator('#shortcuts summary').click();
    await page.locator('#key-open kbd').first().waitFor({timeout:5000});
    await page.locator('#shortcuts').evaluate(el=>el.scrollIntoView({block:'center',behavior:'instant'}));
    await page.mouse.move(2,2);
    await save('shortcuts');
    await require('./check-shortcuts.cjs')(page);
    await page.locator('#shortcuts summary').click();
    // 真实悬停到更新开关，让官网大图也能展示文字、开关和高亮层的留白。
    await page.locator('.update-panel .flip.preference').hover();
    await save('settings-update');
    savedTheme = 'system';
    await require('./check-settings.cjs')(page, artifacts);
    // TUN 指南原本展示 Windows；保留对应平台的实际标题栏和关闭系统代理的示例状态。
    platform = 'windows';
    await page.reload();
    await page.waitForFunction(() => document.body.classList.contains('windows'));
    if (await page.locator('#trafficScope').inputValue() !== 'system') throw Error('Windows 默认范围异常');
    await page.locator('[data-view="system"]').click();
    await page.locator('[data-expand="asia"]').click();
    await page.locator('[data-expand="global"]').click();
    await save('system');
    // 按应用实际的最小窗口尺寸检查 Windows 标题栏和各页滚动范围。
    await page.setViewportSize({ width:920, height:640 });
    for (const view of ['dashboard','nodes','system','routing','subscriptions','connections','history','logs','settings']) {
      await page.locator('[data-view="' + view + '"]').click();
      await inspect('compact-' + view);
      await page.screenshot({ path:path.join(artifacts, 'compact-' + view + '.png') });
    }
    for (const theme of ['black', 'pure-black', 'green']) {
      // 从真实入口切换并标记为待保存，避免定时回读把检查中的配色重置成系统主题。
      await page.locator('[data-pick-theme="' + theme + '"]').click();
      for (const view of ['dashboard','nodes','system','routing','subscriptions','connections','history','logs','settings']) {
        await page.locator('[data-view="' + view + '"]').click();
        await inspect(theme + '-' + view);
      }
    }
    await page.locator('[data-view="dashboard"]').click();
    await page.evaluate(() => { document.documentElement.style.fontSize='200%'; });
    await inspect('large-dashboard');
    await page.screenshot({ path:path.join(artifacts,'large-dashboard.png'),fullPage:true });
    await page.setViewportSize({ width:1440, height:1000 });

    await require('./check-rail.cjs')(page);
    await require('./check-controls.cjs')(page);
    const cover = await context.newPage();
    await cover.setViewportSize({ width: 1200, height: 630 });
    await cover.goto(origin + '/PortShunt/');
    // 分享封面是独立宣传图片，嵌入同批次真实前端截图；与产品截图明确分开。
    await cover.setContent(`<!doctype html><html lang="zh-CN"><meta charset="utf-8"><style>*{box-sizing:border-box}body{margin:0;width:1200px;height:630px;background:linear-gradient(120deg,#fff,#d8e9ff);color:#152239;font-family:-apple-system,'PingFang SC',sans-serif;overflow:hidden}.brand{position:absolute;left:56px;top:52px;display:flex;gap:15px;align-items:center;font-size:30px;font-weight:650}.brand img{width:65px;height:65px}h1{position:absolute;top:175px;left:60px;font-size:56px;line-height:1.25;letter-spacing:-2px;margin:0}h1 span{color:#155ada}p{position:absolute;left:62px;top:337px;font-size:20px;line-height:1.8;color:#516078}.meta{position:absolute;left:62px;bottom:45px;font-size:15px;color:#516078}.screen{position:absolute;left:555px;top:104px;width:755px;box-shadow:0 32px 80px #1e477632;border:1px solid #ffffff26;border-radius:16px}.tag{position:absolute;left:560px;top:64px;color:#516078;font-size:13px;letter-spacing:1px}</style><div class="brand"><img src="${origin}/PortShunt/assets/mark.svg">PortShunt</div><h1>一个节点，<br><span>一个端口。</span></h1><p>独立端口 · 系统分流 · TUN<br>让每个环境使用自己的线路。</p><div class="tag">${fixture.version} · 仪表盘 · 示例数据</div><img class="screen" src="${origin}/PortShunt/assets/dashboard.png"><div class="meta">macOS Apple Silicon　 /　 Windows x64</div></html>`);
    await cover.evaluate(() => Promise.all([...document.images].map(img => img.decode())));
    await cover.screenshot({ path: path.join(assets, 'cover.png') });
    await cover.close();

    await page.setViewportSize({ width: 1440, height: 1050 });
    await page.emulateMedia({ colorScheme: 'light' });
    await page.goto(origin + '/PortShunt/');
    await page.evaluate(() => Promise.all([...document.images].map(img => { img.loading = 'eager'; return img.decode(); })));
    await page.screenshot({ path: path.join(artifacts, 'homepage.png'), fullPage: true });
    const checks = [];
    for (const button of await page.locator('#tabs button').all()) {
      await button.click();
      await page.locator('#screen').evaluate(img => img.decode());
      const info = await page.locator('#screen').evaluate(img => ({ file: img.getAttribute('src'), width: img.naturalWidth, height: img.naturalHeight }));
      if (info.width !== 1300 || info.height !== 1000) errors.push(`图库尺寸错误：${info.file}`);
      checks.push(info);
    }
    await page.locator('[data-image="dashboard"]').click();
    await page.locator('#screen').evaluate(img => img.decode());
    await page.locator('.tour').screenshot({ path: path.join(artifacts, 'website-gallery.png') });
    for (const pathname of ['/PortShunt/', '/PortShunt/tun/', '/PortShunt/providers/', '/PortShunt/browser-proxy/', '/PortShunt/en/']) {
      for (const colorScheme of ['light','dark']) {
        await page.emulateMedia({ colorScheme });
        for (const width of [1440, 1024, 768, 390, 375, 320]) {
          await page.setViewportSize({ width, height: 1000 });
          await page.goto(origin + pathname);
          await page.evaluate(() => Promise.all([...document.images].map(img => { img.loading = 'eager'; return img.decode(); })));
          await page.evaluate(() => document.querySelectorAll('details').forEach(el => el.open = true));
          await inspect(pathname + width + colorScheme);
          if (width === 390) {
            const zoom = await page.addStyleTag({content:':root{font-size:200%!important}'});
            await inspect(pathname + 'large-' + colorScheme);
            await zoom.evaluate(el => el.remove());
          }
          if (pathname !== '/PortShunt/') continue;
          await page.screenshot({path:path.join(artifacts, 'home-' + width + '-' + colorScheme + '.png')});
          if (width < 500) {
            await page.locator('#menu').click();
            await page.locator('#links').waitFor();
            await page.keyboard.press('Escape');
            if (await page.locator('#links').isVisible()) errors.push('菜单未收起');
          }
          await page.locator('.stepper button').nth(1).click();
          await page.locator('.choice [role=radio]').last().click({timeout:4000});
          if (await page.locator('#exit').innerText() !== '本机直连') errors.push('出口切换失败');
          await page.locator('.stepper button').last().click();
          if (await page.locator('#via').innerText() !== 'TUN') errors.push('TUN 演示失败');
          await page.locator('#demoTun [role=switch][aria-checked=true]').click({timeout:4000});
          if (await page.locator('#via').innerText() !== '代理组' || await page.locator('#exit').innerText() !== '本机直连')
            errors.push('关闭 TUN 演示时未保留所选出口');
          if (width === 1440 && colorScheme === 'light') {
            await page.locator('#demo').screenshot({path:path.join(artifacts,'demo.png')});
            await page.locator('.actions .glass-primary').click();
            if (!page.url().endsWith('#download')) errors.push('首屏下载入口失效');
          }
        }
      }
    }
    // 双语首屏既要切换图片，也要同步大图链接。横屏打开动画、竖屏减少动态效果。
    for (const lang of ['', 'en/']) {
      for (const [width,height,colorScheme] of [[844,390,'light'],[375,812,'dark']]) {
        await page.setViewportSize({width,height});
        await page.emulateMedia({colorScheme,reducedMotion:width>height?'no-preference':'reduce'});
        await page.goto(origin + '/PortShunt/' + lang);
        const options = page.locator('#previewModes [role=radio]');
        await options.first().waitFor({timeout:4000});
        await inspect('preview-' + lang + width);
        for (const index of [1,2,3,0]) {
          await options.nth(index).click();
          const expected = [colorScheme==='light'?'dashboard':'dashboard-dark','ports','system','dashboard-black'][index];
          await page.waitForFunction(file => {
            const image = document.querySelector('.showcase img');
            return image.complete && image.naturalWidth === 1300 && image.currentSrc.includes('/'+file+'.png')
              && image.closest('a').href === image.currentSrc;
          }, expected, {timeout:4000});
        }
        await page.locator('.actions .glass-primary').click();
        if (!page.url().endsWith('#download')) errors.push('站点下载链接失效 ' + lang);
      }
    }
    // 把 WebGL2 不可用与关闭脚本分开验证，前者仍可通过原生开关操作。
    const plain = await context.newPage();
    plain.on('pageerror', e => errors.push('无 WebGL ' + e.message));
    await plain.addInitScript(() => {
      const get = HTMLCanvasElement.prototype.getContext;
      HTMLCanvasElement.prototype.getContext = function(type,...args) {
        return type === 'webgl2' ? null : get.call(this,type,...args);
      };
    });
    await plain.goto(origin);
    await plain.locator('.scope-picker [role=radio]').first().waitFor({timeout:4000});
    await plain.locator('#serviceButton:enabled').waitFor({timeout:4000});
    await require('./check-rail.cjs')(plain);
    await plain.locator('[data-view=settings]').click();
    await plain.locator('.setting-toggle:has(#allowLan)').click();
    if (!await plain.locator('#allowLan').isChecked()) errors.push('无 WebGL 原生偏好开关失效');
    await require('./check-settings.cjs')(plain, artifacts, true);
    await plain.goto(origin+'/PortShunt/');
    await plain.locator('.stepper button').last().click();
    if (await plain.locator('#via').innerText() !== 'TUN') errors.push('无 WebGL 演示失败');
    await plain.close();
    fs.writeFileSync(path.join(artifacts,'appearance.json'),JSON.stringify(appearances,null,2));
    const hash = file => crypto.createHash('sha256').update(fs.readFileSync(path.join(root, file))).digest('hex');
    const sourceFiles = fs.readdirSync(path.join(root, 'frontend')).filter(f => /\.(html|css|js|svg)$/.test(f));
    fs.writeFileSync(path.join(assets, 'screenshots.json'), JSON.stringify({ version: fixture.version, data: 'isolated-example-fixture', captured, frontend: Object.fromEntries(sourceFiles.map(f => [`frontend/${f}`, hash(`frontend/${f}`)])), images: Object.fromEntries([...captured.map(f => f.file), 'cover.png'].map(f => [f, hash(`docs/assets/${f}`)])) }, null, 2) + '\n');
    fs.writeFileSync(path.join(artifacts, 'checks.json'), JSON.stringify({ captured, gallery: checks, errors, api: [...new Set(requests)] }, null, 2) + '\n');
    if (errors.length) throw Error(errors.join('\n'));
    console.log(`已生成 ${captured.length} 张产品截图及分享封面；图库切换、手机和桌面页面检查通过。`);
  } finally { await browser?.close(); await new Promise(resolve => server.close(resolve)); }
}
main().catch(e => { console.error(e); process.exit(1); });
