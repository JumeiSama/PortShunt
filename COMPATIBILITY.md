# PortShunt 1.0 与 Clash 配置兼容性

[English quick checks](#english-quick-checks) · [安装包](#安装包与系统集成) · [导入与覆写](#订阅与配置) · [端口和分流](#固定端口与分流) · [诊断与恢复](#诊断与恢复)

PortShunt 1.0.17 只内置 **mihomo**。它从订阅读取节点、代理组、规则和集合，由应用生成监听、控制和网卡配置。系统代理与 TUN 共用规则，固定端口分别绑定节点。只为两个应用分配独立出口时，在应用中填入各自的 HTTP 或 SOCKS5 端口即可。

## 安装包与系统集成

> **自 1.0.10 起，macOS 仅支持 Apple Silicon。** 后续版本只提供 arm64 安装包和更新。
>
> **Linux（amd64、arm64）和 Windows ARM64 需自行验证。** 维护者没有对应实机。请先在目标设备确认安装、启动、固定端口转发和退出后的网络恢复，再用于日常环境。

| 平台 | 安装包与架构 | 使用边界 |
| --- | --- | --- |
| [Windows](https://portshunt.luxsylva.tech/windows/) | EXE，x64、ARM64 | 系统代理和 PAC 使用当前用户设置。TUN 由 UAC 授权。安装包没有 Windows 发布者签名 |
| [macOS](https://portshunt.luxsylva.tech/macos/) | DMG，仅支持 Apple Silicon（`arm64`） | 可按次授权，或安装 macOS 网络服务。升级后如提示签名变化，请关闭系统代理和 TUN 再修复服务。当前版本采用本地临时签名，未经 Apple 公证 |
| [Linux 桌面](https://portshunt.luxsylva.tech/linux/) | DEB，amd64、arm64 | 系统代理和 PAC 使用 GNOME 设置。其他桌面上的应用需自行确认是否读取这些设置。TUN 需要 `/dev/net/tun`、`iproute2` 和 PolicyKit 授权 |

从 [GitHub Releases](https://github.com/JumeiSama/PortShunt/releases/latest) 下载对应安装包和同名 `.sha256` 文件，核对来源与摘要。应用内更新可关闭自动下载，在安装前校验更新包签名并请求确认。内核随应用更新。

若要额外验证项目签名，将安装包和同名 `.sig` 放在一起，在可信的同版本源码目录运行 `node scripts/sign-update.mjs --verify <安装包路径>`。验证只需要 Node.js 与源码内公钥。请保留原始文件名。项目签名和操作系统的发布者认证相互独立。

在「应用设置 → 常规 → 外观与语言」可切换简体中文、English 或跟随系统，调整主题、字号、强调色、模糊与玻璃强度。仪表盘支持调整卡片。可设置关窗后台运行和全局快捷键。托盘可切换来源、代理组和模式。手选组切换只影响新连接，完整成员列表请在「系统代理」查看。

「登录时启动 PortShunt」和「启动时恢复系统代理」默认都关闭。后者仅在上次退出时系统代理开启的情况下尝试恢复，系统授权仍然适用。启动时会先处理上次未归还的系统代理设置。恢复失败请查看运行日志。此选项保留在本机，导入备份不会触发接管。多端口代理、TUN 和局域网共享均需另行开启。

## 订阅与配置

| 场景 | 支持的操作 | 需要注意 |
| --- | --- | --- |
| 导入与分享 | Clash YAML、Base64、订阅链接、本地文件和附件。支持 VMess、VLESS、Shadowsocks、Trojan、Hysteria2 分享链接 | 粘贴的二维码图片和 `portshunt://import` 链接先进入待确认表单。订阅二维码含完整链接和访问凭据，只向可信设备展示 |
| Shadowsocks 入口 | 无插件或使用 `obfs` 时，系统代理、固定端口和测速按入口域名使用当前订阅的精确 `hosts` 别名 | 只处理域名到域名的映射。禁用 DNS 或 `use-hosts` 时跳过。通配符、IP 地址、冲突和循环映射保留原入口 |
| VLESS XHTTP | mihomo 原生处理。分享链接识别 `type=xhttp` 和 `type=splithttp`，可保留路径、主机、模式、TLS 或 REALITY 等参数 | 已移除 Xray。升级和恢复备份时转换可识别的旧节点。参数缺失时原端口保留并拒绝转发，需重新导入并核对绑定。[XHTTP 升级说明](https://portshunt.luxsylva.tech/multiportproxy/#xhttp) |
| 下载路线 | 每条订阅单独保存直连、仅用代理或跟随系统，手动和定时刷新沿用该选择 | 只影响主链接。仅用代理需要匹配的 HTTP(S) 代理。直连仍可能经过系统级 TUN 或 VPN |
| 代理集合 | `http`、`file`、`inline`，支持 `use`、`include-all*`、过滤、重命名、部分参数覆写和健康检查 | 由应用展开为节点，远程集合需可直连或有可用缓存。部分正则扩展和 provider 参数不支持 |
| 规则集合 | `domain`、`ipcidr`、`classical`，支持 YAML 和文本。MRS 支持前两类 | 本地文件要随主配置选入。远程订阅不能读取任意本机路径 |
| 地理规则 | GEOIP、GEOSITE、IP-ASN 按需下载、摘要校验，支持手动和每日更新 | 缺库时可先导入节点，补齐后再启用相关规则。[集合与地理规则](https://portshunt.luxsylva.tech/providers/) |
| 编辑与导出 | 离线编辑主文件、规则、代理组。支持表单、拖动、前后置、原文编辑及恢复原值 | 主文件与可选的本地集合附件包 `.pssub` 均可能含明文凭据。另存的覆写和远程缓存需用加密备份保留。编辑远程主文件后暂停定时刷新主文件 |
| [增量覆写](https://portshunt.luxsylva.tech/providers/#edit) | 规则可增删、改写和移动。代理组可单独调整参数、节点和集合成员，未修改的内容继续跟随上游 | 规则和代理组分别选择增量或整段。旧版的整段覆写保持原样。应用不执行订阅提供的脚本 |
| 网络覆写 | 按订阅设置 DNS、分流 DNS、Fake-IP 及排除域名、TUN 协议栈、MTU、网卡、严格路由、DNS 接管和排除网段 | 每一项可单独跟随应用。只在该订阅作为系统代理或 TUN 来源时采用。跨订阅配置用应用设置 |
| 生效配置 | 在编辑器「管理」或「系统代理」预览已保存的 YAML、名称对照和独立的 TUN 参数 | 隐藏凭据和节点地址，临时端口以 `0` 表示。切换预览模式不会修改当前线路 |
| 刷新与回滚 | 手动刷新先核对节点、规则、组、集合、端口、代理链和候选出口差异。确认时使用预览内容 | 预览 5 分钟后过期。定时刷新直接校验并应用。只有内容变化时才保留旧版，每条订阅最多 8 份，共 64 MiB |

[版本历史](https://portshunt.luxsylva.tech/providers/#history)在本机加密保存。回滚需要原有密钥和对应的集合附件，保留当前订阅地址、端口备注和标签，按现有账号重新核对绑定。远程内容回滚后暂停自动更新，手动刷新后恢复。订阅配额和到期时间取决于服务商上报。

## 固定端口与分流

自动分配会同时检查 TCP 和 UDP，跳过任一协议被占用的端口。已保存的绑定会保留原号。如果启动时出现冲突，请先释放该端口，或手动修改后同步更新客户端的代理地址。

| 场景 | 支持的操作 | 需要注意 |
| --- | --- | --- |
| [独立端口](https://portshunt.luxsylva.tech/browser-proxy/) | 跨订阅选节点，每个本地端口可用 HTTP 和 SOCKS5。支持备注、标签、保留端口换绑、导入导出 TXT（含 HTTP、SOCKS5 写法）、CSV 和映射 JSON | 节点消失或账号身份不明时，保留原号码并拒绝转发。端口号不同也可能共用公网 IP |
| [端口模板](https://portshunt.luxsylva.tech/browser-proxy/#templates) | 最多 64 份命名组合。应用前对照端口、出口、前置和候选，可应用并启动 | 保存和应用范围为全部已选端口。模板不复制代理凭据，不能接管待重绑端口，访问策略和配额按端口号保留 |
| 系统出口共享 | 仪表盘「局域网代理」与本机系统代理共用端口，默认 `7890`。支持 HTTP 和 SOCKS5 的 TCP 连接 | Windows 优先推荐默认路由对应的地址。只监听所选私网 IPv4，无需密码。请仅在可信网络开启。可在应用设置修改端口 |
| [固定端口的局域网访问](https://portshunt.luxsylva.tech/browser-proxy/#lan) | 全局默认关闭。各端口可跟随全局、仅本机、仅允许列表中的设备。每端口最多 64 条 IPv4 地址或 CIDR | 局域网可要求 HTTP Basic 或 SOCKS5 用户名密码认证。凭据传输未经加密，只在可信网络中使用。启用认证时远端 UDP 不可用，本机回环免认证 |
| [流量配额](https://portshunt.luxsylva.tech/browser-proxy/#quota) | 按端口累计 TCP 和 UDP 双向用量，可设置预警比例和每日、每月或手动重置，达到上限停止转发 | `0` 表示不限。按本地时间重置，异常退出可能多计最多 1 MiB。保存或移除策略会断开该端口已有连接 |
| [跨订阅组](https://portshunt.luxsylva.tech/clash-multiple-nodes/#groups) | 自定义配置可组合多个订阅和手动节点。支持手选、按来源和名称正则动态筛选、嵌套、自动测速、故障转移和负载均衡 | 每份配置有独立规则。手选成员失效时拒绝该组请求，需重新选择。动态成员随来源更新 |
| 智能选择 | 自定义智能组按近 24 小时的成功率、延迟和抖动评估节点。固定端口可单独启用自动切换并指定最多 32 个候选 | 智能组仅选具体节点。固定端口默认不换线，启用时只在主节点和所选候选间切换，实际账号和 IP 可能变化 |
| [代理链](https://portshunt.luxsylva.tech/clash-multiple-nodes/#chain) | 共享链路可跨订阅，最多 8 个节点。支持逐跳测试和整链测试，固定端口可为主节点指定独立前置 | 候选出口使用各自的共享链路。前置失效时阻断该链，禁止循环引用。每跳测速包含之前各跳 |
| 系统代理和 PAC | 规则、全局、直连三种模式。支持系统代理守卫、绕过列表、默认或自定义 PAC | 先关闭系统代理再修改 PAC。自定义脚本替代绕过列表，仅影响遵循系统代理设置的应用。PAC 返回直连后，流量仍可能被 TUN 接管 |
| [TUN](https://portshunt.luxsylva.tech/tun/#advanced) | 可与系统代理分别或同时启用。支持 Mixed、System 和 gVisor，MTU 范围 1280 至 9000，最多 128 条排除网段 | 修改生效中的网卡设置或 IPv6 前先关闭 TUN。启停时固定端口可能短暂重连。指定网卡不可用时需自行改选。路由、UDP 和 IPv6 取决于系统与上游支持 |

### 如何核对规则顺序

1. 进入「订阅 → 资源与检查」运行「检查配置」。mihomo 检查生成的配置，不会开启系统代理，也不会验证上游能否连接。
2. 打开「系统代理 → 生效配置」，选择规则模式。系统自定义规则优先。普通订阅接着匹配「规则 → 系统代理 / TUN」中单独保存的订阅覆写，再匹配编辑器处理后的订阅规则。后置规则通常放在 `MATCH` 前。自定义配置则在系统自定义规则之后匹配自己的独立规则。
3. 用目标应用发起新请求，打开「实时连接」，按入口、进程和目标核对实际命中的规则及出口。固定端口使用自己的绑定、前置和候选策略，切换系统代理组不会改变固定端口的绑定。

「规则 → 端口代理」最多可保存 128 条独立分流规则，按顺序应用到全部固定端口。支持域名、后缀、关键词、IP 网段、GEOIP、GEOSITE、IP-ASN、目标端口及网络协议。进程名与系统代理组仅在系统入口可用。点亮系统自定义规则的端口图标，可在保存时追加该条规则。代理组转换为各端口绑定的节点，进程规则不可同步。端口规则的直连会使用本机出口，丢弃和拒绝会阻止请求，其他流量继续走对应端口的节点。

## 诊断与恢复

| 场景 | 可查看和操作的内容 | 覆盖范围 |
| --- | --- | --- |
| 仪表盘 | 上传与下载、本次用量、应用排行、连接、内核内存、订阅配额、固定端口跳转、局域网与 TUN 开关和共享地址复制 | 默认显示系统代理与 TUN，可切换多端口或全部代理。Mac 可按网卡统计含直连的流量 |
| 线路与出口 | 自定义 HTTP(S) 测试目标，节点、代理组与搜索结果测速。分别检测 IPv4 和 IPv6，查看地区和本地估分（满分 90 分） | 公网地址检测依赖回显服务。已知地址可离线核对 DROP 网段与 ASN。分数为经验估算，证据不足时不评分 |
| 流媒体与 AI | 检查 Netflix、Disney+、YouTube Premium、ChatGPT、Claude、Gemini、TikTok 和 GitHub 的公开页面 | 仅在获得对应服务的地区信息时显示地区代码。没有地区信息时，可连接的官方入口显示「可达」。明确限制、超时和限流分别提示。Disney+ 优先使用访客地区。免登录检查无法确认账号权益和实际播放能力 |
| 固定端口延迟 | 经实际端口测试 gstatic，主值只显示同一连接的第二次 HTTPS 请求耗时，悬停可看首连耗时 | 两次共用 8 秒。只有首次请求有效时标为「仅首连」，旧版本保存的单次读数也按首连显示 |
| 端口健康 | 监听状态、重复 IP、拨号错误、节点测速历史，可按需启用 IP 变化监控并复制脱敏报告 | 监控默认关闭。启用后会通过所有监听端口请求公网回显，首次成功建立基准。IP 与变化记录仅在内存保存，最长 24 小时 |
| 实时连接 | 按应用、入口、域名、出口、规则等组合筛选，查看请求时间线和失败原因，按应用、端口或出口批量断开 | 结束和失败记录仅在内存中保留 15 分钟，可暂停或清空。极短连接可能漏采。批量断开包括被筛选隐藏的匹配连接 |
| DNS 与日志 | 分流 DNS、Fake-IP 排除、清理缓存、查询记录和连接详情中的关联 DNS | 默认关闭查询记录，开启后规则内核最近 200 条留在内存。同域名和邻近时间只能提示可能关联，不能证明来自同一进程 |
| 历史流量 | 今日、本周、本月，按应用、节点、订阅和固定端口排行，优先显示本机应用图标，可暂停和清空 | 本机保留近 31 天汇总。域名统计需本次运行主动开启，关闭或退出即清空。无法取得进程名时可能显示未识别 |
| 入口恢复 | 本机握手检查、唤醒重连和手动重启。系统代理与 TUN 共用规则内核，固定端口可独立恢复 | 重启会中断已有连接。单个上游超时不会触发整组重启。其他 VPN 或默认路由变化可能影响 TUN |
| 加密备份 | 本地文件、HTTPS WebDAV 手动上传与恢复。恢复前先停止所有代理及 TUN，应用会为当前配置创建加密快照 | 包含端口策略，不含本机已用配额、流量历史和订阅版本历史。恢复会清除原有订阅历史。离线缺库时保留规则，补齐地理库后才能运行相关规则。自定义 PAC 需检查后重新启用 |

### TUN 验证范围

[网络测试](scripts/smoke-tun.py)在独立的 GitHub 托管环境中使用两个受控出口，通过虚拟网卡发送 IPv4 TCP 请求，核对路由切换与关闭行为。它不覆盖用户网络中的其他 VPN、所有 UDP 和 IPv6 场景或图形授权交互。切换网络后可按 [TUN 恢复指南](https://portshunt.luxsylva.tech/tun/#restore)逐项核对。

## English quick checks

> **PortShunt for Mac requires Apple Silicon starting with 1.0.10.** Please verify Linux (amd64 and arm64) and Windows ARM64 on your own device. The maintainer has no matching hardware for hands-on testing. Check startup, port forwarding and network restoration after quitting.

- **Install the matching build.** Choose Windows x64 or ARM64, macOS for Apple Silicon, or a Linux DEB for amd64 or arm64. Linux system proxy and PAC settings target GNOME. Check the download source and SHA-256 digest before installing.
- **Check older VLESS XHTTP nodes.** PortShunt 1.0 uses mihomo directly and no longer bundles Xray. If a saved node lacks required settings, its old port stays reserved and rejects traffic. Refresh the subscription or import the original link, then verify the account before rebinding.
- **Review subscription changes.** Under **Subscriptions → Edit**, use **Incremental** to keep upstream changes or **Replace section** to keep a complete local list. Open **Manage → Effective config** to review redacted YAML and TUN options. **History** keeps up to eight local versions per subscription within 64 MiB. Rolling back remote content pauses automatic updates until a manual refresh.
- **Check the actual route.** Under **System proxy → Custom profiles**, combine nodes from several subscriptions and add rules. Fixed ports keep their own routes. Only enable automatic switching on a port if changing the exit account and IP is acceptable.
- **Share the system route.** The LAN proxy shares the system proxy port (default `7890`). Select a private interface and enable it only on a trusted network. No password is required.
- **Limit LAN access to fixed ports.** Under **Multi-port proxy → Port policies**, restrict client addresses and set a traffic quota. LAN authentication sends credentials without transport encryption and disables remote UDP. Use it only on trusted networks. Local loopback clients do not need these credentials.

参考资料包括 [mihomo 配置](https://wiki.metacubex.one/config/)、[代理集合](https://wiki.metacubex.one/config/proxy-providers/)、[规则集合](https://wiki.metacubex.one/config/rule-providers/)、[代理组](https://wiki.metacubex.one/config/proxy-groups/)、[路由规则](https://wiki.metacubex.one/config/rules/)、[TUN](https://wiki.metacubex.one/config/inbound/tun/) 和 [Clash Verge Rev 桌面功能](https://github.com/clash-verge-rev/clash-verge-rev#features)。
