# PortShunt 图标

F「交汇」用白色和薄荷绿两条独立线路表示分流。交叉处透明，菜单栏模板加宽间隙。macOS 分层图标使用深蓝底板，由系统绘制光影。

图形定义在 `scripts/generate-branding.cjs`，生成的 `icons/mark.svg` 是通用矢量资源。官网 `docs/assets/mark.svg` 和应用 `frontend/mark.svg` 保持逐字节一致。

`npm ci` 后在 macOS 上运行 `npm run media:icons`，同时生成：

- 1024px PNG；16、24、32、48、64、128、256px 的 Windows ICO。
- 含 Retina 尺寸的 ICNS，以及 `PortShunt.icon` 的两条线路图层。
- 36×36 的单色菜单栏 SVG、模板 RGBA 和 Windows 彩色托盘 RGBA。

图形为本项目绘制，沿用项目 MIT 许可证。不要单独替换某个平台的派生文件；应修改生成器并完整重新生成。
