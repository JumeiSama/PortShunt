# 官网图标与界面截图

客户端截图直接用当前 `frontend/` 渲染，API 数据来自 `site-fixture.cjs`。不复制 UI、不在旧图上覆盖 Logo，不读取用户订阅或访问代理内核。域名、地址、日志、延迟、评分、流量和服务状态均为示例，不能用来判断实际性能或服务可用性。

安装工具后运行以下命令。

```sh
npm ci
npx playwright install chromium
npm run media:icons
npm run media:capture
```

重新生成桌面图标需要 Xcode 附带的 Icon Composer 和 macOS 自带的 `iconutil`。截图支持 Playwright 自带 Chromium，未安装时可用 `PORTSHUNT_BROWSER` 指定浏览器程序。macOS 默认回退到已安装的 Chrome，使用独立临时配置。

截图脚本只监听随机回环端口，拦截 API，拒绝外部网络。每种语言在独立的浏览器上下文中读取客户端显示偏好，打开同一个视图后再切换系统配色。中文示例和英文示例共用节点 ID 和端口。客户端负责界面本地化，订阅名、节点名和日志正文由示例接口按语言提供。单独调用 `fixture.response()` 的交互测试保留原有数据，截图专用的时间线、DNS 记录、增量覆写、端口健康和代理链由 `fixture.media(language)` 提供。

1. 产品预览使用 1300×1000 的桌面窗口，共 20 组中文和 17 组英文明暗截图。系统代理显示 Windows x64 标题栏，其他截图显示 Apple Silicon 版 macOS 布局。
2. 纯黑仪表盘 `dashboard-black.png` 仅供仓库 README 介绍客户端主题。`cover.png` 和 `en-cover.png` 作为旧版分享图保留在截图清单里。当前分享卡片改用下面的 `share.png` 和 `en-share.png`。
3. 生成时先在内存中暂存图片并验证网页预览，新图通过检查后再写入官网目录。PNG 仅做无损压缩，保留较小文件前会解码逐像素比较。

`docs/assets/screenshots.json` 记录版本、平台、界面语言、前端文件、离线词典和图片摘要。升级前端或修改图标后重新生成，再同步页面的图片缓存版本、版本说明和尺寸。截图文件供官网与 README 共用。

## 官网正文、路由和分享图

GitHub Pages 直接从 `main` 分支的 `docs/` 发布。编辑 `website/zh/` 和 `website/en/` 内的正文，页头和页尾在 `website/layout.html`。新增页面时在 `website/pages.json` 中填写中文和英文的菜单名、页面标题、描述以及实际修改日期。新教程以一个 `h1` 和简介开头，每个 `h2` 必须有稳定的 `id`，目录由构建器生成。已有教程中手写的短目录照常保留。

```sh
# Python 3.9 及以上，只使用标准库。普通正文修改只需重新生成网页，提交源文件和发布结果。
python3 scripts/build-site.py --write
python3 scripts/check-site.py
# 复用客户端媒体测试的 Playwright 依赖，不会更新桌面截图。
node scripts/test-site.cjs
PORTSHUNT_WEBKIT=1 node scripts/test-site.cjs
```

- `docs/CNAME` 决定规范域名，`docs/assets/screenshots.json` 提供官网当前对应的客户端版本。每个中文页面都对应 `/en/` 下的同路径页面。页面头部的 `hreflang` 分别声明通用中文（`zh`）、中国大陆简体中文（`zh-CN`）、英文（`en`）和未匹配时的默认版本（`x-default`）。两个中文标签共用一篇简体中文内容，不为不同地区另建重复页面。使用相对链接，普通浏览器无需执行脚本即可访问正文、安装包和指南。
- 首页 `website/switchboard.html` 使用内联 SVG 与原生按钮。三条线路均为示例。点击端口只复制本地示例地址，分流演示在页面内运行，不读取访客网络设置。
- 中英文多端口教程共用 `website/port-address.html`。地址与 curl 命令在浏览器中拼接，只接受 1 到 65535 的十进制端口，不上传用户输入、不检测本机服务、不运行命令。改动时要同时测试两种协议、Windows 命令、无效端口、复制失败和关闭脚本后的示例。
- `/preview/` 和 `/en/preview/` 的 `data-image` 指向同名的 `.png` 与 `-dark.png`。指南使用原生 `picture`、替代文字与无脚本原图链接。手动选择的官网外观只保存在当前浏览器的 `portshunt-site-appearance`，与客户端偏好独立。
- 修改首屏插图或品牌时，先生成页面，再执行 `node scripts/site-share.cjs`。脚本在浏览器内截取独立排版的中英文 1200×630 分享卡，所有请求映射到本地文件。完成后再次运行 `python3 scripts/build-site.py --write`，更新 HTML 中的分享图摘要。正文和软件发版不需要重画分享卡。
- `docs/site.css`、`docs/site.js` 为站点直接使用的静态文件。原有 `assets/atlas.svg` 保留以兼容旧资源链接。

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

`scripts/check-site-ui.cjs` 随截图脚本运行。它自动遍历首页和各个指南，覆盖明暗配色、320 / 375 / 390 / 768 / 1024 / 1440px 宽度、844×390 横屏、200% 根字号、菜单和下载入口。中英文独立预览页的所有预览按钮都要逐一检查图片、尺寸和原图链接，还测试手动覆盖、切换系统外观、偏好跨页恢复、快速连续操作与关闭脚本的回退页面。

完整首页、图库预览、外观采样和检查结果保存在忽略提交的 `target/site-preview/` 或 `target/site-webkit/`。独立站点回归还会验证复制授权失败、双向语言切换、FAQ 深链接和页面 YAML 示例。对比度采样检查网页文字与背景，不覆盖位图内文字、辅助技术实机行为或系统原生控件。

## 发布前核对

日期由正文、关键链接和结构化数据的实际更新决定。仅部署或调整样式时保留原日期。软件发版还要更新两种语言的 `download.html` 版本说明和中英文 README 中的附件链接。仅修改官网时直接从第 2 步开始。

1. 软件发版先运行 `npm run build:ui` 和 `npm run media:capture`。新清单写入后，检查版本、截图、平台、架构和发布附件。保留签名状态和未经实机验证的平台提示。
2. 运行 `python3 scripts/build-site.py --write` 和 `python3 scripts/check-site.py`。检查会重新渲染并比较发布内容，验证下载版本、双向语言链接、规范网址、目录、站内锚点、结构化数据、站点地图、分享封面、客户端源码与截图摘要。
3. 运行 `node scripts/test-site.cjs`。浏览器检查只监听随机回环端口。上传前检查 `git diff --check`，确认 `website/` 和 `docs/` 一致。
4. 等待 GitHub Pages 部署后运行 `python3 scripts/check-site.py --live`，逐项核对线上页面和资源。对新增或大幅更新的页面，在 Google Search Console 的对应站点检查站点地图、索引状态、规范网址和抓取时间。

若主分支正在构建下一版，发布纯官网改动时可在上述静态检查命令后追加 `--release-tag v0.8.3`，将示例标签替换成当前公开安装包对应的本地标签。这样会按该版本的客户端文件、版本号和截图摘要核对。此时不应使用未发布的客户端覆盖官网截图。
