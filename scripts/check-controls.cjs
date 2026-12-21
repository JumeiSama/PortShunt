// 只在截图脚本的隔离上下文中执行，不向真实系统发送任何代理或授权请求。
const assert = require('node:assert/strict');
module.exports = async function checkControls(page) {
  await page.evaluate(() => { document.documentElement.style.fontSize=''; });
  await page.emulateMedia({reducedMotion:'no-preference'});
  // 模拟 WebView 停在动画首帧。原生按钮和读屏副本都有文字，只有检查
  // 玻璃按钮中实际绘制的字符，才能发现「请求成功、按钮空白」的回归。
  const pause = await page.addStyleTag({content:'.out-buttons [data-glass-letter] { animation-play-state:paused!important }'});
  const delay = page.locator('.out-buttons .press button');
  const visibleLabel = () => delay.evaluate(button => Array.from(
    button.querySelectorAll('[data-glass-letter]'),
    letter => getComputedStyle(letter).opacity === '1' ? letter.textContent : ''
  ).join(''));
  // 控制响应时机，避免快速返回时跳过测速中的禁用状态。
  const probe = '**/api/diagnostics/delay';
  const requests = [];
  let finish;
  const pending = new Promise(resolve => { finish = resolve; });
  const respond = async route => {
    requests.push(route.request().postDataJSON().id);
    await pending;
    await route.fulfill({json:{delay:123}});
  };
  await page.route(probe, respond);
  try {
    await delay.click();
    await page.locator('.out-buttons .press button:disabled').waitFor({timeout:3000});
    const progress = await visibleLabel();
    finish();
    await page.locator('.out-buttons .press button:enabled').waitFor({timeout:3000});
    assert.equal(progress, '测速中…');
    assert.equal(await visibleLabel(), '123 ms');
    assert.deepEqual(requests, ['personal-0']);
  } finally {
    finish();
    await page.unroute(probe, respond);
    await pause.evaluate(style => style.remove());
  }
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
  // 玻璃分段控件通过原来的 change 回调工作，验证方向键及作用域回读。
  const scope = page.getByRole('radiogroup', {name:'流量范围'});
  await scope.getByRole('radio', {checked:true}).press('ArrowRight');
  assert.equal(await page.locator('#trafficScope').inputValue(), 'all');
  await scope.getByRole('radio', {name:'系统代理 / TUN'}).click();
  assert.equal(await page.locator('#trafficScope').inputValue(), 'system');
  const service = page.locator('.rail .flip [role=switch]').last();
  await drag(service,-26);
  await page.waitForFunction(() => !document.getElementById('serviceButton').disabled);
  await page.locator('.rail:last-child .flip [role=switch][aria-checked=true]').waitFor({timeout:3000});
  assert.deepEqual(calls.map(([url]) => url), ['/api/stop']);
  await page.locator('.rail .flip [role=switch]').first().press('Space');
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
  await page.getByRole('radio', {name:/全部节点/}).click();
  const group = page.locator('[data-fold=personal]');
  const node = page.locator('[data-node="personal-0"] .node-toggle');
  if (!await node.isVisible()) await group.click();
  await node.scrollIntoViewIfNeeded();
  await node.focus();
  await page.evaluate(() => refresh());
  assert.equal(await node.evaluate(el => el === document.activeElement), true);
  await drag(node,16);
  assert.equal(calls.length,4);
  await drag(node,-18);
  await page.waitForFunction(() => !document.querySelector('[data-node="personal-0"] .node-toggle').disabled);
  assert.deepEqual(calls.slice(4),[['/api/nodes/enabled',{ids:['personal-0'], enabled:false}]]);
  assert.equal(await node.isChecked(),true);
  await page.unroute(pattern,fake);
  // 模拟写入失败，验证回滚、重新启用和键盘焦点。预期错误由浏览器拦截，避免发送真实请求。
  const reject = route => route.abort('failed');
  await page.route('**/api/nodes/enabled',reject);
  await node.press('Space');
  await page.waitForFunction(() => !document.querySelector('[data-node="personal-0"] .node-toggle').disabled);
  assert.equal(await node.isChecked(),true);
  assert.equal(await node.evaluate(el => el === document.activeElement),true);
  await page.unroute('**/api/nodes/enabled',reject);
  await page.locator('[data-view=connections]').click();
  await page.getByRole('radio',{name:'多端口代理',exact:true}).click();
  assert.equal(await page.locator('[data-scope-id=ports]').getAttribute('aria-pressed'),'true');
  await page.emulateMedia({reducedMotion:'reduce'});
  console.log('开关拖动、键盘、回读、模式切换及请求次数检查通过');
};
