'use strict';
// 强制显示有宽度的系统滚动条。Playwright 无头模式默认隐藏滚动条，会掩盖
// 开关画布越界后水平、垂直滚动条互相挤占的问题。所有接口使用本地样本。
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium, webkit } = require('playwright');
const fixture = require('./site-fixture.cjs');
const origin = 'http://127.0.0.1:23456';

async function checkNavIcons(page) {
  // GlassLens 会移除 SVG 的 class 再单独绘制。隔离页面样式后检查每个图元，
  // 可以稳定捕获只在动画几帧中出现的黑色填充，不依赖截图时机和 GPU 速度。
  const broken = await page.locator('.nav-list .nav-item').evaluateAll(buttons => {
    const host = document.body.appendChild(document.createElement('div'));
    const surface = host.attachShadow({mode:'closed'});
    const failures = [];
    for (const button of buttons) {
      const icon = button.querySelector('svg.nav-symbol');
      const color = getComputedStyle(button).color;
      const copy = icon.cloneNode(true);
      copy.removeAttribute('class');
      copy.style.color = color;
      surface.replaceChildren(copy);
      for (const svg of [icon, copy]) {
        for (const shape of svg.children) {
          const style = getComputedStyle(shape);
          if (style.fill !== 'none' || style.stroke !== color) {
            failures.push([button.dataset.view, shape.localName, style.fill, style.stroke, color]);
          }
        }
      }
    }
    host.remove();
    return failures;
  });
  assert.deepEqual(broken, []);
}

