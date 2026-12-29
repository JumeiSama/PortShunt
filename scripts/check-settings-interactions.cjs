'use strict';

// 设置页的按钮会安装系统服务、清缓存、恢复备份或重启应用。测试只让浏览器
// 访问本地前端文件和内存样本，任何未声明的请求都视为错误，不接触运行中的应用。
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {chromium, webkit} = require('playwright');
const fixture = require('./site-fixture.cjs');
const engine = process.env.PORTSHUNT_WEBKIT ? webkit : chromium;
const origin = 'http://127.0.0.1:24179';
const output = path.resolve(__dirname,'../target/settings-interactions',engine.name());
fs.mkdirSync(output,{recursive:true});

async function check(page) {
  const errors = [], calls = [];
  const state = fixture.response('/api/state',{},'macos');
  state.tun.enabled = false;
  state.systemProxy.nodeId = null;
  state.running = false;
  let installed = false, login = false, automatic = false;
  let pac = {enabled:false, script:''};
  const updates = [];
  const delay = ms => new Promise(done=>setTimeout(done,ms));
  await page.addInitScript(()=>{window.__PORTSHUNT_EDITOR__='test-window-key'});
  page.setDefaultTimeout(6000);
  page.on('pageerror', e=>errors.push(e.message));
  page.on('dialog', async d=>{ errors.push(d.message()); await d.dismiss(); });
  await page.route('**/*', async route=>{
    const request=route.request(), url=new URL(request.url()), key=url.pathname;
    const send=json=>route.fulfill({json});
    if(url.origin!==origin){errors.push(url.origin);return route.abort();}
    if(!key.startsWith('/api/'))return route.fulfill({path:path.resolve(__dirname,'../frontend',key==='/'?'index.html':path.basename(key))});
    const body=request.postDataJSON();
    calls.push([key,body]);
    switch(key){
      case '/api/state':return send(state);
      case '/api/settings/display':state.display=body;return send(body);
      case '/api/settings/hide-on-close':state.settings.hideOnClose=body;return send(body);
      case '/api/settings/restore-system-proxy':state.settings.restoreSystemProxy=body;return send(body);
      case '/api/settings':Object.assign(state.settings,body);return send({});
      case '/api/autostart':login=body.enable??login;return send({enabled:login});
      case '/api/network-service':
        if(body.action!=='status')installed=body.action==='install';
        return send({installed,ready:installed});
      case '/api/interfaces':return send(['en0','en1']);
      case '/api/settings/pac':pac=body||pac;return send(pac);
      case '/api/backup':
        assert.equal(request.headers()['x-portshunt-editor'],'test-window-key');
        if(body.action==='restore' || body.action==='pull')
          return send({count:0,snapshot:'before-test.psbackup',missingGeo:['GEOIP']});
        return send(body.action==='push'?{saved:true}:{name:'test.psbackup'});
      case '/api/monitor':
        if(body.action==='dns')return send({rows:[]});
        if(['dns-flush','fake-flush'].includes(body.action)){
          await delay(220);
          return send({active:true});
        }
        break;
      case '/api/update/preference':
        automatic=body.enabled??automatic;
        return send({enabled:automatic});
      case '/api/update/prepare':{
        const next=updates.shift();
        if(next==='disconnect')return route.abort('failed');
        if(next){await delay(180);return route.fulfill(next);}
        break;
      }
      case '/api/update/install':return route.fulfill({status:400,json:{error:'更新已失效，请重新检查'}});
    }
    try{return await send(fixture.response(key,body,'macos'));}
    catch(e){errors.push(e.message);return route.abort();}
  });
  const first=s=>page.locator(s).first();
  const center=async s=>first(s).evaluate(e=>e.scrollIntoView({block:'center',behavior:'instant'}));
  const click=async s=>{await center(s);await first(s).click();};
  const waitText=(s,text)=>first(s).filter({hasText:text}).waitFor();
  const shot=name=>page.screenshot({path:path.join(output,name+'.png')});
  const actions=key=>calls.filter(([k])=>k==='/api/'+key).map(([,body])=>body);
  const switchRow=id=>'.setting-toggle:has(#'+id+') + .flip';
  const settled=async id=>page.waitForFunction(id=>{
    const field=document.getElementById(id);
    const host=field.closest('.setting-toggle').nextElementSibling;
    const button=host.querySelector('[role=switch]');
    return !field.matches(':disabled') && !button.disabled && button.getAttribute('aria-checked')===String(field.checked);
  },id);
  await page.goto(origin);
  await page.click('#nav-settings');
  await first('#installService:enabled').waitFor();
  await first(switchFor('allowLan')).waitFor();
  assert.equal(await page.locator('#lanRow,#lanAddresses,.lan-copy').count(),0);
  await first('[data-section=generalTitle][aria-current]').waitFor();
  const lanCount=actions('lan').length;
  await page.evaluate(()=>refresh());
  assert.equal(actions('lan').length,lanCount);
  // 保留平滑滚动，记录中途每次下划线变化。连续点击不能让选中态扫过中间各组。
  await page.evaluate(()=>{
    window.marked=[];
    const bar=document.querySelector('#settingsIndex');
    new MutationObserver(()=>window.marked.push(bar.querySelector('[aria-current]')?.dataset.section))
      .observe(bar,{attributes:true,subtree:true,attributeFilter:['aria-current']});
  });
  await page.click('[data-section=backupTitle]');
  await page.waitForFunction(()=>scrollY+innerHeight>=document.documentElement.scrollHeight-1);
  assert.deepEqual(await page.evaluate(()=>[...new Set(window.marked)]),['backupTitle']);
  await page.click('[data-section=networkTitle]');
  await page.click('[data-section=portsTitle]');
  await page.waitForFunction(()=>Math.abs(document.querySelector('[aria-labelledby=portsTitle]').getBoundingClientRect().top-
    document.getElementById('settingsIndex').getBoundingClientRect().bottom-8)<2);
  assert.equal(await page.locator('#view-settings h2:focus').count(),0);
  await shot('ports');
  for(const theme of ['black','pure-black','green','white']){
    await click('[data-pick-theme='+theme+']');
    assert.equal(await page.inputValue('#themeMode'),theme);
  }
  await page.selectOption('#themeMode','system');
  for(const lang of ['en','zh-CN']){
    await page.selectOption('#displayLanguage',lang);
    await page.waitForFunction(lang=>document.documentElement.lang===lang,lang);
  }
  await click('.look-box summary');
  // WebKit 可能缓存 display:none 子树上一次显示时的计算样式。切换真实页面后
  // 逐页取样，既验证了设置生效，也检查离开设置再返回时预览没有被轮询覆盖。
  const shadows=async()=>{
    const result=[];
    for(const view of ['dashboard','system','nodes','subscriptions','routing','connections','history','logs','settings']){
      await page.click('[data-view='+view+']');
      const current=await page.locator('#view-'+view+' :is(.panel,.subscription-card,.route-console,.tile:not(.route-console>.tile)):visible')
        .evaluateAll(cards=>cards.map(el=>getComputedStyle(el).boxShadow));
      assert.ok(current.length,view);
      result.push(...current);
    }
    return result;
  };
  assert.equal(await page.inputValue('#cardShadow'),'45');
  const initial=await shadows();
  assert.ok(initial.length>=10&&initial.every(value=>value!=='none'));
  await page.fill('#cardShadow','0');
  assert.ok((await shadows()).every(value=>value==='none'));
  await page.fill('#cardShadow','100');
  assert.ok((await shadows()).every((value,i)=>value!=='none'&&value!==initial[i]));
  for(const [id,value] of Object.entries({accent:'#136896',fontSize:'16',railBlur:'20',glassLevel:'80'})){
    await page.fill('#'+id,value);
    assert.equal(await page.inputValue('#'+id),value);
  }
  await click('#resetLook');
  assert.equal(await page.inputValue('#fontSize'),'14');
  assert.equal(await page.inputValue('#cardShadow'),'45');
  assert.deepEqual(await shadows(),initial);
  await click('#shortcuts summary');
  await first('#key-open').waitFor();
  const keys=await page.locator('#keyGrid button').evaluateAll(buttons=>buttons.map(b=>b.id));
  assert.equal(keys.length,9);
  for(const id of keys){
    await click('#'+id);
    await first('#keyDialog[open]').waitFor();
    await page.click('#keyCancel');
    await first('#keyDialog').waitFor({state:'hidden'});
  }
  await click('#shortcuts summary');
  for(const [id,value] of Object.entries({basePort:'20003',systemPort:'7901',bypass:'*.example.org\nlocal.test',
    dns:'1.1.1.1',dnsPolicy:'+.example.org=1.1.1.1',fakeFilter:'+.example.org'}))await page.fill('#'+id,value);
  await click('#bypassPills button');
  assert.equal(await page.inputValue('#bypass'),'local.test');
  await click('#tunOptions summary');
  await page.selectOption('#tunStack','gvisor');
  await page.fill('#tunInterface','en0');
  await page.fill('#tunMtu','1480');
  await page.fill('#tunExclusions','192.0.2.0/24');
  await page.selectOption('#refreshMinutes','60');
  await page.selectOption('#testMinutes','15');
  await click('#installService');
  await first('#removeService:visible:enabled').waitFor();
  await click('#removeService');
  await first('#installService:visible:enabled').waitFor();
  assert.deepEqual(actions('network-service').map(b=>b.action),[...Array(5).fill('status'),'install','remove']);
  await click('#pacPanel summary');
  await first('#pacFields:enabled').waitFor();
  // 遍历真实渲染的全部开关，先点轨道，再点标签。每次只能产生一次原生 change，
  // 且按下和松开不应改变轨道或滑块尺寸。模拟后端拒绝的情况另有专项测试。
  const ids=await page.locator('#view-settings .setting-toggle input').evaluateAll(fields=>{
    window.changes={};
    for(const f of fields)f.addEventListener('change',()=>window.changes[f.id]=(window.changes[f.id]||0)+1);
    return fields.map(f=>f.id);
  });
  const size=s=>first(s).evaluate(b=>[b,b.querySelector('.switch-thumb')].flatMap(n=>[n.offsetWidth,n.offsetHeight]));
  for(const id of ids){
    const control=switchFor(id);
    await settled(id);
    const initial=await page.isChecked('#'+id);
    await center(control);
    const before=await size(control);
    await first(control).hover();
    await page.mouse.down();
    assert.deepEqual(await size(control),before,id);
    await page.mouse.up();
    await settled(id);
    assert.equal(await page.isChecked('#'+id),!initial,id+' track');
    await click(switchRow(id)+' label');
    await settled(id);
    assert.equal(await page.isChecked('#'+id),initial,id+' label');
    assert.equal(await page.evaluate(id=>window.changes[id],id),2,id);
    assert.deepEqual(await size(control),before,id);
  }
  console.log('开关与标签',ids.length,ids.join(' '));
  await click(switchFor('tunStrict'));
  await click(switchFor('tunDns'));
  await click('#tunDefaults');
  await settled('tunStrict');
  await settled('tunDns');
  assert.equal(await page.isChecked('#tunStrict'),false);
  assert.equal(await page.isChecked('#tunDns'),true);
  await click('#pacExample');
  assert.match(await page.inputValue('#pacScript'),/FindProxyForURL/);
  await click('#pacDefault');
  assert.equal(await page.inputValue('#pacScript'),'');
  await click('#savePac');
  await waitText('#pacNotice','已保存');
  await page.click('.settings-actions .press button');
  await waitText('#settingsNotice','设置已保存');
  assert.equal(actions('settings').length,1);
  assert.equal(actions('settings')[0].appearance.shadow,45);
  await checkDns(page,{click,center,shot,actions,waitText,first});
  await checkBackup(page,{click,actions,waitText});
  await checkUpdate(page,{click,actions,waitText,updates,first,shot});
  assert.deepEqual(errors,[]);
  console.log(engine.name(),'全部设置分组、开关、表单、DNS、备份和更新交互通过');
}

