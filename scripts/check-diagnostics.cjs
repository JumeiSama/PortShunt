'use strict';
// 隔离页面内的全部 HTTP 请求和剪贴板。只在本地虚拟数据上确认断开的 ID 与规则草稿。
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const {chromium}=require('playwright'),fixture=require('./site-fixture.cjs');
(async()=>{
  const browser=await chromium.launch({executablePath:fs.existsSync(chromium.executablePath())?undefined:'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  try{
    const page=await browser.newPage({viewport:{width:920,height:640},colorScheme:'dark',reducedMotion:'reduce'});
    const errors=[],state=fixture.response('/api/state',{},'windows'),calls=[],now=Date.now();
    state.settings.network={...state.settings.network,dnsLog:true};
    let domains=false,archivePaused=false;
    page.on('pageerror',e=>{errors.push(e.message);console.error(e)});
    page.on('dialog',d=>d.accept());
    page.setDefaultTimeout(7000);
    await page.addInitScript(()=>Object.defineProperty(navigator,'clipboard',{value:{writeText:async text=>{window.copied=text;}}}));
    await page.route('**/*',async r=>{
      const req=r.request(),url=new URL(req.url()),key=url.pathname,b=req.postDataJSON();
      if(url.origin!=='http://127.0.0.1:23456')return r.abort();
      const send=json=>r.fulfill({json});
      if(key==='/window')return send({});
      if(key==='/api/state')return send(state);
      if(key.startsWith('/api/')&&b)calls.push({key,...b});
      if(key==='/api/history'){
        if(b.action==='domains-on')domains=true;
        if(b.action==='domains-off')domains=false;
        const data=fixture.response(key,b,'windows');
        if(domains)Object.assign(data.totals,{domains:{'domain.example':123},trackedBytes:246});
        return send({...data,trackDomains:domains});
      }
      if(key==='/api/monitor'){
        if(b.action==='dns')return send({rows:[
          {at:now-1250,host:'docs.example.org',kind:'A',addresses:['192.0.2.20'],server:'dns.example',ms:42},
          {at:now-1200,host:'docs.example.org',kind:'A',addresses:['192.0.2.22'],server:'other.example',ms:82},
          {at:now-48000,host:'docs.example.org',kind:'A',addresses:['192.0.2.20'],server:'late.example',ms:29}
        ]});
        if(b.action==='archive-pause')archivePaused=true;
        if(b.action==='archive-resume')archivePaused=false;
        if(b.action==='close-selected')return send({closed:b.ids,failed:0});
        if(b.action==='list'){
          const data=fixture.response(key,b,'windows');
          data.connections.forEach((r,i)=>Object.assign(r,{exitId:i===2?null:i%2?'n1':'n2',inbound:b.scope==='ports'?20001:undefined,
            start:new Date(now-1000).toISOString(),firstSeen:now-850,lastSeen:now-350}));
          data.ended=archivePaused?[]:[{...data.connections[0],id:'ended-1',app:'Safari Beta',endedBy:now}];
          data.failures=archivePaused?[]:data.failures.map((f,i)=>({...f,at:now,id:'failure-'+i}));
          return send({...data,archivePaused});
        }
      }
      if(key.startsWith('/api/'))return send(fixture.response(key,b,'windows'));
      return r.fulfill({path:path.join(__dirname,'../frontend',key==='/'?'index.html':path.basename(key))});
    });
    await page.goto('http://127.0.0.1:23456');
    const click=s=>page.locator(s).first().click();
    const text=s=>page.locator(s).innerText();
    const visible=s=>page.locator(s).first().waitFor();
    const radio=name=>page.getByRole('radio',{name,exact:true}).click();
    await click('[data-view=history]');
    await require('./check-monitor.cjs')(page);
    await click('[data-view=history]');
    await radio('域名');
    await visible('#toggleDomains');
    await click('#toggleDomains');
    await page.getByText('domain.example',{exact:true}).waitFor();
    assert.match(await text('#historyRows'),/50\.0%/);
    await click('#toggleDomains');
    await page.getByText('域名统计默认关闭',{exact:true}).waitFor();
    await click('[data-view=connections]');
    await radio('系统代理 / TUN');
    await visible('[data-detail=connection-0]');
    await click('#requestState [data-state=all]');
    const search=async query=>page.locator('#connectionFilter').fill(query);
    await search('app:"Safari Beta" port:443 -host:cdn');
    assert.equal(await page.locator('.live-row').count(),1);
    await click('.live-row');
    await page.locator('.timeline').filter({hasText:'确认已结束'}).waitFor();
    await page.locator('#relatedDns').filter({hasText:'dns.example'}).waitFor();
    assert.doesNotMatch(await text('#relatedDns'),/other\.example|late\.example/);
    assert.equal(await page.locator('[data-disconnect],#detailCut').count(),0);
    await click('#dismissDetail');
    await search('');
    await click('#requestState [data-state=failed]');
    await click('.live-row');
    assert.match(await text('#detailBody'),/连接超时/);
    assert.equal(await page.locator('[data-disconnect],#detailCut').count(),0);
    await click('#dismissDetail');
    await click('#requestState [data-state=active]');
    await click('#filterHelp');
    await page.locator('#filterMode').selectOption('-');
    await page.locator('#filterField').selectOption('app');
    await page.locator('#filterValue').fill('Mail');
    await page.locator('#filterValue').press('Enter');
    assert.equal(await page.locator('.live-row').count(),4);
    await click('#clearFilters');
    await click('[data-detail=connection-3]');
    assert.equal(await page.locator('[data-disconnect=app],[data-draft=process]').count(),0);
    await click('#dismissDetail');
    await search('app:Safari');
    await click('[data-detail=connection-0]');
    await click('[data-disconnect=node]');
    await page.locator('#connectionDetail').waitFor({state:'hidden'});
    assert.deepEqual(calls.filter(c=>c.action==='close-selected').at(-1),{key:'/api/monitor',scope:'system',action:'close-selected',ids:['connection-0','connection-4']});
    await click('#archiveToggle');
    await page.getByText('恢复记录',{exact:true}).waitFor();
    await click('#archiveToggle');
    await page.locator('#archiveToggle').filter({hasText:'暂停记录'}).waitFor();
    await click('#clearFilters');
    await click('[data-view=routing]');
    await click('#addRule');
    await page.locator('#ruleRows input').last().fill('prior.example');
    const original=await page.locator('#ruleRows input').count();
    await click('[data-view=connections]');
    await click('[data-detail=connection-0]');
    await click('[data-draft=domain]');
    assert.equal(await page.locator('#ruleRows input').count(),original+1);
    assert.equal(await page.locator('#ruleRows input').first().inputValue(),'docs.example.org');
    assert.equal(await page.locator('#ruleRows input').last().inputValue(),'prior.example');
    assert.equal(calls.filter(c=>c.key==='/api/settings/rules').length,0);
    assert.deepEqual(errors,[]);
    console.log('OK · 连接时间线、DNS 候选匹配、组合筛选、精确批量断开、规则草稿与域名隐私');
  }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1});
