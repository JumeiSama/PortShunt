'use strict';
// 通过实际按钮、浏览器系统配色与资源地址同时验证站点，不依赖某一张预览的初始状态。
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const yaml = require('js-yaml');

module.exports = async function checkSiteUI({page, origin, artifacts, inspect}) {
  const checks = [];
  const home = origin + '/PortShunt/';
  // 从实际生成文件递归取路由，确保英文二级路径也接受同一套操作和移动端检查。
  const routes = fs.readdirSync(path.join(__dirname, '../docs'), {recursive:true})
    .map(file => file.split(path.sep).join('/')).filter(file => /(^|\/)index\.html$/.test(file))
    .map(file => file.slice(0, -'index.html'.length)).sort();
  const ready = () => page.evaluate(async () => {
    await Promise.all([...document.images].map(img => { img.loading = 'eager'; return img.decode(); }));
    await new Promise(resolve => requestAnimationFrame(resolve));
  });
  const preview = async (file, scheme) => {
    const expected = file + (scheme === 'dark' ? '-dark.png' : '.png');
    await page.waitForFunction(name => {
      const img = document.querySelector('#screen');
      return img?.classList.contains('ready') && img.complete && img.naturalWidth === 1300 && img.naturalHeight === 1000
        && new URL(img.currentSrc).pathname.endsWith('/' + name)
        && img.closest('a').href === img.currentSrc && document.querySelector('#zoom').href === img.currentSrc;
    }, expected, {timeout:4000});
    checks.push(expected);
  };
  async function verifyScheme(scheme) {
    await ready();
    await page.waitForFunction(() => [...document.querySelectorAll('.shot img')].every(img =>
      img.complete && img.naturalWidth && img.classList.contains('ready') && img.currentSrc === img.closest('a').href));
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
  async function copyExample(en) {
    // 使用测试页面自己的剪贴板替身，验证成功与权限失败，不改动运行测试者的真实剪贴板。
    await page.evaluate(() => Object.defineProperty(navigator, 'clipboard', {
      configurable:true, value:{writeText:async text => {window.example = text;}}
    }));
    await page.locator('[data-port="20001"]').click();
    assert.equal(await page.evaluate(() => window.example), '127.0.0.1:20001');
    assert.equal(await page.locator('#copyResult').innerText(), (en ? 'Copied ' : '已复制 ') + '127.0.0.1:20001');
    await page.evaluate(() => { navigator.clipboard.writeText = async () => { throw new Error('denied'); }; });
    await page.locator('[data-port="20002"]').click();
    assert.equal(await page.locator('#copyResult').innerText(), (en ? 'Copy manually · ' : '请手动复制 ') + '127.0.0.1:20002');
    await page.evaluate(() => { delete navigator.clipboard; });
  }

  async function verifyPortBuilder(en) {
    const port = page.locator('#localPort');
    const address = page.locator('#proxyURL'), command = page.locator('#curlCommand');
    const copy = target => page.locator('#portBuilder [data-copy="' + target + '"]');
    assert.ok(await port.isVisible());
    assert.equal(await address.innerText(), 'socks5://127.0.0.1:20001');
    assert.equal(await command.innerText(),
      'curl --disable --noproxy localhost --max-time 15 --head --proxy socks5h://127.0.0.1:20001 https://example.com/');
    assert.equal(await page.locator('#portBuilder :is(input,select)').evaluateAll(inputs =>
      inputs.every(input => input.labels.length === 1 && input.getBoundingClientRect().height >= 44)), true);
    // 无效端口不能被静默截断成另一个有效值，旧地址和旧命令也不能继续留在复制按钮旁。
    for (const value of ['', '0', '01', '65536', '200010', '-1', '1e3', '1.5', '23 test']) {
      await port.fill(value);
      assert.equal(await port.getAttribute('aria-invalid'), 'true', value);
      assert.equal(await page.locator('#portBuilder button:disabled').count(), 2);
      assert.equal(await address.innerText(), '—');
      assert.equal(await command.innerText(), '—');
    }
    await port.fill('1');
    assert.equal(await address.innerText(), 'socks5://127.0.0.1:1');
    await port.fill(' 65535 ');
    await page.selectOption('#proxyScheme','http');
    await page.selectOption('#curlPlatform','windows');
    assert.equal(await port.getAttribute('aria-invalid'), 'false');
    assert.equal(await address.innerText(), 'http://127.0.0.1:65535');
    assert.equal(await command.innerText(),
      'curl.exe --disable --noproxy localhost --max-time 15 --head --proxy http://127.0.0.1:65535 https://example.com/');
    // 只替换测试页自己的剪贴板，避免测试过程中向用户系统写入地址或可执行的文本。
    await page.evaluate(() => Object.defineProperty(navigator, 'clipboard', {
      configurable:true, value:{writeText:async text => {window.example = text;}}
    }));
    for (const target of ['proxyURL', 'curlCommand']) {
      await copy(target).click();
      assert.equal(await page.evaluate(() => window.example), await page.locator('#' + target).innerText());
    }
    await page.evaluate(() => {navigator.clipboard.writeText = async () => {throw new Error('denied');};});
    await copy('proxyURL').click();
    assert.equal(await page.evaluate(() => window.getSelection().toString()), 'http://127.0.0.1:65535');
    assert.match(await page.locator('#portMessage').innerText(), en ? /manually/ : /手动复制/);
    await page.evaluate(() => {delete navigator.clipboard;});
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
    // 三种目前没有对应实机的构建在每个下载按钮里单独提醒，中英文都要可见。
    const verify = en ? 'Verify on device' : '需自行验证';
    assert.deepEqual(await page.locator('#download .packages a').evaluateAll(links =>
      links.map(link=>link.querySelector('.check-device')?.innerText || '')),
      ['', verify, '', verify, verify]);
    assert.deepEqual(downloads,[
      ['Windows','x64 · EXE','windows_x64_setup.exe'],['Windows','ARM64 · EXE','windows_arm64_setup.exe'],
      ['macOS','Apple Silicon · DMG','arm64_adhoc.dmg'],
      ['Linux','amd64 · DEB','linux_amd64.deb'],['Linux','arm64 · DEB','linux_arm64.deb']
    ]);
  }
  // 总页面宽度正常并不代表端口号易读。分别检查号码占据的行数和复制得到的内容，
  // 允许主机与端口在冒号处分行，但不能拆开五位数字，也不能把断行写进代理地址。
  async function verifyPortExamples(route, key) {
    const fixed = route.endsWith('multiportproxy/');
    if (!fixed && !route.endsWith('port-proxy/')) return;
    const cells = await page.locator('article table code').evaluateAll(nodes => nodes.map(code => {
      const last = code.lastChild;
      const port = code.textContent.split(':').at(-1);
      if (!last || last.nodeType !== Node.TEXT_NODE || !last.textContent.endsWith(port)) return null;
      const range = document.createRange();
      range.setStart(last, last.length - port.length);
      range.setEnd(last, last.length);
      const rects = Array.from(range.getClientRects()).filter(rect => rect.width > 0);
      return [code.innerText, rects.length];
    }));
    const examples = fixed
      ? ['127.0.0.1:20001', '127.0.0.1:20002', '127.0.0.1:7890']
      : ['20001', '7890', '8443', '443'];
    assert.deepEqual(cells, examples.map(value => [value, 1]), '端口号换行或复制内容不符 ' + key);
  }
  page.setDefaultTimeout(5000);
  for (const route of routes) {
    for (const colorScheme of ['light','dark']) {
      await page.emulateMedia({colorScheme, reducedMotion:'reduce'});
      await page.goto(home + route);
      await verifyScheme(colorScheme);
      // 窄屏显示全称、宽屏显示缩写，示例按钮分行显示地名和端口。朗读名称都应保留相同的文字顺序。
      const mismatch = await page.locator('a.language, .port-line button').evaluateAll(nodes =>
        nodes.filter(node => !(node.getAttribute('aria-label') || node.textContent)
          .trim().startsWith(node.textContent.trim().replace(/\s+/g, ' '))).map(node => node.outerHTML));
      assert.deepEqual(mismatch, [], '可见文字与辅助名称不符 ' + route);
      assert.ok(await page.locator('a.shot:has(picture)').evaluateAll(links => links.every(a => {
        const alt = a.querySelector('img').alt;
        return alt && a.getAttribute('aria-label')?.includes(alt);
      })), '大图链接缺少对应的图片说明 ' + route);
      assert.equal(await page.locator('header section').count(), 0, '正文被插入导航 ' + route);
      const top = route === '' || route === 'en/';
      const gallery = route === 'preview/' || route === 'en/preview/';
      if (top) {
        assert.equal(await page.locator('main img, #screen, #tabs').count(), 0);
        assert.equal(await page.locator('main .switchboard button:enabled').count(), 3);
        assert.equal(await page.locator('main #faq').count(), 1);
        assert.equal(await page.locator('main .directory a').count(), routes.length / 2 - 2);
        assert.equal(await page.locator('.setup a[href="https://github.com/JumeiSama/PortShunt"]').count(), 1);
        assert.equal(await page.locator('.setup a[href="multiportproxy/#address"]').count(), 1);
      }
      if (route.endsWith('providers/')) {
        // 对浏览器中能复制的文本做 YAML 解析，能识别生成器误缩进引起的错层。
        const config = yaml.load(await page.locator('pre code').innerText());
        assert.deepEqual(Object.keys(config), ['proxy-providers','proxy-groups','rule-providers','rules']);
        assert.deepEqual(config['proxy-groups'][0].use, ['office']);
        assert.equal(config.rules.at(-1), 'MATCH,' + config['proxy-groups'][0].name);
      }
      await page.evaluate(() => document.querySelectorAll('.faq details, .notes').forEach(el => el.open = true));
      for (const width of [1440, 1024, 768, 390, 375, 320]) {
        const key = route + width + '-' + colorScheme;
        await page.setViewportSize({width, height:1000});
        await inspect('site-' + key);
        await verifyPortExamples(route, key);
        if (width === 390) {
          const zoom = await page.addStyleTag({content:':root{font-size:200%!important}'});
          await inspect('site-large-' + key);
          await verifyPortExamples(route, 'large-' + key);
          await zoom.evaluate(el => el.remove());
        }
        if (route.endsWith('multiportproxy/') && [1440, 320].includes(width)) {
          await page.locator('#portBuilder').screenshot({path:path.join(artifacts,
            'builder-' + (route.startsWith('en/') ? 'en-' : '') + width + '-' + colorScheme + '.png')});
        }
        if (!top && !gallery) continue;
        if (top) {
          const lines = await page.locator('.port-line button').evaluateAll(nodes => nodes.map(button => {
            const label = button.querySelector('span');
            return label.offsetHeight <= Math.ceil(parseFloat(getComputedStyle(label).lineHeight)) &&
              button.scrollWidth <= button.clientWidth;
          }));
          assert.ok(lines.every(Boolean), '示意图地名溢出或折行 ' + key);
        }
        if (gallery && width <= 390) {
          const rows = await page.locator('#tabs').evaluate(el =>
            new Set([...el.children].map(button => button.offsetTop)).size);
          assert.equal(rows, 1, '手机预览导航发生折行 ' + key);
        }
        // 在视口变化后的下一次绘制完成后取图，避免保留上一个尺寸的粘性页头。
        await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
        await page.screenshot({path:path.join(artifacts, 'home-' + key.replaceAll('/','-') + '.png')});
        if (width < 500) {
          await page.locator('#menu').click();
          await page.locator('#links').waitFor();
          await page.keyboard.press('Escape');
          assert.ok(!await page.locator('#links').isVisible());
        }
      }
      if (route.endsWith('multiportproxy/')) await verifyPortBuilder(route.startsWith('en/'));
    }
  }
  // 两种语言、相反系统外观与手动选择分别测试，覆盖二级菜单中的所有截图。
  for (const lang of ['', 'en/']) {
    const file=name=>(lang?'en-':'')+name;
    const gallery = home + lang + 'preview/';
    for (const [width,height,colorScheme] of [[1440,980,'light'],[375,812,'dark']]) {
      await page.setViewportSize({width,height});
      await page.emulateMedia({colorScheme, reducedMotion:width > height ? 'no-preference' : 'reduce'});
      await page.goto(home + lang);
      if (!lang && width===1440) await page.screenshot({path:path.join(artifacts,'homepage.png'),fullPage:true});
      await copyExample(!!lang);
      await demo(!!lang);
      await page.locator('.library a[href="preview/"]').click();
      // 链接提交后 URL 先变、DOM 稍后更换。等待新页面完成，避免断言读到上一页。
      await page.waitForURL(gallery, {waitUntil:'load'});
      assert.equal(page.url(),gallery);
      await preview(file('dashboard'),colorScheme);
      if (!lang && width===1440) await page.locator('.showcase').screenshot({path:path.join(artifacts,'website-gallery.png')});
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
      await page.goto(home + lang + 'tun/');
      await verifyScheme(other);
      if (width < 500) await page.locator('#menu').click();
      await page.locator('a.language:visible').click();
      const translated = home + (lang ? '' : 'en/') + 'tun/';
      await page.waitForURL(translated, {waitUntil:'load'});
      assert.equal(page.url(),translated);
      await verifyScheme(other);
      await mode('system');
      await verifyScheme(colorScheme);
      await page.goto(gallery);
      await pick(file('system'));
      await page.emulateMedia({colorScheme:other});
      await preview(file('system'),other);
      await page.emulateMedia({colorScheme});
      await preview(file('system'),colorScheme);
    }
    await page.setViewportSize({width:844,height:390});
    await page.goto(home + lang);
    await inspect('landscape-' + lang);
    await demo(!!lang);
    await page.goto(gallery);
    await inspect('landscape-gallery-' + lang);
    await pick(file('connections'));
    await preview(file('connections'),'dark');
  }
  // 慢请求或连续切换不能使旧的亮色位图覆盖最后选中的深色页面。
  await page.goto(home + 'preview/');
  await page.evaluate(() => {
    for (const mode of ['light', 'dark', 'light', 'dark']) {
      document.querySelector('[data-mode=' + mode + ']').click();
      for (const name of ['ports', 'system', 'dashboard', 'settings'])
        document.querySelector('[data-image=' + name + ']').click();
    }
  });
  await preview('settings','dark');
  await mode('system');

  // 已在外部使用的帮助链接要直接打开对应答案，不能只停留在折叠标题。
  await page.goto(home + 'en/#tun');
  await page.locator('details#tun[open] p').waitFor();
  await page.goto(home + 'en/#rebind');
  await page.locator('details#rebind[open] p').waitFor();

  // 没有脚本时，浏览器仍然可以通过原生 picture 和链接读到同色原图。
  const fallback = await page.context().browser().newContext({javaScriptEnabled:false, colorScheme:'dark'});
  try {
    const documentPage = await fallback.newPage();
    await documentPage.route('**/*', route => new URL(route.request().url()).origin === origin ? route.continue() : route.abort());
    for (const lang of ['', 'en/']) for (const colorScheme of ['dark','light']) {
      await documentPage.emulateMedia({colorScheme});
      await documentPage.goto(home+lang);
      assert.equal(await documentPage.locator('main h1:visible').count(), 1);
      assert.equal(await documentPage.locator('.packages a:visible').count(), 5);
      assert.equal(await documentPage.locator('.port-line button:disabled').count(), 3);
      assert.equal(await documentPage.locator('.directory a:visible').count(), routes.length / 2 - 2);
      // 生成器需要脚本，关闭后仍能读到真实的代理地址和完整的终端命令。
      await documentPage.goto(home + lang + 'multiportproxy/#address');
      assert.equal(await documentPage.locator('#portBuilder').isVisible(), false);
      assert.match(await documentPage.locator('article').innerText(), /socks5:\/\/127\.0\.0\.1:20001/);
      assert.match(await documentPage.locator('noscript pre code').innerText(), /curl --disable .*socks5h:\/\/127\.0\.0\.1:20001/);
      await documentPage.goto(home + lang + 'preview/');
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