async function check(browser, platform, language, native) {
  const example = fixture.media(language);
  const page = await browser.newPage({
    viewport: { width: 1317, height: 808 }, colorScheme: 'dark', reducedMotion: 'no-preference',
  });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  page.setDefaultTimeout(6000);
  if (native) await page.addInitScript(() => {
    const context = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function(type, ...args) {
      return type === 'webgl2' ? null : context.call(this, type, ...args);
    };
  });
  await page.route('**/*', async route => {
    const request = route.request(), url = new URL(request.url()), key = url.pathname;
    if (url.origin !== origin) return route.abort();
    if (key === '/window') return route.fulfill({json:{}});
    if (key.startsWith('/api/')) return route.fulfill({json:example.read(key, request.postDataJSON() || {}, platform)});
    return route.fulfill({path:path.join(__dirname,'../frontend', key === '/' ? 'index.html' : path.basename(key))});
  });
  await page.goto(origin);
  await page.locator('.rail .flip button:enabled').first().waitFor();
  await page.locator('.nav-list .rail-glass').waitFor({state:'attached'});
  await checkNavIcons(page);
  const choose = view => page.locator('[data-view=' + view + ']').click();
  const frames = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  async function fits(width,height) {
    await page.setViewportSize({width,height});
    await frames();
    await page.evaluate(() => Promise.all(document.querySelector('.app-shell').getAnimations().map(a => a.finished)));
    const metrics = await page.evaluate(() => {
      const rail = document.querySelector('.sidebar'), menu = rail.querySelector('.nav-window');
      const spill = el => [el.scrollWidth - el.clientWidth,el.scrollHeight - el.clientHeight];
      const switches = [...rail.querySelectorAll('[role=switch]')].filter(el=>el.offsetWidth);
      const box = rail.getBoundingClientRect();
      return {rail:spill(rail),menu:spill(menu),switches:switches.filter(el => {
        const r = el.getBoundingClientRect();
        return r.left >= box.left && r.right <= box.right && r.bottom <= box.bottom && r.top >= box.top;
      }).length};
    });
    assert.deepEqual(metrics, {rail:[0,0],menu:[0,0],switches:2}, JSON.stringify({platform,language,native,width,height,metrics}));
  }
  await page.click('#toggleRail');
  for (const size of [[1317,808],[920,640],[1024,700],[1280,840],[1440,900]]) await fits(...size);
  await page.reload();
  await page.locator('html.rail-collapsed #serviceButton:enabled').waitFor({state:'attached'});
  await fits(1280,840);
  await checkNavIcons(page);
  await page.click('#toggleRail');
  await fits(1280,840);

  // 验证运动过程中的真实矩阵。任何额外缩放、回弹变形、重复底片都应失败。
  await page.evaluate(() => {
    window.travel = [];
    document.addEventListener('transitionrun', e => {
      if (e.propertyName !== 'transform' || !e.target.matches('.rail-glass,.switcher .tab-face')) return;
      const m = new DOMMatrixReadOnly(getComputedStyle(e.target).transform);
      window.travel.push([e.target.classList[0],m.a,m.d]);
    });
  });
  await choose('subscriptions');
  await page.locator('[data-sub-action=edit]').first().click();
  const tabs = page.locator('#renameDialog .switcher');
  await page.locator('#renameInput').waitFor();
  await page.evaluate(() => Promise.all(document.querySelector('#renameDialog').getAnimations().map(a => a.finished)));
  const initial = await tabs.boundingBox();
  await tabs.getByRole('radio').nth(2).click();
  await page.locator('.ruleWork').waitFor();
  await frames();
  assert.deepEqual(await tabs.boundingBox(),initial);
  await page.waitForFunction(() => ['rail-glass','tab-face'].every(name => window.travel.some(([item]) => item===name)));
  assert.ok(await page.evaluate(() => window.travel.every(([,x,y])=>x===1 && y===1)));
  await page.evaluate(()=>Promise.all(document.getAnimations().filter(a=>a.transitionProperty==='transform').map(a=>a.finished)));
  for(const [face,item] of [['.nav-list .rail-glass','.nav-item.active'],['.switcher .tab-face','.switcher [role=radio][aria-checked=true]']]){
    assert.equal(await page.locator(face).count(),1);
    const rect=await page.locator(face).boundingBox(), expected=await page.locator(item).boundingBox();
    assert.ok(Object.keys(rect).every(key=>Math.abs(rect[key]-expected[key])<1.2), JSON.stringify({rect,expected}));
  }
  await page.keyboard.press('Escape');
  await page.locator('#renameDialog').waitFor({state:'detached'});
  await page.emulateMedia({reducedMotion:'reduce'});
  await frames();
  await page.locator('#nav-subscriptions').focus();
  await page.keyboard.press('End');
  await page.locator('#view-settings.active').waitFor();
  await frames();
  await page.fill('#basePort','21234');
  for (const id of ['networkTitle','dnsTitle','backupTitle','generalTitle','portsTitle','timerTitle']) {
    await page.locator('[data-section='+id+']').click();
    await frames();
    const pos = await page.evaluate(id => {
      const rect = document.getElementById(id).getBoundingClientRect();
      const dir = document.getElementById('settingsIndex');
      return [rect.top >= dir.getBoundingClientRect().bottom - 1,rect.bottom <= innerHeight,
        dir.querySelector('[aria-current]')?.dataset.section];
    }, id);
    assert.deepEqual(pos,[true,true,id],JSON.stringify({platform,language,id,pos}));
  }
  assert.equal(await page.inputValue('#basePort'),'21234');
  await page.locator('.nav-item.active').press('Home');
  await page.click('#editDashboard');
  await page.setViewportSize({width:720,height:390});
  await frames();
  const pane = await page.locator('#dashboardDialog').evaluate(el => {
    const c = getComputedStyle(el), list = document.getElementById('dashboardItems');
    return [c.borderTopWidth,c.borderTopLeftRadius,list.clientHeight < list.scrollHeight,
      document.getElementById('dashboardSave').getBoundingClientRect().bottom <= innerHeight,
      el.getAnimations().length];
  });
  assert.deepEqual(pane,['1px','20px',true,true,0]);
  await page.keyboard.press('Escape');
  await page.locator('#dashboardDialog').waitFor({state:'hidden'});
  assert.equal(await page.evaluate(() => document.activeElement.id),'editDashboard');
  assert.deepEqual(errors,[]);
  console.log('OK',platform,language,native?'native':'glass');
  await page.close();
}

(async () => {
  // macOS 应用使用 WebKit。显式选择引擎，CI 只装 Chrome 时仍能运行同一套断言。
  const browser = process.env.PORTSHUNT_WEBKIT ? await webkit.launch() : await chromium.launch({
    executablePath:fs.existsSync(chromium.executablePath()) ? undefined :
      process.env.PORTSHUNT_BROWSER || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    ignoreDefaultArgs:['--hide-scrollbars'], args:['--disable-features=OverlayScrollbar'],
  });
  try {
    for (const platform of ['macos','windows']) {
      for (const language of ['zh-CN','en']) await check(browser,platform,language,false);
    }
    await check(browser,'windows','zh-CN',true);
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
