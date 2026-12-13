# PortShunt 0.5 与 Clash 系列的功能对照

这里以 [mihomo 配置文档](https://wiki.metacubex.one/config/)核对内核语法，以 [Clash Verge Rev 公开功能清单](https://github.com/clash-verge-rev/clash-verge-rev#features)核对桌面操作。PortShunt 使用独立的应用代码，使用内置的 mihomo 和 Xray 处理网络连接。下表以本版可操作的功能为准。

| 使用场景 | PortShunt 0.5 预览版 | 边界或差异 |
| --- | --- | --- |
| 订阅和本地配置 | Clash YAML、V2Ray 链接、Base64、文件附件、重命名、更换链接、后台更新 | 配额、剩余流量和到期时间取决于服务商上报 |
| 代理组 | 手动选择、自动测速、故障转移、负载均衡、嵌套组、搜索和测速排序 | 系统代理一次选一个订阅。固定端口可跨多个订阅选节点 |
| 代理集合 | `http`、`file`、`inline`，支持 `use`、`include-all*`、过滤、重命名、部分参数覆写、健康检查 | 由应用展开为节点。未完整覆盖代理下载链、正则扩展和所有 provider 参数 |
| 规则集合 | `domain`、`ipcidr`、`classical`，支持 YAML、text、MRS | MRS 只适用于前两类。远程配置不能读取本机任意路径 |
| 地理规则 | GEOIP、GEOSITE、IP-ASN，按需下载、摘要校验、手动和每日更新 | 使用 MetaCubeX 数据源，首次下载需联网 |
| 规则与配置 | 可视化自定义规则、订阅独立覆写、原始规则搜索、mihomo 配置检查 | 只导入支持的字段。没有通用 Merge、JavaScript 扩展和完整 YAML 编辑器 |
| 网络设置 | 系统代理、规则／全局／直连、守卫、DNS、IPv6、统一延迟、TCP 并发、域名嗅探 | 未提供所有高级 DNS 策略和自定义监听器 |
| TUN | 实验性，需要系统代理处于开启状态，需系统权限与驱动 | 无常驻特权服务。与固定端口互斥，切换系统线路前须关闭。未做提权接管实测 |
| 端口与节点 | 固定 HTTP / SOCKS5 端口，手动编辑端口和手动节点的基础字段 | 不回显订阅密码，订阅节点的上游参数由订阅源维护 |
| 连接与日志 | 两套入口分别查看连接和用量，按目标或规则搜索，断开单条或全部，按来源和错误过滤日志 | 只保留最近 500 条内存日志 |
| 备份 | 本地加密文件、HTTPS WebDAV 手动上传和恢复，恢复前自动生成加密快照 | 不在后台自动双向同步。远程服务兼容性未实测 |
| 桌面集成 | 登录启动、托盘切换模式、黑白绿及跟随系统主题、自绘 Windows 窗口栏 | 没有 CSS 注入、自定义托盘图标和全局快捷键编辑器 |
| 更新与平台 | Windows x64、macOS Apple Silicon，按发布渠道检查更新 | 内核跟随应用版本发布，不能独立切换 Alpha 内核。暂未提供 Linux、Intel Mac 和 Windows ARM 安装包 |

## 导入后如何核对

1. 在「订阅资源」选中来源并运行「检查配置」。这会检查生成给 mihomo 的配置，不会建立系统代理或验证远端节点能否联网。
2. 在「系统代理」选择同一来源和规则模式。核对代理组成员、跳过的项目和「系统规则」中的原始规则。系统自定义规则优先，其次是订阅覆写，最后是原始规则。
3. 在「实时连接」查看实际命中的规则和出口。参考[外部集合和地理规则指南](https://jumeisama.github.io/PortShunt/providers/)。

参考资料包括 [代理集合](https://wiki.metacubex.one/config/proxy-providers/)、[规则集合](https://wiki.metacubex.one/config/rule-providers/)、[代理组](https://wiki.metacubex.one/config/proxy-groups/)、[路由规则](https://wiki.metacubex.one/config/rules/) 和 [TUN](https://wiki.metacubex.one/config/inbound/tun/)。
