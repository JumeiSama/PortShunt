'use strict';
// 与站点截图共享保留地址和虚构节点。拦截所有 API 和剪贴板写入，避免回归检查
// 修改用户配置、建立真实代理连接或将当前出口发送给任何外部服务。
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const {chromium,webkit}=require('playwright'),fixture=require('./site-fixture.cjs');
const origin='http://127.0.0.1:23456', engine=process.env.PORTSHUNT_WEBKIT?webkit:chromium;
const out=process.env.PORTSHUNT_DASHBOARD_PREVIEW;
(async()=>{
  const browser=await engine.launch(engine===chromium && !fs.existsSync(chromium.executablePath())
    ?{executablePath:process.env.PORTSHUNT_BROWSER||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'}:{});
  try {
    const page=await browser.newPage({viewport:{width:1280,height:920},colorScheme:'dark',locale:'zh-CN'});
    const errors=[], calls=[],state=structuredClone(fixture.response('/api/state',{},'macos'));
    let failLan=true,firstOnly=false,failDelay=false;
    let groupState={auto:'personal-0'}, holdChecks, failChecks=false;
    const requests=()=>calls.filter(c=>/diagnostics\/(exit|services)/.test(c.key)).length;
    const ips=[{interface:'en0',ip:'192.168.1.24'},{interface:'en1',ip:'10.0.1.55'}];
    state.display={language:'zh-CN',dashboard:[]};
    state.tun.enabled=false;
    state.nodes[0].name='香港 01 | 1x HK';
    state.nodes[0].firstDelayMs=167;
    state.nodes[7].lanAllowed=false;
    Object.assign(state.nodes[7],{delayMs:162,firstDelayMs:null});
    const sample=state.nodes[0];
    const more=(count)=>Array.from({length:count},(_,i)=>({...sample,id:'extra'+i,localPort:20003+i,name:'新加坡 '+(i+1),delayMs:56+i}));
    state.nodes.push(...more(4));
    page.on('pageerror',e=>{errors.push(e.message);console.error(e)});
    // 与不支持阻塞确认的桌面 WebView 一致。开共享须走应用内对话框。
    page.on('dialog',d=>{errors.push(d.type());return d.dismiss()});
    page.setDefaultTimeout(7000);
    await page.addInitScript(native=>{
      Object.defineProperty(navigator,'clipboard',{value:{writeText:async text=>{window.copied=text;}}});
      if(native){
        const create=HTMLCanvasElement.prototype.getContext;
        HTMLCanvasElement.prototype.getContext=function(kind,...args){
          return kind==='webgl2'?null:create.call(this,kind,...args);
        };
      }
    },engine===webkit);
    await page.route('**/*',async r=>{
      const req=r.request(),url=new URL(req.url()),key=url.pathname,b=req.postDataJSON();
      if(url.origin!==origin)return r.abort();
      const send=json=>r.fulfill({json});
      if(key==='/window')return send({});
      if(key==='/api/state')return send(state);
      if(key.startsWith('/api/')&&b)calls.push({key,...b});
      if(key==='/api/monitor' && b.action==='groups'){
        if(!groupState)return r.fulfill({status:503,json:{error:'临时失去连接'}});
        return send({active:true,source:'personal',groups:groupState,delays:{}});
      }
      if(['/api/diagnostics/exit','/api/diagnostics/services'].includes(key)){
        if(holdChecks)await holdChecks;
        if(failChecks)return r.fulfill({status:503,json:{error:'模拟断网'}});
      }
      if(key==='/api/lan'){
        if(!b)return send(ips);
        if(failLan)return r.fulfill({status:400,json:{error:'模拟端口已占用'}});
        state.systemEntry=b.enabled?{port:b.port,lanIp:b.ip}:state.systemProxy.nodeId?{port:state.systemProxy.port,lanIp:null}:null;
        return send({systemEntry:state.systemEntry});
      }
      if(key==='/api/diagnostics/delay'){
        if(failDelay)return r.fulfill({status:400,json:{error:'测速超时'}});
        return send({delay:firstOnly?null:42,firstDelayMs:184});
      }
      if(key.startsWith('/api/')){
        const data=fixture.response(key,b,'macos');
        if(key==='/api/traffic'){
          // 两个内核都有 Safari，端口和网卡还带有分别计量的字段。
          // 汇总时同名应用须合并，单独的明细和网卡计数不能再次累加。
          data.usage.ports.apps={Safari:45*1024**2,Terminal:30*1024**2};
        }
        if(key==='/api/diagnostics/exit' && b.scope==='local')data.reports[0].country='CN';
        if(key==='/api/diagnostics/services'){
          Object.assign(data.services[2],{status:'入口可达',state:'reachable',region:'HK'});
          Object.assign(data.services[6],{status:'连接失败',state:'uncertain'});
        }
        if(key==='/api/history'){
          // 只提供一份有效 PNG，其余条目应按进程用途选择不同的内联 SVG。
          data.icons={Safari:'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M/wHwAEAQH/69hh3gAAAABJRU5ErkJggg=='};
          if(out && fs.existsSync(path.join(out,'icons.json')))data.icons=JSON.parse(fs.readFileSync(path.join(out,'icons.json')));
          const total=data.totals.upload+data.totals.download;
          data.totals.apps=Object.fromEntries(['Safari','nsurlsessiond','curl','gh','Google Chrome','ChatGPT','Music','Finder','cloudd'].map((name,i)=>[name,Math.floor(total*[31,23,13,10,8,5,4,3,2][i]/100)]));
        }
        return send(data);
      }
      return r.fulfill({path:path.join(__dirname,'../frontend',key==='/'?'index.html':path.basename(key))});
    });
    const click=s=>page.locator(s).first().click(),wait=s=>page.locator(s).first().waitFor();
    const visibleText=s=>page.locator(s).innerText();
    const refresh=()=>page.evaluate(()=>refresh());
    const shot=async (name,loc=page)=>{if(out)await loc.screenshot({path:path.join(out,name+'.png'),animations:'disabled'})};
    await page.goto(origin);
    await wait('.exit-flag[data-code=HK]');
    await wait('.service-line');
    assert.equal(await page.locator('#dashRules,.rule-shortcut,#trafficNote,#serviceScope').count(),0);
    // 未选中的长线路不能撑宽系统入口；选中长名后仍受卡片宽度限制。
    const widths=await page.locator('#exitScope').evaluate(select=>{
      const measure=()=>select.getBoundingClientRect().width;
      const short=measure(), option=new Option('20001 · '+ '节点'.repeat(70),'test-long');
      select.add(option);
      const unselected=measure(), value=select.value;
      select.value=option.value;
      const long=measure(), card=select.parentElement.clientWidth;
      option.remove();
      select.value=value;
      return {short,unselected,long,card};
    });
    assert.ok(widths.short<=100 && widths.short===widths.unselected && widths.long>widths.short &&
      widths.long<=widths.card*.46+1,JSON.stringify(widths));
    await page.waitForFunction(()=>$('usageScope').options.length===4);
    const usage=async(scope,total,ranking)=>{
      await page.selectOption('#usageScope',scope);
      assert.equal(await visibleText('#usageTotal'),total);
      const entries=await page.locator('.usage-row').evaluateAll(rows=>rows.map(row=>[
        row.querySelector('b').textContent,row.lastElementChild.textContent]));
      assert.deepEqual(entries,ranking);
      assert.equal(await page.inputValue('#trafficScope'),'system');
    };
    const combined=[['Safari','155 MB'],['Terminal','30.0 MB'],['Mail','10.0 MB'],['未识别','5.0 MB']];
    await usage('system','124 MB',[['Safari','110 MB'],['Mail','10.0 MB'],['未识别','4.0 MB']]);
    await usage('ports','76.0 MB',[['Safari','45.0 MB'],['Terminal','30.0 MB'],['未识别','1.0 MB']]);
    await usage('all','200 MB',combined);
    await usage('device','326 MB',combined);
    assert.match(await visibleText('#deviceTraffic'),/仅统计代理流量 · 200 MB/);
    await page.selectOption('#usageScope','all');
    await page.evaluate(async()=>{
      $('trafficScope').value='ports';
      $('trafficScope').dispatchEvent(new Event('change',{bubbles:true}));
      await refreshTraffic();
    });
    assert.equal(await page.inputValue('#usageScope'),'all');
    assert.equal(await visibleText('#usageTotal'),'200 MB');
    await page.evaluate(()=>{
      $('trafficScope').value='system';
      $('trafficScope').dispatchEvent(new Event('change',{bubbles:true}));
    });
    await page.selectOption('#usageScope','system');
    // WebKit 在布局完成后的下一帧才会回弹，同一 JS 调用中量取会漏掉问题。
    for(const offset of [0,90]){
      const gap=await page.evaluate(async offset=>{
        const root=document.scrollingElement;
        scrollTo(0,root.scrollHeight-innerHeight-offset);
        for(let i=0;i<3;i++){
          await refreshTraffic();
          await refresh();
          await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)));
        }
        return root.scrollHeight-innerHeight-scrollY;
      },offset);
      assert.ok(Math.abs(gap-offset)<=1,'刷新改变了底部距离 '+gap+' / '+offset);
    }
    await page.evaluate(()=>scrollTo(0,0));
    assert.equal(await visibleText('.quality-mark strong'),'70');
    assert.equal(await visibleText('.quality-mark small'),'/90');
    assert.equal(await page.locator('.quality-ticks i').count(),18);
    assert.equal(await page.locator('.quality-ticks .lit').count(),14);
    await click('.quality-address button');
    assert.equal(await page.evaluate(()=>window.copied),'192.0.2.85');
    await page.evaluate(()=>scrollTo(0,0));
    assert.ok(await page.isHidden('#exitNote'));
    assert.doesNotMatch(await visibleText('#exitResult'),/−20|上限|来源/);
    assert.doesNotMatch(await visibleText('.outlet'),/规则兜底/);
    assert.equal(await visibleText('.service-line:first-child span'),'SG');
    assert.equal(await visibleText('.service-line:nth-child(3).reachable span'),'HK');
    assert.equal(await page.locator('.service-line .service-symbol').count(),8);
    const iconStyles=()=>page.locator('.service-symbol').evaluateAll(icons=>new Set(icons.map(el=>{
      const css=getComputedStyle(el);
      return [css.stroke,css.fill,css.strokeWidth,css.strokeLinecap,css.strokeLinejoin].join('/');
    })).size);
    assert.equal(await iconStyles(),1);
    assert.equal(await page.locator('.quality-ticks').evaluate(el=>el.clientHeight),18);
    assert.ok(await page.locator('.quality-mark strong').evaluate(el=>parseFloat(getComputedStyle(el).fontSize)<=35));
    await shot('检测深色',page.locator('.service-tile'));
    assert.equal(await visibleText('.service-line:nth-child(4).reachable span'),'TW');
    assert.doesNotMatch(await page.innerHTML('#serviceResults'),/需验证|检测受阻|站点验证/);
    assert.equal(await visibleText('.service-line:nth-child(7).uncertain span'),'失败');
    assert.equal(await visibleText('.service-line:nth-child(8).reachable span'),'可达');
    assert.deepEqual(await page.evaluate(()=>['超时','已限流','无法确认'].map(status=>serviceLabel('uncertain',status,''))),['超时','限流','待确认']);
    assert.doesNotMatch(await visibleText('.service-tile'),/片目可见|入口可达|免登录|服务回显/);
    // 首页切走再返回会立刻轮询。无关自动组改变、轮询报错及恢复均不能清空
    // 卡片或发起新的外部检测。通过真实导航和请求计数同时验证。
    const initial=requests();
    assert.equal(initial,2);
    for(const groups of [{auto:'personal-2'},null,{auto:'personal-1'}]){
      groupState=groups;
      await click('[data-view=system]');
      await page.evaluate(()=>pollGroups());
      await click('[data-view=dashboard]');
      await page.evaluate(()=>pollGroups());
      assert.equal(await visibleText('.quality-mark strong'),'70');
      assert.equal(await page.locator('.service-line').count(),8);
    }
    await page.waitForTimeout(800);
    assert.equal(requests(),initial);
    // 刻意让刷新跨过切页，观察旧结果不闪空、重复进入不再发一批请求。
    let resume;
    holdChecks=new Promise(resolve=>{resume=resolve});
    await click('#inspectExit');
    await page.waitForFunction(()=>exitRequest && serviceRequest);
    await click('[data-view=system]');
    await click('[data-view=dashboard]');
    assert.equal(await visibleText('.quality-mark strong'),'70');
    assert.equal(await page.locator('.service-line').count(),8);
    failChecks=true;
    resume();
    await page.waitForFunction(()=>!exitRequest && !serviceRequest);
    assert.equal(requests(),initial+2);
    assert.equal(await visibleText('.quality-mark strong'),'70');
    assert.equal(await page.locator('.service-line').count(),8);
    for(const id of ['#serviceNote','#exitNote'])assert.match(await visibleText(id),/保留上次结果/);
    holdChecks=null;
    failChecks=false;
    await click('#inspectExit');
    await page.waitForFunction(()=>!exitRequest && !serviceRequest && $('exitNote').hidden && $('serviceNote').hidden);
    assert.equal(requests(),initial+4);
    // 只有服务到期，IP 不重测，服务检测完成前旧结果继续显示。
    await page.evaluate(()=>{nextServices=Date.now()-1;syncExitSelection(appState.catalog)});
    await page.waitForFunction(()=>!serviceRequest && nextServices>Date.now());
    assert.equal(requests(),initial+5);
    assert.equal(calls.filter(c=>c.key.endsWith('/exit')).length,3);
    // 切换到自动组再模拟其真实换线。空轮询保留旧值，确认换线后必须清空。
    state.catalog.catchall='auto';
    await refresh();
    await wait('.service-line');
    const afterRoute=requests();
    groupState=null;
    await page.evaluate(()=>pollGroups());
    assert.equal(await visibleText('.quality-mark strong'),'70');
    groupState={auto:'personal-2'};
    await page.evaluate(()=>pollGroups());
    assert.equal(await page.locator('.service-line').count(),0);
    await wait('.service-line');
    assert.equal(requests(),afterRoute+2);
    state.catalog.catchall='asia';
    await refresh();
    await wait('.service-line');
    // 关闭时仍给出完整地址，不允许把任何固定端口插入系统地址栏。
    assert.equal(await visibleText('#dashIp'),ips[0].ip+':7890');
    assert.equal(await page.locator('#dashPort').count(),0);
    await click('#dashIp');
    assert.equal(await page.evaluate(()=>window.copied),ips[0].ip+':7890');
    assert.match(await visibleText('#dashboardRows'),/42 ms/);
    assert.doesNotMatch(await visibleText('#dashboardRows'),/162 ms/);
    // 点击用户看到的玻璃按钮，模拟无法保存网址。只点隐藏的原按钮会漏掉禁用态不同步。
    await page.evaluate(()=>{
      const write=Storage.prototype.setItem;
      Storage.prototype.setItem=function(key,value){
        if(key==='portshunt-delay-url')throw new DOMException('Quota','QuotaExceededError');
        write.call(this,key,value);
      };
    });
    const delay=page.locator('.out-buttons .press button');
    const probe=async()=>{
      const before=calls.filter(c=>c.key.endsWith('/delay')).length;
      await delay.click();
      await page.waitForFunction(()=>!delayRun && !$('dashDelay').disabled);
      await wait('.out-buttons .press button:enabled');
      assert.equal(calls.filter(c=>c.key.endsWith('/delay')).length,before+1);
    };
    await probe();
    assert.equal(await page.textContent('#dashDelay'),'42 ms');
    await shot('仪表盘');
    await shot('系统出口',page.locator('.outlet'));
    firstOnly=true;await probe();
    assert.equal(await page.textContent('#dashDelay'),'仅首连');
    assert.match(await page.getAttribute('#dashDelay','title'),/184 ms/);
    failDelay=true;await probe();
    assert.equal(await page.textContent('#dashDelay'),'超时');
    failDelay=firstOnly=false;await probe();
    assert.equal(await page.textContent('#dashDelay'),'42 ms');
    for(const [width,font] of [[740,14],[920,14],[1024,18],[1280,14],[1440,18]]){
      await page.setViewportSize({width,height:840});
      await page.evaluate(size=>{document.documentElement.style.setProperty('--ui-size',size+'px')},font);
      const overflow=await page.evaluate(()=>[...document.querySelectorAll('.route-console,.dash-ports,.network-pair,.traffic-heading,.runtime,.port-heading,#dashboardRows,.mini-port,.quality-summary,.service-line,.quality .tile-head,.usage-tile .tile-head')]
        .filter(el=>el.scrollWidth>el.clientWidth+2).map(el=>[el.className,el.scrollWidth,el.clientWidth]));
      assert.deepEqual(overflow,[],`w=${width}, overflow ${JSON.stringify(overflow)}`);
      if(width===920)await shot('窄窗口');
    }
    await page.setViewportSize({width:1280,height:920});
    await page.evaluate(()=>document.documentElement.style.removeProperty('--ui-size'));
    await click('[data-view=system]');
    const group=page.locator('.group-summary').first();
    await group.scrollIntoViewIfNeeded();
    await group.hover();
    await page.mouse.down();
    assert.equal(await group.evaluate(el=>getComputedStyle(el).boxShadow),'none');
    await shot('代理组按下',group);
    await page.mouse.up();
    await click('[data-view=history]');
    await wait('.history-row img.app-badge');
    assert.ok(await page.locator('.history-row img.app-badge').first().evaluate(async img=>{await img.decode();return img.naturalWidth>0}));
    assert.ok(await page.locator('.history-row svg.app-badge path').evaluateAll(paths=>new Set(paths.map(p=>p.getAttribute('d'))).size)>=4);
    if(out)await page.waitForTimeout(950);
    await shot('历史流量');
    await page.getByRole('radio',{name:'节点',exact:true}).click();
    await page.locator('.history-row').filter({hasText:'香港 01'}).first().waitFor();
    assert.equal(await page.locator('.history-row .app-badge').count(),0);
    await click('[data-view=dashboard]');
    assert.deepEqual(await page.locator('.network-option > button').evaluateAll(b=>b.map(v=>v.id)),['dashTun','dashLan']);
    const toggle=()=>click('.network-option:last-child [role=switch]:visible');
    const confirmLan=async()=>{
      await toggle();
      await wait('#subscriptionConfirm[open]');
      await click('#confirmAction');
    };
    await toggle();
    await click('#confirmCancel');
    await wait('.network-option:last-child [role=switch][aria-checked=false]:enabled:visible');
    assert.equal(calls.filter(c=>c.key==='/api/lan').length,0);
    await confirmLan();
    await page.waitForFunction(()=>!portsBusy && $('toast').textContent.includes('模拟端口'));
    assert.equal(await page.getAttribute('#dashLan','aria-checked'),'false');
    failLan=false;
    await confirmLan();
    await page.waitForFunction(()=>!portsBusy && $('dashLan').getAttribute('aria-checked')==='true');
    assert.deepEqual(calls.filter(c=>c.key==='/api/lan'),Array(2).fill({key:'/api/lan',enabled:true,ip:ips[0].ip,port:7890}));
    await wait('.network-option:last-child [role=switch][aria-checked=true]:enabled:visible');
    assert.equal(await visibleText('#dashIp'),'192.168.1.24:7890');
    assert.ok(await page.isDisabled('#dashNetwork'));
    assert.equal(state.settings.allowLan,false);
    assert.match(await visibleText('#dashboardRows'),/:20001/);
    assert.equal(await page.locator('.runtime #dashTun,.runtime #dashLan,.trends #trafficScope,.topbar #dashModes').count(),4);
    assert.equal(await page.locator('#view-system .tun-panel,#switchTun,#dashExpand').count(),0);
    const cardHeight=await page.locator('#dashManage').evaluate(el=>el.clientHeight);
    await toggle();
    await page.waitForFunction(()=>!lanSaving && !$('dashNetwork').disabled);
    await page.selectOption('#dashNetwork','10.0.1.55');
    // 模拟截图中的 0/6，以及独立更改过的系统端口。共享不应启用任何节点端口。
    state.systemEntry=null;
    state.settings.systemPort=7898;
    state.systemProxy.port=7898;
    state.running=false;
    state.nodes.forEach(n=>n.listening=false);
    await refresh();
    assert.equal(await visibleText('#dashIp'),'10.0.1.55:7898');
    await confirmLan();
    await page.waitForFunction(()=>!lanSaving && appState.systemEntry?.lanIp);
    assert.deepEqual(calls.filter(c=>c.key==='/api/lan').at(-1),{key:'/api/lan',enabled:true,ip:ips[1].ip,port:7898});
    assert.equal(state.running,false);
    assert.equal(state.settings.allowLan,false);
    assert.match(await visibleText('#dashboardRows'),/:20001/);
    await click('#dashIp');
    assert.equal(await page.evaluate(()=>window.copied),'10.0.1.55:7898');
    await shot('共享端口',page.locator('.dash-ports'));
    state.pendingRestart=true;
    await refresh();
    assert.equal(await visibleText('#dashIp'),'10.0.1.55:7898');
    await toggle();
    await page.waitForFunction(()=>!lanSaving && !appState.systemEntry?.lanIp);
    state.pendingRestart=false;
    state.systemEntry=null;
    state.systemProxy.port=state.settings.systemPort=7890;
    state.nodes=state.nodes.filter(n=>!n.id.startsWith('extra')).concat(more(498));
    state.portInfo[20500]={note:'示例远端',tags:['重要标签']};
    await refresh();
    // 500 个端口仍然只有四条摘要，完整列表和查找都在多端口页。
    assert.equal(await page.locator('#dashboardRows .mini-port').count(),4);
    assert.equal(await visibleText('#dashboardCount'),'500');
    assert.equal(await page.locator('#dashManage').evaluate(el=>el.clientHeight),cardHeight);
    await click('#dashboardRows .mini-port');
    await wait('#view-nodes.active');
    for(const word of ['20500','重要标签','示例远端','新加坡 498']){
      await page.fill('#searchNodes',word);
      assert.equal(await page.locator('#nodeRows [data-manage="20500"]').count(),1);
    }
    await click('#nodeRows [data-manage="20500"]');
    assert.match(await visibleText('#portTitle'),/20500/);
    await click('#portCancel');
    await click('[data-view=dashboard]');
    state.nodes=state.nodes.filter(n=>!n.id.startsWith('extra')).map(n=>({...n,enabled:false,listening:false,localPort:0}));
    state.running=false;
    await refresh();
    assert.equal(await visibleText('#dashIp'),'10.0.1.55:7890');
    await confirmLan();
    await page.waitForFunction(()=>!lanSaving && appState.systemEntry?.lanIp);
    assert.equal(state.nodes.filter(n=>n.enabled).length,0);
    await toggle();
    await page.waitForFunction(()=>!lanSaving && !appState.systemEntry?.lanIp);
    await page.locator('#dashManage').press('Enter');
    await wait('#view-nodes.active');
    assert.equal(await page.getAttribute('[data-scope=all]','aria-pressed'),'true');
    await click('[data-view=system]');
    await click('#openCommands');
    await click('#systemCommands [data-shell=Terminal]');
    assert.match(await page.evaluate(()=>window.copied),/127\.0\.0\.1:7890/);
    await click('#closeCommands');
    await click('[data-view=dashboard]');
    await page.emulateMedia({colorScheme:'light'});
    if(out)await page.waitForTimeout(2600);
    await shot('本机入口');
    state.systemEntry=null;
    state.systemProxy={nodeId:null,port:0};
    await refresh();
    await wait('.exit-flag.turn[data-code=CN]');
    assert.equal(await page.inputValue('#exitScope'),'local');
    await shot('直连出口',page.locator('.quality'));
    assert.equal(await iconStyles(),1);
    await shot('检测浅色',page.locator('.service-tile'));
    await page.evaluate(()=>showOnlineExit([{ip:'2001:db8:aaaa:bbbb:cccc:dddd:eeee:ffff',country:'TW',family:6,org:'Example Telecom'}],null));
    assert.equal(await page.getAttribute('#exitResult .exit-flag','data-code'),'CN');
    assert.equal(await page.getAttribute('#exitResult .exit-region','data-code'),'TW');
    assert.equal(await visibleText('.quality-mark strong'),'—');
    assert.equal(await page.locator('.quality-ticks .lit').count(),0);
    assert.ok(await page.locator('.quality-copy').evaluate(el=>el.scrollWidth<=el.clientWidth+1));
    assert.match(await page.locator('#exitResult .exit-flag').evaluate(el=>getComputedStyle(el).backgroundImage),/svg\+xml/);
    assert.equal(calls.filter(c=>c.key.endsWith('/exit')).at(-1).scope,'local');
    // 离线以及关闭自动检测时，即使系统入口变化也不能发送网络检查。
    const before=requests();
    await page.selectOption('#exitScope','offline');
    state.systemProxy={nodeId:'personal-0',port:7890};
    await refresh();
    await page.waitForTimeout(850);
    assert.equal(requests(),before);
    await page.evaluate(()=>{$('autoExit').checked=false;$('autoExit').onchange()});
    await page.selectOption('#exitScope','system');
    await refresh();
    await page.waitForTimeout(850);
    assert.equal(requests(),before);
    assert.deepEqual(errors,[]);
    console.log(engine.name()+' · 仪表盘、动态国旗、匿名检测、局域网、500 个端口、按压与历史图标通过');
  } finally {await browser.close();}
})().catch(error=>{console.error(error);process.exitCode=1});
