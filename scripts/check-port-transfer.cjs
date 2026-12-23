'use strict';
// 仅运行在 Rust 测试创建的临时目录和本机随机端口。导入走真实 HTTP 路由及磁盘事务，
// 导出编码及实际写盘在 Rust 单测中覆盖，浏览器不写入用户的下载目录。
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const fixture = require('./site-fixture.cjs');
const engine = process.env.PORTSHUNT_TRANSFER_ENGINE;
const origin = process.env.PORTSHUNT_TRANSFER_URL;
const {chromium,webkit} = require('playwright');

(async () => {
  assert.match(origin || '', /^http:\/\/127\.0\.0\.1:\d+$/);
  const browser = engine === 'webkit' ? await webkit.launch() : await chromium.launch({
    executablePath:fs.existsSync(chromium.executablePath()) ? undefined :
      process.env.PORTSHUNT_BROWSER || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
  });
  try {
    const page = await browser.newPage({viewport:{width:920,height:640},colorScheme:'dark',reducedMotion:'reduce'});
    const errors = [], calls = [];
    page.setDefaultTimeout(6500);
    page.on('pageerror',error => errors.push(error.message));
    await page.addInitScript(([key,editor]) => {
      window.__PORTSHUNT_UI__=key;
      window.__PORTSHUNT_EDITOR__=editor;
    },[process.env.PORTSHUNT_TRANSFER_KEY,process.env.PORTSHUNT_TRANSFER_EDITOR]);
    await page.route('**/*', async route => {
      const request = route.request(), url = new URL(request.url()), key = url.pathname;
      if (url.origin !== origin) return route.abort();
      if (key === '/window') return route.fulfill({json:{}});
      if (key === '/api/ports/import') {
        calls.push(request.postDataJSON());
        return route.continue();
      }
      if (key === '/api/state') return route.continue();
      if (key.startsWith('/api/')) return route.fulfill({json:fixture.response(key,request.postDataJSON())});
      return route.fulfill({path:path.join(__dirname,'../frontend',key==='/'?'index.html':path.basename(key))});
    });
    const f = id => page.locator('#'+id);
    const select = async file => {
      const result = page.waitForResponse(r => r.url()===origin+'/api/ports/import');
      await f('portImportFile').setInputFiles(file);
      await result;
      await page.locator('#portImportDialog:not([inert])').waitFor();
    };
    await page.goto(origin);
    await page.locator('[data-view=nodes]').click();
    await page.locator('#exportPorts:disabled').waitFor();
    await f('importPorts').click();
    await select({name:'bad.csv',mimeType:'text/csv',buffer:Buffer.from('malformed')});
    assert.equal(await f('portImportSave').isEnabled(),false);
    assert.ok((await f('portImportStatus').textContent()).includes('PortShunt'));
    await select(process.env.PORTSHUNT_TRANSFER_TXT);
    assert.equal(await f('portImportSave').isEnabled(),false);
    await page.locator('[data-port-match]').first().click();
    await f('portMatchNode').selectOption({index:1});
    await f('portMatchApply').click();
    await page.locator('#portImportSave:enabled').waitFor();
    // 先取消一次，核实匹配选择和预览不写入状态，重新打开也没有上次的确认资格。
    await f('portImportCancel').click();
    await f('importPorts').click();
    assert.equal(await f('portImportSave').isEnabled(),false);
    assert.equal(calls.filter(c=>c.revision).length,0);
    await select(process.env.PORTSHUNT_TRANSFER_CSV);
    await page.locator('#portImportSave:enabled').waitFor();
    assert.match(await f('portImportPreview').textContent(),/<img>/);
    assert.match(await f('portImportPreview').textContent(),/<script>/);
    assert.equal(await page.locator('#portImportPreview img,#portImportPreview script').count(),0);
    assert.equal(await f('portImportDialog').evaluate(el=>el.scrollWidth<=el.clientWidth+1),true);
    await f('portImportSave').click();
    await page.locator('#portImportDialog').waitFor({state:'hidden'});
    await page.locator('#exportPorts:enabled').waitFor();
    assert.equal(calls.filter(c=>c.revision).length,1);
    await f('importPorts').click();
    await select(process.env.PORTSHUNT_TRANSFER_CSV);
    assert.ok((await f('portImportStatus').textContent()).includes('保持'));
    assert.equal(await f('portImportSave').isEnabled(),false);
    await page.keyboard.press('Escape');
    assert.deepEqual(errors,[]);
  } finally { await browser.close(); }
})().catch(error=>{console.error(error);process.exitCode=1;});
