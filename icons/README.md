# PortShunt 图标

「交汇」沿用 F 方案的交叉双线和两个圆形出口，搭配新版蓝色渐变底板。薄荷色线路在白色线路上方通过，单色模板加宽交叉处的间隙。macOS 分层图标使用蓝色底板，由系统绘制光影。

图形定义在 `scripts/generate-branding.cjs`。官网和应用保留通用矢量资源 `mark.svg`。桌面应用使用 Icon Composer 的 macOS 默认外观导出图，保留高光、圆角和阴影，Windows 安装器、任务栏和托盘共用该外观。窗口和任务栏从主程序内嵌的 ICO 读取两种尺寸，跨屏缩放时重新选择。安装时只通知资源管理器刷新本应用的图标，保留用户的固定项。

在装有 Xcode 和 Icon Composer 的 Mac 上执行 `npm ci` 和 `npm run media:icons`，可以重新生成以下文件。

- 1024px PNG、96px 窗口图标，以及含 16、20、24、32、40、48、64、80、96、128、256px 的 Windows ICO。
- 含 Retina 尺寸的 ICNS，以及 `PortShunt.icon` 的两条线路图层。
- 44×44 的单色菜单栏 SVG 和模板 RGBA，以及 Windows 的 36×36 彩色托盘 RGBA。macOS 彩色标记由 `src/status_badges_macos.mm` 单独绘制，图标主体由系统着色。
- macos/ 中的分层资源及 SHA-256 清单。无图形加速的打包环境验证源文件、资源摘要和协议注册后，再签名整个应用。如只需更新分层资源，可运行 python3 scripts/package-macos.py --compile-icons。

图形为本项目绘制，沿用项目 MIT 许可证。不要单独替换某个平台的派生文件；应修改生成器并完整重新生成。
