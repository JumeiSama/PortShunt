# 官网图标与界面截图

官网图片直接用当前 `frontend/` 渲染，API 数据来自 `site-fixture.cjs`。不复制 UI、不在旧图上覆盖 Logo，不读取用户订阅或访问代理内核。数据中的域名和地址为示例；测速、评分、用量与服务状态都不是产品性能实测。

安装工具后执行：

```sh
npm ci
npx playwright install chromium
npm run media:icons
npm run media:capture
```

重新生成桌面图标需要 Xcode 附带的 Icon Composer 和 macOS 自带的 `iconutil`。截图支持 Playwright 自带 Chromium，未安装时可用 `PORTSHUNT_BROWSER` 指定浏览器程序。macOS 默认回退到已安装的 Chrome，使用独立临时配置。

截图脚本只监听随机回环端口，拦截 API，拒绝外部网络。它在客户端打开同一个视图，切换系统配色，生成 18 组 1300×1000 的浅色和深色实图。系统代理保留 Windows 窗口布局。纯黑仪表盘仅供仓库 README 介绍客户端主题，官网不将它列作功能。另有一张 1200×630 的分享封面。

`docs/assets/screenshots.json` 记录版本、平台、前端文件与图片摘要。升级前端或修改图标后重新生成，再同步页面的图片缓存版本、版本说明和尺寸。截图文件供官网与 README 共用。

## 官网外观和地图

官网使用静态 HTML 和原生控件，配色集中在 `docs/site.css`。默认跟随系统，访客在顶栏选择的偏好只保存在当前浏览器的 `portshunt-site-appearance`。客户端外观设置独立于官网。

- 中英文首页的预览按钮用 `data-image` 记录功能名，例如 `ports`。先生成并检查 `ports.png` 和 `ports-dark.png` 两张图，再添加按钮。
- 指南保留原生 `picture`、替代文字和无脚本原图链接。切换系统配色、手动选择或打开大图时，图片和链接指向同一套资源。
- 地图和端口连线使用相同的 680×440 坐标系。底图来自 Natural Earth 1:110m 公有领域海岸线。需要重画时，将 `ne_110m_land.geojson` 放入 `target/`，运行 `node scripts/draw-site-map.cjs`。脚本校验文件摘要并输出香港、东京的投影位置。页面只展示示例线路，不读取访客位置。

## 客户端控件

客户端侧栏、仪表盘与设置使用共享的 Liquid Glass 开关。节点表格的原生开关通过事件委托支持拖动，避免长列表为每个节点分配单独的渲染资源。桌面端流量范围、节点范围、订阅和实时连接采用同一套滑动选择器。

修改 `ui/` 或锁定依赖后，在项目根目录运行 `npm ci`、`npm run build:ui` 和 `npm run media:capture`。提交客户端离线 JS、CSS 和许可证。共享代码在 `ui/controls.jsx`，上游组件版本见 THIRD_PARTY_NOTICES.md。

## 测试范围

`scripts/check-site-ui.cjs` 随截图脚本运行。它自动遍历首页和各个指南，覆盖明暗配色、320 / 375 / 390 / 768 / 1024 / 1440px 宽度、844×390 横屏、200% 根字号、菜单和下载入口。中英文各 14 个功能预览逐一检查图片、尺寸和原图链接，还测试手动覆盖、切换系统外观、偏好跨页恢复、快速连续操作与关闭脚本的回退页面。

完整首页、图库预览、外观采样和检查结果保存在忽略提交的 `target/site-preview/`。对比度采样检查网页文字与背景，不覆盖位图内文字、辅助技术实机行为或系统原生控件。

## 发布前核对

新增指南时，在首页和中文指南菜单补上普通链接，并把规范网址写入 `docs/sitemap.xml`。各页的 `lastmod` 使用正文、关键链接或结构化数据实际更新的日期（YYYY-MM-DD）。仅重新部署或改样式时保留原日期。发新版时同步更新中英文首页的 `SoftwareApplication` 版本号、发布链接和截图地址。

1. 运行 `npm run build:ui` 和 `npm run media:capture`，等待截图脚本完成后再核对清单。脚本还会模拟 WebGL2 不可用，确认渲染器初始化失败时客户端的原生开关可用。
2. 运行 `python3 scripts/check-site.py`，检查两种语言的下载版本、指南目录、站内链接、截图以及生成这些截图的客户端文件摘要。
3. 等待 Pages 部署后运行 `python3 scripts/check-site.py --live`，逐项核对线上页面和静态资源，也覆盖切换预览后才请求的图片。

若主分支正在构建下一版，发布纯官网改动时可在上述静态检查命令后追加 `--release-tag v0.8.3`，将示例标签替换成当前公开安装包对应的本地标签。这样会按该版本的客户端文件、版本号和截图摘要核对。此时不应使用未发布的客户端覆盖官网截图。
