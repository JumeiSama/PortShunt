#!/usr/bin/env node
'use strict';
// 直接加载产品的 frontend 文件，通过本地示例 API 截图；不复制页面，不修改截图里的 DOM 布局。
// 示例 API 独立于实际应用，默认拒绝外部请求，确保截图不会访问真实订阅或改变系统代理。
const fs = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const crypto = require('node:crypto');
const sharp = require('sharp');
const { chromium } = require('playwright');
const checkAppearance = require('./check-appearance.cjs');
const fixture = require('./site-fixture.cjs');
const root = path.resolve(__dirname, '..');
const assets = path.join(root, 'docs/assets');
const artifacts = path.join(root, 'target/site-preview');
// 两种语言的成图总计约 10 MB。先在内存中向网站检查提供这批新图片，
// 可以避免某页出错或中途退出时，把旧清单和半批新图片混到工作树。
const generated = new Map();
const mime = { '.html': 'text/html', '.css': 'text/css', '.js': 'text/javascript', '.svg': 'image/svg+xml', '.png': 'image/png' };

// 只优化 PNG 存储，不降低颜色精度，不缩放、裁剪或修补产品画面。
// 重编码后的原始像素必须逐字节一致，否则拒绝写入，防止有损选项意外混入发布流程。
async function savePng(page, file) {
  const original = await page.screenshot({animations:'disabled'});
  const encoded = await sharp(original).png({compressionLevel:9}).toBuffer();
  if (encoded.length < original.length) {
    const pixels = data=>sharp(data).ensureAlpha().raw().toBuffer();
    if (!(await pixels(original)).equals(await pixels(encoded))) throw Error('PNG 像素不一致 ' + file);
  }
  if (generated.has(file)) throw Error('重复生成图片 ' + file);
  generated.set(file,encoded.length<original.length ? encoded : original);
}

async function coverImage(context,origin,language) {
  const english = language === 'en', prefix = english ? 'en-' : '';
  const cover = await context.newPage();
  await cover.setViewportSize({ width: 1200, height: 630 });
  // 分享封面是独立宣传图片，嵌入同批次真实前端截图；与产品截图明确分开。
  await cover.setContent(`<!doctype html><html lang="${language}"><meta charset="utf-8"><style>*{box-sizing:border-box}body{margin:0;width:1200px;height:630px;background:linear-gradient(120deg,#fff,#d8e9ff);color:#152239;font-family:-apple-system,'PingFang SC',sans-serif;overflow:hidden}.brand{position:absolute;left:56px;top:52px;display:flex;gap:15px;align-items:center;font-size:30px;font-weight:650}.brand img{width:65px;height:65px}h1{position:absolute;top:175px;left:60px;font-size:56px;line-height:1.25;letter-spacing:-2px;margin:0}h1 span{color:#155ada}p{position:absolute;left:62px;top:337px;font-size:20px;line-height:1.8;color:#516078}.meta{position:absolute;left:62px;bottom:45px;font-size:15px;line-height:1.65;color:#516078}.screen{position:absolute;left:492px;top:76px;width:652px;box-shadow:0 32px 80px #1e477632;border:1px solid #ffffff26;border-radius:16px}.tag{position:absolute;left:496px;top:44px;color:#516078;font-size:13px;letter-spacing:1px}</style><div class="brand"><img src="${origin}/PortShunt/assets/mark.svg">PortShunt</div><h1>${english ? 'One node.<br><span>One port.</span>' : '一个节点，<br><span>一个端口。</span>'}</h1><p>${english ? 'Fixed ports, system routing and TUN<br>Give each profile its own connection.' : '独立端口 · 系统分流 · TUN<br>让每个环境使用自己的线路。'}</p><div class="tag">${fixture.version} · ${english ? 'Dashboard · Sample data' : '仪表盘 · 示例数据'}</div><img class="screen" src="${origin}/PortShunt/assets/${prefix}dashboard.png"><div class="meta">macOS · Apple Silicon<br>Windows &amp; Linux · x64 + ARM64</div></html>`);
  await cover.evaluate(async () => {
    await Promise.all([...document.images].map(img => img.decode()));
    const screen = document.querySelector('.screen').getBoundingClientRect();
    if (screen.right>innerWidth || screen.bottom>innerHeight ||
        [...document.querySelectorAll('.brand,h1,p,.meta')].some(el=>el.getBoundingClientRect().right > screen.left-15))
      throw Error('分享封面内容超出画面或与预览重叠');
  });
  await savePng(cover, prefix + 'cover.png');
  await cover.close();
}

