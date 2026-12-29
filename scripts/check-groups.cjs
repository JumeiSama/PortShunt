'use strict';
// 用浏览器真实的流解码器处理乱序和拆分的中文错误消息。全部 HTTP 请求隔离，
// 仅使用本地虚构数据，保证运行检查时不会改变系统配置、订阅或代理选择。
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const {chromium,webkit}=require('playwright'),fixture=require('./site-fixture.cjs');
const engine=process.env.PORTSHUNT_WEBKIT?webkit:chromium,origin='http://127.0.0.1:23456';
(async()=>{
  const browser=await engine.launch(engine===chromium && !fs.existsSync(chromium.executablePath())
    ?{executablePath:process.env.PORTSHUNT_BROWSER||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'}:{});
  try {
    const page=await browser.newPage({viewport:{width:1260,height:850},colorScheme:'light',locale:'zh-CN'});
    const state=structuredClone(fixture.response('/api/state',{},'macos')),errors=[];
    state.display={language:'zh-CN',dashboard:[]};
    const ids=state.nodes.slice(0,6).map(n=>n.id);
    const many=Array.from({length:420},(_,i)=>({...state.nodes[0],id:'node-'+i,localPort:0,name:'北区 '+i}));
    state.nodes.push(...many);
    many.at(-1).name=state.nodes[0].name;
    state.catalog.groups=[
      state.catalog.groups[0],
      {id:'asia',name:'亚洲线路',kind:'select',selected:ids[0],members:ids},
      {id:'child',name:'海外媒体',kind:'select',selected:'asia',members:['asia',ids[0],ids[1]]},
      {id:'long #组',name:'备用线路',kind:'select',selected:many.at(-1).id,members:many.map(n=>n.id)},
      {id:'url',name:'独立目标',kind:'select',selected:ids[0],members:ids}
    ];
    state.catalog.delayKeys={url:'custom-test-address'};
    page.setDefaultTimeout(7500);
    page.on('pageerror',e=>{errors.push(e.message);console.error(e.message)});
    await page.route('**/*',route=>{
      const req=route.request(),url=new URL(req.url()),key=url.pathname;
      if(url.origin!==origin)return route.abort();
      if(key==='/api/state')return route.fulfill({json:state});
      if(key.startsWith('/api/'))return route.fulfill({json:fixture.response(key,req.postDataJSON(),'macos')});
      return route.fulfill({path:path.join(__dirname,'../frontend',key==='/'?'index.html':path.basename(key))});
    });
    await page.addInitScript(()=>{
      const fetchOriginal=window.fetch;
      window.fetch=async(url,opts)=>{
        if(url==='/api/diagnostics/delay') {
          const {id}=JSON.parse(opts.body);
          return new Promise(resolve=>{
            (window.singles??={})[id]=delay=>resolve(new Response(JSON.stringify({delay})));
          });
        }
        if(url==='/api/system-proxy' && JSON.parse(opts.body).action==='select')
          return new Promise(resolve=>{window.finishChoice=()=>resolve(new Response('{}'))});
        if(url!=='/api/diagnostics/delays')return fetchOriginal(url,opts);
        window.request=JSON.parse(opts.body);
        const stream=new ReadableStream({start(controller){
          const send=value=>new TextEncoder().encode(JSON.stringify(value)+'\n');
          // 最后一条明确留在挂起状态，直到调用放行函数或测试取消。
          controller.enqueue(send({index:3,delay:500}));
          const timeout=send({index:4,error:'连接超时（8 秒）'});
          controller.enqueue(timeout.slice(0,-7));
          controller.enqueue(timeout.slice(-7));
          [299,300,499].forEach((delay,index)=>controller.enqueue(send({index,delay,firstDelayMs:532})));
          window.complete=()=>{controller.enqueue(send({index:5,delay:33,fallback:true}));controller.close()};
          opts.signal.addEventListener('abort',()=>controller.error(new DOMException('Cancelled','AbortError')));
        }});
        return new Response(stream,{headers:{'Content-Type':'application/x-ndjson'}});
      };
    });
    const click=selector=>page.locator(selector).first().click();
    const shot=async name=>{if(process.env.PORTSHUNT_GROUP_PREVIEW)await page.screenshot({path:path.join(process.env.PORTSHUNT_GROUP_PREVIEW,name+'.png')})};
    const grid='[data-owner=asia]', first='[data-expand=asia]';
    await page.goto(origin);
    await page.locator('#sideVersion').filter({hasText:fixture.version}).waitFor();
    await click('[data-view=system]');
    assert.equal(await page.locator('.group-top [data-locate-group]').count(),4);
    assert.equal(await page.locator('.group-top [data-test-group] svg').count(),4);
    assert.equal(await page.locator('#view-system [role=switch], #systemNetwork, #routeValue').count(),0);
    const checkHeading=async()=>{
      // 缩短来源并和四个快捷操作一起靠标题对齐。窄窗口只换行重启和模式，
      // 不能让长名称挤掉任一按钮或留下旧的空白卡片。
      const rect=await page.locator('.topbar :is(#viewName,#systemSource,.routing-shortcuts button)').evaluateAll(nodes=>
        nodes.map(n=>{const r=n.getBoundingClientRect();return [r.left,r.top+r.height/2,r.width]}));
      assert.equal(rect.length,6);
      assert.ok(rect[1][2]>=115 && rect[1][2]<=181,JSON.stringify(rect));
      assert.ok(rect[1][0]-rect[0][0]-rect[0][2]<=24);
      for(let i=1;i<rect.length;i++){
        assert.ok(rect[i][0]>=rect[i-1][0]+rect[i-1][2]);
        assert.ok(Math.abs(rect[i][1]-rect[0][1])<2,JSON.stringify(rect));
      }
    };
    await checkHeading();
    // 覆盖静态按钮及 API 刷新后重新创建的组内、订阅操作。只比较可见的计算样式，
    // 避免主题变量或原生 WebKit 按钮的默认内边距让点击区和图标位置分离。
    const checkTools=async(selector,count)=>{
      const group=page.locator(selector).first();
      await group.waitFor();
      const shapes=await group.evaluate(el=>[...el.querySelectorAll(':scope > .icon-action')].map(b=>{
        // 徽标使用绝对定位。检查实际中心，能发现旧的 flex 规则将图标推到按钮边缘。
        const css=getComputedStyle(b), icon=b.querySelector('svg').getBoundingClientRect(), box=b.getBoundingClientRect();
        return [b.offsetWidth,b.offsetHeight,css.borderRadius,getComputedStyle(el).columnGap,
          icon.width,icon.height,Math.abs(icon.left+icon.right-box.left-box.right)<1,
          Math.abs(icon.top+icon.bottom-box.top-box.bottom)<1,!!b.getAttribute('aria-label')];
      }));
      assert.deepEqual(shapes,Array(count).fill([34,34,'10px','8px',18,18,true,true,true]),selector);
    };
    await checkTools('.routing-shortcuts',4);
    await checkTools('.group-actions',2);
    await page.locator('#openComposite').focus();
    await page.keyboard.press(engine===webkit && process.platform==='darwin'?'Alt+Tab':'Tab');
    assert.deepEqual(await page.evaluate(()=>[document.activeElement.id,
      getComputedStyle(document.activeElement).outlineWidth]),['openChain','2px']);
    await click('[data-view=subscriptions]');
    await checkTools('.subscription-import .button-row',2);
    await checkTools('.subscription-actions',3);
    assert.ok(await page.locator('.subscription-actions').first().evaluate(el=>
      getComputedStyle(el.querySelector('.danger')).color!==getComputedStyle(el.querySelector('button')).color));
    await click('[data-view=nodes]');
    await checkTools('#portTools',6);
    await page.hover('#importPorts');
    assert.equal(await page.locator('#actionHint').innerText(),'导入端口');
    await click('[data-view=system]');
    await page.mouse.move(0,0);
    assert.equal(await page.isVisible('.system-panel'),false);
    state.catalog.mode='global';
    await page.evaluate(()=>refresh());
    assert.equal(await page.isVisible('.system-panel #routeChoice'),true);
    assert.ok((await page.locator('.system-panel').boundingBox()).height<90);
    state.catalog.mode='rule';
    state.catalog.issue='测试告警';
    await page.evaluate(()=>refresh());
    assert.equal(await page.locator('.system-panel #systemHint').innerText(),'测试告警');
    delete state.catalog.issue;
    await page.evaluate(()=>refresh());
    assert.equal(await page.isVisible('.system-panel'),false);
    assert.equal(await page.locator('#view-subscriptions #openGroupIcons').count(),0);
    assert.equal(await page.locator('#view-system #groupSearchBox + #openGroupIcons').count(),1);
    await click('[data-test-group=asia]');
    await page.waitForFunction(()=>[...measured.values()].filter(v=>v.pending).length===1 && measured.size===6);
    assert.equal(await page.locator(grid).count(),0);
    // 在测速尚未结束时展开，已完成的读数要立刻有颜色。快速反向两次也应正常完成。
    const times=await page.evaluate(()=>{
      const head=document.querySelector('[data-expand=asia]');
      head.click();
      const duration=()=>document.querySelector('.group-body')?.getAnimations()[0]?.effect.getTiming().duration;
      const enter=duration();
      document.querySelector('[data-fold-group=asia]').click();
      const exit=duration();
      document.querySelector('[data-expand=asia]').click();
      return [enter,exit,duration()];
    });
    assert.deepEqual(times,[210,160,210]);
    await click('[data-expand=child]');
    await click('[data-expand=url]');
    const colors=()=>page.locator(grid+' .probe').evaluateAll(els=>els.map(el=>{
      const probe=document.createElement('span');
      el.parentNode.append(probe);
      probe.style.color='var(--'+({good:'green',bad:'red',slow:'amber',idle:'muted'})[el.dataset.tone]+')';
      const ok=getComputedStyle(probe).color===getComputedStyle(el).color;
      probe.remove();
      return [el.textContent.trim(),el.dataset.tone,ok,el.disabled];
    }));
    const pending=[['299 ms','good'],['300 ms','slow'],['499 ms','slow'],['500 ms','bad'],['超时','bad'],['测速中…','idle']].map(r=>[...r,true,false]);
    for(const theme of ['light','dark']){
      await page.emulateMedia({colorScheme:theme});
      await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme==='light'?'white':'black');
      await page.waitForTimeout(250);
      assert.deepEqual(await colors(),pending);
      assert.equal(await page.locator('[data-owner=child] [data-tone=good]').count(),2);
      assert.equal(await page.locator('[data-owner=url] [data-tone=good]').count(),0);
      await shot('groups-'+theme);
    }
    // 布局不重建节点，进行中的测速结果、展开状态、选择都应保留。
    assert.equal(await page.getAttribute('#groupList','data-layout'),'cards');
    await click('#openGroupIcons + #systemLayout');
    assert.equal(await page.getAttribute('#groupList','data-layout'),'list');
    assert.deepEqual(await colors(),pending);
    assert.equal(await page.locator(grid+' [aria-pressed=true]').count(),1);
    assert.equal(await page.locator(grid).evaluate(el=>el.children[0].offsetLeft===el.children[1].offsetLeft),true);
    await click('#systemLayout');
    await page.evaluate(()=>window.complete());
    await page.locator('[data-test-group=asia]:enabled').waitFor();
    assert.equal((await colors())[5][0],'33 ms *');
    // 切换中不应突然插入空白面板，也不应降低系统开关的不透明度。
    const member=page.locator(grid+' .member').nth(1);
    const rail=page.locator('#proxyButton + .flip [role=switch]');
    const before=(await member.boundingBox()).y;
    await member.click();
    await page.waitForFunction(()=>window.finishChoice && systemBusy);
    assert.equal(await page.isVisible('.system-panel'),false);
    assert.equal(await page.innerText('#systemState'),'已开启');
    assert.equal(await rail.getAttribute('aria-checked'),'true');
    assert.equal(await rail.evaluate(el=>getComputedStyle(el).opacity),'1');
    assert.ok(Math.abs((await member.boundingBox()).y-before)<1);
    state.catalog.groups[1].selected=ids[1];
    await page.evaluate(()=>finishChoice());
    await page.waitForFunction(id=>!systemBusy && currentRoute.leaf===id,ids[1]);
    assert.ok(Math.abs((await member.boundingBox()).y-before)<1);
    // 第六个节点仍在批次中。单点重测后让旧结果最后返回，仪表盘同时测试另一节点。
    await click('[data-test-group=asia]');
    await page.waitForFunction(()=>[...measured.values()].filter(v=>v.pending).length===1);
    await page.locator(grid+' .probe').nth(5).click();
    await click('[data-view=dashboard]');
    await click('.out-buttons .press button');
    await page.waitForFunction(ids=>ids.every(id=>window.singles?.[id]),[ids[5],ids[1]]);
    assert.equal(await page.isDisabled('#dashDelay'),true);
    await page.evaluate(ids=>{singles[ids[5]](85);singles[ids[1]](58)},ids);
    await page.waitForFunction(()=>!singleProbes.size && !!delayRun);
    assert.equal(await page.textContent('#dashDelay'),'58 ms');
    await page.evaluate(()=>window.complete());
    await page.waitForFunction(()=>!delayRun);
    await click('[data-view=system]');
    assert.equal((await colors())[5][0],'85 ms');
    assert.equal(await page.textContent('#testState'),'');
    // 取消一批保留尚未返回的单测，切换目标才废弃旧读数。
    await click('[data-test-group=asia]');
    await page.waitForFunction(()=>[...measured.values()].filter(v=>v.pending).length===1);
    await page.locator(grid+' .probe').nth(5).click();
    await click('#groupTest + .press button, #groupTest:visible');
    await page.waitForFunction(()=>!delayRun && singleProbes.size===1);
    await page.evaluate(id=>singles[id](39),ids[5]);
    await page.waitForFunction(()=>!singleProbes.size);
    assert.equal((await colors())[5][0],'39 ms');
    // 点击测试时已经展开，验证增量返回确实直接修改了按钮而非重绘后才变色。
    await click('[data-test-group=asia]');
    await page.waitForFunction(()=>[...measured.values()].filter(v=>v.pending).length===1 && measured.size===6);
    assert.deepEqual(await colors(),pending);
    await click('#groupTest + .press button, #groupTest:visible');
    await page.waitForFunction(()=>!delayRun);
    assert.equal(await page.textContent('#testState'),'');
    assert.equal((await colors())[0][0],'299 ms');
    assert.equal(await page.locator(grid+' .probe:disabled').count(),0);
    assert.equal(await page.locator(grid+' .probe svg').count(),1);
    assert.equal(await page.locator('.routing-shortcuts button').count(),4);
    await page.hover('#openChain');
    assert.equal(await page.locator('#actionHint').innerText(),'代理链');
    await click('#hideTimeout');
    assert.equal(await page.locator(grid+' .probe').count(),5);
    assert.equal(await page.locator(grid+' .probe:has-text("500 ms")').count(),1);
    await click('#sortDelay');
    assert.equal(await page.getAttribute('#sortDelay','aria-pressed'),'true');
    await click('#openGroupSearch');
    await page.locator('#groupSearch').fill('北区 1');
    await page.locator('#groupSearch').press('Escape');
    assert.equal(await page.isVisible('#groupSearch'),false);
    await click('#openGroupSearch');
    await page.locator('#groupSearch').fill('北区 1');
    await click('[data-locate-group="long #组"]');
    assert.equal(await page.locator('#groupSearch').inputValue(),'');
    const end=page.locator('.located [data-member="node-419"]');
    await end.waitFor();
    assert.ok(await end.evaluate(n=>n.closest('.members').scrollTop>0));
    // 组内定位是同步的，页面还在平滑滚动。等目标进入实际视口再检验首批顺序，
    // 否则不同平台会在滚动中途读到不同的可见成员。
    await page.waitForFunction(()=>{
      const rect=document.querySelector('.located [data-member="node-419"]')?.getBoundingClientRect();
      return rect && rect.top>=0 && rect.bottom<=innerHeight;
    });
    const ordered=await page.evaluate(()=>orderDelayTargets(collectMembers('long #组')).map(t=>t.id));
    assert.equal(new Set(ordered).size,420);
    assert.ok(ordered.slice(0,32).includes('node-419'));
    await click('#systemLayout');
    assert.ok(await end.evaluate(el=>el.getBoundingClientRect().top<el.closest('.members').getBoundingClientRect().bottom));
    await click('[data-locate-group=child]');
    assert.equal(await page.locator('.located [data-group=child][data-member=asia]').count(),1);
    await page.emulateMedia({reducedMotion:'reduce'});
    await click(first);
    assert.equal(await page.locator(grid).count(),0);
    await click(first);
    assert.equal(await page.locator(grid).evaluate(el=>el.parentNode.getAnimations().length),0);
    // 组网址按目标独立，用户手填网址后优先使用该地址，两个同名节点仍按 ID 区分。
    await click('[data-test-group=url]');
    await page.waitForFunction(()=>window.request.targets[0]?.group==='url');
    await page.evaluate(()=>window.complete());
    await page.locator('#delayUrl:enabled').fill('https://example.org/test');
    await click('[data-test-group=url]');
    await page.waitForFunction(()=>window.request.url==='https://example.org/test');
    assert.deepEqual(await page.evaluate(()=>window.request.targets),ids.map(id=>({id})));
    await page.evaluate(()=>window.complete());
    await page.locator('#delayUrl:enabled').waitFor();
    await click('#resetDelay');
    assert.equal(await page.locator('#delayUrl').inputValue(),'https://www.gstatic.com/generate_204');
    // 全部测速与单组测速共用取消入口。静默退出后允许再次启动。
    for (let i=0;i<2;i++){
      await click('#groupTest + .press button, #groupTest:visible');
      await page.waitForFunction(()=>delayRun && window.request.targets.length>6);
      await click('#groupTest + .press button, #groupTest:visible');
      await page.waitForFunction(()=>!delayRun);
      assert.equal(await page.textContent('#testState'),'');
    }
    state.subscriptions[0].name='超长订阅名称'.repeat(30);
    await page.evaluate(()=>refresh());
    assert.equal(await page.getAttribute('#systemSource','title'),state.subscriptions[0].name);
    for(const language of ['en','zh-CN'])for(const width of [740,920,1024,1280,1440]){
      state.display.language=language;
      await page.evaluate(()=>refresh());
      await page.setViewportSize({width,height:800});
      await checkHeading();
      const overflow=await page.evaluate(()=>[...document.querySelectorAll('.topbar,.system-panel,.group-top,.group-actions,#delayTools,.group-body,.system-main,.routing-shortcuts')]
        .filter(el=>el.scrollWidth>el.clientWidth+2).map(el=>[el.className,el.scrollWidth,el.clientWidth]));
      assert.deepEqual(overflow,[],String(width));
    }
    // 缩放后若标题、订阅与工具无法并排，四个按钮仍须同一行、保持顺序且完整可见。
    await page.setViewportSize({width:375,height:800});
    const positions=await page.locator('.routing-shortcuts button').evaluateAll(buttons=>
      buttons.map(button=>{const r=button.getBoundingClientRect();return [r.top,r.left,r.right]}));
    assert.ok(positions.every(([top,left,right],i)=>top===positions[0][0] && right<=375 &&
      left>=(i?positions[i-1][2]+8:0)),JSON.stringify(positions));
    await page.setViewportSize({width:1280,height:800});
    state.nodes=[];state.catalog={source:'',mode:'rule',groups:[]};state.subscriptions=[];
    await page.evaluate(()=>refresh());
    assert.equal(await page.isDisabled('#systemSource'),true);
    assert.equal(await page.locator('.group-top').count(),0);
    assert.deepEqual(errors,[]);
    console.log('OK · 组内定位、420 个同名与嵌套候选、切换动画、流式着色、取消、网址优先级、六种宽度及空订阅');
  }finally{await browser.close()}
})().catch(e=>{console.error(e);process.exitCode=1});
