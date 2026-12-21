'use strict';
const assert = require('node:assert/strict');
const path = require('node:path');

// 调用方已进入设置页。用同一组几何检查覆盖玻璃开关和 WebGL 不可用时的原生开关。
// 直接量文字和开关的位置，避免只比对父容器时漏掉子元素的额外内边距。
module.exports = async function checkSettings(page, artifacts, native = false) {
  const previous = page.viewportSize();
  const row = page.locator('.update-panel ' + (native ? '.setting-toggle' : '.flip.preference'));
  await page.locator('[data-pick-theme="pure-black"]').click();
  assert.equal(await page.inputValue('#themeMode'), 'pure-black');
  assert.equal(await page.evaluate(() => getComputedStyle(document.body).backgroundColor), 'rgb(0, 0, 0)');
  if (!native) await row.locator('[data-theme=dark]').waitFor();
  for (const width of [920, 1050, 1051, 1280, 1440]) {
    await page.setViewportSize({width, height:width === 920 ? 640 : 840});
    await row.hover();
    const metrics = await row.evaluate(el => {
      const rect = (selector, parent = document) => parent.querySelector(selector).getBoundingClientRect();
      const glow = getComputedStyle(el, '::before');
      const title = rect('.update-panel h2');
      return {
        left: ['b, label span:first-child', 'small, label span + span'].map(selector => rect(selector, el).left - title.left),
        result: rect('#updateResult').left - title.left,
        right: rect('i, [role=switch]', el).right - rect('#checkUpdate').right,
        padding: [-parseFloat(glow.left), -parseFloat(glow.right)],
        color: glow.backgroundColor,
      };
    });
    assert.deepEqual(metrics.left, [0, 0]);
    assert.equal(metrics.result, 0);
    assert.equal(metrics.right, 0);
    assert.ok(metrics.padding.every(value => value >= 12));
    assert.notEqual(metrics.color, 'rgba(0, 0, 0, 0)');
    if (width === 1280) {
      const name = native ? 'native' : 'glass';
      await page.screenshot({path:path.join(artifacts, 'pure-black-update-' + name + '.png')});
    }
  }
  await page.setViewportSize(previous);
  // 用下拉框切回系统模式，确认两种入口共用相同的状态，后续预览仍按系统外观绘制。
  await page.selectOption('#themeMode', 'system');
  assert.equal(await page.locator('[data-pick-theme][aria-pressed=true]').count(), 0);
};
