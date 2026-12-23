'use strict';
// 所有外部请求在浏览器层拦截。默认使用离线样例，也可由 Rust 集成测试提供仅在本次
// 测试中创建的回环 API 和进程密钥，验证同一套交互与真实编译、保存、重载的契约。
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require('playwright');
const fixture = require('./site-fixture.cjs');

(async () => {
  const live = process.env.PORTSHUNT_ROUTING_TEST;
  if (live) assert.match(live,/^http:\/\/127\.0\.0\.1:\d+$/);
  const origin = live || 'http://127.0.0.1:23456';
  const browser = await chromium.launch({
    executablePath: fs.existsSync(chromium.executablePath()) ? undefined
      : process.env.PORTSHUNT_BROWSER || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  });
  const page = await browser.newPage({viewport:{width:1150,height:800},reducedMotion:'reduce'});
  const errors=[], calls=[];
  const state=fixture.response('/api/state');
  state.settings.theme='white';
  state.nodes.push({...state.nodes[0],id:'manual-0',subscriptionId:null,enabled:false,listening:false,localPort:0});
  for(let i=1;i<501;i++)state.nodes.push({...state.nodes.at(-1),id:'manual-'+i,name:'同名区域 / 节点 '+i});
  const plans={revision:'',links:{},ports:{},profiles:[],broken:{},blocked:{}};
  state.advanced=plans;
  page.on('pageerror',e=>{errors.push(e.message);console.error(e.message);});
  page.setDefaultTimeout(8000);
  if (live) await page.addInitScript(([ui,editor])=>{
    window.__PORTSHUNT_UI__=ui;
    window.__PORTSHUNT_EDITOR__=editor;
  },[process.env.PORTSHUNT_ROUTING_KEY,process.env.PORTSHUNT_ROUTING_EDITOR]);
  const write = body => {
    if (body.action==='save') {
      const p=body.profile;
      plans.profiles=plans.profiles.filter(item=>item.id!==p.id).concat([p]);
      if(body.activate){
        const groups=p.groups.map(g=>({...g,selected:g.members[0]||'personal-0',members:[...g.members,'personal-0','office-0']}));
        groups.unshift({id:'default',kind:'select',name:'默认出口',members:groups.map(g=>g.id),selected:groups[0].id});
        state.catalog={source:p.id,mode:'rule',groups,rules:p.rules.length};
      }
    } else if(body.action==='remove') {
      plans.profiles=plans.profiles.filter(item=>item.id!==body.id);
      state.catalog=fixture.response('/api/state').catalog;
    } else if(body.action==='route'){
      const r=body.route;
      if(r.fixed) plans.ports[r.owner]={via:r.via,candidates:r.candidates,selected:null};
      else plans.links[r.owner]=r.via;
    }
    plans.revision=String(calls.length);
  };
  await page.route('**/*', async route=>{
    const request=route.request(), url=new URL(request.url()), key=url.pathname;
    if(url.origin!==origin)return route.abort();
    const send=json=>route.fulfill({json});
    if(key==='/window')return send({});
    if(key.startsWith('/api/')){
      const body=request.postDataJSON();
      if(key==='/api/advanced'){
        calls.push(body);
        // UI 测速只检查提交的链路与结果归属，实际拨号由单元测试的双层本机隧道覆盖。
        if(body.action==='test') return send(body.through
          ? {delays:{[body.through]:null},firstDelays:{[body.through]:146}}
          : {delays:{[body.route.owner]:56,[body.route.via]:25},firstDelays:{[body.route.owner]:200,[body.route.via]:145}});
        if(live)return route.continue();
        if(body.action==='list')return send(plans);
        if(body.action==='preview') {
          if(body.profile.groups[0].include==='(')return route.fulfill({status:400,json:{error:'正则表达式无效'}});
          return send({groups:body.profile.groups.map(g=>({id:g.id,count:3,sample:['personal-0','office-0','manual-0']})),rules:body.profile.rules.length,broken:0});
        }
        write(body);
        return send({saved:true});
      }
      if(live && ['/api/state','/api/rules','/api/subscriptions/document','/api/settings/rules','/api/settings/port-rules'].includes(key))return route.continue();
      if(key==='/api/state')return send(state);
      if(key==='/api/rules' && plans.profiles.length) return send({source:state.catalog.source,custom:true,rules:['DOMAIN-SUFFIX,example.org,低抖动']});
      return send(fixture.response(key, body));
    }
    return route.fulfill({path:path.join(__dirname,'../frontend',key==='/'?'index.html':path.basename(key))});
  });
  const field=id=>page.locator('#'+id);
  const action=name=>page.locator('#routingStudio [data-do="'+name+'"]');
  const shot=async name=>{
    if(!process.env.PORTSHUNT_ROUTING_SCREENSHOTS)return;
    fs.mkdirSync(path.join(__dirname,'../target'),{recursive:true});
    await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(()=>resolve()))));
    await page.screenshot({path:path.join(__dirname,'../target/routing-'+name+'.png')});
  };
  async function checkWidths(name) {
    for(const [width,height] of [[1280,820],[920,640],[768,600]]){
      await page.setViewportSize({width,height});
      const overflow=await page.locator('#routingStudio,#routingContent,#routingTools,.rs-body,#routingStudio footer').evaluateAll(nodes=>
        nodes.filter(n=>n.scrollWidth>n.clientWidth+2).map(n=>[n.id||n.className,n.scrollWidth,n.clientWidth]));
      assert.deepEqual(overflow,[],name+' '+width+'px '+JSON.stringify(overflow));
      if(width!==920)await shot(name+'-'+width);
    }
  }
  try {
    await page.goto(origin);
    await page.locator('[data-view=system]').click();
    await field('openComposite').click();
    await field('routeName').fill('办公 · 低延迟');
    await field('rsGroupName').fill('低抖动');
    await field('rsGroupKind').selectOption('smart');
    await page.locator('[data-source-id=office]').check();
    await field('rsRegion').selectOption('HK');
    const hk=await field('rsInclude').inputValue();
    assert.ok(hk.includes('香港') && hk.includes('🇭🇰') && hk.includes('HKG'));
    await field('rsMatches').filter({hasText:'个成员'}).waitFor();
    if(live) assert.match(await field('rsMatches').innerText(),/香港/);
    await field('rsInclude').fill('(');
    await field('routingStatus').filter({hasText:'正则'}).waitFor();
    await field('rsInclude').fill('香港|东京');
    await field('rsExclude').fill('试用');
    assert.equal(await field('rsRegion').inputValue(),'custom');
    await field('rsRegion').selectOption('US');
    await field('routingKeep').click();
    // 原生 dialog 的 close 事件异步触发，等处理函数提交决定再继续下一次操作。
    await page.waitForFunction(()=>document.getElementById('rsRegion').value==='custom');
    assert.equal(await field('rsInclude').inputValue(),'香港|东京');
    await field('rsRegion').selectOption('JP');
    await field('routingDiscard').click();
    await page.waitForFunction(()=>document.getElementById('rsInclude').value.includes('Osaka'));
    assert.match(await field('rsInclude').inputValue(),/Osaka/);
    assert.equal(await field('rsExclude').inputValue(),'试用');
    await field('rsRegion').selectOption('');
    assert.equal(await field('rsInclude').inputValue(),'');
    await field('rsInclude').fill('香港|东京');
    await field('rsSearch').fill('节点 500');
    await page.locator('[data-member-id="manual-500"]').check();
    await field('rsSearch').fill('');
    assert.equal(await page.locator('#rsOptions input').count(),48);
    await field('rsMatches').filter({hasText:'个成员'}).waitFor();
    await checkWidths('profile');
    await action('add-group').click();
    await field('rsGroupName').fill('手动优先');
    await page.locator('.rs-chips [data-member-id]').first().check();
    await action('group-up').click();
    await action('rules').click();
    await action('add-rule').click();
    await page.locator('.rs-rule input').fill('example.org');
    await page.locator('.rs-rule [data-field=action]').selectOption({label:'低抖动'});
    await checkWidths('rules');
    await action('activate').click();
    await field('routingStudio').waitFor({state:'hidden'});
    const payload=calls.find(c=>c.action==='save').profile;
    assert.deepEqual(payload.groups[1].members,['manual-500']);
    assert.deepEqual(payload.groups[1].sources,['personal','office']);
    assert.deepEqual(payload.rules[0].action.group,{source:payload.id,id:payload.groups[1].id});
    await page.waitForFunction(id=>document.getElementById('systemSource').value===id,payload.id);
    assert.equal(await page.locator('#nodeSource option[value^="custom:"]').count(),0);
    await field('openComposite').click();
    await field('routeName').fill('不要保存');
    await page.keyboard.press('Escape');
    await field('routingKeep').click();
    assert.equal(await field('routeName').inputValue(),'不要保存');
    await action('cancel').click();
    await field('routingDiscard').click();
    await field('openChain').click();
    await field('rs-owner').selectOption('personal-0');
    await field('rs-via').selectOption('office-0');
    await action('probe').first().click();
    assert.equal(calls.at(-1).through,'office-0');
    await page.locator('#rsPath').filter({hasText:'仅首连'}).waitFor();
    assert.equal(await action('probe').first().getAttribute('title'),'首连 146 ms');
    assert.doesNotMatch(await field('routingStatus').innerText(),/测试失败/);
    await action('test').click();
    await page.locator('#rsPath').filter({hasText:'56 ms'}).waitFor();
    await checkWidths('chain');
    await action('save').click();
    await field('routingStudio').waitFor({state:'hidden'});
    if(live && process.env.PORTSHUNT_ROUTING_EDITOR){
      // 使用实际的回环 API 串起跨订阅自定义组、独立中转和只读配置预览。
      // 页面必须展示刚刚保存的规则及前置引用，同时隐藏样例节点的真实地址。
      await field('previewEffective').click();
      await field('effectiveYaml').waitFor();
      const yaml=await field('effectiveYaml').inputValue();
      assert.match(yaml,/DOMAIN-SUFFIX,example\.org,/);
      assert.match(yaml,/dialer-proxy: sys-/);
      assert.doesNotMatch(yaml,/server:\s*127\.0\.0\.1/);
      assert.equal(await page.locator('#renameSave').count(),0);
      await page.getByRole('button',{name:'关闭预览',exact:true}).click();
      await field('renameDialog').waitFor({state:'detached'});
    }
    await field('openChain').click();
    await field('rs-owner').selectOption('office-0');
    await field('rs-via').selectOption('personal-0');
    assert.ok(await action('save').isDisabled());
    assert.ok(await action('test').isDisabled());
    await action('cancel').click();
    await field('routingDiscard').click();
    await page.locator('[data-view=nodes]').click();
    assert.equal(await page.locator('[data-scope=selected]').getAttribute('aria-pressed'),'true');
    await page.locator('#view-nodes [data-manage="20001"]').click();
    await field('portNote').fill('另存备注');
    await field('portRoute').click();
    assert.equal(await field('rsAuto').isChecked(),false);
    await field('rsAuto').check();
    assert.ok(await action('save').isDisabled());
    await page.locator('[data-member-id="office-1"]').check();
    await field('rs-via').selectOption('manual-0');
    await field('rsTestId').selectOption('office-1');
    await page.evaluate(()=>document.documentElement.dataset.theme='black');
    await checkWidths('fixed');
    await action('save').click();
    await field('routingStudio').waitFor({state:'hidden'});
    assert.equal(await field('portNote').inputValue(),'另存备注');
    const fixed=calls.filter(c=>c.action==='route').at(-1).route;
    assert.deepEqual(fixed,{owner:'personal-0',fixed:true,via:'manual-0',candidates:['office-1'],reset:false,expectedPort:20001,expectedExit:'personal-0'});
    await field('portCancel').click();
    await page.locator('[data-view=routing]').click();
    await field('editCompositeRules').click();
    assert.equal(await page.locator('.rs-rule input').inputValue(),'example.org');
    await action('delete').click();await field('routingDiscard').click();
    await field('routingStudio').waitFor({state:'hidden'});
    if (live) {
      // 在 Rust 测试创建的随机回环服务上走一次真实提交，避免模拟响应与
      // serde 请求格式各自正确，连在一起却无法提交。该实例不接管系统网络。
      const add = async (value,action) => {
        await field('addRule').click();
        const row=page.locator('#ruleRows .rule-row').last();
        await row.locator('input').fill(value);
        await row.locator('[data-field=action]').selectOption(action);
        return row;
      };
      const submit = async () => {
        const done=page.waitForResponse(r=>r.url()===origin+'/api/settings/rules');
        await page.click('#rulesForm [type=submit]');
        const response=await done;
        assert.ok(response.ok(),await response.text());
        await page.waitForFunction(()=>!savingRules);
      };
      await add('first.example','drop');
      const sync=await add('second.example','reject');
      await sync.locator('[data-sync-port]').click();
      await sync.locator('[data-move="-1"]').click();
      await submit();
      const read=()=>page.evaluate(async()=>{
        const state=await api('/state');
        return [state.settings.rules,state.portRules].map(rows=>rows.map(r=>[r.value,r.action]));
      });
      const first=['first.example','drop'], second=['second.example','reject'];
      assert.deepEqual(await read(),[[second,first],[second]]);
      await page.click('#savedRuleList summary');
      await page.locator('#savedRuleRows [data-sync-port]').first().click();
      await submit();
      assert.deepEqual(await read(),[[second,first],[second]]);
      await page.locator('#savedRuleRows [data-move="0"]').first().click();
      await submit();
      assert.deepEqual(await read(),[[first],[second]]);
    }
    assert.deepEqual(errors,[]);
    console.log('Routing editor passed: profiles, nested groups, rules, loop blocking, hop tests, fixed candidates, 513 nodes, 3 widths.',live?'Live API.':'Offline fixture.');
  } catch (error) {
    console.error('Editor status:',await field('routingStatus').textContent().catch(()=>''),errors);
    await shot('error');throw error;
  } finally {await browser.close();}
})().catch(error=>{console.error(error);process.exitCode=1;});
