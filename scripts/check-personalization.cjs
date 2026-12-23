'use strict';
// 由 personalization_live_browser 建立全新的回环服务和临时状态。只放行需要核对
// 持久化、校验和权限的真实接口，第三方检查使用本地测试结果，其余网络均拒绝。
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {chromium} = require('playwright');
const fixture = require('./site-fixture.cjs');
const origin = process.env.PORTSHUNT_PREFS_TEST;
const dir = path.resolve(__dirname,'../target/v1/preferences');
const sizes = [[920,640],[1100,760],[1440,900],[1920,1080]];

async function main() {
  assert.match(origin || '', /^http:\/\/127\.0\.0\.1:\d+$/, 'Use cargo test personalization_live_browser -- --ignored');
  fs.mkdirSync(dir,{recursive:true});
  const browser = await chromium.launch({executablePath:fs.existsSync(chromium.executablePath()) ?
    undefined : process.env.PORTSHUNT_BROWSER || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page = await browser.newPage({viewport:{width:1100,height:760},locale:'zh-CN',reducedMotion:'reduce'});
  page.setDefaultTimeout(7500);
  const calls=[], errors=[];
  const $ = selector=>page.locator(selector).first();
  const click = selector=>$(selector).click();
  const view = name=>click('[data-view='+name+']');
  const ready = selector=>$(selector).waitFor();
  const gone = selector=>$(selector).waitFor({state:'hidden'});
  const sync = ()=>page.evaluate(()=>new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(()=>done()))));
  const state = ()=>page.evaluate(()=>api('/state'));
  const value = selector=>$(selector).inputValue();
  const fill = (selector,text)=>$(selector).fill(text);
  const choose = (selector,v)=>$(selector).selectOption(v);
  const response = key=>page.waitForResponse(r=>new URL(r.url()).pathname==='/api/'+key);
  const fit = async (name,nodes) => {
    for(const [width,height] of sizes) {
      await page.setViewportSize({width,height});
      if(name==="pac" || name==="tun")await $(name==="pac"?"#pacScript":"#tunMtu").evaluate(el=>el.scrollIntoView({block:"center"}));
      await sync();
      const spill = await page.evaluate(nodes=>Array.from(document.querySelectorAll(nodes))
        .filter(el=>el.clientWidth && (el.scrollWidth>el.clientWidth+2 || (el.tagName==='DIALOG' &&
          (el.getBoundingClientRect().bottom>innerHeight+1 || el.getBoundingClientRect().top<-1))))
        .map(el=>[el.id||el.className,el.clientWidth,el.scrollWidth,el.offsetHeight]),nodes);
      if (process.env.PORTSHUNT_PREFS_SHOTS) await page.screenshot({path:path.join(dir,name+'-'+width+'.png'),animations:'disabled'});
      if(spill.length)console.error(await page.evaluate(nodes=>{
        const el=document.querySelector(nodes.split(',')[0]), box=el.getBoundingClientRect();
        return [...el.querySelectorAll('*')].map(n=>[n.id || n.tagName+':'+String(n.className).slice(0,60),n.getBoundingClientRect().right-box.right,n.scrollWidth-n.clientWidth]).filter(row=>row[1]>1 || row[2]>1).slice(0,15)
      },nodes));
      assert.deepEqual(spill,[],name+' '+width+'px '+JSON.stringify(spill));
    }
    await page.setViewportSize({width:1100,height:760});
  };
  await page.addInitScript(([ui,editor])=>{
    window.__PORTSHUNT_UI__=ui;window.__PORTSHUNT_EDITOR__=editor;window.__PORTSHUNT_LOCALE__='en';
    localStorage.setItem('portshunt-auto-exit','off');
  },[process.env.PORTSHUNT_PREFS_UI, process.env.PORTSHUNT_PREFS_EDITOR]);
  page.on('pageerror',e=>{errors.push(e.message);console.error(e.message)});
  await page.route('**/*',async route=>{
    const req=route.request(),url=new URL(req.url()),key=url.pathname;
    if(url.origin!==origin){errors.push('Unexpected remote request');return route.abort();}
    if(key==='/window')return route.fulfill({json:{}});
    if(!key.startsWith('/api/'))return route.fulfill({path:path.join(__dirname,'../frontend',key==='/'?'index.html':path.basename(key))});
    const body=req.postDataJSON();
    calls.push(key);
    if(['/api/state','/api/settings/display','/api/settings/theme','/api/settings','/api/settings/pac','/api/ports/policy',
        '/api/import/preview','/api/subscriptions/share'].includes(key)) return route.continue();
    if(key==='/api/interfaces')return route.fulfill({json:['en0','en1']});
    try{return await route.fulfill({json:fixture.response(key,body)});}
    catch(error){errors.push(error.message);return route.fulfill({status:400,json:{error:'Unexpected API'}});}
  });
  try {
    await page.goto(origin);
    await ready('#importDraft[open]');
    assert.equal(await $('#draftLabel').innerText(),'https://link.example');
    assert.equal(await value('#subscriptionUrl'),'');
    assert.equal((await state()).hasImport,false);
    await click('#draftApply');
    assert.equal(await value('#subscriptionName'),'Demo');
    assert.equal(await value('#subscriptionUrl'),'https://link.example/sub?key=draft-private-example');
    assert(!calls.includes('/api/import') && !calls.includes('/api/subscriptions'));
    await click('[data-share-qr]');
    await ready('#shareQr[open]');
    assert(!calls.includes('/api/subscriptions/share'));
    await click('#shareShow');
    await ready('#qrCanvas');
    const png=Buffer.from(await $('#qrCanvas').evaluate(c=>c.toDataURL().split(',')[1]),'base64');
    assert(png.length>500);
    await page.evaluate(()=>{
      Object.defineProperty(document,'hidden',{value:true,configurable:true});
      document.dispatchEvent(new Event('visibilitychange'));
      delete document.hidden;
    });
    await gone('#shareQr');
    await page.waitForFunction(()=>document.getElementById('qrCanvas').width===0);
    // 取消独立文件按钮后，仍应能把本机生成的二维码粘贴到输入框。
    // 构造仅属于本页的剪贴板事件，避免测试读取或污染用户剪贴板。
    assert.equal(await page.locator('[data-read-qr],#qrFile').count(),0);
    await $('#subscriptionUrl').evaluate((input,bytes)=>{
      const clipboardData=new DataTransfer();
      clipboardData.items.add(new File([Uint8Array.from(bytes)],'test.png',{type:'image/png'}));
      input.dispatchEvent(new ClipboardEvent('paste',{clipboardData,bubbles:true,cancelable:true}));
    },[...png]);
    await ready('#importDraft[open]');
    assert.equal(await $('#draftLabel').innerText(),'https://sub.example');
    assert(await $('#draftOverwrite').isVisible());
    await click('#draftApply');
    assert.equal(await value('#subscriptionUrl'),'https://sub.example/source?token=qr-private-example');
    assert.equal((await state()).subscriptions.length,1);
    // 普通页面即使带桌面请求头，也无法读取二维码、脚本或凭据。
    const unauthorized=await page.evaluate(async()=>Promise.all([
      ['subscriptions/share','sample'],['ports/policy',{action:'list'}],['settings/pac',null],['import/preview',null]
    ].map(async([key,body])=>(await fetch('/api/'+key,{method:'POST',headers:{'Content-Type':'application/json',
      'X-PortShunt-UI':window.__PORTSHUNT_UI__},body:JSON.stringify(body)})).status)));
    assert.deepEqual(unauthorized,[400,400,400,400]);

    await view('dashboard');
    await click('#editDashboard');
    await ready('#dashboardDialog[open]');
    const row = id=>'#dashboardItems [data-item="'+id+'"]';
    const order = ()=>page.locator('#dashboardItems [data-item]').evaluateAll(items=>items.map(i=>i.dataset.item));
    await click(row('routes')+' [data-shift="1"]');
    assert.equal((await order())[0],'monitor');
    await $(row('monitor')).dragTo($(row('routes')));
    assert.equal((await order())[0],'routes');
    for(const id of await order())await $(row(id)+' input').uncheck();
    await click('#dashboardSave');
    assert(await $('#dashboardError').innerText());
    await $(row('services')+' input').check();
    await click('#dashboardSave');
    await gone('#dashboardDialog');
    assert.deepEqual((await state()).display.dashboard,['services']);
    assert(await $('.service-tile #exitScope').isVisible());
    assert(!await $('.quality').isVisible());
    await page.reload();
    await ready('.service-tile #exitScope');
    await fit('only-services','.deck,.service-tile,.topbar');
    assert(await $('.service-tile').evaluate(el=>el.clientWidth>=el.parentElement.clientWidth-3));
    await click('#editDashboard');
    await click('#dashboardDefault');
    await click('#dashboardSave');
    await gone('#dashboardDialog');
    await ready('.quality #exitScope');
    assert.equal((await state()).display.dashboard.length,6);
    await view('settings');
    await choose('#displayLanguage','system');
    await page.waitForFunction(()=>document.documentElement.lang==='en');
    await click('#pacPanel summary');
    await ready('#pacFields:not(:disabled)');
    await click('#pacExample');
    const example=await value('#pacScript');
    assert.match(example,/FindProxyForURL/);
    await click('#pacPanel summary');
    await click('#pacPanel summary');
    assert.equal(await value('#pacScript'),example);
    await fill('#pacScript','invalid');
    const badPac=response('settings/pac');
    await click('#savePac');
    assert.equal((await badPac).status(),400);
    await ready('#pacFields:not(:disabled)');
    await fill('#pacScript',example);
    await $('#pacEnabled').evaluate(el=>el.click());
    const savedPac=response('settings/pac');
    await click('#savePac');
    assert.equal((await savedPac).status(),200);
    await page.waitForFunction(()=>document.getElementById('pacEnabled').checked && !document.getElementById('pacFields').disabled);
    await fit('pac','#pacPanel,#pacFields,#pacForm,.topbar');
    await click('#tunOptions summary');
    await ready('#tunFields:not(:disabled)');
    await choose('#tunStack','gvisor');
    await fill('#tunMtu','1260');
    assert.equal(await $('#tunMtu').evaluate(el=>el.checkValidity()),false);
    await fill('#tunMtu','1420');
    await fill('#tunInterface','en0');
    await fill('#tunExclusions','0.0.0.0/0');
    const save=async()=>{
      const done=response('settings');
      await $('#saveSettings').evaluate(el=>el.click());
      const status=(await done).status();
      await page.waitForFunction(()=>!document.getElementById('saveSettings').disabled);
      return status;
    };
    assert.equal(await save(),400);
    assert.equal(await value('#tunExclusions'),'0.0.0.0/0');
    await fill('#tunExclusions','198.51.100.0/24');
    assert.equal(await save(),200);
    assert.equal((await state()).settings.network.tun.mtu,1420);
    await fit('tun','#tunOptions,#tunFields,.topbar,#view-settings');
    await page.reload();
    await view('settings');
    await click('#pacPanel summary');
    await ready('#pacFields:not(:disabled)');
    assert.equal(await value('#pacScript'),example);
    assert.equal(await value('#tunStack'),'gvisor');
    assert.equal(await value('#displayLanguage'),'system');

    await view('nodes');
    await click('#openPortPolicies');
    await ready('#policyDialog[open] #policyPort:enabled');
    assert.equal(await value('#policyPort'),'20001');
    assert.match(await $('#policyPort').innerText(),/系统代理/);
    await choose('#policyLan','allow');
    await fill('#policyNetworks','0.0.0.0/0');
    await click('#policyAuth');
    await fill('#policyUser','sample-user');
    await fill('#policyPassword','test-password-only');
    await fill('#policyLimit','20');
    await choose('#policyCycle','day');
    await choose('#policyPort','20002');
    await ready('#policyConfirm[open]');
    await click('#keepPolicy');
    assert.equal(await value('#policyPort'),'20001');
    assert.equal(await value('#policyPassword'),'test-password-only');
    await page.keyboard.press('Escape');
    await ready('#policyConfirm[open]');
    await click('#keepPolicy');
    await click('#savePolicy');
    await ready('#policyStatus.delay-bad');
    assert.match(await $('#policyStatus').innerText(),/\/0/);
    await fill('#policyNetworks','192.168.10.0/24');
    await fit('policy-light','#policyDialog,#policyForm,.policy-body,#policyFields,.policy-grid,#policyForm footer');
    await click('#savePolicy');
    await gone('#policyDialog');
    await page.waitForFunction(()=>!document.getElementById('policyPassword').value);
    await click('#toggleTheme');
    await click('#openPortPolicies');
    await ready('#policyDialog[open] #policyPort:enabled');
    assert.equal(await value('#policyPassword'),'');
    assert.equal(await value('#policyUser'),'sample-user');
    assert.equal(await value('#policyNetworks'),'192.168.10.0/24');
    const secretView=JSON.stringify(await state());
    for(const word of ['sample-user','test-password-only','192.168.10.0/24','qr-private-example','draft-private-example','FindProxyForURL'])assert(!secretView.includes(word),word);
    const watch = response('ports/policy');
    await fit('policy-dark','#policyDialog,#policyForm,.policy-body,#policyFields,.policy-grid,#policyForm footer');
    assert.equal((await watch).request().postDataJSON().action,'usage');
    await click('#resetPolicy');
    await click('#confirmPolicy');
    await page.waitForFunction(()=>document.getElementById('policyStatus').textContent.includes('reset'));
    await choose('#policyCycle','manual');
    await click('#savePolicy');
    await ready('#policyConfirm[open]');
    await click('#confirmPolicy');
    await gone('#policyDialog');
    await ready('.manage-port');
    await click('.manage-port');
    await click('#portPolicy');
    await ready('#policyPort:enabled');
    assert.equal(await value('#policyCycle'),'manual');
    await click('#removePolicy');
    await click('#keepPolicy');
    await click('#cancelPolicy');
    assert.deepEqual(errors,[]);
    assert(!calls.includes('/api/tun') && !calls.includes('/api/start') && !calls.includes('/api/system-proxy'));
  } catch(error) {
    await page.screenshot({path:path.join(dir,'failure.png')}).catch(()=>{});
    console.error({errors, last:calls.slice(-8)});
    throw error;
  } finally {await browser.close();}
}
main().catch(error=>{console.error(error);process.exitCode=1;});
