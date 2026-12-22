'use strict';
// 通过实际按钮、浏览器系统配色与资源地址同时验证站点，不依赖某一张预览的初始状态。
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');

module.exports = async function checkSiteUI({page, origin, artifacts, inspect}) {
  const checks = [];
  const home = origin + '/PortShunt/';
  const routes = ['', ...fs.readdirSync(path.join(__dirname, '../docs')).filter(name =>
    fs.existsSync(path.join(__dirname, '../docs', name, 'index.html'))).map(name => name + '/')];
  const ready = () => page.evaluate(async () => {
    await Promise.all([...document.images].map(img => { img.loading = 'eager'; return img.decode(); }));
    await new Promise(resolve => requestAnimationFrame(resolve));
  });
  const preview = async (file, scheme) => {
    const expected = file + (scheme === 'dark' ? '-dark.png' : '.png');
    await page.waitForFunction(name => {
      const img = document.querySelector('#screen');
      return img.classList.contains('ready') && img.complete && img.naturalWidth === 1300 && img.naturalHeight === 1000
        && new URL(img.currentSrc).pathname.endsWith('/' + name)
        && img.closest('a').href === img.currentSrc && document.querySelector('#zoom').href === img.currentSrc;
    }, expected, {timeout:4000});
    checks.push(expected);
  };
  async function verifyScheme(scheme) {
    await ready();
    const result = await page.evaluate(() => ({
      scheme: getComputedStyle(document.documentElement).colorScheme,
      images: [...document.querySelectorAll('.shot img')].map(img =>
        img.classList.contains('ready') && img.currentSrc === img.closest('a').href),
      links: [...document.querySelectorAll('a[href*=".png"]')].map(a => new URL(a.href).pathname)
    }));
    assert.equal(result.scheme, scheme, page.url());
    assert.ok(result.images.every(Boolean), '截图与大图链接不一致 ' + page.url());
    for (const href of result.links) assert.equal(href.endsWith('-dark.png'), scheme === 'dark', href);
  }
  async function mode(value) {
    await page.locator('.appearance summary').click();
    await page.locator('[data-mode="' + value + '"]').click();
    assert.equal(await page.locator('[data-mode][aria-pressed=true]').getAttribute('data-mode'), value);
  }
  async function pick(file) {
    const item = page.locator('[data-image="' + file + '"]');
    if (!await item.isVisible()) await page.locator('.more summary').click();
    await item.click({timeout:4000});
  }
  async function demo(en) {
    await page.locator('.stepper button').nth(1).click();
    await page.locator('#routes button').last().click();
    assert.equal(await page.locator('#exit').innerText(), en ? 'Direct' : '本机直连');
    await page.locator('.stepper button').last().click();
    assert.equal(await page.locator('#via').innerText(), 'TUN');
    await page.locator('#demoTun[aria-checked=true]').click();
    assert.equal(await page.locator('#via').innerText(), en ? 'Group' : '代理组');
    assert.equal(await page.locator('#exit').innerText(), en ? 'Direct' : '本机直连');
    assert.deepEqual(await page.locator('.lane:not(.sys) code').allTextContents(), ['20001','20002']);
    await page.locator('.actions .cta').click();
    assert.ok(page.url().endsWith('#download'));
    // 不点击安装包或发起外部下载，核对每种架构的链接及可见文字一一对应。
    const downloads=await page.locator('#download .packages a').evaluateAll(links=>links.map(link=>[
      link.querySelector('b').textContent,link.querySelector('small').textContent,
      new URL(link.href).pathname.split('/').pop().replace(/^PortShunt_\d+\.\d+\.\d+_/,'')
    ]));
    // 四种目前没有对应实机的构建在每个下载按钮里单独提醒，中英文都要可见。
    const verify = en ? 'Verify on device' : '需自行验证';
    assert.deepEqual(await page.locator('#download .packages a').evaluateAll(links =>
      links.map(link=>link.querySelector('.check-device')?.innerText || '')),
      ['', verify, '', verify, verify, verify]);
    assert.deepEqual(downloads,[
      ['Windows','x64 · EXE','windows_x64_setup.exe'],['Windows','ARM64 · EXE','windows_arm64_setup.exe'],
      ['macOS','Apple Silicon · DMG','arm64_adhoc.dmg'],['macOS','Intel · DMG','x86_64_adhoc.dmg'],
      ['Linux','amd64 · DEB','linux_amd64.deb'],['Linux','arm64 · DEB','linux_arm64.deb']
    ]);
  }
  page.setDefaultTimeout(5000);
  for (const route of routes) {
    for (const colorScheme of ['light','dark']) {
      await page.emulateMedia({colorScheme, reducedMotion:'reduce'});
      await page.goto(home + route);
      await verifyScheme(colorScheme);
      await page.evaluate(() => document.querySelectorAll('.faq details, .notes').forEach(el => el.open = true));
      for (const width of [1440, 1024, 768, 390, 375, 320]) {
        const key = route + width + '-' + colorScheme;
        await page.setViewportSize({width, height:1000});
        await inspect('site-' + key);
        if (width === 390) {
          const zoom = await page.addStyleTag({content:':root{font-size:200%!important}'});
          await inspect('site-large-' + key);
          await zoom.evaluate(el => el.remove());
        }
        if (route && route!=='en/') continue;
        if (width <= 390) {
          const rows = await page.locator('#tabs').evaluate(el =>
            new Set([...el.children].map(button => button.offsetTop)).size);
          assert.equal(rows, 1, '手机预览导航发生折行 ' + key);
        }
        // 在视口变化后的下一次绘制完成后取图，避免保留上一个尺寸的粘性页头。
        await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
        await page.screenshot({path:path.join(artifacts, 'home-' + key.replace('/','-') + '.png')});
        if (width < 500) {
          await page.locator('#menu').click();
          await page.locator('#links').waitFor();
          await page.keyboard.press('Escape');
          assert.ok(!await page.locator('#links').isVisible());
        }
      }
    }
  }
  // 两种语言、相反系统外观与手动选择分别测试，覆盖二级菜单中的所有截图。
  for (const lang of ['', 'en/']) {
    const file=name=>(lang?'en-':'')+name;
    for (const [width,height,colorScheme] of [[1440,980,'light'],[375,812,'dark']]) {
      await page.setViewportSize({width,height});
      await page.emulateMedia({colorScheme, reducedMotion:width > height ? 'no-preference' : 'reduce'});
      await page.goto(home + lang);
      await preview(file('dashboard'),colorScheme);
      if (!lang && width===1440) {
        await page.screenshot({path:path.join(artifacts,'homepage.png'),fullPage:true});
        await page.locator('.showcase').screenshot({path:path.join(artifacts,'website-gallery.png')});
      }
      const files = await page.locator('#tabs button').evaluateAll(items => items.map(el=>el.dataset.image));
      for(const key of ['ports','system','port-health','proxy-chain']) assert.ok(files.includes(file(key)));
      assert.ok(files.every(key=>key.startsWith('en-')===Boolean(lang)) && !files.includes(file('dashboard-black')));
      for (const name of files) {
        await pick(name);
        await preview(name,colorScheme);
      }
      await pick(file('ports'));
      const other = colorScheme === 'light' ? 'dark' : 'light';
      await mode(other);
      await preview(file('ports'), other);
      await page.locator('#zoom').click();
      await page.locator('dialog[open] img').evaluate(img => img.decode());
      assert.equal(await page.locator('dialog img').getAttribute('src'), await page.locator('#full').getAttribute('href'));
      await page.locator('dialog button').first().click();
      assert.equal(await page.locator('dialog .actual img').count(),1);
      await page.keyboard.press('Escape');
      await page.goto(home + 'tun/');
      await verifyScheme(other);
      await mode('system');
      await verifyScheme(colorScheme);
      await page.goto(home + lang);
      await pick(file('system'));
      await page.emulateMedia({colorScheme:other});
      await preview(file('system'),other);
      await page.emulateMedia({colorScheme});
      await preview(file('system'),colorScheme);
      await demo(!!lang);
    }
    await page.setViewportSize({width:844,height:390});
    await page.goto(home + lang);
    await inspect('landscape-' + lang);
    await pick(file('connections'));
    await preview(file('connections'),'dark');
    await demo(!!lang);
  }
  // 慢请求或连续切换不能使旧的亮色位图覆盖最后选中的深色页面。
  await page.goto(home);
  await page.evaluate(() => {
    for (const mode of ['light', 'dark', 'light', 'dark']) {
      document.querySelector('[data-mode=' + mode + ']').click();
      for (const name of ['ports', 'system', 'dashboard', 'settings'])
        document.querySelector('[data-image=' + name + ']').click();
    }
  });
  await preview('settings','dark');
  await mode('system');

  // 没有脚本时，浏览器仍然可以通过原生 picture 和链接读到同色原图。
  const fallback = await page.context().browser().newContext({javaScriptEnabled:false, colorScheme:'dark'});
  try {
    const documentPage = await fallback.newPage();
    await documentPage.route('**/*', route => new URL(route.request().url()).origin === origin ? route.continue() : route.abort());
    for (const lang of ['', 'en/']) for (const colorScheme of ['dark','light']) {
      await documentPage.emulateMedia({colorScheme});
      await documentPage.goto(home+lang);
      const visible = documentPage.locator('.shot:visible');
      assert.equal(await visible.count(),1);
      const src = await visible.locator('img').evaluate(img => img.currentSrc);
      assert.equal(src,await visible.evaluate(a => a.href));
      assert.ok(src.includes(lang?'en-dashboard':'/dashboard'));
      assert.equal(src.includes('-dark.png'),colorScheme === 'dark');
    }
  } finally { await fallback.close(); }
  console.log('官网明暗主题、图片配对、原图、分流、下载、菜单与指南检查完成。');
  return checks;
};
