# PortShunt

PortShunt 是一款独立的 Rust 桌面应用，用于把代理节点整理成独立的本地端口，方便指纹浏览器、自动化工具和其他应用分别配置连接。

macOS Apple Silicon 和 Windows x64 版本均内置 mihomo 与 Xray 内核。应用代码、构建配置和 Git 仓库历史均独立维护。项目只复用这两个代理内核的发行程序，并在 `THIRD_PARTY_NOTICES.md` 与 `resources/cores/` 中保留对应许可信息。

[下载 Windows 和 macOS 最新正式版](https://github.com/JumeiSama/PortShunt/releases/latest) · [配置指南](https://jumeisama.github.io/PortShunt/) · [Clash 配置兼容性与功能对照](COMPATIBILITY.md)

Windows x64 请选择 `windows_x64_setup.exe`，Apple Silicon Mac 请选择 `arm64_adhoc.dmg`。Windows 包未使用发布者证书签名，Mac 包使用本地临时签名，尚未通过 Apple 公证。

使用 0.6.5 的用户可到「应用设置 → 软件更新」检查更新。从 0.6.3 或更早版本升级，请先退出旧版，手动安装 0.6.6。已有订阅、主题和已启用节点的端口会保留。首次升级后可到「订阅管理」刷新已有订阅，以获取代理组及用量。原有自定义规则迁移到「系统规则」，供系统代理和 TUN 的规则模式使用。

![PortShunt 0.6.6 仪表盘与示例数据](docs/assets/dashboard.png?v=anonymous-066)

[**0.6.6 正式版**](https://github.com/JumeiSama/PortShunt/releases/tag/v0.6.6) 支持免登录检测流媒体与 AI 服务，修复大型页面标题被截断造成的误判，并显示每项结果的判断依据。界面截图使用 0.6.6 的真实前端与隔离示例数据。

## 仪表盘与网络诊断

- 仪表盘顶部的「流量范围」同时切换速度、累计和总用量。Mac 读到网卡后默认显示「Mac 网卡」，也能切换为「全部代理」「系统 / TUN」或「多端口」。系统代理与 TUN 共用一个内核，只计一次。切换节点或重启内核保留本次运行已采集的用量，完全退出应用后清零。
- 点击准星图标，只展开当前节点所在的组。大组可以单独滚动。规则模式按订阅中第一条有效的 `MATCH` 或 `FINAL` 定位兜底线路，实际请求可能匹配其他规则，可在「实时连接」核对。负载均衡没有唯一出口时会定位到组。
- 系统代理页支持单节点、整组、全部节点和搜索结果测速。默认使用 `https://www.gstatic.com/generate_204`，也可改为公开的 HTTP 或 HTTPS 网址。地址含查询参数时仅在本次会话使用。测试通过独立临时内核执行，关闭系统代理时也能测。
- 手动测速默认采用「统一延迟」，优先取第二次请求的耗时。「首次请求」包含建立连接和握手时间。对比不同客户端时，请选择同一节点、相同地址和相同计时方式。切换方式、网址或来源会清空旧结果。「应用设置」里的统一延迟选项单独控制自动选路的健康检查。
- 仪表盘默认自动检测所选入口的出口 IP。可选系统入口、已监听的固定端口，或在未开启系统代理和 TUN 时选择本机网络。线路切换后会重新检测，仪表盘可见时每五分钟更新，失败后约一分钟重试。可在「应用设置 → 定时任务」关闭自动检测，或点击刷新图标手动检查。
- 「IP 纯净度」通过所选入口访问 icanhazip.com 和 ident.me，按 IPv4、IPv6 地址独立评估，展示有数据的最低分。鼠标悬停可查看地址与来源。参考 [IPQuality](https://github.com/xykt/IPQuality) 多来源交叉验证的思路，分数是 PortShunt 的估算，越高表示已知风险越少。已关闭的入口不会回退到本机直连。
- 纯净度是本地经验分，不代表历史信誉概率。证据上限 90 分，Spamhaus DROP 命中扣 55、Blocklist.de 近期记录扣 30；同一 IP 的 Tor、代理/VPN、数据中心标记分别扣 45、35、20，重叠时只计最高项。少于两项来源、或信息不完整且无明确风险时不评分。
- 「流媒体与 AI 检测」与评分共用所选入口，参考 [IPQuality](https://github.com/xykt/ipquality) 的公开页面检测思路，独立实现 Netflix、Disney+、YouTube Premium、ChatGPT、Claude、Gemini 的免登录检查。读取公开页面标题、元信息及明确的地区限制；遇到同站或已知官方登录跳转时停止，和已识别的公开登录页一样显示「入口可达」，不要求输入账号，也不携带 Cookie 或登录令牌。每项最多请求 4 次，页面最多读取 3 MiB，每项总时限 12 秒。
- 检测结果区分「入口可达」「片目可见」「订阅页可见」「地区限制」「检测受阻」和「无法确认」等状态。鼠标悬停可查看依据，屏幕阅读器也可读取；地区代码仅来自页面，不作为解锁证明。可达不代表会员权益、实际播放或 AI 对话一定可用，遇到站点验证不报成功。仪表盘自动检查间隔为 IP 5 分钟、服务 30 分钟；可在设置关闭。
- 「Mac 网卡」按本次运行期间 en 系列接口收发的字节计量，包括直连、局域网和协议开销，排除回环与 utun，不与代理计数相加。应用排行仅统计代理内核计量的流量，无法归属的字节列为「未识别」。每 500 毫秒采样，速率按最近 5 秒均值显示，图表保留最近 60 个读数。
- PortShunt 在本机匹配 [DROP 原始网段名单](https://www.spamhaus.org/blocklists/do-not-route-or-peer/)，有本地 IP-ASN 数据库时显示 ASN 与机构。名单按需缓存 24 小时，更新失败后至少间隔一小时重试；超过 72 小时或缺失时显示未知。未命中只表示不在这份名单内，无法证明 IP 没有滥用历史。
- 已知地址时选择「离线查询」，输入公网 IP 并点击「本地查询」。可复用本机缓存或选择同地址族的 [drop_v4.json](https://www.spamhaus.org/drop/drop_v4.json) / [drop_v6.json](https://www.spamhaus.org/drop/drop_v6.json) 原始文件。手选文件不覆盖自动更新缓存，离线查询不会将输入的地址或名单发送到外部。

## 三种网络入口

| | 多端口代理 | 系统代理 | TUN 虚拟网卡 |
| --- | --- | --- | --- |
| 适合的应用 | 能指定 HTTP 或 SOCKS5 地址 | 遵循系统代理设置 | 通过虚拟网卡路由的应用 |
| 选择范围 | 可以跨订阅挑选多个节点 | 选择一个订阅或手动来源 | 与系统代理共用来源和代理组 |
| 出口 | 每个端口固定使用一个节点 | 规则、全局或直连 | 与系统代理共用模式和规则 |
| 启停 | 侧栏「多端口代理」开关 | 侧栏「系统代理」开关 | 「系统代理」或托盘菜单，开启时需授权 |

## 多端口代理

「多端口代理 → 全部节点」按订阅分组，手动导入的节点单列。有多个来源时默认收起，搜索会展开匹配的组。表头只勾选已展开的节点，组头勾选本组内符合筛选的节点。可以跨订阅勾选后点击「加入端口」，也可以直接打开单个节点的开关。可在「已选节点」点击端口号修改固定端口、复制地址、测试延迟或移出。手动导入的节点可修改名称、主机和远端端口。移出会释放端口并保留节点。运行中增减端口会重载端口服务，现有端口连接可能短暂中断。仅切换系统代理时不会重启固定端口。

![按订阅分组与跨组勾选](docs/assets/ports.png?v=anonymous-066)

## 订阅管理

- 订阅卡片读取服务商的 `Subscription-Userinfo` 响应头，用上传与下载之和计算已用量。剩余量最低显示为 0。未提供的字段显示「未提供」，用量随刷新更新。
- 可重命名、更换订阅链接、刷新订阅或定时更新。新地址下载或解析失败时保留旧配置。按来源、名称、协议、服务器及远端端口匹配旧节点，以保留启用状态、端口和收藏。
- 仪表盘的流量统计来自本机运行中的内核。订阅用量来自服务商，可能包含其他设备的使用量。

## 功能

- 为启用的代理节点提供独立 HTTP 与 SOCKS5 本地端口。
- 导入 Clash YAML、V2Ray 分享链接与 Base64 订阅内容。
- 同时管理多个订阅，并自由组合其中的节点。
- 在「订阅管理」点「重命名」，为导入时未填写名称的订阅补上名字，或修改已有名称。无需重新下载，改名会同步到节点列表和系统代理选择器。
- 支持自动测速、定时刷新、菜单栏或托盘驻留。Windows 使用可拖拽的自绘标题栏，可最小化、最大化或还原、全屏和关闭。F11 可切换全屏。
- 内置 mihomo 与 Xray，无需自行安装或选择内核路径。
- 从 0.6.5 起，应用支持自动下载并校验后续更新，经确认后安装并重启。可在「应用设置 → 软件更新」关闭自动更新，或手动检查。
- 支持白色、黑色、绿色主题，或跟随系统外观自动切换黑白主题。
- 连接测试显示失败原因，帮助定位节点、网络或本地端口问题。

## 系统代理

1. 在「系统代理」选择来源，展开代理组后选择节点或其他组。支持 `select`、`url-test`、`fallback`、`load-balance` 等内联分组。各订阅独立保存手动选择。订阅有代理组时只列出这些组，只有节点时显示「全部节点」。
2. 在规则模式中，按顺序匹配系统自定义规则、当前订阅的规则覆写、订阅原始规则，没有 MATCH 时使用兜底出口。全局模式可在上方选择全局出口。直连模式跳过所有代理组。未导入的规则或组会提示数量。支持外置 `proxy-providers`、`rule-providers`、`use`、筛选、重命名、HTTP / inline / file 集合、YAML / text / MRS 规则、RULE-SET、GEOIP、GEOSITE、IP-ASN，以及按 SHA-256 校验和缓存回退。
3. 系统代理的资源更新与固定端口的节点选择互不影响。多端口代理只为「已选节点」分配端口，代理组由系统代理独立管理。
4. 在「订阅管理 → 资源与检查」可单项或批量更新集合、刷新地理数据库，点击「检查配置」可在不开启系统代理的情况下运行 mihomo 配置检查，在「实时连接」查看命中的规则、线路、请求流量并断开连接。
5. 打开侧栏下方的「系统代理」开关。仅使用系统网络设置的应用会受影响。macOS 修改当前网络服务，Windows 修改当前用户的 WinINet 代理。切换时先启动新线路，已有系统代理连接可能重新建立。关闭系统代理、退出或系统内核异常时尝试恢复原设置。异常关机后下次启动重试恢复。

## TUN 虚拟网卡

在「系统代理」选择订阅和模式，点击「开启 TUN」后完成 macOS 管理员授权或 Windows UAC 确认。等到界面显示虚拟网卡和当前物理接口，在「实时连接」核对新请求的命中规则与出口。无需先打开系统代理，也可以同时开启三种入口。

切换代理组无需再次授权。启停 TUN 时，正在运行的固定端口会短暂重连，保留节点和端口号。程序每 20 秒检查路由。如果切换 Wi-Fi 或有线网络后出现「需检查」，请关闭并重新开启 TUN。更改 IPv6 设置前也要先关闭 TUN。

关闭系统代理不会关闭 TUN。macOS 的系统代理和 TUN 分别申请权限：系统代理复用当前授权句柄，关闭 TUN 会撤销网卡和路由、保留当前进程中的授权会话。系统授权过期、IPv6 设置变更或应用完全退出后可能再次提示。应用不保存密码，不安装常驻特权服务。详见 [TUN 设置与恢复指南](https://jumeisama.github.io/PortShunt/tun/)。

![Windows 示例，系统代理关闭，TUN 和两个固定端口同时运行](docs/assets/system.png?v=anonymous-066)

## 外部集合和地理规则

在「订阅管理」导入远程订阅或本地 YAML。使用 `type: file` 时，同时选择同名的集合附件。配置可以只列出 `proxy-providers`，代理组通过 `use` 选择集合。应用按订阅声明顺序合并同名节点。远程集合按各自的 `interval` 刷新，最小周期 60 秒。更新失败且有可用缓存时，界面会标记回退状态。

系统代理使用 `GEOIP`、`GEOSITE` 或 `IP-ASN` 时，首次下载相应数据库并校验 SHA-256。「应用设置」可以打开每日更新，也可以在「订阅管理 → 资源与检查」逐个下载。详见[配置示例与排错](https://jumeisama.github.io/PortShunt/providers/)。

![代理集合、规则集和地理库](docs/assets/resources.png?v=anonymous-066)

## 网络与备份

- 在「应用设置」选择登录启动、系统代理守卫、DNS、IPv6、TCP 并发、统一延迟和域名嗅探。登录启动只打开应用。守卫只在当前网络恢复到启用前的设置时重新应用，不抢占其他软件设置的代理。
- 在「应用设置 → 加密备份与恢复」用至少 10 个字符的口令生成 `.psbackup` 文件，也可以通过 HTTPS WebDAV 上传和取回。备份使用 PBKDF2-HMAC-SHA256 和 AES-256-GCM，包含订阅、节点、端口、偏好和集合附件。WebDAV 凭据不写入备份。加密文件上限为 64 MiB。
- 恢复前需停止多端口代理，关闭系统代理和 TUN。应用会用本次口令在数据目录保存 `before-restore-*.psbackup`。地理库优先使用本机缓存，缺少时按需下载。备份不自动开启代理，不同步系统网络恢复记录或登录启动项。

## 本机开发

macOS 需要 Rust stable、Xcode Command Line Tools 和 Tauri 2 CLI。Windows 请先完成下方的内核准备步骤。首次编译时 Cargo 会下载 Rust 依赖。

```sh
cargo install tauri-cli
cargo check
cargo test
cargo tauri dev
```

## 构建 Windows x64 安装包

使用 Windows x64、Rust stable MSVC、Visual Studio C++ 构建工具、WebView2、Python 3 和 Node.js。准备脚本下载并校验固定版本的 Windows 内核。构建后安装包内置两个内核。

```powershell
python scripts/prepare-windows.py
cargo test --locked
npx --yes @tauri-apps/cli@2 build --ci --bundles nsis -- --locked
```

## 构建 macOS 安装包

在 Apple Silicon Mac 上运行 `python3 scripts/package-macos.py`。此脚本校验内核清单，把内核放入 `Contents/Helpers`，逐层签名，生成并验证 DMG 及其 SHA-256 文件。输出位于 `target/release/bundle/dmg/`。

正式分发时，安装带私钥的 Developer ID Application 证书，用 `xcrun notarytool store-credentials PortShunt` 在本机钥匙串保存公证配置，再运行以下命令，将证书名称替换为本机实际名称。

```sh
python3 scripts/package-macos.py --identity 'Developer ID Application: NAME (TEAMID)' --profile PortShunt
```

正式模式等待 Apple 接受公证后附加并验证票据，检查磁盘镜像。不要将证书、专用密码或私钥提交到仓库。

## 版本更新检查

稳定版检查 GitHub Releases。设置中的自动更新可关闭；开启后在启动时及每 6 小时检查，下载并验证版本签名后询问是否安装。选择稍后可在本次运行的设置页继续安装。发行时用 `node scripts/sign-update.mjs <macOS 更新归档> <Windows 安装程序>` 签名，向同一个版本的 Release 上传所提供的包和 dist 下的 latest.json。密钥留在构建机或由 TAURI_SIGNING_PRIVATE_KEY_PATH 指定。

`PORTSHUNT_RELEASES_API` 仅覆盖版本查询地址。更新清单和包仍来自配置的正式发行仓库，签名须与应用内公钥和目标版本匹配。

## 内置内核

macOS 安装版的普通代理直接运行应用包中的辅助程序。两端的临时 TUN 会话均从内置归档提取并校验 mihomo。Windows 安装版及默认本地开发构建在首次启动服务时解压内核并核对 SHA-256。`resources/cores/manifest.json` 记录目标架构、版本与摘要。

- mihomo：GPL-3.0，许可证见 `resources/cores/mihomo-LICENSE.txt`
- Xray-core：MPL-2.0，许可证见 `resources/cores/xray-LICENSE.txt`

代理内核有各自的上游维护者、版本和许可要求。修改或重新分发内核时，请同时核对其对应源代码与许可证义务。
