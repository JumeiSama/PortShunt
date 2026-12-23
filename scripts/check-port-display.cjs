'use strict';
// 只用离线示例数据复现 Windows 的状态行、收藏与延迟列。所有请求在浏览器内拦截，
// 不触碰本机订阅、系统代理或当前正在使用的端口。
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium, webkit } = require('playwright');
const fixture = require('./site-fixture.cjs');
const origin = 'http://127.0.0.1:23456';
const engine = process.env.PORTSHUNT_WEBKIT ? webkit : chromium;
(async () => {
  const browser = await engine.launch(engine === chromium && !fs.existsSync(chromium.executablePath())
    ? {executablePath:process.env.PORTSHUNT_BROWSER || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'} : {});
  const dir = path.join(__dirname,'../target/qa');
  fs.mkdirSync(dir,{recursive:true});
  try {
    for (const language of ['zh-CN','en']) {
      const page = await browser.newPage({viewport:{width:1280,height:840},colorScheme:'dark',reducedMotion:'reduce'});
      const errors = [];
      page.on('pageerror', error => errors.push(error.message));
      const state = structuredClone(fixture.response('/api/state',{},'windows'));
      state.display = {language,dashboard:[]};
      state.portsHealth = {checkedSeconds:0,fresh:true,events:{}};
      state.cores.target = 'windows-amd64';
      const first = state.nodes[0], second = state.nodes[7];
      Object.assign(first,{name:'HK 香港 01 | 1x HK',favorite:false,delayMs:92,firstDelayMs:5844});
      Object.assign(second,{delayMs:3014,firstDelayMs:null});
      await page.route('**/*', async route => {
        const request = route.request(), url = new URL(request.url()), key = url.pathname;
        if (url.origin !== origin) return route.abort();
        const reply = json => route.fulfill({json});
        if (key === '/window') return reply({});
        if (key === '/api/state') return reply(state);
        if (key === '/api/nodes/favorite') {
          const {id,favorite} = request.postDataJSON();
          state.nodes.find(node => node.id === id).favorite = favorite;
          return reply({saved:true});
        }
        if (key.startsWith('/api/')) return reply(fixture.response(key,request.postDataJSON(),'windows'));
        return route.fulfill({path:path.join(__dirname,'../frontend',key==='/'?'index.html':path.basename(key))});
      });
      await page.goto(origin);
      await page.click('[data-view=nodes]');
      for (const id of ['openHealth','openPortTemplates','openPortPolicies','scanPorts','testButton']) {
        const icon=page.locator('#'+id);
        assert.equal(await icon.locator('svg').count(),1);
        const label=await icon.getAttribute('aria-label');
        assert.ok(label);
        await icon.hover();
        await page.waitForFunction(name=>!$('actionHint').hidden && $('actionHint').textContent.includes(name),label,{timeout:3000});
      }
      const star = page.locator('[data-star="personal-0"]');
      await star.waitFor();
      assert.equal(await star.locator('svg path').count(),1);
      assert.equal(await star.locator('svg').evaluate(el=>getComputedStyle(el).fill),'none');
      assert.equal(await page.innerText('[data-node=personal-0] .port-delay'),'92 ms');
      assert.match(await page.getAttribute('[data-node=personal-0] .port-delay','title'),language==='en'?/First 5844 ms/:/首连 5844 ms/);
      assert.match(await page.innerText('[data-node=office-1] .port-delay'),language==='en'?/First only/:/仅首连/);
      // 第一条应在第二条仍被网络阻塞时出现。第二行故意带旧端口，不能覆盖现有读数。
      await page.evaluate(()=>{
        const realFetch=window.fetch;
        window.fetch=(url,options)=>{
          if(url!=='/api/test')return realFetch(url,options);
          if(options.headers.Accept!=='application/x-ndjson')throw Error('expected NDJSON');
          const stream=new ReadableStream({start(controller){
            const send=row=>controller.enqueue(new TextEncoder().encode(JSON.stringify(row)+'\n'));
            send({id:'personal-0',port:20001,delayMs:47,firstDelayMs:208,success:true});
            send({id:'office-1',port:30002,delayMs:19,firstDelayMs:80,success:true});
            window.finishPorts=()=>{
              send({done:true,count:2});
              controller.close();
              window.fetch=realFetch;
            };
          }});
          return Promise.resolve(new Response(stream,{headers:{'Content-Type':'application/x-ndjson'}}));
        };
      });
      await page.click('#testButton + .press button, #testButton:visible');
      await page.waitForFunction(()=>$('testButton').disabled &&
        document.querySelector('[data-node=personal-0] .port-delay').textContent==='47 ms',null,{timeout:5000});
      assert.match(await page.innerText('[data-node=office-1] .port-delay'),language==='en'?/First only/:/仅首连/);
      await page.evaluate(()=>window.finishPorts());
      await page.waitForFunction(()=>!$('testButton').disabled);
      for (const [width,font] of [[920,14],[1024,18],[1051,12],[1191,14],[1280,14],[1440,18]]) {
        await page.setViewportSize({width,height:840});
        const violations = await page.evaluate(async size => {
          document.documentElement.style.setProperty('--ui-size',size+'px');
          await document.fonts.ready;
          await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));
          const issues = [];
          const rect = selector => {
            const source = document.querySelector(selector);
            // 玻璃分段和主按钮挂载后，原生源控件隐藏，量取实际可点击的同级控件。
            return (source.getBoundingClientRect().width ? source : source.nextElementSibling || source).getBoundingClientRect();
          };
          const start = selector => rect(selector).left + parseFloat(getComputedStyle(document.querySelector(selector)).paddingLeft);
          const row = '[data-node=personal-0] ';
          const align = (name,values) => {
            if (Math.max(...values)-Math.min(...values)>1) issues.push([name,...values]);
          };
          // 比较文字起点和首行中心，避免仅凭截图判断中英文字体、DPI 和按钮默认边距。
          align('panel',[rect('#nodeTabs').left,rect('#portSummary').left,rect('#nodesCount').left]);
          if (innerWidth>=1280 && size<=14 && document.documentElement.lang!=='en') {
            const centers=['#nodeTabs','#searchNodes','#favoritesOnly','#disableSelected','#testButton','#nodeSource'].map(s=>rect(s).top+rect(s).height/2);
            align('toolbar',centers);
          }
          if(document.querySelector('#portHealthSummary')) issues.push('unexpected polling summary');
          align('node',[start('#portsTable th:nth-child(3)'),...['.node-name','.node-meta','.manage-port'].map(key=>rect(row+key).left)]);
          align('address',[start('#portsTable th:nth-child(7)'),rect(row+'.copy-address').left]);
          align('delay',[start('#portsTable th:last-child'),start(row+'.port-delay')]);
          align('star',['.star','.node-name'].map(key=>{const b=rect(row+key);return b.top+b.height/2;}));
          for (const el of document.querySelectorAll('.port-delay small,#favoritesOnly')) {
            if (el.scrollWidth>el.clientWidth+1) issues.push([el.className,el.scrollWidth,el.clientWidth]);
          }
          if (document.documentElement.scrollWidth > innerWidth+1) issues.push('window overflow');
          return issues;
        },font);
        if (width===1280 || violations.length) await page.screenshot({path:path.join(dir,`ports-${engine.name()}-${language}-${width}.png`)});
        assert.deepEqual(violations,[],`${language} ${width} / ${font}px ${JSON.stringify(violations)}`);
      }
      await page.click('#favoritesOnly');
      assert.equal(await star.count(),0);
      await page.click('#favoritesOnly');
      await star.click();
      await page.waitForSelector('[data-star=personal-0][aria-pressed=true]');
      assert.notEqual(await star.locator('svg').evaluate(el=>getComputedStyle(el).fill),'none');
      await page.click('#favoritesOnly');
      assert.equal(await page.locator('#nodeRows .star').count(),2);
      await page.evaluate(()=>setScope('all'));
      assert.equal(await page.locator('#favoritesOnly svg').count(),1);
      assert.equal(await page.getAttribute('#favoritesOnly','aria-pressed'),'false');
      // 分组标题的跨列数也要随隐藏列变化，否则 WebKit 为不存在的列留白。
      // 大订阅使用表内滚动，不能让整个窗口滚走操作栏或遮住最后一行。
      state.nodes.push(...Array.from({length:230},(_,i)=>({...second,id:'extra-'+i,
        name:'Long name '.repeat(10)+i,enabled:false,localPort:0,subscriptionId:'personal'})));
      await page.evaluate(()=>{document.documentElement.style.setProperty('--ui-size','14px');return refresh()});
      assert.equal(await page.locator('#selectAll:visible').count(),0);
      assert.ok(await page.locator('.source-card').count()>=2);
      await page.click('[data-pick-group=personal]');
      assert.ok(await page.isChecked('[data-pick-group=personal]'));
      assert.ok(!await page.isChecked('[data-pick-group=office]'));
      await page.click('[data-pick-group=personal]');
      await page.click('[data-fold=personal]');
      for (const width of [1280,920,1051,1191,1440]) {
        await page.setViewportSize({width,height:840});
        await page.waitForFunction(()=>document.querySelector('.node-group [colspan]').colSpan===
          [...document.querySelectorAll('#portsTable th')].filter(el=>el.offsetWidth).length-1);
        // 长域名与端口保留在 title，正常字号下不应把一行撑到两倍高度。
        const row=page.locator('[data-node=personal-0]');
        assert.ok(await row.evaluate(el=>el.offsetHeight<=90),String(width));
        const host=row.locator('.server-cell');
        if(await host.isVisible()) {
          assert.equal(await host.getAttribute('title'),await host.textContent());
          assert.equal(await host.locator('span').evaluate(el=>getComputedStyle(el).whiteSpace),'nowrap');
        }
        const [height,overflow,name,end]=await page.evaluate(()=>{
          const box=document.querySelector('.grouped-table');
          box.scrollTop=box.scrollHeight;
          const result=[box.clientHeight,box.scrollWidth-box.clientWidth,
            document.querySelector('[data-node=extra-229] .node-name').clientWidth,
            document.querySelector('#nodeRows tbody:last-child tr:last-child').getBoundingClientRect().bottom-box.getBoundingClientRect().bottom];
          box.scrollTop=0;
          return result;
        });
        assert.ok(height>480 && overflow<=1 && name>=85 && Math.abs(end+11)<=1,
          JSON.stringify({language,width,height,overflow,name,end}));
      }
      // 点卡片只勾选，键盘也能取消，不能触发实际分配端口。
      await page.click('#portLayout');
      assert.ok(!await page.isVisible('#portsTable thead'));
      assert.ok(await page.locator('.source-card').first().evaluate(el=>parseInt(getComputedStyle(el).borderRadius)>=12));
      const box=page.locator('[data-node=extra-0] .node-select');
      await page.click('[data-node=extra-0] .node-name');
      assert.ok(await box.isChecked());
      assert.ok(!await page.isChecked('[data-node=extra-0] .node-toggle'));
      await box.press('Space');
      assert.ok(!await box.isChecked());
      await box.press('Space');
      await page.click('#portLayout');
      assert.ok(await box.isChecked());
      await page.fill('#searchNodes','Long name');
      await page.click('#portLayout');
      assert.equal(await page.locator('#nodeRows [data-node]').count(),230);
      assert.ok(await box.isChecked());
      await page.setViewportSize({width:920,height:840});
      assert.ok(await page.locator('.grouped-table').evaluate(el=>el.scrollWidth<=el.clientWidth+1));
      await page.reload();
      await page.click('[data-view=nodes]');
      await page.evaluate(()=>setScope('all'));
      assert.equal(await page.getAttribute('.grouped-table','data-layout'),'cards');
      assert.equal(await page.getAttribute('#groupList','data-layout'),'cards');
      assert.deepEqual(errors,[]);
      await page.close();
    }
    console.log(engine.name(),'中英文、6 种窗口、3 种字号、SVG 收藏和两种延迟读数通过');
  } finally { await browser.close(); }
})().catch(error=>{console.error(error);process.exitCode=1;});