(async()=>{
  const browser=await engine.launch(engine===webkit||fs.existsSync(chromium.executablePath())?{}:{
    executablePath:process.env.PORTSHUNT_BROWSER||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
  });
  const page=await browser.newPage({viewport:{width:1280,height:840},locale:'zh-CN',reducedMotion:'no-preference'});
  try {await check(page);}
  catch(e){
    await page.screenshot({path:path.join(output,'failure.png')});
    throw e;
  } finally {await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});

// 在按下、等待响应和恢复后量取按钮边界，同时确认反馈未越过容器。
// 仅检查静态截图可能遗漏分隔线压到按钮、键盘焦点被裁掉和抬起时的位移。
async function checkDns(page,{click,center,shot,actions,waitText,first}) {
  const metrics=()=>page.locator('#view-settings .dns-actions button').evaluateAll(buttons=>buttons.map(b=>{
    const r=b.getBoundingClientRect(),panel=b.closest('.panel').getBoundingClientRect();
    const group=b.parentElement;
    const css=getComputedStyle(b);
    return {left:r.left,top:r.top,width:r.width,height:r.height,
      clear:parseFloat(getComputedStyle(group).borderTopWidth)===0 && r.top-group.previousElementSibling.querySelector('[role=switch]').getBoundingClientRect().bottom>=8 &&
        r.bottom+5<=panel.bottom && r.left-5>=panel.left && r.right+5<=panel.right,
      steady:css.transform==='none' && ['none','1'].includes(css.scale)};
  }));
  for(const [width,height] of [[920,640],[1280,840]]){
    await page.setViewportSize({width,height});
    // 等待窗口改变引起的侧栏宽度过渡结束，只测量按键动作造成的变化。
    await page.evaluate(async()=>{
      await new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(done)));
      await Promise.allSettled(document.querySelector('.app-shell').getAnimations().map(a=>a.finished));
    });
    await center('#flushDns');
    const before=await metrics();
    assert.ok(before.every(b=>b.clear&&b.steady),JSON.stringify(before));
    await first('#flushDns').hover();
    await page.mouse.down();
    await page.waitForTimeout(80);
    assert.deepEqual(await metrics(),before);
    await shot('dns-pressed-'+width);
    await page.mouse.up();
    await first('#flushDns[aria-busy=true]').waitFor();
    assert.equal(await page.isDisabled('#flushFake'),true);
    await waitText('#dnsActionNote','已清理 DNS 缓存');
    assert.deepEqual(await metrics(),before);
  }
  // macOS 的 Tab 可能跳过所有非文本控件，使用键盘输入明确激活键盘焦点模式。
  await page.focus('#flushFake');
  await page.keyboard.press('ArrowRight');
  assert.ok(await first('#flushFake').evaluate(el=>el.matches(':focus-visible')&&getComputedStyle(el).outlineStyle!=='none'));
  await page.keyboard.press('Enter');
  await page.click('#confirmCancel');
  const count=()=>actions('monitor').filter(b=>b.action==='fake-flush').length;
  assert.equal(count(),0);
  await click('#flushFake');
  await page.click('#confirmAction');
  await waitText('#dnsActionNote','已清理 Fake-IP 映射');
  assert.equal(count(),1);
  await click('#openDns');
  await first('#view-logs.active #dnsJournal[open]').waitFor();
  await waitText('#dnsRows','请在应用设置开启');
  await page.click('#nav-settings');
  await click(switchFor('dnsLog'));
  await page.click('.settings-actions .press button');
  await waitText('#settingsNotice','设置已保存');
  await click('#openDns');
  await waitText('#dnsRows','等待系统代理规则内核');
  await page.click('#nav-settings');
}

