'use strict';
// 使用测试数据和独立浏览器上下文，所有访问在发往网络前拦截。
// 实际按屏幕顺序点开关，再核对请求，避免只交换文字却仍指向原来的功能。
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const {chromium,webkit}=require('playwright'),fixture=require('./site-fixture.cjs');
const engine=process.env.PORTSHUNT_WEBKIT?webkit:chromium, origin='http://127.0.0.1:23456';
(async()=>{
  const browser=await engine.launch(engine===chromium && !fs.existsSync(chromium.executablePath())
    ?{executablePath:process.env.PORTSHUNT_BROWSER||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'}:{});
  try {
    const page=await browser.newPage({viewport:{width:1280,height:840},reducedMotion:'reduce',locale:'zh-CN'});
    const state=structuredClone(fixture.response('/api/state',{},'macos')),errors=[],calls=[];
    const rules=Array.from({length:60},(_,i)=>'DOMAIN-SUFFIX,site'+i+'.example,DIRECT');
    rules.push('DOMAIN,ai.example,REJECT','DOMAIN-SUFFIX,openai.example,国内服务','AND,((DOMAIN,x.example),(NETWORK,TCP)),DIRECT','PROCESS-NAME,app,DIRECT');
    state.settings.rules.push({kind:'process',value:'app',action:'drop'},{kind:'domain',value:'jobs.example',action:{group:{source:'personal',id:'group:jobs'}}});
    state.portRules=[];
    state.tun.enabled=false;
    state.display={language:'zh-CN',dashboard:[]};
    state.nodes[0].name='🇹🇼 台湾 01 | 1x TW';
    state.catalog.groups[1].name='✈️ 节点选择';
    state.catalog.groups[2].name='🎬 Netflix';
    state.catalog.groups.push({id:'group:jobs',name:'国内服务',kind:'select',selected:'asia',members:['asia','personal-0']});
    state.subscriptions[0].quota.expire=1;
    state.subscriptions[1].quota.expire=4102444800;
    let conflict=true;
    page.setDefaultTimeout(6000);
    page.on('pageerror',e=>{errors.push(e.message);console.error(e.message)});
    await page.route('**/*',route=>{
      const req=route.request(),url=new URL(req.url()),key=url.pathname,body=req.postDataJSON();
      const send=json=>route.fulfill({json});
      if(url.origin!==origin)return route.abort();
      if(key==='/api/state')return send(state);
      if(key==='/window')return send({});
      if(key.startsWith('/api/')&&body)calls.push([key,body]);
      if(key==='/api/tun'){state.tun.enabled=body.enable;return send({});}
      if(key==='/api/diagnostics/exit'){
        const d=fixture.response(key,body,'macos');
        d.reports[0].country='TW';
        return send(d);
      }
      if(key==='/api/subscriptions/local')return send({imported:1});
      if(key==='/api/rules')return send({rules,source:state.catalog.source});
      if(key==='/api/settings/rules'){
        if(body.ports) state.portRules.push(...body.ports.indices.map(i=>body.rules[i]));
        state.settings.rules=body.rules;
        return send({saved:true,rules:body.rules,portRules:state.portRules});
      }
      if(key==='/api/settings/port-rules'){
        if(conflict){
          conflict=false;
          return route.fulfill({status:400,json:{error:'端口规则已变化，请重新载入后再保存'}});
        }
        state.portRules=body.rules;
        return send({saved:true});
      }
      if(key==='/api/ports/policy')return send({20002:{lan:'inherit',revision:'v1'}});
      if(key==='/api/ports/health')return send({minutes:0,ports:{20001:{id:'personal-0',exitId:'personal-0',listening:true}},scores:{}});
      if(key==='/api/test') {
        const results=state.nodes.filter(n=>n.enabled).map(n=>{
          n.delayMs=-1;
          return {id:n.id,success:false,error:'连接失败'};
        });
        return send({results});
      }
      if(key.startsWith('/api/'))return send(fixture.response(key,body,'macos'));
      return route.fulfill({path:path.join(__dirname,'../frontend',key==='/'?'index.html':path.basename(key))});
    });
    const $=s=>page.locator(s).first(),click=s=>$(s).click(),see=s=>$(s).waitFor();
    const view=name=>click('[data-view='+name+']');
    const match=(s,hasText)=>page.locator(s).filter({hasText}).first().waitFor();
    const shot=async name=>{if(process.env.PORTSHUNT_PREVIEW)await page.screenshot({path:path.join(process.env.PORTSHUNT_PREVIEW,name+'.png')})};
    await page.goto(origin);
    await see('#exitResult .exit-flag[data-code=CN]');
    await see('#overviewFlag[data-code=CN]');
    assert.match(await $('#systemOverview').innerText(),/^台湾 01/);
    assert.equal(await $('#exitResult .exit-region').getAttribute('data-code'),'TW');
    assert.deepEqual(await page.locator('button.nav-item[data-view]').evaluateAll(ns=>ns.slice(0,5).map(n=>n.dataset.view)),['dashboard','system','nodes','routing','subscriptions']);
    for (const enable of [true,false]) {
      await click('.network-option:first-child [role=switch]:visible');
      await see('.network-option:first-child [role=switch][aria-checked='+enable+']:visible:enabled');
      assert.equal(await $('#dashLan').getAttribute('aria-checked'),'false');
    }
    assert.deepEqual(calls.filter(([key])=>['/api/tun','/api/lan'].includes(key)),[['/api/tun',{enable:true}],['/api/tun',{enable:false}]]);
    await view('subscriptions');
    await click('#openLocalFiles');
    await click('#localLoad');
    await match('#localStatus','请先选择主配置');
    await page.keyboard.press('Escape');
    await click('#openLocalFiles');
    const file=(name,text)=>({name,mimeType:'text/plain',buffer:Buffer.from(text)});
    await $('#localYaml').setInputFiles(file('main.yaml','proxies: []'));
    await $('#localAssets').setInputFiles([file('a.txt','a'),file('b.txt','b')]);
    await click('#localLoad');
    await $('#localFiles').waitFor({state:'hidden'});
    assert.deepEqual(calls.find(([k])=>k==='/api/subscriptions/local')[1],{name:'main.yaml',text:'proxies: []',files:{'a.txt':'YQ==','b.txt':'Yg=='}});
    await view('system');
    await click('#openGroupIcons');
    await see('#iconStyles [data-style=B][aria-pressed=true]');
    await shot('palette');
    await click('#iconStyles [data-style=A]');
    await $('#iconScope').selectOption('personal');
    await click('#iconStyles [data-style=C]');
    await $('#iconScope').selectOption('office');
    assert.equal(await $('#iconStyles [aria-pressed=true]').getAttribute('data-style'),'A');
    await click('#closeGroupIcons');
    await page.reload();
    await view('system');
    await see('[data-expand=asia] b .variant-C');
    await see('[data-expand=asia] small .group-flag[data-code=CN]');
    await see('[data-expand="group:jobs"] small .variant-C');
    await click('[data-expand="group:jobs"]');
    await see('[data-member=asia] b .variant-C');
    await shot('icons');
    await page.emulateMedia({colorScheme:'dark'});
    await page.waitForFunction(()=>document.documentElement.dataset.theme==='black');
    await shot('icons-dark');
    const examples=await page.evaluate(()=>['🇭🇰 香港','🫎 未收录','<script>','👍🏽 推荐','☁️ Cloud','Ⓜ️ 微软'].map(v=>groupIcons.label(v,'B')));
    assert.match(examples[0],/data-code="HK"/);
    assert.equal(examples[1],'🫎 未收录');
    assert.equal(examples[2].includes('<script>'),false);
    for(const sample of examples.slice(3))assert.match(sample,/variant-B/);
    await click('#openGroupIcons');
    await $('#iconScope').selectOption('personal');
    await click('#inheritIcons');
    await see('#iconStyles [data-style=A][aria-pressed=true]');
    await click('#closeGroupIcons');
    await view('system');
    await see('[data-expand=asia] b .variant-A');
    await view('nodes');
    await click('#testButton + .press button, #testButton:visible');
    await see('#nodeRows .fix-exit');
    assert.equal(await page.locator('#nodeRows .fix-exit').count(),1);
    await match('#nodeRows','连接失败');
    await click('.fix-exit');
    await match('#portTitle','20001');
    await click('#portCancel');
    assert.deepEqual(await page.evaluate(()=>{
      const n=appState.nodes[0];
      const ok=delayLabel({...n,delayMs:42,firstDelayMs:100});
      appState.advanced={ports:{[n.id]:{selected:'office-1'}}};
      return [ok,delayLabel(n)];
    }),['42 ms','连接失败']);
    await click('#openPortPolicies');
    await see('#policyLan:enabled');
    assert.equal(await $('#policyLan').inputValue(),'local');
    await $('#policyPort').selectOption('20002');
    assert.equal(await $('#policyLan').inputValue(),'inherit');
    await click('#closePolicy');
    await click('#openHealth');
    await see('#healthRows .health-row');
    await click('#healthPrivacy');
    await page.setViewportSize({width:768,height:600});
    await $('#healthMessage').evaluate(n=>n.textContent='长消息'.repeat(60));
    await shot('health');
    assert.ok(await page.evaluate(()=>{
      const bottom=n=>n.getBoundingClientRect().bottom;
      const dialog=document.querySelector('#healthDialog');
      return bottom(dialog)<=innerHeight && bottom(document.querySelector('#healthMessage'))<=bottom(dialog)+1 && bottom(document.querySelector('#healthClear'))<=bottom(dialog);
    }));
    await click('#healthClose');
    await page.setViewportSize({width:1280,height:840});
    await view('routing');
    await match('#importedCount','64 / 64');
    await click('#nextRules');
    await $('#filterRules').fill(' AI ');
    await match('#importedCount','2 / 64');
    assert.deepEqual(await page.locator('#importedRules small').allTextContents(),['61','62']);
    assert.equal(await $('#rulePage').innerText(),'1 / 1');
    await $('#filterRules').fill('absent');
    await see('#importedRules .empty-state');
    await $('#filterRules').fill('ai');
    await click('[data-copy-rule="62"]');
    await see('#ruleRows [data-field=action]');
    assert.equal(await $('#ruleRows [data-field=action]').inputValue(),'proxy');
    const scope=async which=>page.locator('#ruleScopes + .choice [role=radio]:visible, #ruleScopes button:visible').nth(which).click();
    const save=()=>click('#rulesForm [type=submit]');
    await scope(0);
    assert.equal(await $('#ruleTitle').innerText(),'新增自定义规则');
    assert.equal(await page.locator('#copyPortRules').count(),0);
    await click('#addRule');
    const draft=page.locator('#ruleRows .rule-row').last();
    await draft.locator('input').fill('test.example');
    const sync=draft.locator('[data-sync-port]');
    assert.equal(await sync.getAttribute('aria-pressed'),'false');
    await sync.locator('svg').click();
    assert.equal(await sync.getAttribute('aria-pressed'),'true');
    await draft.locator('[data-field=kind]').selectOption('process');
    assert.ok(await sync.isDisabled());
    assert.equal(await sync.getAttribute('aria-pressed'),'false');
    await draft.locator('[data-field=kind]').selectOption('suffix');
    await draft.locator('[data-field=action]').selectOption('direct');
    await sync.click();
    await save();
    await match('#ruleNotice','端口代理有未保存');
    await scope(1);
    assert.equal(await page.locator('#ruleRows option[value=process],#ruleRows [data-sync-port]').count(),0);
    assert.equal(await $('#ruleRows input').inputValue(),'openai.example');
    await save();
    await match('#ruleNotice','已变化');
    await save();
    await match('#ruleNotice','已保存');
    assert.deepEqual(state.portRules.map(r=>r.action),['proxy']);
    assert.deepEqual(calls.filter(([key])=>key==='/api/settings/port-rules').at(-1)[1].previous,[]);
    await scope(0);
    assert.equal(await sync.getAttribute('aria-pressed'),'true');
    await save();
    await click('#confirmCancel');
    assert.ok(!calls.some(([key])=>key==='/api/settings/rules'));
    await shot('rule-edit');
    await save();
    await click('#confirmAction');
    await match('#ruleNotice','已同步到端口代理');
    const change=calls.filter(([key])=>key==='/api/settings/rules').at(-1)[1];
    assert.equal(change.previous.length,4);
    assert.deepEqual(change.ports.indices,[4]);
    assert.equal(change.ports.previous[0].value,'openai.example');
    assert.deepEqual(state.portRules.map(r=>r.action),['proxy','direct']);
    assert.equal(await page.locator('[data-sync-port][aria-pressed=true]').count(),0);
    await save();
    await match('#ruleNotice','适用于系统代理');
    assert.ok(!calls.filter(([key])=>key==='/api/settings/rules').at(-1)[1].ports);
    // 新增区域保存后清空，原有和新规则都进入默认收起的同一列表。
    assert.equal(await page.locator('#ruleRows input').count(),0);
    assert.equal(await page.locator('#savedRuleList').evaluate(el=>el.open),false);
    await click('#savedRuleList summary');
    assert.equal(await page.locator('#savedRuleRows input').count(),5);
    assert.ok(await page.locator('#savedRuleRows [data-sync-port]').nth(2).isDisabled());
    await click('#savedRuleRows [data-move="1"]:enabled');
    assert.equal(await $('#savedRuleRows input').inputValue(),'192.168.0.0/16');
    await page.locator('#savedRuleRows [data-move="-1"]').nth(1).click();
    await click('#savedRuleRows [data-move="0"]');
    await page.evaluate(()=>refresh());
    assert.equal(await $('#savedRuleRows input').inputValue(),'192.168.0.0/16');
    await $('#savedRuleRows input').fill('');
    await click('#savedRuleList summary');
    await save();
    assert.ok(await page.locator('#savedRuleList').evaluate(el=>el.open));
    await $('#savedRuleRows input').fill('10.0.0.0/8');
    await shot('saved-rules');
    for (const width of [920,1024,1280]) {
      await page.setViewportSize({width,height:840});
      assert.ok(await page.locator('#savedRuleRows').evaluate(el=>el.scrollWidth<=el.clientWidth+1));
    }
    await save();
    await match('#ruleNotice','已保存');
    assert.deepEqual(state.settings.rules.map(r=>r.value),['10.0.0.0/8','app','jobs.example','test.example']);
    for (let i=0;i<4;i++) await click('#savedRuleRows [data-move="0"]');
    await save();
    await match('#ruleNotice','已保存');
    assert.equal(state.settings.rules.length,0);
    assert.equal(state.portRules.length,2);
    assert.deepEqual(errors,[]);
    console.log(engine.name(),'· 三套图标与继承、旗帜、开关、附件、测速、策略、健康、规则查找与保存通过');
  } finally { await browser.close(); }
})().catch(e=>{ console.error(e);process.exitCode=1; });
