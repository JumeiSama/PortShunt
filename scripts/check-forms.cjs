'use strict';
// 在同一份离线前端上检查增强控件和脚本未挂载时的原生控件。所有请求均在
// 浏览器内截获，用模拟的导入错误检查输入是否保留，不读写用户订阅或设置。
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {chromium,webkit} = require('playwright');
const fixture = require('./site-fixture.cjs');
const engine = process.env.PORTSHUNT_WEBKIT ? webkit : chromium;
const origin = 'http://127.0.0.1:23456';

async function check(browser,native) {
  const page = await browser.newPage({locale:'zh-CN',colorScheme:'dark',reducedMotion:'reduce'});
  const state = fixture.response('/api/state',{},'macos'), errors = [], requests = [];
  page.setDefaultTimeout(6000);
  page.on('pageerror',error=>errors.push(error.message));
  await page.route('**/*',route=>{
    const request = route.request(), url = new URL(request.url()), key = url.pathname;
    if (url.origin !== origin) {errors.push(url.origin);return route.abort();}
    if (native && key==='/glass.js') return route.fulfill({contentType:'text/javascript',body:''});
    if (key==='/api/state') return route.fulfill({json:state});
    if (key==='/api/settings/display') {
      state.display=request.postDataJSON();
      return route.fulfill({json:state.display});
    }
    if (key==='/api/subscriptions/add') {
      requests.push(request.postDataJSON());
      return route.fulfill({status:400,json:{error:'订阅下载超时'}});
    }
    if (key.startsWith('/api/')) return route.fulfill({json:fixture.response(key,request.postDataJSON(),'macos')});
    return route.fulfill({path:path.join(__dirname,'../frontend',key==='/'?'index.html':path.basename(key))});
  });
  const submit = native ? '#addSubscription' : '.subscription-form .press button';
  const name = page.locator('#subscriptionName'), route = page.locator('#subscriptionRoute');
  const optional = page.locator('.subscription-form label small');
  await page.goto(origin);
  await page.click('#nav-subscriptions');
  await page.waitForSelector(submit);
  assert.equal(await optional.innerText(),'选填');
  assert.equal(await name.inputValue(),'');
  await name.fill('个人网络');
  assert.equal(await optional.innerText(),'选填');
  await page.fill('#subscriptionUrl','https://example.org/subscribe');
  await page.click(submit);
  await page.waitForSelector('#importStatus[data-state=error]');
  assert.equal(await optional.innerText(),'选填');
  assert.equal(await name.inputValue(),'个人网络');
  assert.deepEqual(requests,[{name:'个人网络',url:'https://example.org/subscribe',downloadRoute:'direct'}]);

  for (const language of ['zh-CN','en']) {
    await page.emulateMedia({colorScheme:language==='en'?'light':'dark'});
    await page.click('#nav-settings');
    await page.selectOption('#displayLanguage',language);
    await page.waitForFunction(lang=>document.documentElement.lang===lang,language);
    // 同时覆盖导航移到左侧及表单收回一行的边界。最大字号下仍需看全英文提示。
    for (const width of [375,740,821,918,1121,1280]) {
      await page.setViewportSize({width,height:900});
      await page.locator('#fontSize').evaluate((input,size)=>{
        input.value=size;
        input.dispatchEvent(new Event('input',{bubbles:true}));
      },width===740?14:18);
      const context = [engine.name(),native?'原生':'增强',language,width].join(' ');
      const settings = await page.locator('[aria-labelledby=timerTitle]').evaluate(panel=>{
        const box = el=>el.getBoundingClientRect();
        const rows = [...panel.querySelectorAll('.preference-row,.setting-toggle,.flip.preference')].filter(r=>r.offsetHeight);
        return {
          inset:box(panel.querySelector('h2')).left-box(panel).left-panel.clientLeft,
          heights:[...panel.querySelectorAll('select')].map(el=>box(el).height),
          rows:rows.map(row=>{
            const style=getComputedStyle(row), heading=box(row.querySelector('b') || row.querySelector('label span:first-child'));
            const note=box(row.querySelector('small,label span+span')), control=box(row.querySelector('select,i,[role=switch]'));
            const stacked=style.flexDirection==='column';
            return [style.paddingTop,style.paddingBottom,note.top-heading.bottom,
              stacked?control.top-note.bottom>=8:control.left-Math.max(heading.right,note.right)>=15.9,
              Math.abs(control.right-box(row).right)<.1];
          })
        };
      });
      assert.deepEqual(settings,{inset:20,heights:[40,40],rows:Array(4).fill(['12px','12px',4,true,true])},context);
      await page.click('#nav-subscriptions');
      const form = await page.locator('.subscription-import').evaluate((panel,submit)=>{
        const rect = selector=>panel.querySelector(selector).getBoundingClientRect();
        const fields = [...panel.querySelectorAll('.subscription-form input,select')];
        const box = panel.getBoundingClientRect(), grid = rect('.subscription-form');
        const marker = panel.querySelector('label small');
        return {
          insets:[rect('h2').left,grid.left,rect('#importStatus').left].map(x=>Math.round(x-box.left-panel.clientLeft)),
          right:Math.round(box.right-panel.clientLeft-rect(submit).right),
          heights:[...fields,panel.querySelector(submit)].map(el=>el.getBoundingClientRect().height),
          gaps:fields.map(el=>el.getBoundingClientRect().top-el.previousElementSibling.getBoundingClientRect().bottom),
          heading:rect('p').top-rect('h2').bottom,
          gridGap:getComputedStyle(panel.querySelector('.subscription-form')).gap,
          inline:marker.getBoundingClientRect().top===marker.parentElement.getBoundingClientRect().top,
          fits:panel.scrollWidth<=panel.clientWidth+1
        };
      },submit);
      assert.deepEqual(form,{insets:[20,20,20],right:20,heights:[40,40,40,40],gaps:[8,8,8],heading:4,gridGap:'16px',inline:true,fits:true},context);
      assert.ok(await optional.isVisible(),context);
      assert.equal(await optional.innerText(),language==='en'?'Optional':'选填',context);
      await page.click('#nav-settings');
    }
  }
  // WebKit 的系统菜单不属于页面 DOM。用英文首字母选择实际选项，
  // 再核对 change 监听器同步的说明，避免仅测试脚本设置 value 的路径。
  await page.click('#nav-subscriptions');
  assert.equal(await name.inputValue(),'个人网络');
  assert.equal(await page.getByRole('textbox',{name:'Subscription name Optional'}).count(),1);
  assert.equal(await name.getAttribute('placeholder'),'You can rename it later.');
  assert.equal(await route.evaluate(el=>getComputedStyle(el).appearance),'none');
  const hint = await page.textContent('#routeHint');
  await route.press('p');
  assert.equal(await route.inputValue(),'proxy');
  assert.notEqual(await page.textContent('#routeHint'),hint);
  assert.deepEqual(errors,[]);
  await page.close();
}

(async()=>{
  const browser = await engine.launch(engine===chromium && !fs.existsSync(chromium.executablePath())
    ? {executablePath:process.env.PORTSHUNT_BROWSER||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'} : {});
  try {
    await check(browser,false);
    await check(browser,true);
    console.log(engine.name(),'订阅与设置的原生及增强控件、中英文、六种宽度、导入报错和键盘选项通过');
  } finally {await browser.close();}
})().catch(error=>{console.error(error);process.exitCode=1;});
