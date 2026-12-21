const assert = require('node:assert/strict');

// 玻璃控件和原生回退共用同一组断言。页面能跳转还不够，必须确认没有顺带切换代理。
module.exports = async function checkRail(page) {
  const commands = [];
  const pattern = /\/api\/(start|stop|system-proxy)$/;
  const record = route => {
    commands.push(route.request().url());
    return route.fulfill({json:{}});
  };
  await page.route(pattern, record);
  try {
    for (const [view, name] of [['system','系统代理'], ['nodes','多端口代理']]) {
      const link = page.locator(`.rail [data-goto="${view}"]`);
      const toggle = page.getByRole('group',{name:'代理页面与开关'}).getByRole('switch',{name,exact:true});
      assert.equal(await toggle.count(), 1);
      const initial = await toggle.isChecked();
      for (const target of ['span','small','space','keyboard']) {
        await page.locator('[data-view=dashboard]').click();
        if (target === 'keyboard') await link.press('Enter');
        else if (target === 'space') {
          const {width} = await link.boundingBox();
          await link.click({position:{x:width-5,y:6}});
        } else await link.locator(target).click();
        assert.equal(await page.locator(`#view-${view}.active`).count(), 1);
        assert.equal(await toggle.isChecked(), initial);
      }
    }
    await page.locator('[data-view=dashboard]').click();
    assert.deepEqual(commands, []);
  } finally {
    await page.unroute(pattern, record);
  }
};
