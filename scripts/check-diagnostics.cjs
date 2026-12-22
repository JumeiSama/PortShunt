'use strict';
// 隔离页面内的全部 HTTP 请求和剪贴板。只在本地虚拟数据上确认断开的 ID 与规则草稿。
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const {chromium}=require('playwright'),fixture=require('./site-fixture.cjs');
(async()=>{
  const browser=await chromium.launch({executablePath:fs.existsSync(chromium.executablePath())?undefined:'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  try{
    const page=await browser.newPage({viewport:{width:920,height:640},locale:'en-US',colorScheme:'dark',reducedMotion:'reduce'});
    const errors=[],state=fixture.response('/api/state',{},'windows'),calls=[],now=Date.now();
    state.settings.network={...state.settings.network,dnsLog:true};
    let domains=false,archivePaused=false,bulkMode=false,batches=0,releaseClear;
    // 专门挂起“清空”响应，以确定的顺序复现用户在响应前切换入口并查看新连接。
    const clearDone=new Promise(resolve=>{releaseClear=resolve});
    let pendingClear=false;
    const v4={ip:'192.0.2.3',asn:64500,country:'SG'},v6={ip:'2001:db8:abcd:1234:5678:abc0:0001:0123',country:null,asn:null};
    state.exitChanges={latest:1,count:1};
    state.portInfo[20999]={missing:'旧订阅 · 失效节点',note:'私密标签'};
    const health={minutes:0,notice:state.exitChanges,changes:[{id:1,port:20001,before:'192.0.2.1',after:v4.ip,at:now}],
      progress:{active:false,round:1,total:2,done:2,skipped:0},
      apps:{ports:{20001:{'本地应用':4,'':1}}},scores:{
        'personal-0':{samples:3,lastMs:51,lastAt:now,meanMs:45,jitterMs:12,successRate:1,streak:0},
        'office-1':{samples:2,lastMs:null,lastAt:now,meanMs:83,jitterMs:null,successRate:.5,streak:1}
      },
      ports:{
        20001:{id:'personal-0',exitId:'personal-0',listening:true,reading:{at:now,round:1,addresses:[v4,v6]}},
        20002:{id:'office-1',exitId:'office-1',listening:true,reading:{at:now,round:1,addresses:[v4]}}
      }
    };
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
      if(key==='/api/ports/health'){
        if(b.action==='scan')health.progress={active:true,round:2,total:b.ids.length,done:0,skipped:0};
        if(b.action==='cancel')Object.assign(health.progress,{active:false,canceled:true});
        if(b.action==='ack')health.notice.count=0;
        if(b.action==='watch'){
          health.minutes=b.minutes;
          // 将第二个端口在第一轮检测前标为额度已满，仍显示在列表中，但不能参与检测。
          if(b.minutes===0)health.ports[20002].quotaBlocked=true;
        }
        return send(health);
      }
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
        if(b.action==='clear'){
          pendingClear=true;
          await clearDone;
          return send({});
        }
        if(b.action==='close-selected'){
          if(bulkMode&&b.ids.length===512){
            batches++;
            return send(batches===1?{closed:b.ids.slice(1),failed:1}:{closed:[],failed:b.ids.length});
          }
          return send({closed:b.ids,failed:0});
        }
        if(b.action==='list'){
          const data=fixture.response(key,b,'windows');
          data.connections.forEach((r,i)=>Object.assign(r,{exitId:i===2?null:i%2?'n1':'n2',inbound:b.scope==='ports'?20001:undefined,
            start:new Date(now-1000).toISOString(),firstSeen:now-850,lastSeen:now-350}));
          data.connections[3].start='';
          if(b.scope==='ports'&&pendingClear)data.connections=[{...data.connections[0],id:'reopened'}];
          else if(b.scope==='ports'&&bulkMode){
            const seed=data.connections[0];
            data.connections=Array.from({length:1025},(_,i)=>({...seed,id:'batch-'+i}));
          }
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
    // 系统使用 12 小时制时，毫秒要跟在秒后面。固定本地时间也验证小于 10ms 的前导零。
    assert.match(await page.locator('.timeline time').first().innerText(),/:\d{2}\.\d{3}\s*(AM|PM)$/);
    assert.match(await page.evaluate(()=>fullTime(new Date(2026,11,22,13,2,3,7).getTime())),/1:02:03\.007\s*PM$/);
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
    const dnsBefore=calls.filter(c=>c.action==='dns').length;
    await click('[data-detail=connection-3]');
    assert.equal(await text('#relatedDns'),'没有匹配的 DNS 记录。');
    assert.match(await text('#detailBody'),/音乐（推断）/);
    assert.equal(calls.filter(c=>c.action==='dns').length,dnsBefore);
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
    await click('[data-view=nodes]');
    await visible('#healthCount');
    await click('#openHealth');
    await visible('[data-health-port="20001"]');
    assert.match(await text('#healthRows'),/本地应用 ×4/);
    assert.match(await text('#healthRows'),/SG · AS64500 · 重复 ×2/);
    assert.match(await text('#healthRows'),/抖动 12 ms/);
    assert.match(await text('#healthRows'),/待重新绑定/);
    for(const width of [920,1100,1440]){
      await page.setViewportSize({width,height:width===920?640:860});
      assert.deepEqual(await page.evaluate(()=>[...document.querySelectorAll('#healthDialog,#healthBody,#healthRows,.health-row,.health-flex,#portTools')].filter(el=>el.scrollWidth>el.clientWidth+2).map(el=>el.id||el.className)),[]);
      if(process.env.PORTSHUNT_DIAGNOSTIC_SCREENSHOTS)await page.screenshot({path:'/tmp/ps-diag-health-'+width+'.png'});
    }
    await click('#healthAck');
    await page.locator('#healthAck').waitFor({state:'hidden'});
    await click('#healthReport');
    await page.getByText('脱敏报告已复制，仅包含状态与计数。').waitFor();
    const report=await page.evaluate(()=>window.copied);
    assert.doesNotMatch(report,/本地应用|香港|私密标签|office|20001|192\.0\.2|2001:db8|example|AS64500/);
    assert.match(report,/最近一次测速失败 ×1/);
    await click('[data-health-mode=repeat]');
    assert.equal(await page.locator('.health-row').count(),2);
    await click('[data-health-mode=nodes]');
    assert.equal(await page.locator('.health-row').count(),2);
    assert.ok(await page.isHidden('#healthScan'));
    await click('[data-health-mode=all]');
    await page.locator('#healthInterval').selectOption('15');
    await page.getByText('已开启 IP 变化监控',{exact:true}).waitFor();
    await page.locator('#healthInterval').selectOption('0');
    await page.getByText('已关闭 IP 变化监控',{exact:true}).waitFor();
    assert.match(await text('#healthRows'),/端口配额已用尽或不可用/);
    assert.match(await text('#healthScan'),/· 1$/);
    await page.locator('#healthQuery').fill('本地应用');
    await click('#healthScan');
    await visible('#healthCancel');
    assert.deepEqual(calls.filter(c=>c.action==='scan').at(-1).ids,['personal-0']);
    await click('#healthCancel');
    await visible('#healthScan');
    assert.equal(calls.filter(c=>c.action==='cancel').at(-1).round,2);
    await click('[data-jump-port="20001"]');
    await visible('[data-detail=connection-0]');
    assert.equal(await page.locator('#connectionFilter').inputValue(),'in:20001');
    assert.match(await text('#connectionRows'),/固定端口 :20001/);
    if(process.env.PORTSHUNT_DIAGNOSTIC_SCREENSHOTS){
      await page.setViewportSize({width:920,height:640});
      await page.screenshot({path:'/tmp/ps-diag-requests.png'});
      await click('[data-detail=connection-0]');
      await page.screenshot({path:'/tmp/ps-diag-detail.png'});
    }
    if(await page.locator('#connectionDetail').isVisible())await click('#dismissDetail');
    // 第一批部分未关闭时仍处理第二批。第二批完全失败后，不再发送最后一条或“全部断开”。
    bulkMode=true;
    await radio('多端口代理');
    await click('[data-detail=batch-0]');
    await click('[data-disconnect=in]');
    await page.locator('#connectionDetail').waitFor({state:'hidden'});
    assert.deepEqual(calls.filter(c=>c.action==='close-selected'&&c.scope==='ports')
      .map(c=>[c.ids.length,c.ids[0],c.ids.at(-1)]),[[512,'batch-0','batch-511'],[512,'batch-512','batch-1023']]);
    assert.equal(calls.filter(c=>c.action==='clear').length,0);
    await click('#closeAll');
    await radio('系统代理 / TUN');
    await page.locator('#connectionRows .empty-state').filter({hasText:'没有匹配的活动连接'}).waitFor();
    await radio('多端口代理');
    await click('[data-detail=reopened]');
    const revision=await page.evaluate(()=>liveRevision);
    releaseClear();
    await page.waitForFunction(before=>liveRevision>before,revision);
    assert.ok(await page.locator('#connectionDetail').isVisible());
    assert.ok(await page.locator('[data-detail=reopened]').isVisible());
    assert.deepEqual(errors,[]);
    console.log('OK · 连接时间线、DNS 候选匹配、组合筛选、精确批量断开、规则草稿、域名隐私、健康检测和报告脱敏');
  }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1});
