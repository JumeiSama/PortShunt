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
    const wifi={interface:'WLAN 2',ip:'192.168.1.24'}, wired={interface:'Ethernet',ip:'10.0.0.2'};
    const vm={interface:'VMware Network Adapter VMnet1',ip:'192.168.45.1',manualOnly:true};
    let addresses = [wifi,wired,vm], exported;
    let resolveRequest;
    const preferences = [];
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
      if (key === '/api/ports/export') {
        exported=request.postDataJSON();
        return route.fulfill({json:{path:'example.txt'}});
      }
      if (key === '/api/import') {
        assert.equal(request.postDataJSON().links,'proxies: []');
        return route.fulfill({json:{imported:0}});
      }
      if (key === '/api/settings') {
        preferences.push(request.postDataJSON());
        return route.fulfill(await new Promise(resolve => { resolveRequest = resolve; }));
      }
      if (key.startsWith('/api/subscriptions/')) {
        calls.push([key, request.postDataJSON()]);
        return route.fulfill(await new Promise(resolve => { resolveRequest = resolve; }));
      }
      if (key.startsWith('/api/')) return route.fulfill({json:fixture.response(key, request.postDataJSON(), 'windows')});
      const file = key === '/' ? 'index.html' : path.basename(key);
      return route.fulfill({path:path.join(__dirname,'../frontend',file)});
    });
    // 浏览器发出 request 事件可能早于 Playwright 的路由处理，等待模拟服务器接收请求。
    const received = async () => {
      for (let i=0; !resolveRequest && i<200; ++i) await new Promise(resolve => setTimeout(resolve, 10));
      assert.ok(resolveRequest);
    };
    const respond = async result => {
      await received();
      resolveRequest(result);
      resolveRequest = null;
    };
    const click = selector => page.locator(selector).click();
    const navigate = view => click('[data-view="' + view + '"]');
    const refresh = () => page.evaluate(() => refresh());
    await page.goto(origin);
    await page.waitForSelector('body.windows');
    await navigate('nodes');
    assert.equal(await page.locator('#addressPicker,#addressHost').count(),0);
    await page.locator('#nodeRows [data-copy]').first().click();
    assert.match(await page.evaluate(() => window.testCopy), /^127\.0\.0\.1:\d+$/);
    await click('#exportPorts');
    await click('#portExportSave');
    await page.waitForFunction(()=>$('toast').textContent.includes('example.txt'));
    assert.equal(exported.host,'127.0.0.1');
    assert.equal(await page.locator('#showLan,#view-nodes #importDetails,#view-nodes #importLinks').count(),0);
    await navigate('dashboard');
    await page.locator('#view-dashboard.active #dashIp[data-copy="192.168.1.24:7890"]').click();
    assert.equal(await page.evaluate(() => window.testCopy),'192.168.1.24:7890');
    // 两块网卡都还在，单纯保留旧 select.value 会导致接上网线后仍显示 Wi-Fi。
    const pollLan=async list=>{
      addresses=list;
      await page.waitForFunction(()=>!readingLan);
      await page.evaluate(()=>refreshLan());
    };
    await pollLan([wired,wifi,vm]);
    assert.equal(await page.inputValue('#dashNetwork'),wired.ip);
    assert.equal(await page.getAttribute('#dashIp','data-copy'),wired.ip+':7890');
    await page.selectOption('#dashNetwork',vm.ip);
    await pollLan([wired,wifi,vm]);
    assert.equal(await page.inputValue('#dashNetwork'),vm.ip);
    await pollLan([wifi,vm]);
    assert.equal(await page.inputValue('#dashNetwork'),wifi.ip);
    await pollLan([vm]);
    assert.equal(await page.inputValue('#dashNetwork'),'');
    assert.ok(await page.isDisabled('#dashIp') && await page.isDisabled('#dashLan'));
    await page.selectOption('#dashNetwork',vm.ip);
    assert.equal(await page.getAttribute('#dashIp','data-copy'),vm.ip+':7890');
    assert.equal(await page.locator('#lanRow,#lanAddresses,.lan-copy').count(),0);
    assert.equal(await page.locator('#settingsForm.dirty').count(),0);
    await navigate('settings');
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
    await navigate('nodes');
    await refresh();
    assert.equal(await page.locator('#addressPicker,#addressHost').count(),0);
    await navigate('subscriptions');
    assert.equal(await page.inputValue('#subscriptionRoute'),'direct');
    await click('#openNodeImport');
    await page.fill('#importLinks','proxies: []');
    await click('#importButton');
    await page.locator('#nodeImport').waitFor({state:'hidden'});
    assert.equal(await page.inputValue('#importLinks'),'');
    await page.hover('#routeHelp');
    assert.match(await page.innerText('#actionHint'),/首次安装/);
    await page.fill('#subscriptionUrl','https://subscription.example/private');
    await click('.subscription-form .press button');
    await page.waitForFunction(() => document.querySelector('#importStatus').textContent.includes('1 秒'));
    assert.ok(await page.isDisabled('#addSubscription'));
    assert.equal(calls[0][1].downloadRoute,'direct');
    assert.ok(await page.isDisabled('#subscriptionRoute'));
    await capture('windows-import');
    await respond({status:400,json:{error:'订阅下载超时'}});
    await page.waitForSelector('#importStatus[data-state=error]');
    assert.ok(await page.isEnabled('#addSubscription'));
    assert.ok(await page.inputValue('#subscriptionUrl'));
    await page.selectOption('#subscriptionRoute','proxy');
    await page.hover('#routeHelp');
    assert.match(await page.innerText('#actionHint'), /不会改用直连/);
    const retry = page.waitForRequest('**/api/subscriptions/add');
    await click('.subscription-form .press button');
    await retry;
    await received();
    assert.equal(calls[1][1].downloadRoute,'proxy');
    state.subscriptions[0].missingGeo = ['GEOIP'];
    await respond({json:{imported:6,missingGeo:['GEOIP']}});
    await page.waitForSelector('#importStatus[data-state=done]');
    await page.waitForFunction(() => document.querySelector('#subscriptionCards').textContent.includes('下载 GEOIP'));
    state.subscriptions[0].missingGeo = [];
    await refresh();
    assert.doesNotMatch(await page.innerText('#subscriptionCards'), /下载 GEOIP/);
    assert.equal(await page.inputValue('#subscriptionRoute'),'direct');
    assert.doesNotMatch(await page.innerText('#subscriptionCards'), /仅用代理|跟随系统/);
    assert.match(await page.innerText('#subscriptionCards'), /personal.example · 更新于 \d{4}-/);
    const office = '[data-sub-id=office]';
    const updating = page.waitForRequest('**/api/subscriptions/refresh');
    await click(office+'[data-sub-action=refresh]');
    await updating;
    state.subscriptions[1].groupCount++;
    await refresh();
    assert.ok(await page.isDisabled(office+'[data-sub-action=delete]'));
    await page.waitForSelector('.subscription-card .subscription-status[data-state=pending]');
    await respond({json:{updated:6}});
    await page.waitForSelector('.subscription-card .subscription-status',{state:'detached'});
    await refresh();
    assert.equal(await page.locator('.subscription-card .subscription-status').count(),0);
    assert.doesNotMatch(await page.innerText('#subscriptionCards'),/已更新 \d+ 个节点/);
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
    assert.equal(await page.innerText('#editRoute [aria-pressed=true]'),'直连');
    await page.getByRole('button',{name:'仅用代理',exact:true}).click();
    await page.getByRole('button',{name:'更换链接'}).click();
    await page.fill('#editUrl','https://subscription.example/new');
    const replacing = page.waitForRequest('**/api/subscriptions/refresh');
    await click('#renameSave');
    await replacing;
    await received();
    assert.equal(calls[4][1].downloadRoute,'proxy');
    await page.waitForSelector('#editStatus[data-state=pending]');
    await respond({status:400,json:{error:'订阅地址不可用'}});
    await page.waitForFunction(() => document.querySelector('#renameError').textContent.includes('不可用'));
    assert.ok(await page.isHidden('#editStatus'));
    await page.fill('#editUrl','');
    assert.equal(await page.innerText('#editRoute [aria-pressed=true]'),'仅用代理');
    await capture('windows-edit-route');
    // 不更换链接时只存新路线，无需先通过旧路线下载成功。
    await click('#renameSave');
    await received();
    assert.deepEqual(calls[5],['/api/subscriptions/rename',{id:'personal',name:'个人网络',downloadRoute:'proxy'}]);
    state.subscriptions[0].downloadRoute='proxy';
    await respond({json:{saved:true}});
    await page.waitForFunction(()=>appState.subscriptions[0].downloadRoute==='proxy' && !document.querySelector('#renameSave'));
    await click('[data-sub-id=personal][data-sub-action=edit]');
    assert.equal(await page.innerText('#editRoute [aria-pressed=true]'),'仅用代理');
    await click('#renameCancel');
    state.subscriptions[0].local=true;
    await refresh();
    await click('[data-sub-id=personal][data-sub-action=edit]');
    assert.ok(await page.isHidden('#editRoute'));
    await click('#renameCancel');
    await navigate('settings');
    // 慢保存时再次编辑，旧请求回包前允许提交新版，后端只能依次收到两份明确提交的快照。
    const save = '.settings-actions .press button';
    const submit = async () => {
      const sent = page.waitForRequest('**/api/settings');
      await click(save);
      await sent;
      await received();
      await page.waitForSelector(save + ':disabled');
      assert.doesNotMatch(await page.innerText('#settingsNotice'), /未保存/);
    };
    await page.fill('#basePort','22001');
    await submit();
    await page.fill('#basePort','22002');
    await page.waitForSelector(save + ':enabled');
    assert.match(await page.innerText('#settingsNotice'), /未保存/);
    await click(save);
    await page.waitForSelector(save + ':disabled');
    assert.equal(preferences.length,1);
    const second = page.waitForRequest('**/api/settings');
    Object.assign(state.settings,preferences[0]);
    await respond({json:{saved:true}});
    await second;
    await received();
    assert.deepEqual(preferences.map(p => p.basePort),[22001,22002]);
    assert.ok(preferences.every(p => !('rules' in p)));
    await page.fill('#basePort','22003');
    Object.assign(state.settings,preferences[1]);
    await respond({json:{saved:true}});
    await refresh();
    assert.equal(await page.inputValue('#basePort'),'22003');
    await submit();
    await respond({status:400,json:{error:'校验失败'}});
    await page.waitForSelector(save + ':enabled');
    assert.equal(await page.inputValue('#basePort'),'22003');
    await submit();
    Object.assign(state.settings, preferences.at(-1));
    await respond({json:{saved:true}});
    await page.waitForSelector(save + ':enabled');
    assert.equal(await page.innerText('#settingsNotice'),'设置已保存');
    assert.equal(await page.locator('#settingsForm.dirty').count(),0);
    assert.deepEqual(errors,[]);
    console.log('Windows 滚动条拖动、局域网地址、慢下载、地理库补齐、卡片轮询、订阅删除和并发保存重试检查通过');
  } finally { await browser.close(); }
}
check().catch(error=>{ console.error(error); process.exitCode=1; });
