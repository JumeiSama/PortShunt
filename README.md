# PortShunt 多端口代理

[官网下载](https://portshunt.luxsylva.tech/#download) · [GitHub Releases](https://github.com/JumeiSama/PortShunt/releases/latest) · [分流演示](https://portshunt.luxsylva.tech/#demo) · [English setup guide](https://portshunt.luxsylva.tech/en/)

PortShunt 是面向 **Windows、macOS 和 Linux 桌面** 的开源多端口代理工具。导入 Clash 订阅后，可同时运行多个代理节点，为每个指纹浏览器环境或本地应用指定独立的 HTTP / SOCKS5 端口。切换系统代理时，固定端口仍使用原来的节点。

PortShunt is an open-source **multi-port proxy manager** for Windows, macOS and Linux. Run multiple Clash nodes simultaneously and assign one local HTTP or SOCKS5 proxy port per browser profile. System proxy and TUN share a separate routing policy. The desktop app supports English and Simplified Chinese. [View the English dashboard](docs/assets/en-dashboard.png?v=glass-106) · [Compatibility notes](COMPATIBILITY.md#english-quick-checks)

## 如何同时使用两个 Clash 节点

1. 在「订阅管理」中导入自己的订阅。应用仅内置 mihomo，需要自备节点。
2. 打开「多端口代理 → 全部节点」，跨订阅选择两个节点，点击「加入端口」。也可以拖动节点旁的开关逐个加入。
3. 在「已选节点」查看实际分配的端口，开启侧栏「多端口代理」右侧的开关。将下面的示例端口替换成你看到的数字。

| 浏览器环境 | 代理协议 | 主机 | 本地端口 | 示例节点 |
| --- | --- | --- | --- | --- |
| A | SOCKS5 | `127.0.0.1` | `20001` | 香港 01 |
| B | HTTP | `127.0.0.1` | `20002` | 东京 02 |

每个端口都支持 HTTP 和 SOCKS5。两个节点可能共用公网 IP，可在仪表盘分别选择固定端口核对出口。使用普通浏览器时，参看 [Edge 和 Firefox 独立代理设置与出口验证](https://portshunt.luxsylva.tech/browser-ip/)。

在仪表盘选择与另一台设备同网段的网卡，只在可信网络中开启「局域网代理」。如果已分配固定端口但服务尚未运行，确认「开启并启动端口」。从开关旁选择要用的端口，点击复制完整地址，如 `192.168.1.24:20001`。另一台设备若分栏填写，主机填 `192.168.1.24`，端口填 `20001`。请以实际显示的地址为准。系统代理和设为「仅本机」的端口仍只供本机使用。

[跨订阅使用多个 Clash 节点](https://portshunt.luxsylva.tech/clash-multiple-nodes/) · [指纹浏览器独立代理设置](https://portshunt.luxsylva.tech/browser-proxy/) · [TUN 设置与网络恢复](https://portshunt.luxsylva.tech/tun/) · [Clash 节点与规则集合](https://portshunt.luxsylva.tech/providers/) · [配置兼容性与功能对照](COMPATIBILITY.md)

## 下载与升级

[PortShunt 1.0.6 正式版](https://github.com/JumeiSama/PortShunt/releases/tag/v1.0.6) 提供以下安装包。下载后请核对发布页中同名的 `.sha256` 文件。

> **Linux（amd64、arm64）、Intel Mac 和 Windows ARM64 需自行验证。** 维护者没有对应实机。请先在目标设备确认安装、启动、固定端口转发和退出后的网络恢复，再用于日常环境。
>
> **Please verify Linux (amd64 and arm64), Intel Mac and Windows ARM64 on your own device.** The maintainer has no matching hardware for hands-on testing. Check startup, port forwarding and network restoration after quitting.

| 平台 | Intel / AMD x64 | ARM64 | 安装说明 |
| --- | --- | --- | --- |
| Windows | [x64 EXE](https://github.com/JumeiSama/PortShunt/releases/download/v1.0.6/PortShunt_1.0.6_windows_x64_setup.exe) | [ARM64 EXE · 需自行验证](https://github.com/JumeiSama/PortShunt/releases/download/v1.0.6/PortShunt_1.0.6_windows_arm64_setup.exe) | 当前没有发布者签名。[安装与校验](https://portshunt.luxsylva.tech/windows/) |
| macOS | [Intel DMG · 需自行验证](https://github.com/JumeiSama/PortShunt/releases/download/v1.0.6/PortShunt_1.0.6_x86_64_adhoc.dmg) | [Apple Silicon DMG](https://github.com/JumeiSama/PortShunt/releases/download/v1.0.6/PortShunt_1.0.6_arm64_adhoc.dmg) | 本地临时签名，未经 Apple 公证。请先将应用移到「应用程序」目录 |
| Linux | [amd64 DEB · 需自行验证](https://github.com/JumeiSama/PortShunt/releases/download/v1.0.6/PortShunt_1.0.6_linux_amd64.deb) | [arm64 DEB · 需自行验证](https://github.com/JumeiSama/PortShunt/releases/download/v1.0.6/PortShunt_1.0.6_linux_arm64.deb) | 适用于支持 WebKitGTK 4.1 的 Debian 系桌面。[安装说明](https://portshunt.luxsylva.tech/multiportproxy/#linux) |

**升级之前**，建议在「应用设置 → 加密备份与恢复」导出 `.psbackup`，记录重要端口与账号的对应关系。0.6.5 及以上版本可以检查应用内更新，更早版本请退出后手动安装。macOS 曾经安装过网络服务的用户，若提示应用签名已变化，请先关闭系统代理和 TUN，再到「应用设置 → macOS 网络服务」点击「修复服务」。

**1.0 已移除内置 Xray**，VLESS XHTTP 由 mihomo v1.19.35 原生处理。启动和恢复备份时会转换可以确认的旧记录。参数不全时保留原端口并阻止转发，请刷新订阅或重新导入原始链接，再检查账号和出口。[XHTTP 迁移说明](https://portshunt.luxsylva.tech/multiportproxy/#xhttp) · [Mac 安装指南](https://portshunt.luxsylva.tech/macos/) · [Upgrade guide](https://portshunt.luxsylva.tech/en/#migration)

## 1.0.6 更新

- Disney+ 现在优先读取服务返回的访客地区，修复入口可达却缺少地区代码的问题。缺少可信地区信息时仍显示「—」。
- 首页测速完成、超时或取消后可再次点击。即使本机无法保存测速网址，已测得的延迟也会正常显示。
- 局域网开关改用应用内确认框。端口开始监听后，开关旁直接显示可复制的 `IP:端口`。有多个共享端口时可以切换，重新选择网卡会同步更新地址。

### 1.0.5 的仪表盘与延迟改进

- [仪表盘](docs/assets/dashboard-dark.png?v=glass-106)可选择网卡、切换局域网代理、搜索全部固定端口、复制地址和测速。没有固定端口时可以查看本机代理地址，复制终端命令或选择节点。
- IP 纯净度的环形图和分数统一为满分 90 分。出口地区变化时会切换旗帜。系统代理与 TUN 都关闭时，默认检测本机网络。流媒体与 AI 卡片按各服务的反馈显示地区、受限或超时，证据不足时显示「—」。
- 测速主读数只显示同一连接的第二次请求耗时。把鼠标停在结果上可查看首连耗时。未能确认连接复用时显示「仅首连」。
- [历史流量](docs/assets/history.png?v=glass-106)优先显示应用原图标，缺失时按类别显示内置图标。修复了按下代理组时出现黑条的问题。

### 1.0.4 的端口冲突修复

- 系统代理、TUN 换线和测速内核启动前，同时检查同一端口的 TCP 和 UDP。即使只有 UDP 被占用，也会改选其他临时端口，避免在 Windows 上等待内核启动超时。
- 自动分配固定端口也会跳过这类冲突。升级会保留已绑定和待重绑的端口，方便浏览器继续使用原来的地址。

### 1.0.3 的 Windows 图标与多端口页改进

- Windows 桌面快捷方式与任务栏从同一份应用图标中选择合适的尺寸。多端口页的星标改用 SVG 绘制，收藏、取消和筛选均保留原有操作。
- 搜索框、本地抽检、端口汇总和页脚使用相同缩进。节点名称、来源和管理按钮按列对齐。
- [多端口代理](docs/assets/fixed-ports.png?v=glass-106)开始区分首连和复用延迟。应用设置的默认值见[首次安装说明](DEFAULTS.md)。

### 为什么端口延迟会达到几秒？

点击「测试延迟」时，PortShunt 通过每个正在监听且可转发的本地端口请求 `https://www.gstatic.com/generate_204`，最多同时测试 6 个端口。每个端口的两次请求合计限时 8 秒，必须收到 HTTP 204。排队和创建客户端的时间不计入读数。

- **首连**从发出第一次请求计到收到响应头，包含建立代理链路、TLS 握手和等待目标响应的时间。解析、重传或拥塞也可能拉长这个读数。1.0.2 及以前的多端口页只显示第一次请求的结果。
- **主读数**只显示同一条连接上第二次请求的耗时，即使比首连更慢也照实显示。复用未确认或第二次没有拿到有效响应时，显示「仅首连」，把鼠标停在读数上可查看首次耗时。旧记录也按「仅首连」显示。首次请求失败时显示「连接失败」。
- 如果首连需要数秒而主读数只有几十毫秒，优先排查建连阶段。若两项都慢，请比较相同节点到同一目标的表现，并检查是否经过前置链路。这里测量的是实际 HTTPS 请求，不能直接与 ICMP Ping 比较。

仪表盘、系统代理组、代理链、固定端口、端口健康和智能选路使用相同的计时方法。仅首连成功的结果不参与延迟排序或质量统计。服务商自带的自动测速组仍由内核按配置检查。

## 1.0 系列功能

| 你想做的事 | 从哪里开始 |
| --- | --- |
| 追踪一次请求 | 打开[实时连接](docs/assets/connections.png?v=glass-106)，组合筛选应用、端口、域名、节点、规则和状态。查看[时间线](docs/assets/connection-detail.png?v=glass-106)，从目标创建规则，或按应用、端口和出口批量断开连接 |
| 查看端口健康 | 在[端口健康](docs/assets/port-health.png?v=glass-106)对比 IP、地区、ASN、重复出口、延迟、抖动和近 24 小时成功率。查看哪些应用在用端口，按需开启出口变化提醒，复制脱敏诊断报告 |
| 配置固定端口 | [端口模板](https://portshunt.luxsylva.tech/browser-proxy/#templates)可保存多套组合，套用前核对差异。「端口策略」可为每个端口设置局域网访问、认证、流量上限和预警 |
| 组合多条订阅 | 在「系统代理 → 自定义配置」手选节点，按来源、地区预设或正则添加动态成员，还可嵌套代理组并独立配置规则。地区预设匹配节点名称，实际位置请检查出口 |
| 设置中转和智能选路 | 在[代理链](docs/assets/proxy-chain.png?v=glass-106)中配置共享前置或为单个固定端口指定中转，逐跳测试最多 8 个节点。智能组根据近期质量选路。固定端口默认保持绑定，只有主动设置候选才会自动换线 |
| 跟踪订阅变化 | 在[订阅编辑器](https://portshunt.luxsylva.tech/providers/#edit)为规则、代理组选择增量修改或整段替换，单独覆写 DNS 和 TUN 参数。「管理」可查看脱敏生效配置、版本历史和回滚入口。手动刷新前预览差异和受影响端口 |
| 调整桌面 | 在仪表盘调整卡片顺序、显隐和宽度，设置中选择简体中文、English 或跟随系统。支持 PAC、TUN 协议栈、MTU、指定网卡、DNS 接管和排除网段 |
| 导入和分享 | 从二维码图片或 `portshunt://import` 链接填入待确认草稿，确认前不下载订阅。二维码含完整地址和访问凭据，请只向可信设备展示 |

![PortShunt 1.0.6 的端口健康与出口检查示例](docs/assets/port-health.png?v=glass-106)

### 端口策略、监控与隐私

- **局域网**默认关闭。可以让指定端口跟随全局设置、仅限本机或只接受白名单中的 IPv4 地址和 CIDR。可对远程客户端要求 HTTP Basic 或 SOCKS5 用户名密码认证。凭据在网络中未经加密，请限于可信局域网。本机回环免认证，启用认证后远端 UDP 关闭。
- **流量配额**按端口号累计 TCP、UDP 上传和下载，可按本机日期每日、每月重置或手动重置。达到上限时阻止继续转发。保存或移除策略会断开该端口已有连接。异常退出可能保守多计最多 1 MiB。策略随加密备份保存，已用额度留在本机。
- **出口监控**默认关闭，开启后会通过各个监听端口请求公网回显。首次成功建立基线，分别记录 IPv4 和 IPv6 变化。出口和变化记录仅存于内存，最长 24 小时。测速和网络诊断会向所选测试服务发出请求。
- **请求分析**仅使用能观测到的阶段，未知耗时会标明。结束和失败记录仅在内存中保留最多 15 分钟。DNS 查询记录默认关闭，开启后保留最近 200 条。域名和时间相近仅表示可能关联。域名流量排行也需主动开启，关闭或退出即清空。
- **配置历史**按订阅加密保存在本地，每条最多 8 份，共用 64 MiB。回滚后远程订阅暂停自动刷新，手动刷新可恢复。定时刷新会直接校验并应用，手动刷新才显示预览。恢复备份会清除原有订阅历史。

<details>
<summary>旧版更新记录和使用方法</summary>

### [0.8.4 · 关窗后台运行与桌面图标统一](https://github.com/JumeiSama/PortShunt/releases/tag/v0.8.4)

- **关窗后继续运行**。在「应用设置 → 启动与后台运行」切换「关闭窗口后继续在后台运行」，立即生效。开启时，已启动的代理和定时任务继续运行。关闭时，关窗即退出。
- **Windows** 新装或从旧版升级时默认开启。左键单击托盘图标打开窗口，右键选择「退出 PortShunt」彻底退出。旧版未区分默认值与手动关闭，升级后可重新关闭，新选择会一直保留。
- **macOS** 新装默认开启，升级时保留原选择。关窗后只保留菜单栏图标，选择「打开 PortShunt」可恢复窗口和程序坞图标。普通最小化行为不变。
- Windows 应用图标使用 Mac 分层图标的渲染结果。Mac 菜单栏的交汇线使用透明背景和系统单色模板，彩色标记单独显示。

### [0.8.3 · 可视化订阅编辑器](https://github.com/JumeiSama/PortShunt/releases/tag/v0.8.3)

- **[基本信息](docs/assets/subscription-info.png)** 隐藏原链接中的路径和密钥。选择下载路线，或在「更换链接」中填入新地址。
- **[规则](docs/assets/subscription-rules.png)** 可选择类型、匹配内容和策略，搜索、拖动排序、复制、删除和撤销。后置规则位于兜底规则 `MATCH` 之前。
- **[代理组](docs/assets/subscription-groups.png)** 可选择节点、其他代理组与代理集合，设置测速、故障转移和负载均衡。点「高级」可编辑原文。
- 0.8.3 保存规则或代理组会覆盖整个区块，1.0 也支持增量修改。点击「恢复订阅原值」并保存即可取消覆盖。[配置文件](docs/assets/subscription-file.png)中的导出、取消和保存按钮等高对齐。导出仅包含主文件，请妥善保管其中的凭据。

### [0.8.2 · 固定端口绑定与故障恢复](https://github.com/JumeiSama/PortShunt/releases/tag/v0.8.2)

- **同名账号分开匹配**。订阅中的账号 A、B 即使使用同一个服务器、协议、名称和远端端口，也会按完整配置匹配。若刷新后只剩 B，B 继续使用原端口，A 的端口保留备注并拒绝转发。无法唯一确认时，到「多端口代理 → 已选节点」手动重绑或释放。
- **更新时保留无关连接**。增删和换绑先检查候选端口，撤销旧规则并断开受影响的连接。未改动的普通固定入口无需重启。
- **本机故障自动恢复**。固定端口检查进程和 SOCKS5 握手。每个内核一分钟最多自动尝试三次，间隔至少六秒。关闭开关后停止重试。上游拨号失败会显示在对应端口，不会触发自动换线。
- **分享链接**。修复 Trojan 密码转义、VLESS 的 flow 和 XHTTP 的 REALITY 设置。旧记录会尝试从本地原文补回可唯一确认的字段。若提示凭据缺失，请刷新或重新导入。
- **升级提示**。旧版曾经发生的错绑无法自动追溯。若曾使用同名账号，请按浏览器环境逐个核对原端口和实际出口。客户端也应关闭代理失败后自动直连。

### [0.8.1 · 新版仪表盘与浅深色界面](https://github.com/JumeiSama/PortShunt/releases/tag/v0.8.1)

- [浅色仪表盘](docs/assets/dashboard.png?v=glass-106)和[深色仪表盘](docs/assets/dashboard-dark.png?v=glass-106)把系统出口、固定端口和运行状态放在同一页。点阵地图用于示意，实际出口请以 IP 检测结果为准。
- 上传与下载共用一条时间轴。把鼠标移到曲线上，或用 Tab 聚焦后按左右方向键，查看同一时刻的上下行速率。Home 和 End 可跳到最早和最新的采样点。
- 可收起侧栏为列表腾出空间。展开后仍可单独控制系统代理和多端口代理。

### 0.8.0 的故障恢复与诊断

- **系统入口**可从仪表盘、系统代理页或托盘重启。先验证新规则内核，再切换系统代理和 TUN 的转发目标。系统代理端口保持不变。多端口代理可单独重启。重启会中断对应的活动连接。
- **自动恢复**会检查本机握手和进程退出状态。系统内核连续无响应或退出时会受限重试。定时器间隔达到 30 秒时，默认在网络稳定后重连系统规则内核，可在设置中关闭「唤醒后重连」。
- **上游超时**说明请求可能已到达本机代理。如果多个端口连接同一服务器均超时，先尝试不同主机的节点，再检查网络和服务状态。此类失败不会触发反复重启。
- **订阅编辑**优先使用本地副本。即使更新失败，也能查看已保存的文件、代理组与规则。「导出文件」只导出主文件，不合并单独的覆写。旧版缺少原文时使用本地数据重建，注释和未保存字段可能缺失。请妥善保管文件中的凭据。
- **网络与外观**支持分流 DNS、Fake-IP 排除、清理缓存、系统代理绕过列表、Terminal / PowerShell / CMD 代理命令，以及强调色、字号、侧栏模糊与玻璃强度。可选 DNS 查询记录保留系统规则内核最近 200 条 A / AAAA 记录，默认关闭，仅驻留内存。

[**0.8.0 正式版**](https://github.com/JumeiSama/PortShunt/releases/tag/v0.8.0) 支持为每条订阅选择独立的[下载路线](https://portshunt.luxsylva.tech/providers/#route)。手动和定时刷新都会使用该订阅保存的选择。

- **直连**适合新安装或只接受直连的订阅。新链接默认直连，忽略系统和环境代理。TUN、VPN 仍可能接管流量。
- **仅用代理**通过系统或环境中匹配的 HTTP(S) 代理下载。代理不可用时停止，不自动切换到直连。
- **跟随系统**沿用旧版行为，没有配置代理或命中代理例外时可直连。已有订阅升级后保留此选项。

在「订阅管理 → 编辑 → 基本信息」可单独更改下载路线，无需重新粘贴链接。这个选择只影响订阅主链接，外部集合、地理库和节点流量各自独立。

[实时连接](docs/assets/connections.png?v=glass-106) · [连接详情](docs/assets/connection-detail.png?v=glass-106) · [历史流量](docs/assets/history.png?v=glass-106)

</details>

### 托盘与全局快捷键

- **快速切换**。单击 Mac 菜单栏图标，或右键单击 Windows 托盘图标。展开订阅或代理组，当前项带 ✓，收藏项优先显示，测过的节点会显示已有延迟。自动组仍由内核选路。Windows 左键单击可还原窗口。
- **大订阅**。菜单优先展示规则兜底组或默认出口，最多列出 12 个组，每组最多 18 个成员。更多线路请进入「系统代理页面」搜索。直连模式下选节点只更新预选项。切换系统出口不会改绑固定端口。
- **运行状态**。绿色圆点代表系统代理，紫色菱形代表 TUN，橙黄色短线代表多端口代理。标记可同时出现，悬停查看当前服务与合计上下行速率。
- **全局快捷键**。在「应用设置 → 全局快捷键」点击操作，按下组合键或手动选择后点击「应用快捷键」。可显示主窗口、打开系统代理页、切换三种服务、切换规则／全局／直连模式以及测试多端口延迟。默认均未绑定，仅保存在本机。点击已绑定项可更换或解除。
- **侧栏**。点击左下角代理名称或状态进入对应页面，只有右侧开关会启停代理。

[查看全局快捷键示例](docs/assets/shortcuts.png?v=glass-106) · [查看新版仪表盘](docs/assets/dashboard.png?v=glass-106)

### 界面主题

点击窗口上方的外观按钮可在浅色与深色之间切换。若设置页还有未保存的修改，切换只会预览，请回到「应用设置」确认并保存。也可以在「界面主题」中选择跟随系统、绿色或纯黑色。

![PortShunt 纯黑色仪表盘与示例数据](docs/assets/dashboard-black.png?v=glass-106)

[查看主题选择](docs/assets/settings.png?v=glass-106) · [查看软件更新与悬停效果](docs/assets/settings-update.png?v=glass-106)

订阅管理支持编辑订阅文件、规则和代理组。系统自定义规则可选择「丢弃」或当前订阅的代理组，切换订阅后仅使用对应来源的代理组规则。

## 仪表盘与网络诊断

- 首页固定端口列表可滚动、展开，支持按名称、端口、备注和标签搜索。点击名称可编辑备注或重新绑定，点击地址可复制。没有绑定端口时，卡片改为本机入口，可查看系统代理地址、复制终端代理命令或选择节点。
- 仪表盘顶部的「流量范围」同时切换速度、累计和总用量。默认选择「系统代理 / TUN」。仅使用固定端口时，切换到「多端口」或「全部代理」。Mac 还可选择「Mac 网卡」。系统代理与 TUN 共用同一份总量，转发时只计一次。切换节点或重启内核保留本次运行已采集的用量，完全退出应用后清零。
- 点击准星图标，只展开当前节点所在的组。大组可以单独滚动。规则模式按订阅中第一条有效的 `MATCH` 或 `FINAL` 定位兜底线路，实际请求可能匹配其他规则，可在「实时连接」核对。负载均衡没有唯一出口时会定位到组。
- 系统代理页支持单节点、整组、全部节点和搜索结果测速。默认使用 `https://www.gstatic.com/generate_204`，也可改为公开的 HTTP 或 HTTPS 网址。地址含查询参数时仅在本次会话使用。测试通过独立临时内核执行，关闭系统代理时也能测。
- 手动测速默认用 GET 请求 gstatic 的 204 页面，自定义网址使用 HEAD，以免下载完整网页。对比客户端时请使用同一节点和同一网址，核对是否都计入握手时间。切换网址或来源会清空当前测速结果。「应用设置」里的统一延迟开关仅控制内核自带的自动测速组。
- 仪表盘默认检测系统入口，系统代理和 TUN 都关闭时自动检测本机网络。也可手动选择正在监听的固定端口。明确选中的固定端口关闭后，检测会停下并等待重新选择。线路变更会触发新一轮检测。可在「应用设置 → 定时任务」关闭自动检测，或点击刷新手动检查。
- 「IP 纯净度」通过所选入口访问 icanhazip.com、ident.me 和 IPQuery，按 IPv4、IPv6 地址独立评估，显示有数据的最低分。国旗和地区与显示的 IP 对应。缺少匹配地区时会向 country.is 查询请求自身的地区，不向其上传待查地址。旗帜图标随应用分发。
- 纯净度是本地估算，环形图满分为 90 分。Spamhaus DROP 命中扣 55 分，Blocklist.de 近期记录扣 30 分。同一 IP 的 Tor、代理或 VPN、数据中心标记分别扣 45、35、20 分，重叠时只计最高项。少于两项来源或信息不完整且没有明确风险时显示「—」。
- 「流媒体与 AI 检测」和 IP 评分共用所选入口，参考 [FlClash](https://github.com/concord-net/FlClash) 的按服务区分地区信号的做法。Netflix、Disney+、YouTube Premium 和 Gemini 读取公开网页或同站跳转提供的地区，Disney+ 优先使用同一响应中的 `physical-location` 或页面的访客位置字段。ChatGPT 和 Claude 还会尝试验证各自站点的回显。请求不携带账号、Cookie 或登录令牌。
- 绿点旁显示服务报告的地区，如 HK。无法建立连接或超时显示灰点与「超时」。明确拒绝显示「受限」。缺少地区证据显示「—」，避免把系统出口地区误填到分流后的服务。悬停可查看依据。匿名访问结果不能证明会员权益、实际播放或 AI 对话可用。自动检查间隔为 IP 5 分钟、服务 30 分钟。
- 历史流量的应用排行优先读取本机图标，缺少可用图标时按应用类型显示本地绘制的备用图形。进程路径只在本次运行的内存中保留，界面收到的是 PNG 图标。
- 「Mac 网卡」按本次运行期间 en 系列接口收发的字节计量，包括直连、局域网和协议开销，排除回环与 utun，不与代理计数相加。应用排行仅统计代理流量。系统代理按本机原始连接查询应用，TUN 在网卡转发前识别应用。进程路径不写入用量历史，极短连接、权限受限或无法确认来源的流量仍列为「未识别」。每 500 毫秒采样，速率按最近 5 秒均值显示，图表保留最近 60 个读数。
- PortShunt 在本机匹配 [DROP 原始网段名单](https://www.spamhaus.org/blocklists/do-not-route-or-peer/)，有本地 IP-ASN 数据库时显示 ASN 与机构。名单按需缓存 24 小时，更新失败后至少间隔一小时重试；超过 72 小时或缺失时显示未知。未命中只表示不在这份名单内，无法证明 IP 没有滥用历史。
- 已知地址时选择「离线查询」，输入公网 IP 并点击「本地查询」。可复用本机缓存或选择同地址族的 [drop_v4.json](https://www.spamhaus.org/drop/drop_v4.json) / [drop_v6.json](https://www.spamhaus.org/drop/drop_v6.json) 原始文件。手选文件不覆盖自动更新缓存，离线查询不会将输入的地址或名单发送到外部。

## 三种网络入口

| | 多端口代理 | 系统代理 | TUN 虚拟网卡 |
| --- | --- | --- | --- |
| 适合的应用 | 能指定 HTTP 或 SOCKS5 地址 | 遵循系统代理设置 | 通过虚拟网卡路由的应用 |
| 选择范围 | 可以跨订阅挑选多个节点 | 订阅、手动节点或跨订阅配置 | 与系统代理共用来源和代理组 |
| 出口 | 默认固定，允许单独配置候选 | 规则、全局或直连 | 与系统代理共用模式和规则 |
| 启停 | 侧栏「多端口代理」开关 | 侧栏「系统代理」开关 | 「系统代理」或托盘菜单，macOS 支持一次授权安装网络服务 |

## 多端口代理

「多端口代理 → 全部节点」按订阅分组，手动导入的节点单列。有多个来源时默认收起，搜索会展开匹配的组。表头只勾选已展开的节点，组头勾选本组内符合筛选的节点。可以跨订阅勾选后点击「加入端口」，也可以直接打开单个节点的开关。可在「已选节点」点击端口号修改固定端口、复制地址、测试延迟或移出。手动导入的节点可修改名称、主机和远端端口。移出会释放端口并保留节点。运行中增减端口会更新相关监听，移出或换绑会关闭该入口的已有连接。仅切换系统代理时不会重启固定端口。

在「已选节点」管理备注与标签，查看每个端口本次运行的上传、下载、活跃及累计连接数。采样可能遗漏极短连接。点击「检测重复 IP」会通过运行中的入口请求公网回显，比较 IPv4 和 IPv6。可按 TXT、CSV、HTTP 或 SOCKS5 导出。需要更换节点时可保留端口，选择尚未占用的节点。订阅更新中消失的绑定保留为待重绑，拒绝转发。保护只覆盖实际通过这些入口的请求，客户端本身也应关闭失败后直连。

![固定端口与用量示例](docs/assets/fixed-ports.png?v=glass-106)

![按订阅分组与跨组勾选](docs/assets/ports.png?v=glass-106)

## 订阅管理

- 订阅卡片读取服务商的 `Subscription-Userinfo` 响应头，用上传与下载之和计算已用量。剩余量最低显示为 0。未提供的字段显示「未提供」，用量随刷新更新。
- 可重命名、更换订阅链接、刷新订阅或定时更新。新地址下载或解析失败时保留旧配置。仅在同一订阅内按完整代理配置匹配旧节点，保留启用状态、端口和收藏。HTTP 或 SOCKS5 在账号明确、原组与新组均唯一且只换密码时可以保留绑定。
- 仪表盘的流量统计来自本机运行中的内核。订阅用量来自服务商，可能包含其他设备的使用量。

## 功能

- 为启用的代理节点提供独立 HTTP 与 SOCKS5 本地端口。
- 导入 Clash YAML、V2Ray 分享链接与 Base64 订阅内容。
- 同时管理多个订阅，并自由组合其中的节点。
- 在「订阅管理 → 编辑 → 基本信息」修改名称和链接。单独修改规则或代理组后，刷新订阅会保留这些修改，也可恢复原始内容。
- 编辑远程订阅的完整文件后，定时刷新会暂停。手动刷新前请确认是否覆盖本地修改。文件可能包含密钥，请勿分享。
- 「实时连接」可查看活动、已结束或失败请求。鼠标悬停或键盘焦点位于列表时暂停刷新。打开详情可复制域名、IP 和摘要，分享前请核对访问目标。
- 批量断开会包含当前筛选隐藏的匹配连接，确认后只处理当时的连接编号。内核日志没有提供的目标、规则或错误原因会保留为未知。
- 「历史流量」从升级后开始统计。按本机日期查看今日、本周（周一开始）或本月，按应用、节点、订阅和固定端口汇总。节点、订阅按当时的显示名统计，改名后分开显示，同名项目可能合并。端口按编号累计。系统代理和 TUN 共用一份内核总量，不含 Mac 物理网卡的额外流量。
- 自动记录最近 31 天的每日汇总，每 30 秒和正常退出时保存至本机 state.traffic.json。历史不含目标地址和进程路径，不随配置备份。可以随时暂停、继续和清空。异常退出可能丢失最近一段未写入的数据。短连接或采样时间差造成的未归属流量会显示为「未识别」。
- 在「运行日志」中查看应用、入口端口和代理组，支持暂停显示、筛选和清除。采样可能遗漏短连接，TUN 推断的应用会标注「推断」。
- 支持自动测速、定时刷新、菜单栏或托盘驻留。Windows 使用可拖拽的自绘标题栏，可最小化、最大化或还原、全屏和关闭。F11 可切换全屏。
- 仅内置 mihomo，无需自行安装或选择内核路径。
- 从 0.6.5 起，应用支持自动下载并校验后续更新，经确认后安装并重启。可在「应用设置 → 软件更新」关闭自动更新，或手动检查。
- 支持白色、深色、纯黑色和绿色主题。跟随系统时，自动切换白色或深色。
- 连接测试显示失败原因，帮助定位节点、网络或本地端口问题。

## 系统代理

1. 在「系统代理」选择来源，展开代理组后选择节点或其他组。支持 `select`、`url-test`、`fallback`、`load-balance` 等内联分组。各订阅独立保存手动选择。订阅有代理组时只列出这些组，只有节点时显示「全部节点」。
2. 在规则模式中，按顺序匹配系统自定义规则、当前订阅的规则覆写、订阅原始规则，没有 MATCH 时使用兜底出口。全局模式可在上方选择全局出口。直连模式跳过所有代理组。未导入的规则或组会提示数量。支持外置 `proxy-providers`、`rule-providers`、`use`、筛选、重命名、HTTP / inline / file 集合、YAML / text / MRS 规则、RULE-SET、GEOIP、GEOSITE、IP-ASN，以及按 SHA-256 校验和缓存回退。
3. 系统代理的资源更新与固定端口的节点选择互不影响。多端口代理只为「已选节点」分配端口，代理组由系统代理独立管理。
4. 在「订阅管理 → 资源与检查」可单项或批量更新集合、刷新地理数据库，点击「检查配置」可在不开启系统代理的情况下运行 mihomo 配置检查，在「实时连接」查看命中的规则、线路、请求流量并断开连接。
5. 打开侧栏下方的「系统代理」开关。仅使用系统网络设置的应用会受影响。macOS 修改当前网络服务，Windows 修改当前用户的 WinINet 代理，Linux 使用 GNOME 设置。修改 PAC 前请先关闭系统代理，使用自定义脚本时脚本会替代绕过列表。切换时先启动新线路，已有系统代理连接可能重新建立。关闭系统代理、退出或系统内核异常时尝试恢复原设置。异常关机后下次启动重试恢复。

## TUN 虚拟网卡

在「系统代理」选择订阅和模式，点击「开启 TUN」，按需完成 macOS 管理员授权、Windows UAC 或 Linux PolicyKit 确认。等到界面显示虚拟网卡和当前物理接口，在「实时连接」核对新请求的命中规则与出口。无需先打开系统代理，也可以同时开启三种入口。

切换代理组无需再次授权。启停 TUN 时，正在运行的固定端口会短暂重连，保留节点和端口号。程序每 20 秒检查路由。连续确认物理出口变化后会尝试重新绑定。若仍显示「需检查」，请关闭并重新开启 TUN。更改 IPv6 设置前也要先关闭 TUN。

关闭系统代理不会关闭 TUN。macOS 用户可以先关闭两个开关，在「应用设置 → macOS 网络服务」选择「安装服务」，按系统提示授权一次。显示「服务已就绪」后，日常切换和重启应用无需重复输入密码。服务限定安装用户和同一签名摘要的应用，升级后如提示不匹配，请在同一位置选择「修复服务」。关闭两个开关后可移除服务，恢复按需授权。应用不保存密码。详见 [TUN 设置与恢复指南](https://portshunt.luxsylva.tech/tun/)。

![Windows 示例，系统代理关闭，TUN 和两个固定端口同时运行](docs/assets/system.png?v=glass-106)

## 外部集合和地理规则

在「订阅管理」导入远程订阅或本地 YAML。使用 `type: file` 时，同时选择同名的集合附件。配置可以只列出 `proxy-providers`，代理组通过 `use` 选择集合。应用按订阅声明顺序合并同名节点。远程集合按各自的 `interval` 刷新，最小周期 60 秒。更新失败且有可用缓存时，界面会标记回退状态。

系统代理使用 `GEOIP`、`GEOSITE` 或 `IP-ASN` 时，首次下载相应数据库并校验 SHA-256。「应用设置」可以打开每日更新，也可以在「订阅管理 → 资源与检查」逐个下载。详见[配置示例与排错](https://portshunt.luxsylva.tech/providers/)。

![代理集合、规则集和地理库](docs/assets/resources.png?v=glass-106)

## 网络与备份

- 在「应用设置」选择登录启动、系统代理守卫、DNS、IPv6、TCP 并发、统一延迟和域名嗅探。登录启动只打开应用。守卫只在当前网络恢复到启用前的设置时重新应用，不抢占其他软件设置的代理。
- 在「应用设置 → 加密备份与恢复」用至少 10 个字符的口令生成 `.psbackup` 文件，也可以通过 HTTPS WebDAV 上传和取回。备份使用 PBKDF2-HMAC-SHA256 和 AES-256-GCM，包含订阅、节点、端口、模板、端口策略、偏好和集合附件。WebDAV 凭据不写入备份。加密文件上限为 64 MiB。
- 恢复前需停止多端口代理，关闭系统代理和 TUN。应用会用本次口令在数据目录保存 `before-restore-*.psbackup`。地理库优先使用本机缓存，缺少时按需下载。备份不自动开启代理，不同步系统网络恢复记录、流量历史、订阅版本历史、已用配额或登录启动项。自定义 PAC 需检查后重新启用。

## 本机开发

准备 Rust stable、Tauri 2 CLI、Node.js 与 Python 3。macOS 需要 Xcode 和命令行工具。Windows 需要 MSVC、Visual Studio C++ 构建工具和 WebView2。Linux 依赖见 [Linux 构建与测试工作流](.github/workflows/linux.yml)。Windows 和 macOS 的原生接口使用 C++14 或 Objective-C++。

```sh
# 从锁文件安装依赖，生成离线前端资源及双语词典。
npm ci
npm run build:ui
# 在目标架构原生构建，Windows 可将 python3 换成 python。
# 脚本按固定摘要验证上游归档和可执行文件的目标架构。
python3 scripts/prepare-core.py
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo tauri dev
```

需要重新生成官网截图时，请参阅 [媒体与界面验证](scripts/README-media.md)。该流程使用隔离示例数据。

## 构建安装包

在目标桌面上完成内核准备后，选择对应命令。Windows 输出在 `target/release/bundle/nsis/`，Linux 输出在 `target/release/bundle/deb/`。macOS 脚本逐层签名，检查主程序和辅助程序架构，输出完整应用、更新归档、DMG 和 SHA-256 文件。

```sh
# Windows x64 / ARM64
npx --yes @tauri-apps/cli@2.13.1 build --ci --bundles nsis -- --locked
# Debian 系 Linux amd64 / arm64
npx --yes @tauri-apps/cli@2.13.1 build --ci --bundles deb -- --locked
# Apple Silicon / Intel Mac
python3 scripts/package-macos.py
```

正式分发时，安装带私钥的 Developer ID Application 证书，用 `xcrun notarytool store-credentials PortShunt` 在本机钥匙串保存公证配置，再运行以下命令，将证书名称替换为本机实际名称。

```sh
python3 scripts/package-macos.py --identity 'Developer ID Application: NAME (TEAMID)' --profile PortShunt
```

正式模式等待 Apple 接受公证后附加并验证票据，检查磁盘镜像。不要将证书、专用密码或私钥提交到仓库。

## 版本更新检查

稳定版从 GitHub Releases 检查更新。设置中的自动更新可关闭。开启后在启动时及每 6 小时检查，下载并验证版本签名后询问是否安装。选择稍后可在本次运行的设置页继续安装。

手动安装前也能离线验证项目签名。请使用已信任的同版本源码和其中 `tauri.conf.json` 的公钥，把原名安装包和同名 `.sig` 放在同一目录，再运行 `node scripts/sign-update.mjs --verify <安装包路径>`。此检查覆盖内容、原始文件名及版本，无法替代 Apple 公证或 Windows 发布者签名。

发布时将 6 个安装包、2 个 macOS 更新归档及各自的 `.sha256` 置于 `dist/v版本号/`。运行 `node scripts/sign-update.mjs --release` 先核对 8 份摘要，再生成并复核 8 份 `.sig` 和 `latest.json`。清单只列出应用内使用的 6 个升级目标。将这 25 个文件上传到同一个 Release。签名密钥留在构建机，路径可用 `TAURI_SIGNING_PRIVATE_KEY_PATH` 指定。使用临时密钥进行本机回归可运行 `python3 scripts/check-signatures.py`。

`PORTSHUNT_RELEASES_API` 仅覆盖版本查询地址。更新清单和包仍来自配置的正式发行仓库，签名须与应用内公钥和目标版本匹配。

## 内置内核

所有平台只分发 [mihomo v1.19.35](https://github.com/MetaCubeX/mihomo/tree/v1.19.35)。macOS 安装版的普通代理直接运行 `Contents/Helpers/mihomo`。临时 TUN 会话、Windows 和 Linux 安装版从内置归档提取内核并核对 SHA-256。目标平台、版本和上游归档摘要见 [scripts/cores.json](scripts/cores.json)。

请查看 [mihomo 的 GPL-3.0 许可](resources/cores/mihomo-LICENSE.txt) 与 [第三方组件说明](THIRD_PARTY_NOTICES.md)。修改或重新分发内核时，请核对对应源码和许可证义务。
