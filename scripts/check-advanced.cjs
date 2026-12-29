'use strict';
// 用同样的大列表在多种窗口下测量表头和分组位置；所有网络请求与剪贴板均隔离。
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const {chromium}=require('playwright'),fixture=require('./site-fixture.cjs');
(async()=>{
  const browser=await chromium.launch({executablePath:fs.existsSync(chromium.executablePath())?undefined:'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  try{
    const page=await browser.newPage({viewport:{width:920,height:640},colorScheme:'dark',reducedMotion:'reduce'});
    let failRestart=false,failClose=false;
    const errors=[],state=fixture.response('/api/state',{},'windows'),calls=[];
    state.portInfo={20001:{note:"个人环境",tags:["A01"]},20999:{missing:"旧订阅 · 节点 1",tags:[]}};
    state.nodes.push(...Array.from({length:682},(_,i)=>({...state.nodes[2],id:'n'+i,name:"示例节点 "+i,subscriptionId:i<226?'personal':i<451?'office':'third'})));
    state.subscriptions.push({...state.subscriptions[0],id:'third',name:'第三组'});
    page.on('pageerror',e=>errors.push(e.message));
    page.on('dialog',d=>d.accept());
    page.setDefaultTimeout(6000);
    await page.addInitScript(()=>Object.defineProperty(navigator,'clipboard',{value:{writeText:async text=>{window.copied=text;}}}));
    await page.route('**/*',async r=>{
      const req=r.request(),url=new URL(req.url()),key=url.pathname,b=req.postDataJSON();
      if(url.origin!=='http://127.0.0.1:23456')return r.abort();
      const send=json=>r.fulfill({json});
      if(key==='/window')return send({});
      if(key==='/api/state')return send(state);
      if(key==='/api/settings/restore-system-proxy'){
        calls.push([key,b]);
        if(failClose)return r.fulfill({status:500,json:{error:'模拟写入失败'}});
        state.settings.restoreSystemProxy=b;
        return send(b);
      }
      if(key==='/api/settings/hide-on-close'){
        calls.push([key,b]);
        if(failClose)return r.fulfill({status:500,json:{error:'模拟写入失败'}});
        state.settings.hideOnClose=b;
        return send(b);
      }
      if(key==='/api/settings/theme'){
        calls.push([key,b]);
        state.settings.theme=b;
        return send({saved:true});
      }
      if(key==='/api/cores/restart'){
        calls.push([key,b]);
        if(failRestart)return r.fulfill({status:400,json:{error:'模拟内核启动失败'}});
        return send({restarted:true});
      }
      if(key.startsWith('/api/ports/')||key==='/api/settings'||key.endsWith('/document'))calls.push([key,b]);
      if(key==='/api/ports/ip')return send({port:state.nodes.find(n=>n.id===b.id).localPort,addresses:['192.0.2.7']});
      if(key==='/api/ports/change')return send({saved:true});
      if(key.endsWith('/export'))return send({path:'sample.txt'});
      if(key.endsWith('/document'))return send({text:'proxies: []',revision:'saved',recovered:true,path:'sample.yaml'});
      if(key==='/api/settings'){Object.assign(state.settings,b);return send({saved:true});}
      if(key==='/api/monitor'&&b.action==='dns')return send({rows:[{time:'10:00:00',kind:'A',host:'sample.example',addresses:['192.0.2.3'],server:'udp://127.0.0.1:5353',ms:35}]});
      if(key.startsWith('/api/'))return send(fixture.response(key,b,'windows'));
      return r.fulfill({path:path.join(__dirname,'../frontend',key==='/'?'index.html':path.basename(key))});
    });
    await page.goto('http://127.0.0.1:23456');
    const click=s=>page.locator(s).first().click();
    // 两次快捷切换均只提交单个主题值，禁止借用全量保存接口改变网络偏好。
    for (const theme of ['white','black']) {
      await click('#toggleTheme');
      await page.waitForSelector('#toggleTheme:enabled');
      assert.deepEqual(calls.at(-1),['/api/settings/theme',theme]);
      assert.equal(await page.locator('html').getAttribute('data-theme'),theme);
    }
    await click('#toggleRail');
    assert.equal(await page.locator('.nav-item:visible').count(),9);
    assert.equal(await page.locator('.rail [role=switch]:visible').count(),2);
    await click('#toggleRail');
    // 同一时刻的两组值和端点均来自本次样本。将指针移出图表，以便单独验证键盘。
    await page.mouse.move(0,0);
    const values=await page.evaluate(()=>{
      const now=performance.now();
      historyPoints=[];
      for(const time of [now-1000,now]){
        showTraffic({system:{available:true,up:1024,down:time===now?4096:2048}},time);
      }
      for(const key of ['Home','ArrowRight']) {
        $('trendChart').dispatchEvent(new KeyboardEvent('keydown',{key}));
        if(key==='Home')window.firstSample=$('trendValue').textContent;
      }
      return [window.firstSample,$('trendValue').textContent,$('downEnd').style.bottom,$('upEnd').style.bottom];
    });
    assert.deepEqual(values,['1 秒前 · 下载 2.0 KB/s · 上传 1.0 KB/s','现在 · 下载 4.0 KB/s · 上传 1.0 KB/s','100%','25%']);
    await click('#dashRestart');
    await page.waitForSelector('#dashRestart:enabled');
    assert.deepEqual(calls.at(-1),['/api/cores/restart',{scope:'system'}]);
    await click('[data-view=system]');
    failRestart=true;
    await click('#systemRestart');
    await page.getByText('模拟内核启动失败').waitFor();
    await page.waitForSelector('#systemRestart:enabled');
    failRestart=false;
    state.coreHealth={upstream:'同一上游的多个端口连接超时'};
    await page.evaluate(()=>refresh());
    assert.ok(await page.isVisible('#upstreamAlert'));
    delete state.coreHealth;
    await page.evaluate(()=>refresh());
    assert.ok(!await page.isVisible('#upstreamAlert'));
    await click('[data-view=nodes]');
    // 状态提示不能把上游拨号失败当作本机服务退出。恢复后仍能查阅上次失败时间。
    state.portsHealth={checkedSeconds:2,fresh:false,warning:'mihomo 正在退避',events:{20001:{ok:false,time:'10:00:30',failure:'10:00:30',age:2}}};
    await page.evaluate(()=>refresh());
    assert.match(await page.innerText('#portsAlertText'),/正在退避/);
    assert.equal(await page.locator('#portHealthSummary').count(),0);
    assert.equal(await page.innerText('#scanSummary'),'');
    state.portsHealth.lastRecovery='10:01:00';
    state.portsHealth.local='正在恢复';
    state.portsHealth.warning=null;
    await page.evaluate(()=>refresh());
    assert.match(await page.innerText('#portsAlertText'),/拨号失败/);
    state.portsHealth.events[20001].ok=true;
    await page.evaluate(()=>refresh());
    assert.ok(!await page.isVisible('#portsAlert'));
    assert.equal(await page.getAttribute('#portSummary','title'),'10:01:00');
    assert.equal(await page.locator('#portHealthSummary').count(),0);
    delete state.portsHealth;
    await page.evaluate(()=>refresh());
    await click('#portsRestart');
    await page.waitForSelector('#portsRestart:enabled');
    assert.deepEqual(calls.at(-1),['/api/cores/restart',{scope:'ports'}]);
    await click('#scanPorts');
    await page.waitForFunction(()=>document.querySelector('#scanSummary').textContent.includes('1 个重复'));
    assert.equal(await page.locator('.exit-ip.delay-bad').count(),2);
    for(const f of ['txt','csv','http','socks5','json']){
      await click('#exportPorts');
      assert.equal(await page.locator('#portFormat option').count(),3);
      const txt=!['csv','json'].includes(f);
      await page.selectOption('#portFormat',txt?'txt':f);
      assert.equal(await page.isVisible('#portNotation'),txt);
      if (txt) await page.selectOption('#portNotation',f);
      await click('#portExportSave');
      await page.waitForSelector('#portExportDialog',{state:'hidden'});
      assert.equal(calls.at(-1)[1].format,f);
    }
    await click('#view-nodes [data-manage="20001"]');
    for(const k of ['Terminal','PowerShell','CMD']){
      await click('#portCommands [data-shell='+k+']');
      assert.match(await page.evaluate(()=>window.copied),/127.0.0.1:20001/);
    }
    assert.ok(!await page.isVisible('#portQuery'));
    await click('#filterTargets');
    await page.fill('#portQuery','__no_results__');
    assert.equal(await page.locator('#portTarget option').count(),1);
    assert.match(await page.innerText('#targetCount'),/没有匹配/);
    await page.fill('#portQuery','示例节点 1');
    await page.press('#portQuery','Enter');
    assert.ok(await page.isVisible('#portDialog'));
    await page.selectOption('#portTarget','n1');
    await click('#filterTargets');
    assert.equal(await page.inputValue('#portTarget'),'n1');
    await click('#portSave');
    assert.equal(calls.at(-1)[1].target,'n1');
    assert.equal(calls.at(-1)[1].port,20001);
    await click('#lostPorts button');
    assert.ok(await page.isVisible('#releasePort'));await click('#portCancel');
    await page.getByRole('radio',{name:/全部节点/}).click();
    const fold='[data-fold="personal"]';
    for(const width of [920,1024,1051,1191,1300,1440]){
      await page.setViewportSize({width,height:800});
      const measure=()=>page.evaluate(()=>[...document.querySelectorAll('#portsTable th,[data-fold=personal] strong')].map(el=>Math.round(el.getBoundingClientRect().left)));
      const before=await measure();await click(fold);
      assert.deepEqual(await measure(),before,'列偏移 '+width);
      await click(fold);assert.deepEqual(await measure(),before);
    }
    await page.locator('.rail [data-goto=system]').hover();
    await page.screenshot({path:'target/advanced-preview.png'});
    await click('[data-view=subscriptions]');await click('[data-sub-action=edit]');await page.getByRole('radio',{name:'配置文件'}).click();
    await page.waitForSelector('#exportSub:visible');
    assert.equal(await page.inputValue('#subText'),'proxies: []');
    await click('#exportSub');
    await page.getByRole('button',{name:'确认导出'}).click();
    await page.getByText('文件已导出至 sample.yaml').waitFor();
    assert.equal(calls.at(-1)[1].section,'export');await click('#renameCancel');
    await click('[data-view=settings]');await click('.look-box summary');
    await page.fill('#fontSize','16');
    await page.fill('#cardShadow','72');
    const restore=page.locator('.flip.preference').filter({hasText:'启动时恢复系统代理'}).getByRole('switch');
    assert.equal(await restore.isChecked(),false);
    for(const [requested,reject] of [[true,false],[false,true],[false,false]]){
      failClose=reject;
      await restore.click();
      await page.waitForFunction(()=>!document.getElementById('restoreSystemProxy').disabled);
      assert.deepEqual(calls.at(-1),['/api/settings/restore-system-proxy',requested]);
      if(reject)await page.getByText(/未能保存系统代理恢复设置/).waitFor();
      await page.evaluate(()=>refresh());
      assert.equal(await page.isChecked('#restoreSystemProxy'),reject?!requested:requested);
      assert.equal(await page.inputValue('#fontSize'),'16');
    }
    // 操作真实玻璃开关。切换不能顺带保存草稿，写入失败要回滚，轮询不能丢失字体修改。
    const background=page.locator('.flip.preference').filter({hasText:'关闭窗口后继续在后台运行'}).getByRole('switch');
    assert.equal(await background.getAttribute('aria-checked'),'true');
    assert.equal(await page.getAttribute('[data-window=close]','title'),'关闭到托盘');
    for(const [requested,reject] of [[false,false],[true,true],[true,false]]){
      failClose=reject;
      await background.click();
      await page.waitForFunction(()=>!document.getElementById('hideOnClose').disabled);
      assert.deepEqual(calls.at(-1),['/api/settings/hide-on-close',requested]);
      if(reject)await page.getByText(/未能保存关窗设置/).waitFor();
      await page.evaluate(()=>refresh());
      const expected=reject?!requested:requested;
      assert.equal(await page.isChecked('#hideOnClose'),expected);
      assert.equal(await page.getAttribute('[data-window=close]','title'),expected?'关闭到托盘':'退出 PortShunt');
      assert.equal(await page.inputValue('#fontSize'),'16');
    }
    await page.fill('#bypass','*.example.org\n192.0.2.3');await click('#bypassPills button');
    await page.fill('#dnsPolicy','+.example.org=1.1.1.1');
    await click('.settings-actions .press button');
    assert.equal(calls.at(-1)[1].appearance.fontSize,16);
    assert.equal(calls.at(-1)[1].appearance.shadow,72);
    assert.ok(!Object.hasOwn(calls.at(-1)[1],'hideOnClose'));
    assert.ok(!Object.hasOwn(calls.at(-1)[1],'restoreSystemProxy'));
    assert.equal(calls.at(-1)[1].network.wakeRestart,true);
    assert.equal(calls.at(-1)[1].network.bypass,'192.0.2.3');
    await click('#openDns');await page.locator('#dnsRows').getByText('35 ms').waitFor();
    assert.deepEqual(errors,[]);console.log('694 个节点、6 种窗口、端口操作、IP 重复、五种导出、订阅恢复、DNS、绕过与外观通过');
  }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
