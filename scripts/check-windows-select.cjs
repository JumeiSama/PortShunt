'use strict';
// 用 Windows 平台状态加载真实客户端，确认打开的是可命中、可滚动的顶层选项。
// 只检查收起时的边框无法发现深色主题下系统弹出的白底列表。
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const {chromium}=require('playwright'),fixture=require('./site-fixture.cjs');
const origin='http://127.0.0.1:23456', out=process.env.PORTSHUNT_SELECT_PREVIEW;
(async()=>{
  const browser=await chromium.launch({executablePath:fs.existsSync(chromium.executablePath())?
    undefined:process.env.PORTSHUNT_BROWSER||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  try {
    const page=await browser.newPage({viewport:{width:1280,height:860},locale:'zh-CN',colorScheme:'dark'});
    const state=structuredClone(fixture.response('/api/state',{},'windows')),changes=[],errors=[];
    state.cores.target='windows-amd64';
    state.systemProxy.nodeId='system';
    state.tun.enabled=false;
    let finishChoice;
    page.setDefaultTimeout(5000);
    page.on('pageerror',err=>errors.push(err.message));
    await page.route('**/*',route=>{
      const req=route.request(),url=new URL(req.url()),key=url.pathname;
      if(url.origin!==origin)return route.abort();
      if(key==='/window')return route.fulfill({json:{}});
      if(key==='/api/state')return route.fulfill({json:state});
      if(key==='/api/system-proxy'){
        const body=req.postDataJSON();
        if(body.action==='select')return new Promise(resolve=>{
          finishChoice=()=>{
            state.catalog.groups.find(g=>g.id===body.group).selected=body.member;
            resolve(route.fulfill({json:{}}));
          };
        });
        changes.push(body);
        state.catalog.source=body.source;
        return route.fulfill({json:{}});
      }
      if(key.startsWith('/api/'))return route.fulfill({json:fixture.response(key,req.postDataJSON(),'windows')});
      return route.fulfill({path:path.join(__dirname,'../frontend',key==='/'?'index.html':path.basename(key))});
    });
    await page.goto(origin);
    const source=page.locator('#systemSource');
    const exit=page.locator('.windows #exitScope');
    await exit.waitFor();
    await page.waitForFunction(()=>$('exitScope').value==='system');
    const short=(await exit.boundingBox()).width;
    await exit.selectOption('personal-0');
    assert.ok(short<100 && (await exit.boundingBox()).width>short);
    await exit.selectOption('system');
    assert.equal((await exit.boundingBox()).width,short);
    await page.locator('.windows [data-view=system]').click();
    await page.locator('[data-expand=asia]').click();
    const member=page.locator('[data-group=asia][data-member=personal-1]');
    await member.waitFor();
    await page.waitForFunction(()=>!document.querySelector('.group-body').getAnimations().length);
    const position=()=>page.evaluate(()=>{
      const control=document.querySelector('#proxyButton + .flip [role=switch]');
      const style=getComputedStyle(control);
      return [control.getAttribute('aria-checked'),style.opacity,style.backgroundColor,
        getComputedStyle(control.querySelector('.switch-thumb')).transform,
        $('systemState').innerText,document.querySelector('[data-expand=asia]').getBoundingClientRect().top,
        document.querySelector('.app-shell').scrollTop];
    });
    const initial=await position();
    assert.equal(initial[0],'true');
    await member.click();
    await page.waitForFunction(()=>systemBusy);
    await page.evaluate(()=>refresh());
    assert.deepEqual(await position(),initial);
    finishChoice();
    await page.waitForFunction(()=>!systemBusy && currentRoute.leaf==='personal-1');
    assert.deepEqual(await position(),initial);
    const shot=async name=>{if(out)await page.screenshot({path:path.join(out,name+'.png'),animations:'disabled'})};
    const open=async()=>{
      await source.click();
      await page.waitForSelector('#systemSource:open');
      assert.equal(await source.evaluate(el=>getComputedStyle(el).appearance),'base-select');
      const style=await source.evaluate(el=>{
        const item=el.selectedOptions[0], menu=getComputedStyle(el,'::picker(select)');
        const b=item.getBoundingClientRect();
        return {bg:menu.backgroundColor,radius:parseFloat(menu.borderRadius),item:getComputedStyle(item).backgroundColor,
          fits:b.x>=0 && b.right<=innerWidth && b.height>=32 && b.bottom<=innerHeight};
      });
      assert.ok(style.fits && style.radius>=10,JSON.stringify(style));
      assert.notEqual(style.item,style.bg);
      return style.bg;
    };
    const dark=await open();
    await page.evaluate(()=>refresh());
    await page.waitForSelector('#systemSource:open');
    await shot('dark');
    await page.keyboard.press('Escape');
    assert.equal(await source.inputValue(),'personal');
    assert.equal(changes.length,0);
    await page.emulateMedia({colorScheme:'light'});
    await page.waitForFunction(()=>document.documentElement.dataset.theme==='white');
    assert.notEqual(dark,await open());
    await shot('light');
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Enter');
    await page.waitForFunction(()=>!systemBusy && $('systemSource').value==='office');
    assert.deepEqual(changes,[{action:'source',source:'office'}]);
    // 收起时限制超长名称，展开允许换行。长列表用真实键盘滚到最后再选择。
    for(let i=0;i<80;i++){
      const id='extra-'+i;
      state.subscriptions.push({id,name:'订阅 '+i+' '+'long'.repeat(i===0?35:1)});
      state.nodes.push({...state.nodes[0],id:'n-'+id,subscriptionId:id});
    }
    await page.setViewportSize({width:920,height:640});
    await page.evaluate(()=>refresh());
    await open();
    await page.keyboard.press('End');
    await shot('narrow');
    await page.keyboard.press('Enter');
    await page.waitForFunction(()=>!systemBusy && $('systemSource').value==='extra-79');
    assert.equal(changes.length,2);
    assert.equal(await page.evaluate(()=>document.querySelector('.app-shell').scrollWidth<=innerWidth),true);
    await page.locator('[data-view=settings]').click();
    await page.locator('#testMinutes').click();
    await page.waitForSelector('#testMinutes:open');
    await shot('settings');
    await page.keyboard.press('Escape');
    // 下载路线复用了设置页的收起样式。WebView2 使用自己的箭头时，
    // 不应再画背景箭头或保留它占用的空白，也不能阻断键盘对原生选项的选择。
    await page.locator('[data-view=subscriptions]').click();
    const route=page.locator('#subscriptionRoute');
    await route.click();
    await page.waitForSelector('#subscriptionRoute:open');
    assert.deepEqual(await route.evaluate(el=>{
      const css=getComputedStyle(el);
      return [el.offsetHeight,css.appearance,css.backgroundImage,css.paddingRight];
    }),[40,'base-select','none','12px']);
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Enter');
    assert.equal(await route.inputValue(),'proxy');
    assert.match(await page.textContent('#routeHint'),/不会改用直连/);
    assert.deepEqual(errors,[]);
    console.log('Windows 布局 · 原生下拉面板、深浅主题、轮询、键盘、长列表与窄窗口通过');
  } finally {await browser.close()}
})().catch(error=>{console.error(error);process.exitCode=1});
