// 只在截图脚本的隔离上下文中执行，不向真实系统发送任何代理或授权请求。
const assert = require('node:assert/strict');
module.exports = async function checkControls(page) {
  await page.evaluate(() => { document.documentElement.style.fontSize=''; });
  await page.emulateMedia({reducedMotion:'no-preference'});
  const calls = [];
  const fake = async route => {
    calls.push([new URL(route.request().url()).pathname, route.request().postDataJSON()]);
    // 模拟命令返回后服务仍是先前状态，验证控件会跟随后端回读。
    await route.fulfill({json:{}});
  };
  const pattern = /\/api\/(start|stop|system-proxy|tun|nodes\/enabled)$/;
  await page.route(pattern, fake);
  async function drag(field, dx) {
    const {x,y,width,height} = await field.boundingBox();
    await page.mouse.move(x+width/2,y+height/2);
    await page.mouse.down();
    await page.mouse.move(x+width/2+dx,y+height/2,{steps:8});
    await page.mouse.up();
  }
  const service = page.locator('.rail [role=switch]').last();
  await drag(service,-26);
  await page.waitForFunction(() => !document.getElementById('serviceButton').disabled);
  await page.locator('.rail:last-child [role=switch][aria-checked=true]').waitFor({timeout:3000});
  assert.deepEqual(calls.map(([url]) => url), ['/api/stop']);
  await page.locator('.rail [role=switch]').first().press('Space');
  await page.waitForFunction(() => !document.getElementById('proxyButton').disabled);
  assert.deepEqual(calls[1],['/api/system-proxy',{action:'enable'}]);
  await page.locator('.switch-tile [role=switch]').click();
  await page.waitForFunction(() => !document.getElementById('switchTun').disabled);
  assert.deepEqual(calls[2],['/api/tun',{enable:false}]);
  await page.getByRole('radio',{name:'全局',exact:true}).click({timeout:3000});
  await page.waitForFunction(() => !document.getElementById('proxyButton').disabled);
  assert.deepEqual(calls[3],['/api/system-proxy',{action:'mode',mode:'global'}]);
  await page.locator('[data-view=settings]').click();
  const lan = page.locator('.setting-toggle:has(#allowLan) + .flip [role=switch]');
  await lan.scrollIntoViewIfNeeded();
  await drag(lan,30);
  assert.equal(await page.locator('#allowLan').isChecked(),true);
  await lan.press('Space');
  assert.equal(await page.locator('#allowLan').isChecked(),false);
  assert.equal(await page.locator('#settingsForm.dirty').count(),1);
  await page.locator('[data-view=nodes]').click();
  await page.locator('[data-scope=all]').click();
  const group = page.locator('[data-fold=personal]');
  const node = page.locator('[data-node="personal-0"] .node-toggle');
  if (!await node.isVisible()) await group.click();
  await node.scrollIntoViewIfNeeded();
  await drag(node,16);
  assert.equal(calls.length,4);
  await drag(node,-18);
  await page.waitForFunction(() => !document.querySelector('[data-node="personal-0"] .node-toggle').disabled);
  assert.deepEqual(calls.slice(4),[['/api/nodes/enabled',{ids:['personal-0'], enabled:false}]]);
  await page.unroute(pattern,fake);
  await page.emulateMedia({reducedMotion:'reduce'});
  console.log('开关拖动、键盘、回读、模式切换及请求次数检查通过');
};
