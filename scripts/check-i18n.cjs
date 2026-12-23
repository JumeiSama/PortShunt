'use strict';
// 使用真实构建的 HTML、React 玻璃控件和离线词典。所有 HTTP 请求在浏览器内拦截，
// 偏好仅写入本测试的内存快照。不会读取用户订阅、触发代理/TUN 或向外发送数据。
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {chromium} = require('playwright');
const fixture = require('./site-fixture.cjs');
const source = path.join(__dirname,'../frontend');
const origin = 'http://127.0.0.1:23456';
const samples = [[920,640],[1100,760],[1440,900],[1920,1080],[768,620]];
const run = async () => {
  const browser = await chromium.launch({
    executablePath:fs.existsSync(chromium.executablePath()) ? undefined :
      process.env.PORTSHUNT_BROWSER || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
  });
  try {
    const page = await browser.newPage({
      viewport:{width:920,height:640},locale:'zh-CN',colorScheme:'light',reducedMotion:'reduce'
    });
    page.setDefaultTimeout(7000);
    const errors=[], calls=[], state=structuredClone(fixture.response('/api/state',{},'windows'));
    page.on('pageerror',e=>{errors.push(e.message);console.error(e.message)});
    // 故意让用户数据与静态、动态 UI 文案重名，且让 WebView 语言和宿主语言相反。
    state.cores.target='windows-arm64';
    state.display={language:'system',dashboard:[]};
    state.subscriptions[0].name='系统代理';
    state.nodes[0].name='连接失败';
    state.nodes[7].name='已选节点 · 8';
    state.portInfo[20001]={note:'下载',tags:[]};
    state.advanced={revision:'',links:{},ports:{},profiles:[],broken:{},blocked:{}};
    await page.addInitScript(()=>{window.__PORTSHUNT_LOCALE__='en'});
    await page.route('**/*',async route=>{
      const req=route.request(), url=new URL(req.url()), api=url.pathname, body=req.postDataJSON();
      if (url.origin!==origin) {errors.push('Unexpected remote request');return route.abort();}
      const send=json=>route.fulfill({json});
      if (api==='/window') return send({});
      if (!api.startsWith('/api/')) return route.fulfill({path:path.join(source,api==='/'?'index.html':path.basename(api))});
      if (body) calls.push([api,body]);
      if (api==='/api/state') return send(state);
      if (api==='/api/settings/display') {state.display=body;return send(body);}
      if (api==='/api/advanced') return send(state.advanced);
      if (api==='/api/settings/pac') return send({enabled:false,script:'// 系统代理'});
      if (api==='/api/ports/health') return send({
        minutes:0,ports:{20001:{id:'personal-0',exitId:'personal-0',listening:true}},
        scores:{},apps:{ports:{20001:{'系统代理':4}}}
      });
      if (api==='/api/logs') return send({logs:['连接失败']});
      if (api==='/api/subscriptions/document' && body.section==='network') {
        const defaults={dns:'https://dns.example/dns-query',dnsPolicy:'',fakeIp:true,fakeFilter:'',
          stack:'mixed',mtu:1500,strictRoute:false,dnsHijack:true,interface:'',excludeAddress:''};
        return send({revision:'v1',defaults,network:Object.fromEntries(Object.keys(defaults).map(k=>[k,null]))});
      }
      const data=fixture.response(api,body,'windows');
      if (api==='/api/monitor' && body.action==='list') {
        data.connections[0].app='系统代理';
        data.connections[0].route=['已选节点 · 8','系统代理'];
        data.connections[3].app='Music $& 系统代理';
      }
      if (api==='/api/subscriptions/document' && body.section==='file') data.text='# 规则\n' + data.text;
      return send(data);
    });

    const $=selector=>page.locator(selector).first();
    const text=selector=>$(selector).textContent();
    const click=selector=>$(selector).click();
    const view=key=>click('[data-view='+key+']');
    const shown=selector=>$(selector).waitFor();
    const frames=()=>page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(()=>resolve()))));
    const language=async (setting,expected)=>{
      await $('#displayLanguage').selectOption(setting);
      await page.waitForFunction(value=>document.documentElement.lang===value,expected);
      await frames();
    };
    const fit=async (name,selectors)=>{
      for (const [width,height] of samples) {
        await page.setViewportSize({width,height});
        await frames();
        const spill=await page.evaluate(selectors=>{
          const errs=[];
          if(document.querySelector('.main-area').getBoundingClientRect().top>=innerHeight)errs.push('main area');
          if(document.documentElement.scrollWidth>innerWidth+2)errs.push('html');
          for (const node of document.querySelectorAll(selectors)) {
            if(!node.clientWidth)continue;
            if(node.scrollWidth>node.clientWidth+2)errs.push([node.id||node.className||node.tagName,node.scrollWidth,node.clientWidth]);
            if(node.tagName==='DIALOG') {
              const b=node.getBoundingClientRect();
              if(b.left<-1||b.right>innerWidth+1||b.top<-1||b.bottom>innerHeight+1)errs.push('dialog');
            }
          }
          return errs;
        },selectors);
        const dir=process.env.PORTSHUNT_I18N_SCREENSHOTS;
        if(dir) {
          fs.mkdirSync(dir,{recursive:true});
          await page.screenshot({path:path.join(dir,name+'-'+width+'.png'),animations:'disabled'});
        }
        assert.deepEqual(spill,[],name+' '+width+'px '+JSON.stringify(spill));
      }
      await page.setViewportSize({width:920,height:640});
    };

    await page.goto(origin);
    await shown('#serviceResults .service-line');
    await shown('.optics [role=radio]');
    assert.equal(await $('html').getAttribute('lang'),'en');
    assert.equal(await text('#viewName'),'Dashboard');
    assert.equal(await text('#platformLabel'),'Windows · ARM64');
    assert.deepEqual(await page.evaluate(()=>[
      ['macos','darwin-arm64'],['macos',null],['windows','windows-amd64'],
      ['linux','linux-amd64'],['linux','linux-arm64'],['windows','darwin-arm64'],['linux',null]
    ].map(args=>desktopPlatformLabel(...args))),[
      'macOS · Apple Silicon','macOS','Windows · x64','Linux · x64','Linux · ARM64','Windows','Linux'
    ]);
    assert.equal(await text('#systemOverview'),'连接失败');
    assert.equal(await text('#quotaOverview>div:last-child b'),'系统代理');
    assert.equal(await text('#systemSource option[value=personal]'),'系统代理');
    assert.equal(await text('#testMinutes option[value="0"]'),'Off');
    assert.match(await $('#pacScript').getAttribute('placeholder'),/bypass/i);
    assert.match(await $('#toggleRail').getAttribute('aria-label'),/sidebar/i);
    assert.match(await $('.service-line').getAttribute('title'),/signing in/);
    // 成功时主界面只保留服务回显的地区，英文解释移到悬停提示。
    assert.match(await text('#serviceResults'),/NetflixSGChatGPTJPDisney\+LimitedClaudeTW · VerifyYouTubeHKGeminiUSTikTokReachableGitHubReachable/);
    assert.doesNotMatch(await text('#serviceResults'),/入口可达/);
    // 检查原始模板的所有静态文本和可访问性特性。不修改作为业务标识的 value。
    const untranslated=await page.evaluate(html=>{
      const doc=new DOMParser().parseFromString(html,'text/html'),missing=new Set();
      const check=s=>{const t=s?.trim();if(t&&/[\u3400-\u9fff]/.test(t)&&window.psT(t)===t)missing.add(t)};
      for (const el of doc.querySelectorAll('*')) {
        if (el.matches('script,style,[translate=no]:not(textarea)'))continue;
        for (const k of ['title','aria-label','aria-valuetext','placeholder','alt','label'])check(el.getAttribute(k));
        if (!el.matches('textarea,code'))for (const child of el.childNodes)if(child.nodeType===3)check(child.data);
      }
      return [...missing];
    },fs.readFileSync(path.join(source,'index.html'),'utf8'));
    assert.deepEqual(untranslated,[]);
    // 在浏览器里验证源词典与实际包逐项一致。用不同数字验证每个动态占位符，
    // 尤其是英文中参数顺序不同或短模板会吞掉长句的情况。
    const files=fs.readdirSync(source).filter(name=>/^locale-.*\.json$/.test(name)).sort();
    const priority=['locale-errors.json','locale-desktop.json'];
    const ordered=[priority[0],...files.filter(file=>!priority.includes(file)),priority[1]];
    const words=Object.assign({},...ordered.map(name=>JSON.parse(fs.readFileSync(path.join(source,name),'utf8'))));
    const stale=await page.evaluate(words=>{
      const sample=(_,n)=>String(101+Number(n));
      return Object.entries(words).filter(([cn,en]) =>
        window.psT(cn)!==en || window.psT(cn.replace(/\{(\d+)\}/g,sample))!==en.replace(/\{(\d+)\}/g,sample)
      ).map(([cn])=>cn);
    },words);
    assert.deepEqual(stale,[],'Check the placeholders and run npm run build:ui');
    assert.deepEqual(await page.evaluate(()=>[
      window.psT('已选节点 · 8'),window.psT('端口 20123 已占用，请选择其他端口'),
      window.psT('选择 连接失败 $& <label>'),window.psT('无关 text · 连接失败'),
      window.psT('选择 '+'长'.repeat(50000)).length
    ]),['Selected · 8',words['端口 {0} 已占用，请选择其他端口'].replace('{0}','20123'),
      'Select 连接失败 $& <label>','无关 text · 连接失败',50003]);

    await fit('dashboard','.topbar,#pageActions,.view.active .deck,.nav-item');
    await view('settings');
    const guardLabel='.setting-toggle:has(#guard) + .flip label';
    if(await $(guardLabel).count())assert.match(await text(guardLabel),/proxy guard/i);
    await $('#dns').fill('系统代理');
    await $('#pacPanel summary').click();
    await page.waitForFunction(()=>document.getElementById('pacScript').value==='// 系统代理');
    const testText=await page.evaluate(()=>{
      const host=document.createElement('div');
      host.id='languageProbe';host.hidden=true;
      host.innerHTML='<button title="关闭">  关闭  </button><span translate="no">系统代理</span><code>连接失败</code>';
      host.querySelector('button').onclick=()=>host.dataset.pressed='yes';
      document.body.append(host);
      return new Promise(resolve=>requestAnimationFrame(()=>resolve(host.textContent)));
    });
    assert.equal(testText,'  Close  系统代理连接失败');
    await page.evaluate(()=>{
      const button=document.querySelector('#languageProbe button');
      button.firstChild.data='  更新失败：ECONNRESET  ';
      button.title='连接失败';
      button.click();
    });
    assert.equal(await $('#languageProbe').getAttribute('data-pressed'),'yes');
    assert.equal(await $('#languageProbe button').getAttribute('title'),'Connection failed');
    assert.match(await text('#languageProbe button'),/^  Update failed.*ECONNRESET  $/);
    await language('zh-CN','zh-CN');
    assert.equal(await text('#viewName'),'应用设置');
    assert.equal(await text('#languageProbe button'),'  更新失败：ECONNRESET  ');
    assert.equal(await $('#languageProbe button').getAttribute('title'),'连接失败');
    assert.equal(await $('#toggleRail').getAttribute('aria-label'),'收起侧栏');
    if(await $(guardLabel).count())assert.match(await text(guardLabel),/系统代理守卫/);
    assert.equal(await text('#nodeTabs button'),'已选节点 · 2');
    assert.equal(await $('#logType option[value="系统代理"]').getAttribute('value'),'系统代理');
    assert.equal(await $('#dns').inputValue(),'系统代理');
    assert.equal(await $('#pacScript').inputValue(),'// 系统代理');
    await language('en','en');
    assert.equal(await text('#nodeTabs button'),'Selected · 2');
    assert.equal(await text('#viewName'),'Settings');
    if(await $(guardLabel).count())assert.match(await text(guardLabel),/proxy guard/i);
    await $('#pacPanel summary').click();
    assert.deepEqual(calls.filter(([api])=>api==='/api/settings/display').map(([,b])=>b.language),['zh-CN','en']);
    // 模拟重复回读，页面处于空闲时不得反复替换文案或触发自己的观察器。
    assert.equal(await page.evaluate(async()=>{
      const button=document.querySelector('#languageProbe button');
      let updates=0;
      const observer=new MutationObserver(records=>updates+=records.length);
      observer.observe(button,{attributes:true,childList:true,subtree:true,characterData:true});
      for(let i=0;i<500;i++)window.psSetLanguage('en');
      await new Promise(resolve=>requestAnimationFrame(resolve));
      observer.disconnect();
      return updates;
    }),0);

    // 大批量新增节点以及持续刷新的仪表盘应只处理新增内容。静态区域不得反复写回，
    // 逐项插入后用户名称、内部 ID、可访问性标签均应保持一致。
    const bulk=await page.evaluate(async()=>{
      const host=document.getElementById('languageProbe');
      const fragment=document.createDocumentFragment();
      for(let i=0;i<600;i++){
        const item=document.createElement('button');
        item.dataset.id='系统代理-'+i;
        item.title='分配端口 连接失败 '+i;
        item.innerHTML='<span class="node-name">系统代理</span>连接失败';
        fragment.appendChild(item);
      }
      host.replaceChildren(fragment);
      await new Promise(resolve=>requestAnimationFrame(resolve));
      const good=[...host.children].filter((item,i)=>item.textContent==='系统代理Connection failed'
        && item.title==='Assign a port to 连接失败 '+i && item.dataset.id==='系统代理-'+i).length;
      host.remove();
      return good;
    });
    assert.equal(bulk,600);
    await view('nodes');
    assert.equal(await text('[data-node=personal-0] .node-name'),'连接失败');
    assert.equal(await text('[data-node=personal-0] .node-meta'),'系统代理');
    assert.equal(await $('.manage-port').getAttribute('title'),'下载');
    assert.equal(await text('[data-node=office-1] .node-name'),'已选节点 · 8');
    await fit('nodes','.topbar,#pageActions,.nav-item,#portTools,#portsTable th');
    await click('#openHealth');
    await shown('#healthRows .health-row');
    assert.match(await text('#healthRows'),/系统代理 ×4/);
    await fit('health','#healthDialog,#healthBody,#healthRows,.health-row,.health-flex');
    await click('#healthClose');
    await page.getByRole('radio',{name:'All nodes · 12',exact:true}).click();
    await click('[data-fold=personal]');
    assert.equal(await text('[data-fold=personal] strong'),'系统代理');
    assert.equal(await text('[data-node=personal-0] .node-name'),'连接失败');
    await view('system');
    await click('#openComposite');
    await shown('#rsOptions label');
    assert.equal(await text('#rsOptions b'),'连接失败');
    await fit('routing','#routingStudio,#routingContent,#routingTools,.rs-body,#routingStudio footer');
    await click('#routingClose');
    await view('subscriptions');
    assert.equal(await page.locator('[data-sub-action=edit]').first().getAttribute('aria-label'),'Edit');
    assert.match(await text('.subscription-details small[title]'),/^personal\.example · Updated .* · 3 groups$/);
    await view('system');
    await click('#openGroupIcons');
    await shown('#iconStyles [aria-pressed=true]');
    assert.match(await text('#iconStyles'),/Outline.*Duotone.*Tinted tiles/);
    assert.equal(await text('#iconScope option[value=personal]'),'系统代理');
    await fit('icons','#groupIcons,#iconStyles,#iconStyles button');
    await click('#closeGroupIcons');
    await view('subscriptions');
    await click('[data-sub-action=edit]');
    await shown('#renameDialog');
    const editor=$('#renameDialog');
    const tab=name=>editor.getByRole('radio',{name,exact:true}).click();
    assert.equal(await $('#renameInput').inputValue(),'系统代理');
    await tab('File');
    await shown('#subText');
    assert.match(await $('#subText').inputValue(),/^# 规则/);
    assert.match(await text('.codeBox pre'),/^# 规则/);
    await tab('Rules');
    await shown('.orderRow');
    assert.equal(await text('.inspector .bar h2'),'Edit rule');
    await fit('editor','#renameDialog,#renameDialog header,.bodyArea,.patchMode,.switcher');
    await tab('Manage');
    await shown('.netGrid');
    await fit('network','#renameDialog,#renameDialog header,.bodyArea,.configNav,.netGrid,.configScroll,.switcher');
    await page.keyboard.press('Escape');
    await editor.waitFor({state:'detached'});

    await view('connections');
    await shown('[data-detail=connection-0]');
    await click('#pauseLive');
    assert.match(await text('[data-detail=connection-0]'),/系统代理.*已选节点 · 8/);
    await click('[data-detail=connection-0]');
    assert.match(await text('#detailBody'),/Request timeline/);
    assert.match(await text('#detailBody'),/已选节点 · 8/);
    await click('#dismissDetail');
    const inferred='Music $& 系统代理 (inferred)';
    assert.ok((await text('[data-detail=connection-3]')).includes(inferred));
    await click('[data-detail=connection-3]');
    assert.ok((await text('#detailBody')).includes(inferred));
    await click('#dismissDetail');
    await view('logs');
    await page.waitForFunction(()=>document.getElementById('logOutput').textContent==='连接失败');
    await view('dashboard');
    await frames();
    assert.equal(calls.filter(([api])=>api==='/api/diagnostics/exit').length,1);
    assert.equal(calls.filter(([api])=>api==='/api/diagnostics/services').length,1);
    assert.deepEqual(await page.evaluate(()=>{
      delete window.__PORTSHUNT_LOCALE__;
      const first=window.psSetLanguage('system');
      window.__PORTSHUNT_LOCALE__='de-DE';
      return [first,window.psSetLanguage('system')];
    }),['zh-CN','en']);
    await frames();
    assert.deepEqual(errors,[]);
    console.log('OK · '+Object.keys(words).length+' 条离线文案，双向语言切换、动态数据保护、玻璃控件与 '+samples.length+' 种窗口宽度');
  } finally {await browser.close();}
};
run().catch(error=>{console.error(error);process.exitCode=1;});
