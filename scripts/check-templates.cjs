'use strict';
// 仅由 templates_live_browser 单独启动。所有写操作都指向本轮随机端口，
// 不访问用户配置、外部页面、系统代理和 TUN，也不依赖已有桌面窗口。
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const {chromium}=require('playwright');
const fixture=require('./site-fixture.cjs');
const origin=process.env.PORTSHUNT_TEMPLATE_TEST;
const first=process.env.PORTSHUNT_TEMPLATE_FIRST, blocked=process.env.PORTSHUNT_TEMPLATE_BLOCKED;

(async()=>{
  assert.match(origin||'',/^http:\/\/127\.0\.0\.1:\d+$/,'Use cargo test templates_live_browser -- --ignored');
  const browser=await chromium.launch({
    executablePath:fs.existsSync(chromium.executablePath()) ? undefined :
      process.env.PORTSHUNT_BROWSER || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  });
  const page=await browser.newPage({viewport:{width:1280,height:830},reducedMotion:'reduce'});
  const errors=[], requests=[];
  let stale=false, many=false, emptyBook=true;
  page.on('pageerror',e=>{errors.push(e.message);console.error(e.message);});
  page.setDefaultTimeout(8000);
  await page.addInitScript(key=>{window.__PORTSHUNT_UI__=key;},process.env.PORTSHUNT_TEMPLATE_KEY);
  await page.route('**/*',async route=>{
    const request=route.request(),url=new URL(request.url()),key=url.pathname;
    if(url.origin!==origin)return route.abort();
    if(key==='/window')return route.fulfill({json:{}});
    if(key==='/api/port-templates'){
      const data=request.postDataJSON();
      requests.push(data);
      // 第一次进入时仅隐藏预设模板，保存仍走真实后端及版本校验。
      if (data.action==='list' && emptyBook) {
        const result=await route.fetch(), book=await result.json();
        return route.fulfill({json:{...book,templates:[]}});
      }
      if(data.action==='apply' && stale) {
        stale=false;
        return route.continue({postData:JSON.stringify({...data,revision:'expired'})});
      }
      if(data.action==='preview' && many) {
        // 只扩展预览 DOM 测试数据。切回真实场景时必须重新检查、再次确认，
        // 此处不会真的启动几百个监听器。
        const res=await route.fetch(), review=await res.json();
        review.rows=Array.from({length:513},(_,i)=>({...review.rows[i%review.rows.length],port:11000+i}));
        return route.fulfill({json:review});
      }
      return route.continue();
    }
    if(key==='/api/state')return route.continue();
    if(key.startsWith('/api/'))return route.fulfill({json:fixture.response(key,request.postDataJSON())});
    return route.fulfill({path:path.join(__dirname,'../frontend',key==='/'?'index.html':path.basename(key))});
  });
  const f=id=>page.locator('#'+id);
  const open=async()=>{
    await f('openPortTemplates').click();
    await page.locator('#portTemplates[open]:not([aria-busy])').waitFor();
  };
  const wait=()=>page.locator('#portTemplates[open]:not([aria-busy])').waitFor();
  const select=async id=>{await f('templateChoice').selectOption(id);await wait();};
  const shot=async name=>{
    if(process.env.PORTSHUNT_TEMPLATE_SCREENSHOTS) {
      await page.screenshot({path:path.join(__dirname,'../target/routing-template-'+name+'.png')});
    }
  };
  async function widths(mode){
    for(const [width,height] of [[1280,830],[920,640],[768,600]]){
      await page.setViewportSize({width,height});
      await page.evaluate(()=>new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(()=>done()))));
      const report=await page.locator('#portTemplates,#templateFrame,#templateScroll,.pt-row,#templateFrame footer').evaluateAll(nodes=>
        nodes.filter(n=>n.scrollWidth>n.clientWidth+2 || n.id==='templateFrame' && n.scrollHeight>n.clientHeight+2)
          .map(n=>[n.id||n.className,n.clientWidth,n.scrollWidth,n.clientHeight,n.scrollHeight]));
      assert.deepEqual(report,[],JSON.stringify(report));
      if(width!==920)await shot(mode+'-'+width);
    }
  }
  try {
    await page.goto(origin);
    await page.locator('[data-view=nodes]').click();
    await open();
    assert.ok(await f('templateChoice').isHidden());
    assert.ok(await f('templateRemove').isHidden());
    assert.ok(await f('templateSave').isEnabled());
    await f('templateSave').click();
    assert.match(await f('templateStatus').innerText(),/请输入模板名称/);
    assert.equal(requests.filter(r=>r.action==='save').length,0);
    emptyBook=false;
    await f('templateName').fill('首次保存');
    await f('templateSave').click();
    await wait();
    assert.match(await f('templateStatus').innerText(),/端口模板已保存/);
    assert.match(await page.locator('#templateChoice option:checked').innerText(),/首次保存/);
    await f('templateRemove').click();
    await f('templateDelete').click();
    await wait();
    requests.length=0;
    await select(first);
    assert.equal(await f('templateChoice').inputValue(),first);
    assert.equal(await f('templateCurrent').innerText(),'2');
    assert.equal(await page.locator('#templateRows .pt-row[data-change]').count(),3);
    assert.equal(await f('templateStart').isDisabled(),true);
    assert.equal(await f('templateApply').isDisabled(),true);
    assert.equal(await page.locator('#portTemplates img,#portTemplates script').count(),0);
    await page.locator('#templateRows summary').first().click();
    assert.match(await f('templateRows').innerText(),/node-3/);
    await widths('routes');
    await select(blocked);
    assert.equal(await f('templateStart').isDisabled(),true);
    assert.equal(await f('templateApply').isDisabled(),true);
    assert.equal(await f('templateConsentRow').isVisible(),false);
    assert.equal(await page.locator('#templateRows [data-change=error]').count(),1);
    await page.evaluate(()=>document.documentElement.dataset.theme='black');
    await widths('blocked');
    await f('templateRemove').click();
    await f('templateKeep').click();
    assert.equal(requests.filter(r=>r.action==='remove').length,0);
    await f('templateRemove').click();
    await f('templateDelete').click();
    await wait();
    assert.equal(await page.locator('#templateChoice option').count(),1);
    await f('templateName').fill('工作 <script>');
    await f('templateSave').click();
    await f('templateStatus').filter({hasText:'同名'}).waitFor();
    await f('templateName').fill('家用线路');
    await f('templateSave').click();
    await wait();
    const second=await f('templateChoice').inputValue();
    assert.notEqual(second,first);
    assert.equal(await f('templateApply').isVisible(),false);
    assert.equal(await f('templateStart').isEnabled(),true);
    many=true;
    await select(first);
    assert.equal(await page.locator('#templateRows [data-change]').count(),50);
    await f('templateMore').click();
    assert.equal(await page.locator('#templateRows [data-change]').count(),100);
    many=false;
    await f('templateReload').click();
    await wait();
    await f('templateConsent').check();
    stale=true;
    await f('templateStart').click();
    await f('templateStatus').filter({hasText:'刷新预览'}).waitFor();
    assert.equal(await f('templateConsent').isChecked(),false);
    await f('templateConsent').check();
    await f('templateStart').click();
    await f('portTemplates').waitFor({state:'hidden'});
    await page.waitForFunction(()=>appState.running && appState.nodes.find(n=>n.id==='node-0')?.enabled);
    await open();
    await select(second);
    assert.equal(await f('templateStart').isVisible(),false);
    await f('templateConsent').check();
    await f('templateApply').click();
    await f('portTemplates').waitFor({state:'hidden'});
    await page.waitForFunction(()=>appState.running && appState.nodes.find(n=>n.id==='node-5')?.enabled);
    await open();
    // 分支可独立运行。离线渲染本模块的英文字典，用户提供的节点、备注和模板名必须原样保留。
    await page.evaluate(dict=>{
      if(!window.psT)window.psT=text=>dict[text]||text;
      const field=document.getElementById('portTemplates');
      const text=document.createTreeWalker(field,NodeFilter.SHOW_TEXT);
      while(text.nextNode()) {
        const node=text.currentNode, key=node.textContent.trim();
        if(node.parentElement.closest('[translate="no"]'))continue;
        if(dict[key])node.textContent=node.textContent.replace(key,dict[key]);
      }
      for(const node of field.querySelectorAll('[placeholder]')){
        node.placeholder=dict[node.placeholder]||node.placeholder;
      }
    },require('../frontend/locale-templates.json'));
    await select(first);
    assert.match(await f('templateTitle').textContent(),/Port templates/);
    assert.match(await f('templateRows').textContent(),/同名节点/);
    await widths('english');
    await page.keyboard.press('Escape');
    await f('portTemplates').waitFor({state:'hidden'});
    assert.deepEqual(errors,[]);
    assert.equal(requests.filter(r=>r.action==='apply').length,3);
  } finally {
    await browser.close();
  }
})().catch(error=>{console.error(error);process.exitCode=1;});
