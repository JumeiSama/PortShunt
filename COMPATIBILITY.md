# PortShunt 与 Clash 系列的功能对照

这里以 [mihomo 配置文档](https://wiki.metacubex.one/config/)核对内核语法，以 [Clash Verge Rev 公开功能清单](https://github.com/clash-verge-rev/clash-verge-rev#features)核对桌面操作。PortShunt 使用独立的应用代码，使用内置的 mihomo 和 Xray 处理网络连接。下表以本版可操作的功能为准。

| 使用场景 | PortShunt 0.7.7 正式版 | 边界或差异 |
| --- | --- | --- |
| 订阅和本地配置 | Clash YAML、V2Ray 链接、Base64、文件附件、重命名、更换链接、下载计时、删除确认、后台更新 | 配额、剩余流量和到期时间取决于服务商上报 |
| 仪表盘 | 上传与下载曲线、本次运行总用量、应用排行、活动连接、内核内存、剩余配额、系统代理和 TUN 快捷开关 | 默认显示系统代理 / TUN。Mac 可按网卡统计含直连的流量。短连接和无法取得进程名的流量可能显示为未识别 |
| 线路诊断 | 自定义 HTTP/HTTPS 目标、单节点和分组测速、按搜索结果测速、定位规则兜底或全局出口 | 手动测速可切换统一延迟与首次请求 |
| IP 出口检测 | 分别评估 IPv4、IPv6，显示本地估分及扣分原因；已知地址可离线核对 DROP 网段及 ASN | 自动识别公网地址需要远端回显。分数是经验估算，证据不足时不评分 |
| 流媒体与 AI | 检查 Netflix、Disney+、YouTube Premium、ChatGPT、Claude 和 Gemini 的公开页面 | 结果不代表登录后的账号权益或实际播放能力 |
| 代理组 | 手动选择、自动测速、故障转移、负载均衡、嵌套组、搜索和测速排序 | 系统代理一次选一个订阅。固定端口可跨多个订阅选节点 |
| 代理集合 | `http`、`file`、`inline`，支持 `use`、`include-all*`、过滤、重命名、部分参数覆写、健康检查 | 由应用展开为节点。未完整覆盖代理下载链、正则扩展和所有 provider 参数 |
| 规则集合 | `domain`、`ipcidr`、`classical`，支持 YAML、text、MRS | MRS 只适用于前两类。远程配置不能读取本机任意路径 |
| 地理规则 | GEOIP、GEOSITE、IP-ASN，按需下载、摘要校验、手动和每日更新 | 使用 MetaCubeX 数据源，首次下载需联网 |
| 规则与配置 | 可视化自定义规则、订阅独立覆写、原始规则搜索、mihomo 配置检查 | 只导入支持的字段。支持编辑订阅文件、规则和代理组，未提供通用 Merge 和 JavaScript 扩展 |
| 网络设置 | 系统代理、规则／全局／直连、守卫、DNS、IPv6、统一延迟、TCP 并发、域名嗅探 | 未提供所有高级 DNS 策略和自定义监听器 |
| TUN | 可独立启用，与系统代理共用代理组及规则，可同时使用固定端口，支持托盘开关和路由状态监测 | macOS 可选安装网络服务，未安装时按需授权。Windows 仍使用 UAC。启停时固定端口短暂重连，物理网卡变更后按提示重新开启 |
| 局域网共享 | 在设置中查看和复制私有 IPv4，在多端口代理页切换网卡并复制地址和端口 | 默认关闭。运行中修改需重启端口，其他设备能否连接还取决于防火墙和网络隔离 |
| 端口与节点 | 固定 HTTP / SOCKS5 端口，手动编辑端口和手动节点的基础字段 | 不回显订阅密码，订阅节点的上游参数由订阅源维护 |
| 连接与日志 | 系统代理和 TUN 共用规则内核，固定端口单独查看连接和用量，按目标或规则搜索，断开单条或全部，按来源和错误过滤日志 | 只保留最近 500 条内存日志 |
| 备份 | 本地加密文件、HTTPS WebDAV 手动上传和恢复，恢复前自动生成加密快照 | 不在后台自动双向同步。远程服务兼容性未实测 |
| 桌面集成 | 登录启动、侧栏导航与开关独立、托盘切换订阅、节点与模式，组合状态图标、速率提示、9 项全局快捷键，Windows 托盘左键显示主窗口和右键打开菜单、白色／深蓝色／纯黑色／绿色及跟随系统主题、自绘 Windows 窗口栏和内置滚动条 | 快捷键默认未绑定，仅在本机生效。托盘最多展示 12 组，每组最多 18 项，完整列表见系统代理页 |
| 更新与平台 | Windows x64、macOS Apple Silicon，可关闭自动下载，验证更新签名并确认后安装 | 内核跟随应用版本发布，不能独立切换 Alpha 内核。暂未提供 Linux、Intel Mac 和 Windows ARM 安装包 |

## TUN 验证范围

在 GitHub 托管的 Windows x64 与 macOS Apple Silicon 环境中，测试通过真实虚拟网卡向两个受控出口发送 IPv4 TCP 请求，核对切换线路、固定端口与关闭行为。Windows 使用安装后的程序，覆盖系统代理与 TUN 同开、关闭系统代理后继续使用 TUN。macOS 通过 runner 的管理员权限调用网卡会话入口，验证主动退出和主进程断开后恢复路由，未自动点击图形授权对话框。

实际路由还受其他 VPN 和操作系统设置影响。UDP、IPv6 需要上游支持，未在所有网络环境验证。遇到路由变化时可参考 [TUN 设置与恢复指南](https://portshunt.luxsylva.tech/tun/)。

## 导入后如何核对

1. 在「订阅管理 → 资源与检查」选中来源并运行「检查配置」。这会检查生成给 mihomo 的配置，不会建立系统代理或验证远端节点能否联网。
2. 在「系统代理」选择同一来源和规则模式。核对代理组成员、跳过的项目和「系统规则」中的原始规则。系统自定义规则优先，其次是订阅覆写，最后是原始规则。
3. 在「实时连接」查看实际命中的规则和出口。参考[外部集合和地理规则指南](https://portshunt.luxsylva.tech/providers/)。

参考资料包括 [代理集合](https://wiki.metacubex.one/config/proxy-providers/)、[规则集合](https://wiki.metacubex.one/config/rule-providers/)、[代理组](https://wiki.metacubex.one/config/proxy-groups/)、[路由规则](https://wiki.metacubex.one/config/rules/) 和 [TUN](https://wiki.metacubex.one/config/inbound/tun/)。
