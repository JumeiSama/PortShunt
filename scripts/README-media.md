# 官网图标与界面截图

官网图片直接用当前 `frontend/` 渲染，API 数据来自 `site-fixture.cjs`。不复制 UI、不在旧图上覆盖 Logo，不读取用户订阅或访问代理内核。数据中的域名和地址为示例；测速、评分、用量与服务状态都不是产品性能实测。

安装工具后执行：

```sh
npm ci
npx playwright install chromium
npm run media:icons
npm run media:capture
```

生成 ICNS 需要 macOS 自带的 `iconutil`。截图支持 Playwright 自带 Chromium，未安装时可用 `PORTSHUNT_BROWSER` 指定浏览器程序；macOS 默认回退到已安装的 Chrome，使用独立临时配置。

截图脚本只监听随机回环端口，拦截 API，拒绝外部网络。它使用产品页面的实际导航按钮生成仪表盘、多端口、系统代理、系统规则、订阅、资源与检查、实时连接、运行日志、应用设置九张 1300×1000 图片，以及 1200×630 分享封面。系统代理截图保留 Windows 窗口布局，以匹配 TUN 指南。

`docs/assets/screenshots.json` 记录版本、平台、前端文件与图片摘要。升级前端或修改图标后重新生成，再同步页面的图片缓存版本、版本说明和尺寸。截图文件供官网与 README 共用。

脚本同时检查九个图库标签能否加载、首页与两篇指南在桌面及手机宽度下有无横向溢出。完整首页、图库预览和检查结果保存在忽略提交的 `target/site-preview/`。示例响应未覆盖的新请求或运行错误会使脚本失败。
