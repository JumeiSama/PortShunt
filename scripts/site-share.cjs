#!/usr/bin/env node
'use strict';
// 复用静态首页的矢量图和语言，分享图不需要加载桌面应用，也不会把某次发行的版本写进长期封面。
const fs = require('node:fs');
const path = require('node:path');
const {chromium} = require('playwright');
const sharp = require('sharp');
const docs = path.resolve(__dirname, '../docs');

async function main() {
  const bundled = fs.existsSync(chromium.executablePath());
  const browser = await chromium.launch(bundled ? {} : {executablePath:
    process.env.PORTSHUNT_BROWSER || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  try {
    const page = await browser.newPage({viewport:{width:1200, height:630}, colorScheme:'light', reducedMotion:'reduce'});
    // 用保留域名拦截本地文件加载，避免为封面开启公网服务，也不访问下载地址或访客网络。
    await page.route('**/*', route => {
      const url = new URL(route.request().url());
      const file = path.resolve(docs, '.' + url.pathname + (url.pathname.endsWith('/') ? 'index.html' : ''));
      if (url.origin !== 'https://site.invalid' || !file.startsWith(docs + path.sep)) return route.abort();
      return route.fulfill({path:file});
    });
    for (const english of [false, true]) {
      await page.goto('https://site.invalid/' + (english ? 'en/' : ''));
      await page.addStyleTag({content:[
        'header, footer, .skip, main > :not(.hero-surface), .actions, .version, figcaption, .port-line button .icon {display:none}',
        '.hero-surface {border:0}', '.hero {height:630px; width:1080px; padding:0; grid-template-columns:43fr 57fr}',
        '.hero h1 {font-size:62px; margin:0 0 32px}', '.hero h1 span {font-size:85px; margin-bottom:14px}',
        ':lang(en) .hero h1 {font-size:53px}', '.intro > p {font-size:24px; line-height:1.6}',
        '.platforms {margin-top:40px; gap:23px}', '.platforms a {font-size:19px}', '.platforms .icon {width:21px; height:21px}',
        '.port-line button {grid-template-columns:1fr; padding-inline:15px}', '.port-line button span, .client {font-size:17px}'
      ].join('\n')});
      await page.locator('.intro > p').evaluate((el, en) => {
        el.textContent = en ? 'Run multiple Clash nodes at once. Give each app its own proxy port.' :
          '多个 Clash 节点同时在线。每个应用都能使用独立的代理端口。';
      }, english);
      await page.evaluate(async () => {
        await document.fonts.ready;
        if (document.body.scrollWidth > innerWidth || document.body.scrollHeight > innerHeight ||
            !document.querySelector('.platforms use').getBBox().width ||
            document.querySelector('.intro').getBoundingClientRect().right > document.querySelector('.switchboard').getBoundingClientRect().left)
          throw new Error('分享图超出边界，或平台图标未加载');
      });
      const name = (english ? 'en-' : '') + 'share.png';
      const pixels = await page.screenshot({animations:'disabled'});
      await sharp(pixels).png({compressionLevel:9}).toFile(path.join(docs, 'assets', name));
      console.log(name, '1200 × 630');
    }
  } finally {
    await browser.close();
  }
}
main().catch(error => {console.error(error); process.exitCode = 1;});