async function checkBackup(page,{click,actions,waitText}){
  await click('#backupTitle');
  await page.fill('#passphrase','test-only-backup');
  await page.fill('#davUrl','https://example.invalid/backup');
  await page.fill('#davUser','sample');
  await page.fill('#davPass','sample');
  await page.setInputFiles('#backupFile',{name:'fixture.psbackup',mimeType:'application/octet-stream',buffer:Buffer.from('sample')});
  // 恢复前的订阅 ID 可能与备份内相同，保持旧草稿仍可保存会导致恢复结果被覆盖。
  await page.evaluate(()=>{
    const notes=document.getElementById('overrides');
    notes.value='DOMAIN,draft.example,REJECT';
    notes.dataset.source='draft';
    notes.dispatchEvent(new Event('input'));
    document.getElementById('saveOverrides').disabled=false;
  });
  for(const action of ['restore','push','pull']){
    const before=actions('backup').length;
    await click('[data-backup='+action+']');
    await page.click('#confirmCancel');
    assert.equal(actions('backup').length,before);
    if(action==='restore')assert.equal(await page.inputValue('#overrides'),'DOMAIN,draft.example,REJECT');
    await click('[data-backup='+action+']');
    await page.click('#confirmAction');
    await page.waitForFunction(()=>!document.querySelector('#passphrase').value);
    if(action==='push')await waitText('#backupStatus','备份已上传');
    else{
      await waitText('#backupStatus','before-test.psbackup');
      await waitText('#backupStatus','下载 GEOIP');
      if(action==='restore')assert.equal(actions('backup').at(-1).data,Buffer.from('sample').toString('base64'));
      assert.equal(await page.inputValue('#backupFile'),'');
      assert.equal(await page.inputValue('#overrides'),'');
      assert.equal(await page.isEnabled('#saveOverrides'),false);
    }
    await page.fill('#passphrase','test-only-backup');
    if(action!=='pull')await page.fill('#davPass','sample');
    assert.equal(actions('backup').at(-1).action,action);
  }
  await click('[data-backup=export]');
  await page.waitForFunction(()=>!document.querySelector('#passphrase').value);
  assert.equal(actions('backup').length,4);
  await click('#backupTitle');
}