async function main() {
  fs.mkdirSync(artifacts, { recursive: true });
  const errors = [], requests = [], captured = [], appearances = {};
  // 只监听回环接口。路径检查避免静态预览服务器向上访问其他文件。
  const server = http.createServer((req, res) => {
    const url = new URL(req.url, 'http://localhost');
    const site = url.pathname.startsWith('/PortShunt/');
    const base = path.join(root, site ? 'docs' : 'frontend');
    let relative = site ? url.pathname.slice('/PortShunt/'.length) : url.pathname.slice(1);
    if (site && relative === 'assets/' + path.basename(relative) && generated.has(path.basename(relative))) {
      res.writeHead(200,{'Content-Type':'image/png','Cache-Control':'no-store'});
      res.end(generated.get(path.basename(relative)));
      return;
    }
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
    async function capture(language) {
      const english = language === 'en', prefix = english ? 'en-' : '';
      const example = fixture.media(language);
      const label = (zh,en)=>english ? en : zh;
      // 语言由 API 的 display 偏好切换。浏览器的区域设置只负责本地日期、原生控件等，
      // 分开上下文可确保切换语言时没有上次截图残留的选项、折叠状态或存储值。
      const context = await browser.newContext({ viewport: { width: 1300, height: 1000 }, deviceScaleFactor: 1, locale: label('zh-CN','en-US'), timezoneId: 'Asia/Shanghai', colorScheme: 'light', reducedMotion: 'reduce', serviceWorkers: 'block' });
      let platform = 'macos', savedTheme = 'system';
      await context.route('**/*', async route => {
        const req = route.request(), url = new URL(req.url());
        if (url.origin !== origin) { errors.push(`外部请求：${url.origin}`); return route.abort(); }
        if (url.pathname === '/window') return route.fulfill({ json: { maximized: false, fullscreen: false } });
        if (url.pathname.startsWith('/api/')) {
          requests.push(url.pathname);
          try {
            const body = req.postDataJSON() || {};
            // 截图使用保留域名的虚构节点。通过产品的批量响应接口展示延迟分级，
            // 不访问用户网络，也不对生成后的图片或页面节点直接写入结果。
            if (url.pathname === '/api/diagnostics/delays') {
              const examples=[42,71,86,168,352,527];
              const lines=body.targets.map(({id},index)=>{
                if (!/^personal-[0-5]$/.test(id)) throw Error('未知的测速示例节点');
                const delay=examples[Number(id.at(-1))];
                return JSON.stringify({index,delay,firstDelayMs:delay+136});
              });
              return route.fulfill({contentType:'application/x-ndjson',body:lines.join('\n')+'\n'});
            }
            const result = example.read(url.pathname, body, platform);
            // 模拟用户保存后的外观，定时刷新与首次读取保持一致，避免截图出现未保存提示。
            if (url.pathname === '/api/state') result.settings.theme = savedTheme;
            return route.fulfill({ json: result });
          } catch (e) { errors.push(e.message); console.error(e.message); return route.fulfill({ status: 500, json: { error: e.message } }); }
        }
        return route.continue();
      });
      const page = await context.newPage();
      page.setDefaultTimeout(8000);
      page.on('pageerror', e => errors.push(e.message));
      page.on('response', r => { if (r.status() >= 400) errors.push(`${r.status()} ${r.url()}`); });
      await page.clock.setFixedTime(new Date(fixture.capturedAt));
      await page.goto(origin);
      await page.waitForFunction(v => document.getElementById('sideVersion').textContent === v && document.querySelectorAll('.service-line').length === 8, fixture.version);
      // 图表也调用产品现有绘制函数；仅输入可重复的示例采样，不把虚构测速解释为实测数据。
      await page.evaluate(({data,series}) => {
        // 模拟网卡数据延迟到达，确保它不会抢走系统代理默认范围。
        showTraffic(data);
        if ($('trafficScope').value !== 'system' || !$('usageRanking').textContent.includes('Safari'))
          throw Error('仪表盘默认范围或系统代理应用排行异常');
        historyPoints = [];
        const now = performance.now();
        for (const [i,rates] of series.entries()) {
          const sample = structuredClone(data);
          Object.assign(sample.system,rates);
          showTraffic(sample, now - (series.length-1-i)*1000);
        }
      }, {data:example.traffic,series:example.series});
      async function inspect(name) {
        const report = await page.evaluate(checkAppearance);
        appearances[name] = report;
        if (report.overflow) errors.push('页面横向溢出 ' + name);
        if (report.small.length) errors.push('触控尺寸不足 ' + name + ' ' + report.small.join(','));
        for (const [pair, info] of Object.entries(report.pairs)) {
          if (info.ratio < 4.5) errors.push([name, info.element, pair, info.ratio].join(' '));
        }
      }
      async function snapshot(name) {
        name = prefix + name;
        const expected = platform === 'macos' ? 'macOS · Apple Silicon' : 'Windows · x64';
        if ((await page.locator('#platformLabel').textContent()) !== expected) throw Error('平台信息异常 ' + name);
        // 只查可见文字。下拉菜单中的简体中文选项需要保留，隐藏的表单和模板也不属于当前画面。
        const missing = await page.evaluate(language=>{
          if (document.documentElement.lang !== language) throw Error('客户端语言与预期不一致');
          if (language !== 'en') return [];
          const found = new Set();
          for (const element of document.body.querySelectorAll('*')) {
            if (element.matches('option,optgroup,script,style') || !element.checkVisibility({opacityProperty:true,visibilityProperty:true})) continue;
            for (const child of element.childNodes)
              if (child.nodeType===3 && /[\u3400-\u9fff]/.test(child.data)) found.add(child.data.trim());
            const selected = element.selectedOptions?.[0]?.text;
            if (selected && /[\u3400-\u9fff]/.test(selected)) found.add(selected);
          }
          return [...found];
        },language);
        if (missing.length) {
          const warning = name + ' 中存在未翻译内容 ' + missing.join(' / ');
          console.error(warning); errors.push(warning);
        }
        await inspect(name);
        await page.evaluate(() => Promise.all([...document.images].map(img => img.decode())));
        await savePng(page, name + '.png');
        captured.push({ file: name + '.png', width: 1300, height: 1000, platform, language, version: await page.locator('#sideVersion').innerText() });
        console.log(`已重截 ${name} · ${platform} · ${fixture.version}`);
      }
      async function systemColors(colorScheme) {
        // 由客户端自己的系统主题监听器更新表格、图表和弹窗。等两帧让异步控件跟上，
        // 避免给整张浅色截图套滤镜，或在切换过程中截到两套颜色混用的界面。
        await page.emulateMedia({colorScheme});
        await page.waitForFunction(theme => document.documentElement.dataset.theme === theme,
          colorScheme === 'dark' ? 'black' : 'white');
        await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
      }
      async function save(name, {keepHover=false}={}) {
        if (!keepHover) await page.mouse.move(2,2);
        await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
        await snapshot(name);
        await systemColors('dark');
        await snapshot(name + '-dark');
        await systemColors('light');
      }
      await page.locator('.rail .flip [role=switch]').first().waitFor();
      await systemColors('light');
      await save('dashboard');
      if (!english) {
        // 仓库 README 仍单独介绍客户端的纯黑主题。官网只使用同名的明暗配对。
        savedTheme = 'pure-black';
        await page.evaluate(() => refresh());
        await page.locator('html[data-theme=pure-black] .switch-tile [data-theme=dark]').first().waitFor();
        await snapshot('dashboard-black');
        savedTheme = 'system';
        await page.evaluate(() => refresh());
        await page.emulateMedia({ colorScheme: 'light' });
        await page.waitForFunction(() => document.documentElement.dataset.theme === 'white');
      }
      await page.locator('[data-view="nodes"]').click();
      await page.waitForFunction(() => document.querySelector('[data-meter]')?.textContent.includes(window.psT('活跃')) && document.querySelector('[data-meter] i')?.style.width === '100%');
      if (!english) await save('fixed-ports');
      await page.locator('#openHealth').click();
      await page.locator('#healthRows [data-health-port="20002"]').waitFor();
      await page.locator('#healthChanges:not([open]) summary').click();
      await page.locator('#healthEvents b').waitFor();
      await save('port-health');
      await page.locator('#healthClose').click();
      await page.getByRole('radio', {name:label(/全部节点/,/All nodes/)}).click();
      // 筛出两个订阅已收藏的节点，两行端口均可直接看到，也能检查筛选时跨来源的勾选状态。
      await page.locator('#favoritesOnly').click();
      await page.locator('input.node-select[value="personal-0"]').check();
      await page.locator('input.node-select[value="office-1"]').check();
      await save('ports');
      await page.locator('[data-view="subscriptions"]').click();
      await save('subscriptions');
      // 从订阅卡片打开实际弹窗，和应用使用相同的按页读取路径。导出、保存均不触发。
      await page.locator('[data-sub-id=personal][data-sub-action=edit]').click();
      const dialog = page.locator('#renameDialog');
      await dialog.locator('#renameInput').waitFor();
      if (!english) await save('subscription-info');
      for (const [tab, ready, name] of [
        [label('配置文件','File'), '#subText', 'subscription-file'],
        [label('规则','Rules'), '.ruleWork', 'subscription-rules'],
        [label('代理组','Proxy groups'), '.groupWork', 'subscription-groups'],
      ]) {
        await dialog.getByRole('radio', { name: tab, exact: true }).click();
        await dialog.locator(ready).waitFor();
        if (name === 'subscription-groups') await dialog.locator('button.item').filter({hasText:label('自动选择','Auto select')}).click();
        await save(name);
      }
      await dialog.locator('#renameCancel').click();
      await dialog.waitFor({state:'detached'});
      await page.getByRole('radio', {name:label('资源与检查','Resources & checks')}).click();
      await save('resources');
      await page.locator('[data-view="routing"]').click();
      await page.waitForFunction(() => document.querySelectorAll('#importedRules .asset').length > 0);
      await page.locator('#savedRuleList summary').click();
      await save('rules');
      await page.locator('[data-view="connections"]').click();
      await page.waitForFunction(() => document.querySelectorAll('#connectionRows .connection').length > 0);
      await page.locator('#pauseLive').click();
      await save('connections');
      await page.locator('.live-row').first().click();
      await page.locator('#relatedDns b').waitFor();
      await save('connection-detail');
      await page.keyboard.press('Escape');
      await page.locator('[data-view=history]').click();
      await page.getByRole('radio',{name:label('本周','This week'),exact:true}).click();
      await page.locator('.daily-series>div').nth(4).waitFor({timeout:5000});
      await save('history');
      if (!english) await require('./check-monitor.cjs')(page);
      await page.locator('[data-view="logs"]').click();
      await page.waitForFunction(text => document.getElementById('logOutput').textContent.includes(text),label('[连接]','[mihomo]'));
      await page.locator('#dnsJournal summary').click();
      await page.locator('#dnsJournal').filter({hasText:'dns.example'}).waitFor();
      await save('logs');
      // 截取已就绪状态，只使用示例接口，避免截图流程触发本机服务安装。
      await page.locator('[data-view="settings"]').click();
      await page.getByText(label('服务已就绪','Service ready'), { exact: true }).waitFor();
      await page.getByRole('button', {name:label('保存设置','Save settings')}).waitFor();
      await page.locator('html[data-theme-mode=system]').waitFor();
      await save('settings');
      await page.locator('#shortcuts summary').click();
      await page.locator('#key-open kbd').first().waitFor({timeout:5000});
      await page.locator('#shortcuts').evaluate(el=>el.scrollIntoView({block:'center',behavior:'instant'}));
      await save('shortcuts');
      if (!english) await require('./check-shortcuts.cjs')(page);
      await page.locator('#shortcuts summary').click();
      if (!english) {
        // 快捷键测试会触发临时通知。等通知自然淡出，避免更新页截图混入上一步的反馈。
        await page.waitForFunction(() => {
          const toast = document.getElementById('toast');
          return !toast.classList.contains('show') && getComputedStyle(toast).opacity === '0';
        });
        // 真实悬停到更新开关，让官网大图也能展示文字、开关和高亮层的留白。
        await page.locator('.update-panel .flip.preference').hover();
        await save('settings-update',{keepHover:true});
        await require('./check-settings.cjs')(page, artifacts);
      }
      // 用已配置的共享链路进入编辑页，连同每一跳的检测结果展示。任何写入请求都会被回绝。
      await page.locator('[data-view="system"]').click();
      await page.locator('#openChain').click();
      await page.locator('#rs-owner').selectOption('personal-3');
      await page.locator('#routingStudio [data-do=test]').click();
      await page.locator('#rsPath').filter({hasText:'188 ms'}).waitFor();
      await save('proxy-chain');
      // TUN 指南原本展示 Windows；保留对应平台的实际标题栏和关闭系统代理的示例状态。
      platform = 'windows';
      await page.reload();
      await page.waitForFunction(() => document.body.classList.contains('windows'));
      if (await page.locator('#trafficScope').inputValue() !== 'system') throw Error('Windows 默认范围异常');
      await page.locator('[data-view="system"]').click();
      await page.locator('[data-expand="asia"]').click();
      await page.locator('[data-expand="global"]').click();
      await page.locator('#groupTest + .press button').click();
      await page.locator('[data-owner=global] .probe[data-tone=bad]:enabled').waitFor();
      await save('system');
      await coverImage(context,origin,language);
      if (english) { await context.close(); return; }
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
      // 把 WebGL2 不可用与关闭脚本分开验证，平移开关在无图形加速时仍可操作。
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
      await plain.locator('.rail .flip [role=switch]:enabled >> nth=1').waitFor({timeout:4000});
      await require('./check-rail.cjs')(plain);
      await plain.locator('[data-view=settings]').click();
      await plain.locator('.setting-toggle:has(#allowLan) + .flip [role=switch]').click();
      if (!await plain.locator('#allowLan').isChecked()) errors.push('无 WebGL 偏好开关失效');
      await require('./check-settings.cjs')(plain, artifacts, false);
      await plain.close();
      const checks = await require('./check-site-ui.cjs')({page, origin, artifacts, inspect});
      fs.writeFileSync(path.join(artifacts,'appearance.json'),JSON.stringify(appearances,null,2));
      await context.close();
      return checks;
    }
    await capture('en');
    const checks = await capture('zh-CN');
    fs.writeFileSync(path.join(artifacts, 'checks.json'), JSON.stringify({ captured, gallery: checks, errors, api: [...new Set(requests)] }, null, 2) + '\n');
    if (errors.length) throw Error(errors.join('\n'));
    const hash = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
    const sourceFiles = fs.readdirSync(path.join(root, 'frontend')).filter(f => /\.(html|css|js|svg|png)$/.test(f) || /^locale-.*\.json$/.test(f)).sort();
    const frontend = Object.fromEntries(sourceFiles.map(f => ['frontend/' + f, hash(fs.readFileSync(path.join(root, 'frontend', f)))]));
    const images = Object.fromEntries([...generated].map(([file,bytes])=>[file,hash(bytes)]));
    // 网页里动态切换的每张图都必须来自本次生成，禁止旧文件意外通过尺寸检查。
    for (const file of checks) if (!generated.has(file)) throw Error('预览引用了旧截图 ' + file);
    for (const [file,bytes] of generated) fs.writeFileSync(path.join(assets,file),bytes);
    fs.writeFileSync(path.join(assets, 'screenshots.json'), JSON.stringify({
      version:fixture.version, data:'isolated-example-fixture', captured, frontend, images,
    }, null, 2) + '\n');
    console.log(`已生成 ${captured.length} 张产品截图及分享封面；图库切换、手机和桌面页面检查通过。`);
  } finally { await browser?.close(); await new Promise(resolve => server.close(resolve)); }
}
main().catch(e => { console.error(e); process.exit(1); });
