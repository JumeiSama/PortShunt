# 官网图标与界面截图

官网图片直接用当前 `frontend/` 渲染，API 数据来自 `site-fixture.cjs`。不复制 UI、不在旧图上覆盖 Logo，不读取用户订阅或访问代理内核。域名、地址、日志、延迟、评分、流量和服务状态均为示例，不能用来判断实际性能或服务可用性。

安装工具后执行：

```sh
npm ci
npx playwright install chromium
npm run media:icons
npm run media:capture
```

重新生成桌面图标需要 Xcode 附带的 Icon Composer 和 macOS 自带的 `iconutil`。截图支持 Playwright 自带 Chromium，未安装时可用 `PORTSHUNT_BROWSER` 指定浏览器程序。macOS 默认回退到已安装的 Chrome，使用独立临时配置。

截图脚本只监听随机回环端口，拦截 API，拒绝外部网络。每种语言在独立的浏览器上下文中读取客户端显示偏好，打开同一个视图后再切换系统配色。中文示例和英文示例共用节点 ID 和端口。客户端负责界面本地化，订阅名、节点名和日志正文由示例接口按语言提供。单独调用 `fixture.response()` 的交互测试保留原有数据，截图专用的时间线、DNS 记录、增量覆写、端口健康和代理链由 `fixture.media(language)` 提供。

1. 产品预览使用 1300×1000 的桌面窗口，共 20 组中文和 17 组英文明暗截图。系统代理显示 Windows x64 标题栏，其他截图显示 Apple Silicon 版 macOS 布局。
2. 纯黑仪表盘 `dashboard-black.png` 仅供仓库 README 介绍客户端主题。分享封面 `cover.png` 和 `en-cover.png` 是单独排版的 1200×630 图片，嵌入同批次仪表盘。
3. 生成时先在内存中暂存图片并验证网页预览，新图通过检查后再写入官网目录。PNG 仅做无损压缩，保留较小文件前会解码逐像素比较。

`docs/assets/screenshots.json` 记录版本、平台、界面语言、前端文件、离线词典和图片摘要。升级前端或修改图标后重新生成，再同步页面的图片缓存版本、版本说明和尺寸。截图文件供官网与 README 共用。

## 官网外观和地图

官网使用静态 HTML 和原生控件，配色集中在 `docs/site.css`。默认跟随系统，访客在顶栏选择的偏好只保存在当前浏览器的 `portshunt-site-appearance`。客户端外观设置独立于官网。

- 中英文首页的预览按钮用 `data-image` 记录图片名。中文使用 `ports`、`port-health`、`proxy-chain` 等，英文对应 `en-ports`、`en-port-health`、`en-proxy-chain`。每个名称都要生成同名的 `.png` 与 `-dark.png` 两张图。
- 指南保留原生 `picture`、替代文字和无脚本原图链接。切换系统配色、手动选择或打开大图时，图片和链接指向同一套资源。
- 地图和端口连线使用相同的 680×440 坐标系。底图来自 Natural Earth 1:110m 公有领域海岸线。需要重画时，将 `ne_110m_land.geojson` 放入 `target/`，运行 `node scripts/draw-site-map.cjs`。脚本校验文件摘要并输出香港、东京的投影位置。页面只展示示例线路，不读取访客位置。

## 客户端控件

客户端侧栏使用单层磨砂背景平移。仪表盘、侧栏与设置使用共享的 CSS 开关，滑动时保持尺寸不变。节点表格的原生开关通过事件委托支持拖动，避免长列表为每个节点分配单独的渲染资源。桌面端流量范围、节点范围、订阅和实时连接采用同一套滑动选择器。

修改 `ui/` 或锁定依赖后，在项目根目录运行 `npm ci`、`npm run build:ui` 和 `npm run media:capture`。提交客户端离线 JS、CSS 和许可证。共享代码在 `ui/controls.jsx`，上游组件版本见 THIRD_PARTY_NOTICES.md。

侧栏、设置与弹窗的回归测试会模拟占用布局空间的滚动条，在中英文和不同窗口尺寸下检查折叠、键盘导航、焦点恢复、减少动态效果和禁用 WebGL2 时的操作。

```sh
node scripts/check-navigation.cjs
node scripts/check-dashboard.cjs
node scripts/check-groups.cjs
node scripts/check-port-display.cjs
node scripts/check-forms.cjs
node scripts/check-windows-select.cjs
npx playwright install webkit
PORTSHUNT_WEBKIT=1 node scripts/check-navigation.cjs
PORTSHUNT_WEBKIT=1 node scripts/check-dashboard.cjs
PORTSHUNT_WEBKIT=1 node scripts/check-groups.cjs
PORTSHUNT_WEBKIT=1 node scripts/check-port-display.cjs
PORTSHUNT_WEBKIT=1 node scripts/check-forms.cjs
```

代理组回归检查会保留最后一个请求，核对其余节点在整批完成前的颜色、取消操作和各组定位。系统代理截图通过同一批量接口注入示例延迟。

表单回归检查订阅及设置的原生和增强控件，覆盖键盘选择、选填提示和报错后的输入保留。多端口回归检查覆盖中英文、8 种窗口、3 种字号。用本地示例验证表头、端口流量与延迟对齐、地址复制、收藏筛选、首连与复用读数、实时连接及历史排行的单位位置。Windows 构建流程还会读取已安装应用的桌面快捷方式，比较两个原生窗口图标与 ICO 的实际像素。

## 测试范围

`scripts/check-site-ui.cjs` 随截图脚本运行。它自动遍历首页和各个指南，覆盖明暗配色、320 / 375 / 390 / 768 / 1024 / 1440px 宽度、844×390 横屏、200% 根字号、菜单和下载入口。中英文各页的所有预览按钮都要逐一检查图片、尺寸和原图链接，还测试手动覆盖、切换系统外观、偏好跨页恢复、快速连续操作与关闭脚本的回退页面。

完整首页、图库预览、外观采样和检查结果保存在忽略提交的 `target/site-preview/`。对比度采样检查网页文字与背景，不覆盖位图内文字、辅助技术实机行为或系统原生控件。

## 发布前核对

新增指南时，在首页和中文指南菜单补上普通链接，并把规范网址写入 `docs/sitemap.xml`。各页的 `lastmod` 使用正文、关键链接或结构化数据实际更新的日期（YYYY-MM-DD）。仅重新部署或改样式时保留原日期。发新版时同步更新中英文首页的 `SoftwareApplication` 版本号、发布链接和截图地址。

1. 运行 `npm run build:ui` 和 `npm run media:capture`，等待截图脚本完成后再核对清单。脚本还会模拟 WebGL2 不可用，确认开关在没有图形加速时仍能操作。
2. 运行 `python3 scripts/check-site.py`，检查两种语言的下载版本、指南目录、站内链接、截图以及生成这些截图的客户端文件摘要。
3. 等待 Pages 部署后运行 `python3 scripts/check-site.py --live`，逐项核对线上页面和静态资源，也覆盖切换预览后才请求的图片。

若主分支正在构建下一版，发布纯官网改动时可在上述静态检查命令后追加 `--release-tag v0.8.3`，将示例标签替换成当前公开安装包对应的本地标签。这样会按该版本的客户端文件、版本号和截图摘要核对。此时不应使用未发布的客户端覆盖官网截图。
