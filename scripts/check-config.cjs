'use strict';
// 直接执行构建产物。所有请求都由当前进程模拟，包含伪造的敏感名称和重复操作，
// 不加载真实用户数据，也不会开启系统代理、TUN 或访问测试域名。
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require('playwright');
const fixture = require('./site-fixture.cjs');
(async () => {
  const browser = await chromium.launch({
    executablePath: fs.existsSync(chromium.executablePath())
      ? undefined
      : process.env.PORTSHUNT_BROWSER || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  });
  try {
    const page = await browser.newPage({
      viewport: { width: 1280, height: 840 },
      colorScheme: 'dark',
      reducedMotion: 'reduce',
    });
    const errors = [],
      writes = [],
      decisions = [],
      previews = [];
    page.on('pageerror', (e) => errors.push(e.message));
    page.setDefaultTimeout(6000);
    const origin = 'http://127.0.0.1:23456';
    const state = fixture.response('/api/state');
    const defaults = {
      dns: 'https://dns.example/dns-query',
      dnsPolicy: 'dev.example=192.0.2.1',
      fakeIp: true,
      fakeFilter: 'example.org',
      stack: 'mixed',
      mtu: 1500,
      strictRoute: false,
      dnsHijack: true,
      interface: '',
      excludeAddress: '',
    };
    const network = Object.fromEntries(Object.keys(defaults).map((k) => [k, null]));
    let history = Array.from({ length: 8 }, (_, i) => ({
      id: 'version' + i,
      time: 1797813250 - i * 3600,
      reason: i ? 'scheduled' : 'groups',
      nodes: 12,
      groups: 4,
      rules: 120 + i,
    }));
    const changes = {
      added: { count: 2, names: ['<img src=x onerror="alert(1)">', '长节点'.repeat(20)] },
      changed: { count: 1, names: ['保留绑定的账号'] },
      removed: { count: 1, names: ['旧出口'] },
      rules: { before: 120, after: 120, changed: true },
      groups: { before: 4, after: 5, changed: true },
      assets: { before: 3, after: 3, changed: false },
      ports: [
        { port: 20001, name: '旧出口', status: 'blocked' },
        { port: 20002, name: '保留绑定的账号', status: 'updated' },
        { port: 20003, name: '跨订阅中转', status: 'interrupted' },
        { port: 20004, name: '仅备用出口受影响', status: 'standby' },
        { port: 20005, name: '更新链路', status: 'route' },
      ],
      chains: { count: 1, names: ['中转节点'] },
      customGroups: { count: 1, names: ['办公 · 稳定性优先'] },
      needsSelection: { count: 1, names: ['办公 · 已失效手选'] },
      interrupted: 1,
      protected: 1,
      stale: 0,
      networkChanged: true,
      missingGeo: [],
      rollbackHold: true,
    };
    let failConfirm = false,
      incomplete = false;
    await page.addInitScript(() => {
      window.__PORTSHUNT_EDITOR__ = 'sample-window-token';
    });
    await page.route('**/*', async (route) => {
      const request = route.request(),
        url = new URL(request.url()),
        key = url.pathname;
      if (url.origin !== origin) return route.abort();
      const send = (json) => route.fulfill({ json });
      if (key === '/window') return send({});
      if (key === '/api/state') return send(state);
      if (!key.startsWith('/api/'))
        return route.fulfill({
          path: path.join(__dirname, '../frontend', key === '/' ? 'index.html' : path.basename(key)),
        });
      const body = request.postDataJSON();
      if (key.startsWith('/api/subscriptions/')) {
        assert.equal(request.headers()['x-portshunt-editor'], 'sample-window-token');
        if (key.endsWith('/document')) {
          if (body.section === 'network') return send({ revision: 'network-v1', network, defaults });
          if (body.section === 'history')
            return send({ revision: 'history-v1', versions: history, incomplete });
          if (body.section.startsWith('effective')) {
            const mode = body.section.split('-')[1] || 'rule';
            return send({
              text:
                'mixed-port: 0\nproxies:\n  - name: sys-sample\n    password: ••••••\nrules:\n  - MATCH,' +
                (mode === 'direct' ? 'DIRECT' : 'sys-sample'),
              mode,
              redacted: true,
              skipped: 1,
              tun: defaults,
              labels: { 'sys-sample': '示例节点' },
            });
          }
          const doc = fixture.response(key, body);
          if (doc.editor) doc.editor.incremental = body.section === 'proxy-groups';
          return send(doc);
        }
        if (key.endsWith('/refresh')) {
          if (!body.preview) {
            writes.push(body);
            return send({ updated: 12 });
          }
          previews.push(body);
          return send({
            ...changes,
            token: 'preview-' + previews.length,
            reason: body.rollback ? 'rollback' : 'refresh',
          });
        }
        if (key.endsWith('/review')) {
          decisions.push(body);
          if (body.action === 'clear') {
            history = [];
            incomplete = false;
            return send({ cleared: true });
          }
          assert.equal(body.token, 'preview-' + previews.length);
          if (failConfirm && body.action === 'apply') {
            failConfirm = false;
            return route.fulfill({ status: 400, json: { error: '预览已失效，请重新预览' } });
          }
          return send(body.action === 'cancel' ? { cancelled: true } : { updated: 12, protected: 1 });
        }
      }
      return send(fixture.response(key, body));
    });
    await page.goto(origin);
    await page.click('[data-view=subscriptions]');
    const editor = page.locator('#renameDialog');
    const modal = page.locator('.reviewLayer');
    const button = (root, name) => root.getByRole('button', { name, exact: true }).click();
    const tab = async (name) => editor.getByRole('radio', { name, exact: true }).click();
    const open = async () => {
      await page.click('[data-sub-id=personal][data-sub-action=edit]');
      await editor.waitFor();
    };
    const save = async () => {
      await button(editor, '保存');
      await editor.waitFor({ state: 'detached' });
    };
    const manage = async () => {
      await tab('管理');
      await editor.locator('.netGrid').waitFor();
    };
    const checkFit = async (root) => {
      // 等待共享玻璃控件完成 resize 重算，避免把切换尺寸间的临时镜片位置算作溢出。
      await page.evaluate(
        () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))),
      );
      const result = await root.evaluate((d) => {
        const b = d.getBoundingClientRect();
        const spill = [
          d,
          ...d.querySelectorAll(
            'header,footer,.bodyArea,.configNav,.netGrid,.netPanel,.configScroll,.effectiveView,.versionRow,.reviewDetails,.miniBody,.patchMode,.switcher',
          ),
        ]
          .filter((el) => el.scrollWidth > el.clientWidth + 2)
          .map((el) => [el.tagName, el.className, el.scrollWidth, el.clientWidth]);
        return {
          spill,
          inside: b.top >= -1 && b.bottom <= innerHeight + 1 && b.left >= -1 && b.right <= innerWidth + 1,
        };
      });
      assert.ok(result.inside && !result.spill.length, JSON.stringify({ result, size: page.viewportSize() }));
    };
    // 仅从系统来源查看时隐藏订阅写入口。切换到自定义来源后仍应使用同一个只读组件。
    await page.click('[data-view=system]');
    await page.click('#previewEffective');
    await editor.locator('#effectiveYaml').waitFor();
    await checkFit(editor);
    assert.equal(await editor.locator('#renameSave,.configNav,.switcher').count(), 0);
    await editor.getByLabel('预览模式').selectOption('global');
    await editor.locator('#effectiveYaml').waitFor();
    await button(editor, '关闭预览');
    await editor.waitFor({ state: 'detached' });
    await page.click('[data-view=subscriptions]');
    await open();
    await tab('规则');
    assert.equal(await editor.getByLabel('覆写模式').inputValue(), 'false');
    await editor.getByLabel('覆写模式').selectOption('true');
    await save();
    assert.equal(writes[0].edit.incremental, true);
    assert.deepEqual(writes[0].edit.edges, [2, 1]);
    await open();
    await tab('代理组');
    assert.equal(await editor.getByLabel('覆写模式').inputValue(), 'true');
    await editor.getByLabel('覆写模式').selectOption('false');
    await save();
    assert.equal(writes[1].edit.incremental, undefined);
    await open();
    await manage();
    for (const [width, height] of [
      [1280, 840],
      [1024, 720],
      [820, 630],
      [720, 640],
      [390, 844],
      [360, 680],
    ]) {
      await page.setViewportSize({ width, height });
      await checkFit(editor);
      if (width === 1280 || width === 390)
        await page.screenshot({ path: 'target/config-network-' + width + '.png', animations: 'disabled' });
      await button(editor, '生效配置');
      await editor.locator('#effectiveYaml').waitFor();
      await checkFit(editor);
      assert.ok(await editor.locator('#effectiveYaml').evaluate((el) => el.readOnly));
      await editor.getByLabel('预览模式').selectOption('direct');
      await page.waitForFunction(() =>
        document.getElementById('effectiveYaml')?.value.includes('MATCH,DIRECT'),
      );
      assert.equal(state.catalog.mode, 'rule');
      await button(editor, 'TUN');
      assert.match(await editor.locator('.configSheet').innerText(), /1500/);
      await button(editor, '名称对照');
      assert.match(await editor.locator('.configSheet').innerText(), /示例节点/);
      await button(editor, '版本历史');
      await editor.locator('.versionRow').first().waitFor();
      await checkFit(editor);
      await button(editor, '网络覆写');
      await editor.locator('.netGrid').waitFor();
    }
    await page.setViewportSize({ width: 1280, height: 840 });
    const net = (name) => editor.getByLabel(name, { exact: true });
    assert.ok(await net('Fake-IP').isDisabled());
    await net('Fake-IP · 跟随应用').uncheck();
    await net('Fake-IP').selectOption('false');
    await net('DNS 服务器 · 跟随应用').uncheck();
    await net('DNS 服务器').fill('');
    await net('MTU · 跟随应用').uncheck();
    await net('MTU').fill('20');
    await button(editor, '保存');
    await editor.locator('.error').filter({ hasText: '1280' }).waitFor();
    await net('MTU').fill('1430');
    await button(editor, '版本历史');
    await button(editor.locator('.mini'), '取消');
    await save();
    assert.deepEqual(writes.at(-1).edit.network, { ...network, mtu: 1430, dns: '', fakeIp: false });
    await open();
    await manage();
    await button(editor, '版本历史');
    await editor.locator('.versionRow button').first().click();
    await modal.waitFor();
    await checkFit(modal);
    assert.match(await modal.innerText(), /待重绑/);
    assert.match(await modal.innerText(), /当前线路失效/);
    assert.match(await modal.innerText(), /备用线路变化/);
    assert.match(await modal.innerText(), /受影响的自定义组/);
    await modal.locator('summary').filter({ hasText: '需重新选择出口的组' }).click();
    assert.match(await modal.innerText(), /办公 · 已失效手选/);
    await modal.locator('summary').first().click();
    assert.equal(await modal.locator('img').count(), 0);
    assert.match(await modal.innerText(), /onerror/);
    await page.screenshot({ path: 'target/config-review.png', animations: 'disabled' });
    await page.keyboard.press('Escape');
    await modal.waitFor({ state: 'detached' });
    await editor.locator('footer:not([inert])').waitFor();
    assert.equal(decisions.at(-1).action, 'cancel');
    assert.equal(previews.at(-1).rollback.record, 'version0');
    await editor.locator('.versionRow button').first().click();
    failConfirm = true;
    await button(modal, '确认回滚');
    await editor.locator('.error').filter({ hasText: '预览已失效' }).waitFor();
    await button(editor, '清空历史');
    await button(editor, '确认清空');
    await editor.locator('.configEmpty').waitFor();
    assert.equal(decisions.at(-1).revision, 'history-v1');
    assert.ok(await editor.getByRole('button', { name: '清空历史', exact: true }).isDisabled());
    // 即使索引已丢失，本机若仍留有损坏的密钥，也需提供清除途径，才能继续正常记录。
    incomplete = true;
    await button(editor, '网络覆写');
    await editor.locator('.netGrid').waitFor();
    await button(editor, '版本历史');
    await editor.locator('.configWarning').filter({ hasText: '缺失或损坏' }).waitFor();
    await button(editor, '清空历史');
    await button(editor, '确认清空');
    await editor.locator('.configWarning').waitFor({ state: 'detached' });
    assert.equal(decisions.at(-1).action, 'clear');
    assert.equal(incomplete, false);
    await button(editor, '关闭');
    await page.setViewportSize({ width: 390, height: 760 });
    await page.click('[data-sub-id=personal][data-sub-action=refresh]');
    await modal.waitFor();
    await checkFit(modal);
    await button(modal, '应用更新');
    // 旧节点失效时卡片高亮提示受保护的端口，即使操作本身顺利完成。
    await page.locator('.subscription-status').filter({ hasText: '端口已保护' }).waitFor();
    assert.equal(decisions.at(-1).action, 'apply');
    assert.equal(previews.length, 3);
    await page.setViewportSize({ width: 1280, height: 840 });
    await page.getByRole('radio', { name: '资源与检查', exact: true }).click();
    await page.click('#refreshAssets');
    await modal.waitFor();
    await button(modal, '取消');
    await modal.waitFor({ state: 'detached' });
    assert.equal(previews.at(-1).resourcesOnly, true);
    assert.deepEqual(errors, []);
    console.log(
      '配置管理通过 6 种尺寸、增量切换、独立继承、只读预览、回滚取消、冲突、清空历史、端口影响和集合刷新检查',
    );
  } finally {
    await browser.close();
  }
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
