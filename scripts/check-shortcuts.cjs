'use strict';
const assert = require('node:assert/strict');
// 拦截注册请求，只验证渲染和请求次数，不占用开发机上的真实快捷键。
module.exports = async function checkShortcuts(page) {
  const pattern = '**/api/shortcuts';
  const saves = [], recording = [];
  const handle = async route => {
    const request=route.request().postDataJSON();
    if ('recording' in request) {
      recording.push(request.recording);
      return route.fulfill({json:{}});
    }
    saves.push(request);
    if (request.binding === 'Ctrl+Alt+S') {
      return route.fulfill({json:{bindings:{open:request.binding},unavailable:['open']}});
    }
    return route.fulfill({json:{bindings:request.binding?{open:request.binding}:{}, unavailable:[]}});
  };
  await page.route(pattern, handle);
  try {
    const modal=page.locator('#keyDialog');
    const open=page.locator('#key-open');
    await open.click();
    await modal.waitFor();
    await page.evaluate(()=>window.dispatchEvent(new CustomEvent('portshunt:bound-key',{detail:'tun'})));
    assert.match(await page.locator('#keyMessage').textContent(),/TUN/);
    await page.keyboard.press('Control+Alt+P');
    assert.equal(await page.locator('#keyLetter').inputValue(),'P');
    await page.locator('#keyApply').click();
    await modal.waitFor({state:'hidden'});
    assert.deepEqual(saves,[{action:'open',binding:'Ctrl+Alt+P'}]);
    await open.click();
    await modal.waitFor();
    await page.keyboard.press('Escape');
    assert.equal(saves.length,1);
    await open.click();
    await modal.waitFor();
    await page.selectOption('#keyLetter','S');
    await page.locator('#keyApply').click();
    await page.locator('#key-open.unavailable').waitFor();
    await open.click();
    await modal.waitFor();
    await page.locator('#keyClear').click();
    await modal.waitFor({state:'hidden'});
    assert.deepEqual(saves.at(-1),{action:'open',binding:null});
    assert.equal(await open.locator('kbd').count(),0);
    assert.equal(await page.locator('#settingsForm.dirty').count(),0);
    assert.deepEqual(recording.slice(0,7),[true,false,true,false,true,false,true]);
  } finally {
    await page.unroute(pattern, handle);
  }
};
