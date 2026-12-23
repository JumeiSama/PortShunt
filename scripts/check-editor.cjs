'use strict';
// 浏览器加载构建后的实际页面，所有网络交互限制在内存中的测试路由，包括导出请求。
// 模拟跨页读延迟、版本冲突和重开，独立于真实订阅、系统代理和磁盘上的配置。
const assert = require('node:assert/strict');
const fs = require('node:fs'),
  path = require('node:path');
const { chromium } = require('playwright');
const fixture = require('./site-fixture.cjs');
const { load } = require('js-yaml');
(async () => {
  const browser = await chromium.launch({
    executablePath: fs.existsSync(chromium.executablePath())
      ? undefined
      : process.env.PORTSHUNT_BROWSER || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  });
  const p = await browser.newPage({
    viewport: { width: 1280, height: 840 },
    colorScheme: 'dark',
    reducedMotion: 'reduce',
  });
  const errors = [],
    writes = [],
    origin = 'http://127.0.0.1:23456',
    docs = {};
  const state = fixture.response('/api/state');
  p.on('pageerror', (e) => errors.push(e.message));
  p.setDefaultTimeout(5000);
  let readError = false,
    delay = false,
    conflict = false,
    exportCount = 0,
    release;
  await p.route('**/*', async (route) => {
    const request = route.request(),
      url = new URL(request.url()),
      key = url.pathname;
    if (url.origin !== origin) return route.abort();
    const send = (json) => route.fulfill({ json });
    if (key === '/window') return send({});
    if (key === '/api/state') return send(state);
    if (key.startsWith('/api/')) {
      const body = request.postDataJSON();
      if (key === '/api/subscriptions/document') {
        if (body.section === 'export' || body.section === 'export-bundle') {
          assert.equal(body.revision,docs.file.revision);
          if (body.section === 'export-bundle') return send({ path: 'sample.pssub' });
          exportCount++;
          return send({ path: 'sample.yaml' });
        }
        if (readError) {
          readError = false;
          return route.fulfill({ status: 400, json: { error: '读取失败' } });
        }
        if (delay) {
          delay = false;
          await new Promise((done) => {
            release = done;
          });
        }
        return send((docs[body.section] ??= fixture.response(key, body)));
      }
      if (key === '/api/subscriptions/refresh') {
        writes.push(body);
        if (conflict) {
          conflict = false;
          return route.fulfill({ status: 400, json: { error: '订阅内容已变化' } });
        }
        const { section, text, edges } = body.edit,
          doc = docs[section];
        if (text === null) delete docs[section];
        else {
          doc.custom = true;
          doc.text = text;
          doc.editor.edges = edges;
        }
        return send({ saved: true });
      }
      return send(fixture.response(key, body));
    }
    return route.fulfill({
      path: path.join(__dirname, '../frontend', key === '/' ? 'index.html' : path.basename(key)),
    });
  });
  const get = (t) => p.locator('#profileEditor ' + t),
    item = (t) => get('.orderRow').filter({ hasText: t });
  const tap = async (n, root = get('.editor')) => root.getByRole('button', { name: n, exact: true }).click();
  const radio = async (n) => {
    await get('.switcher').getByRole('radio', { name: n, exact: true }).click();
    await get(
      { 规则: '.ruleWork', 代理组: '.groupWork', 配置文件: '#subText', 基本信息: '.infoPage' }[n],
    ).waitFor();
  };
  const txt = async (t) => get(t).innerText(),
    input = (n) => get('.editor').getByLabel(n, { exact: true });
  const open = async () => {
    await p.locator('[data-sub-id=personal][data-sub-action=edit]').click();
    await get('.editor').waitFor();
  };
  const save = async () => {
    await tap('保存');
    await get('.editor').waitFor({ state: 'detached' });
  };
  try {
    await p.goto(origin);
    await p.click('[data-view=subscriptions]');
    await open();
    for (const [w, h] of [
      [1440, 900],
      [1280, 840],
      [1024, 720],
      [900, 640],
      [768, 600],
      [720, 720],
      [390, 844],
      [360, 680],
    ]) {
      await p.setViewportSize({ width: w, height: h });
      for (const name of ['规则', '代理组', '配置文件', '基本信息']) {
        await radio(name);
        const m = await get('.editor').evaluate((d) => {
          const buttons = Array.from(d.querySelectorAll('footer .gl'), (b) => [
            b.offsetWidth,
            b.offsetHeight,
            b.offsetTop,
          ]);
          const e = d.getBoundingClientRect(),
            a = d.querySelector('.bodyArea').getBoundingClientRect();
          const spill = [
            ...d.querySelectorAll(
              '.split,.inspector,.inventory,.bar,.placement,.infoPage,.infoLine,.choices,.bodyArea,.sourcePage,.list,.fields,footer,header,.orderRow,.groupWork .two',
            ),
          ]
            .filter((el) => el.scrollWidth > el.clientWidth + 2)
            .map((el) => el.className + '+' + (el.scrollWidth - el.clientWidth));
          return {
            spill,
            buttons,
            clipped: e.bottom > innerHeight + 1 || e.left < 0 || a.height < 60 || e.top < 0,
          };
        });
        if (w === 1280 || w === 720)
          await p.screenshot({ path: 'target/editor-' + w + '-' + name + '.png', animations: 'disabled' });
        assert.equal(m.buttons.length, name === '配置文件' ? 3 : 2);
        assert.ok(
          !m.clipped &&
            !m.spill.length &&
            !m.buttons.some((a) => a[1] !== 40 || a[2] !== m.buttons[0][2] || (w >= 720 && a[0] !== 112)),
          JSON.stringify({ w, h, name, ...m }),
        );
      }
    }
    await p.setViewportSize({ width: 1280, height: 840 });
    await radio('配置文件');
    await tap('导出文件');
    assert.equal(exportCount, 0);
    await tap('确认导出');
    await get('.banner').filter({ hasText: 'sample.yaml' }).waitFor();
    await tap('关闭提示');
    // 附件需要独立授权。取消后重新打开时，不能沿用上一次的选择。
    Object.assign(docs.file,{canBundle:true,revision:'local-asset'});
    await radio('基本信息');
    await radio('配置文件');
    await tap('导出文件');
    const include = get('.mini input[type="checkbox"]');
    assert.equal(await include.isChecked(),false);
    await include.check();
    await tap('取消',get('.mini'));
    await tap('导出文件');
    assert.equal(await include.isChecked(),false);
    await include.check();
    await tap('确认导出');
    await get('.banner').filter({ hasText: 'sample.pssub' }).waitFor();
    await tap('关闭提示');
    await input('配置文件内容').fill('x: [');
    await tap('导出文件');
    assert.match(await txt('.banner'), /请先保存/);
    assert.equal(exportCount, 1);
    conflict = true;
    await tap('保存');
    await get('.error').filter({ hasText: '订阅内容已变化' }).waitFor();
    assert.equal(await input('配置文件内容').inputValue(), 'x: [');
    await get('.switcher').getByRole('radio', { name: '规则', exact: true }).click();
    await tap('放弃修改');
    await get('.ruleWork').waitFor();
    await input('搜索规则或策略').fill('media');
    assert.equal(await get('.orderRow').count(), 1);
    await tap('更多操作 · media.example');
    await tap('上移');
    assert.match(await get('.orderRow').nth(2).innerText(), /media/);
    await tap('新建');
    await tap('添加后置规则');
    assert.match(await txt('.error'), /匹配内容/);
    await input('匹配内容').fill('office.example');
    await input('代理策略').selectOption('开发服务');
    await tap('添加后置规则');
    assert.match(await get('.orderRow').nth(-2).innerText(), /office/);
    assert.match(await get('.orderRow').last().innerText(), /MATCH/);
    await tap('高级');
    const rules = await input('高级编辑').inputValue();
    assert.match(rules, /office.example,开发服务\nMATCH/);
    await input('高级编辑').fill(rules.replace('office.example', 'mail.example'));
    await tap('返回表单');
    await item('mail.example').waitFor();
    await tap('更多操作 · mail.example');
    await tap('删除规则');
    assert.equal(await item('mail.example').count(), 0);
    await tap('撤销');
    await item('mail.example').waitFor();
    await save();
    assert.deepEqual(writes.at(-1), {
      id: 'personal',
      edit: {
        section: 'rules',
        revision: 'rules-v1',
        text: rules.replace('office.example', 'mail.example'),
        edges: [2, 2],
      },
    });
    await open();
    await radio('规则');
    await item('mail.example').waitFor();
    assert.match(await txt('.list'), /后置/);
    await tap('恢复订阅原值');
    await tap('恢复原值');
    assert.equal(await item('mail.example').count(), 0);
    await save();
    assert.equal(writes.at(-1).edit.text, null);
    await open();
    await radio('代理组');
    await item('自动选择').first().locator('button.item').click();
    await tap('选择成员');
    await tap('代理集合');
    await input('备用线路').check();
    await tap('完成');
    assert.match(await txt('.memberTokens'), /备用线路/);
    await tap('选择成员');
    await tap('代理组');
    await input('节点选择').check();
    await tap('完成');
    assert.match(await txt('.mini'), /循环/);
    await p.keyboard.press('Escape');
    assert.equal(await get('.mini').count(), 0);
    await tap('新建');
    await input('组名').fill('办公室');
    await input('代理组类型').selectOption('fallback');
    await tap('选择成员');
    await input('新加坡 01').check();
    await tap('完成');
    await tap('添加前置代理组');
    await tap('高级');
    assert.match(await input('高级编辑').inputValue(), /办公室/);
    await tap('返回表单');
    await save();
    const groupEdit = writes.at(-1).edit;
    assert.equal(groupEdit.section, 'proxy-groups');
    assert.deepEqual(groupEdit.edges, [1, 0]);
    const groups = load(groupEdit.text);
    assert.equal(groups[0].type, 'fallback');
    assert.deepEqual(groups[0].proxies, ['新加坡 01']);
    assert.equal(groups[2].lazy, false);
    assert.deepEqual(groups[2].use, ['亚太线路', '备用线路']);
    await open();
    await radio('代理组');
    await item('办公室').waitFor();
    await input('搜索组名或成员').fill('办公室');
    assert.equal(await get('.orderRow').count(), 1);
    await tap('更多操作 · 办公室');
    await tap('删除代理组');
    await tap('撤销');
    assert.equal(await get('.orderRow').count(), 1);
    await radio('基本信息');
    readError = true;
    await get('.switcher').getByRole('radio', { name: '配置文件' }).click();
    await tap('重新读取');
    await get('#subText').waitFor();
    delay = true;
    await get('.switcher').getByRole('radio', { name: '规则', exact: true }).click();
    for (let i = 0; i < 100 && !release; i++) await new Promise((done) => setTimeout(done, 10));
    await radio('代理组');
    release();
    await get('.groupWork').waitFor();
    docs.rules = {
      revision: 'large',
      text:
        Array.from({ length: 5000 }, (_, i) => 'DOMAIN,' + i + '.example,DIRECT').join('\n') + '\nMATCH,DIRECT',
    };
    await radio('规则');
    assert.equal(await get('.orderRow').count(), 80);
    await tap('下一页');
    assert.match(await get('.orderRow').first().innerText(), /80\.example/);
    await input('搜索规则或策略').fill('4999.example');
    assert.equal(await get('.orderRow').count(), 1);
    await save();
    assert.equal(writes.length, 4);
    delete docs.rules;
    await open();
    await radio('规则');
    await get('.grab').first().dragTo(get('.orderRow').nth(1));
    assert.match(await get('.orderRow').first().innerText(), /api.example/);
    await tap('取消');
    await tap('放弃修改');
    await get('.editor').waitFor({ state: 'detached' });
    for (const theme of ['white', 'green', 'pure-black']) {
      state.settings.theme = theme;
      await p.evaluate(() => refresh());
      await open();
      await radio('代理组');
      await p.screenshot({ path: 'target/editor-' + theme + '.png', animations: 'disabled' });
      await tap('高级');
      await input('高级编辑').fill('- &a {name: Demo, type: select, proxies: [DIRECT], custom: *a}');
      await tap('返回表单');
      assert.match(await txt('.error'), /引用/);
      await tap('取消');
      await tap('放弃修改');
      await get('.editor').waitFor({ state: 'detached' });
    }
    assert.equal(await get('#subText').count(), 0);
    assert.deepEqual(errors, []);
    console.log(
      '订阅编辑器通过 8 种窗口、按钮对齐、导出、版本冲突、表单与高级模式、恢复、集合、循环、撤销、慢请求和 5001 条规则分页测试',
    );
  } catch (e) {
    await p.screenshot({ path: 'target/editor-failure.png' });
    console.log(errors);
    throw e;
  } finally {
    await browser.close();
  }
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