async function checkUpdate(page,{click,actions,waitText,updates,first,shot}){
  // 模拟传输中断、空响应、签名失败与重试。只能在后端明确提供票据后展示安装弹窗。
  for(const [reply,message] of [
    ['disconnect','与本机更新服务的连接中断'],
    [{json:{}},'数据不完整'],
    [{status:400,json:{error:'更新包签名验证失败，请重新检查更新'}},'签名验证失败'],
    [{json:{available:false}},'当前已是最新版本'],
  ]){
    updates.push(reply);
    await click('#checkUpdate');
    await waitText('#updateResult',message);
    assert.equal(await page.isEnabled('#checkUpdate'),true);
    assert.equal(await page.isVisible('#updateDialog'),false);
  }
  await shot('update');
  const version='2.0.0', ticket='local-only';
  updates.push({json:{available:true,version,ticket,size:12000}});
  await click('#checkUpdate');
  await first('#checkUpdate:disabled').waitFor();
  await first('#updateDialog[open]').waitFor();
  await page.click('#postpone');
  await click('#checkUpdate');
  assert.equal(actions('update/prepare').length,5);
  assert.ok(actions('update/prepare').every(b=>b.manual));
  assert.equal(actions('update/install').length,0);
  await page.click('#installNow');
  await waitText('#updateResult','更新已失效');
  assert.deepEqual(actions('update/install'),[{version,ticket}]);
  await waitText('#checkUpdate','检查更新');
  updates.push({json:{available:false}});
  await click(switchFor('autoUpdate'));
  await first('#updateResult').filter({hasText:'当前已是最新版本'}).waitFor({timeout:10000});
  assert.deepEqual(actions('update/prepare').at(-1),{manual:false});
  await page.emulateMedia({reducedMotion:'reduce'});
  assert.equal(await first('#flushDns').evaluate(b=>getComputedStyle(b).transitionDuration),'0s');
  assert.equal(await first('.flip.preference .switch-thumb').evaluate(b=>getComputedStyle(b).transitionDuration),'0s');
}

function switchFor(id) {return '.setting-toggle:has(#'+id+') + .flip [role=switch]';}
