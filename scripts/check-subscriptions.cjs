'use strict';
// 仅通过 Playwright 的隔离路由模拟网络。绝不访问用户的真实订阅、剪贴板或代理配置。
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const {chromium} = require('playwright');
const fixture = require('./site-fixture.cjs');

async function check() {
  const browser = await chromium.launch({
    ignoreDefaultArgs:['--hide-scrollbars'],
    executablePath:fs.existsSync(chromium.executablePath()) ? undefined :
      process.env.PORTSHUNT_BROWSER || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
  });
  try {
    const page = await browser.newPage({viewport:{width:920,height:640}, colorScheme:'dark', reducedMotion:'reduce'});
    const errors = [], calls = [];
    const state = fixture.response('/api/state', {}, 'windows');
    state.settings.allowLan = true;
    let addresses = [{interface:'Wi-Fi', ip:'192.168.1.24'}, {interface:'Ethernet', ip:'10.0.0.2'}];
    let resolveRequest;
    const origin = 'http://127.0.0.1:23456';
    page.setDefaultTimeout(6000);
    page.on('pageerror', e => errors.push(e.message));
    page.on('dialog', async dialog => { errors.push(dialog.type()); await dialog.dismiss(); });
    await page.addInitScript(() => Object.defineProperty(navigator, 'clipboard', {value:{
      writeText: async text => { window.testCopy = text; }
    }}));
    await page.route('**/*', async route => {
      const request = route.request(), url = new URL(request.url()), key = url.pathname;
      if (url.origin !== origin) return route.abort();
      if (key === '/window') return route.fulfill({json:{}});
      if (key === '/api/state') return route.fulfill({json:state});
      if (key === '/api/lan') return route.fulfill({json:addresses});
      if (key.startsWith('/api/subscriptions/')) {
        calls.push([key, request.postDataJSON()]);
        return route.fulfill(await new Promise(resolve => { resolveRequest = resolve; }));
      }
      if (key.startsWith('/api/')) return route.fulfill({json:fixture.response(key, request.postDataJSON(), 'windows')});
      const file = key === '/' ? 'index.html' : path.basename(key);
      return route.fulfill({path:path.join(__dirname,'../frontend',file)});
    });
    const respond = async result => {
      assert.ok(resolveRequest);
      resolveRequest(result);
      resolveRequest = null;
    };
    const click = selector => page.locator(selector).click();
    const navigate = view => click('[data-view="' + view + '"]');
    const refresh = () => page.evaluate(() => refresh());
    await page.goto(origin);
    await page.waitForSelector('body.windows');
    await navigate('nodes');
    await page.selectOption('#addressHost','10.0.0.2');
    await page.locator('#nodeRows [data-copy]').first().click();
    assert.match(await page.evaluate(() => window.testCopy), /^10\.0\.0\.2:\d+$/);
    await click('#showLan');
    await click('.lan-copy[data-copy="192.168.1.24"]');
    assert.equal(await page.evaluate(() => window.testCopy),'192.168.1.24');
    assert.equal(await page.locator('#settingsForm.dirty').count(),0);
    await page.evaluate(() => document.querySelector('.app-shell').scrollTo(0,0));
    const width = await page.evaluate(() => innerWidth - document.querySelector('.app-shell').clientWidth);
    assert.equal(width,14);
    const artifacts = path.join(__dirname,'../target/site-preview');
    fs.mkdirSync(artifacts,{recursive:true});
    const capture = name => page.screenshot({path:path.join(artifacts,name+'.png')});
    await capture('windows-scrollbar');
    await page.mouse.move(920-width/2,75);
    await page.mouse.down();
    await page.mouse.move(920-width/2,235,{steps:12});
    await page.mouse.up();
    await page.waitForFunction(() => document.querySelector('.app-shell').scrollTop > 0);
    addresses = [];
    await refresh();
    await page.waitForFunction(() => !document.querySelector('.lan-copy'));
    assert.equal(await page.inputValue('#addressHost'),'127.0.0.1');
    await navigate('subscriptions');
    await page.fill('#subscriptionUrl','https://subscription.example/private');
    await click('.subscription-form .press button');
    await page.waitForFunction(() => document.querySelector('#importStatus').textContent.includes('1 秒'));
    assert.ok(await page.isDisabled('#addSubscription'));
    await capture('windows-import');
    await respond({status:400,json:{error:'订阅下载超时'}});
    await page.waitForSelector('#importStatus[data-state=error]');
    assert.ok(await page.isEnabled('#addSubscription'));
    assert.ok(await page.inputValue('#subscriptionUrl'));
    const retry = page.waitForRequest('**/api/subscriptions/add');
    await click('.subscription-form .press button');
    await retry;
    await respond({json:{imported:6}});
    await page.waitForSelector('#importStatus[data-state=done]');
    const office = '[data-sub-id=office]';
    const updating = page.waitForRequest('**/api/subscriptions/refresh');
    await click(office+'[data-sub-action=refresh]');
    await updating;
    state.subscriptions[1].groupCount++;
    await refresh();
    assert.ok(await page.isDisabled(office+'[data-sub-action=delete]'));
    await page.waitForSelector('.subscription-card .subscription-status[data-state=pending]');
    await respond({json:{updated:6}});
    await page.waitForSelector('.subscription-card .subscription-status[data-state=done]');
    await click('[data-sub-id=personal][data-sub-action=delete]');
    assert.match(await page.innerText('#confirmDetails'), /TUN/);
    await click('#confirmCancel');
    await click(office+'[data-sub-action=delete]');
    await refresh();
    await page.keyboard.press('Escape');
    assert.equal(calls.length,3);
    await click(office+'[data-sub-action=delete]');
    await capture('windows-delete');
    assert.match(await page.innerText('#confirmDetails'), /办公网络.*6 个节点/);
    const deleting = page.waitForRequest('**/api/subscriptions/delete');
    await click('#confirmAction');
    await deleting;
    await refresh();
    assert.deepEqual(calls[3],['/api/subscriptions/delete',{id:'office'}]);
    state.subscriptions = state.subscriptions.filter(s=>s.id !== 'office');
    state.nodes = state.nodes.filter(n=>n.subscriptionId !== 'office');
    await respond({json:{deleted:true}});
    await page.waitForSelector(office,{state:'detached'});
    assert.equal(await page.innerText('#subscriptionCountNav'),'1');
    assert.equal(calls.length,4);
    await click('[data-sub-id=personal][data-sub-action=edit]');
    await page.fill('#editUrl','https://subscription.example/new');
    const replacing = page.waitForRequest('**/api/subscriptions/refresh');
    await click('#renameSave');
    await replacing;
    await page.waitForSelector('#editStatus[data-state=pending]');
    await respond({status:400,json:{error:'订阅地址不可用'}});
    await page.waitForFunction(() => document.querySelector('#renameError').textContent.includes('不可用'));
    assert.ok(await page.isHidden('#editStatus'));
    assert.deepEqual(errors,[]);
    console.log('Windows 滚动条拖动、局域网地址、慢下载、重试、卡片轮询和订阅删除检查通过');
  } finally { await browser.close(); }
}
check().catch(error=>{ console.error(error); process.exitCode=1; });
