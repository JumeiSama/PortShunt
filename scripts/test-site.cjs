#!/usr/bin/env node
'use strict';
// 官网独立回归不启动代理内核、不重写桌面截图，和完整发版共用同一个浏览器检查模块。
const fs = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const {chromium, webkit} = require('playwright');
const checkAppearance = require('./check-appearance.cjs');
const checkSiteUI = require('./check-site-ui.cjs');
const docs = path.resolve(__dirname, '../docs');
const safari = process.env.PORTSHUNT_WEBKIT === '1';
const artifacts = path.resolve(__dirname, '../target', safari ? 'site-webkit' : 'site-preview');
const mime = {'.html':'text/html', '.css':'text/css', '.js':'text/javascript', '.svg':'image/svg+xml', '.png':'image/png'};

async function main() {
  fs.mkdirSync(artifacts, {recursive:true});
  const errors = [], reports = {};
  // 用项目子路径测试相对链接，防止线上根目录能用、在 Pages 项目地址却跳到别的仓库。
  const server = http.createServer((req,res) => {
    const url = new URL(req.url, 'http://localhost');
    const prefix = '/PortShunt/';
    const file = path.resolve(docs, url.pathname.slice(prefix.length) + (url.pathname.endsWith('/') ? 'index.html' : ''));
    if (!url.pathname.startsWith(prefix) || !file.startsWith(docs + path.sep) || !fs.statSync(file,{throwIfNoEntry:false})?.isFile()) {
      res.writeHead(404).end();
      return;
    }
    res.writeHead(200, {'Content-Type':mime[path.extname(file)] || 'application/octet-stream', 'Cache-Control':'no-store'});
    fs.createReadStream(file).pipe(res);
  });
  await new Promise(resolve => server.listen(0,'127.0.0.1',resolve));
  const origin = 'http://127.0.0.1:' + server.address().port;
  let browser;
  try {
    browser = safari ? await webkit.launch() : await chromium.launch(fs.existsSync(chromium.executablePath()) ?
      {} : {executablePath:process.env.PORTSHUNT_BROWSER || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
    const page = await browser.newPage({serviceWorkers:'block'});
    await page.route('**/*', route => {
      if (new URL(route.request().url()).origin === origin) return route.continue();
      errors.push('意外的站外请求 ' + route.request().url());
      return route.abort();
    });
    page.on('pageerror', error => errors.push(page.url() + ' ' + error.message));
    page.on('response', res => { if (res.status() >= 400) errors.push(res.status() + ' ' + res.url()); });
    const inspect = async name => {
      const report = reports[name] = await page.evaluate(checkAppearance);
      if (report.overflow) errors.push('横向溢出 ' + name);
      if (report.small.length) errors.push('触控目标不足 44px ' + name + ' ' + report.small.join(','));
      for (const [colors, info] of Object.entries(report.pairs)) {
        if (info.ratio < 4.5) errors.push([name, info.element, colors, info.ratio].join(' '));
      }
    };
    const gallery = await checkSiteUI({page, origin, artifacts, inspect});
    fs.writeFileSync(path.join(artifacts, 'site-tests.json'), JSON.stringify({reports, gallery, errors}, null, 2));
    if (errors.length) throw Error(errors.join('\n'));
    console.log(browser.version(), Object.keys(reports).length, 'layout checks,', gallery.length, 'preview checks');
  } finally {
    if (browser) await browser.close();
    server.close();
  }
}
main().catch(error => {console.error(error); process.exitCode=1;});
