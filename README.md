# PortShunt

PortShunt 是一款独立的 Rust 桌面应用，用于把代理节点整理成独立的本地端口，方便指纹浏览器、自动化工具和其他应用分别配置连接。

macOS Apple Silicon 和 Windows x64 版本均内置 mihomo 与 Xray 内核。应用代码、构建配置和 Git 仓库历史均独立维护。项目只复用这两个代理内核的发行程序，并在 `THIRD_PARTY_NOTICES.md` 与 `resources/cores/` 中保留对应许可信息。

[下载 Windows 和 macOS 预览版](https://github.com/JumeiSama/PortShunt/releases/tag/v0.5.0-preview.1) · [配置指南](https://jumeisama.github.io/PortShunt/) · [Clash 配置兼容性与功能对照](COMPATIBILITY.md)

Windows x64 请选择 `windows_x64_setup.exe`，Apple Silicon Mac 请选择 `arm64_adhoc.dmg`。Windows 包未使用发布者证书签名，Mac 包使用本地临时签名，尚未通过 Apple 公证。

升级时先退出旧版。保留已有订阅、主题和已启用节点的端口，回收未选节点的旧端口。首次升级后请到「订阅管理」刷新已有订阅，以获取代理组及用量。原有自定义规则迁移到「系统规则」，只影响系统代理的规则模式。

![控制台与示例数据](docs/assets/dashboard.png)

## 两套独立的入口

| | 系统代理 | 分流端口 |
| --- | --- | --- |
| 选择范围 | 选择一个订阅或手动导入的来源 | 可同时使用多个订阅的节点 |
| 出口 | 规则、全局或直连，可使用代理组 | 每个端口固定直达一个节点 |
| 启停 | 在「系统代理」单独开关 | 顶栏「启动端口」「停止端口」 |

## 分流端口

在「分流端口 → 全部节点」选择来源，点开节点开关或勾选后点击「加入端口」。可在「已选节点」点击端口号修改固定端口、复制地址、测试延迟或移出。手动导入的节点可修改名称、主机和远端端口。移出会释放端口并保留节点。运行中增减端口会重载端口服务，现有端口连接可能短暂中断。仅切换系统代理时不会重启固定端口。

![固定端口](docs/assets/ports.png)

## 订阅管理

- 订阅卡片读取服务商的 `Subscription-Userinfo` 响应头，用上传与下载之和计算已用量。剩余量最低显示为 0。未提供的字段显示「未提供」，用量随刷新更新。
- 可重命名、更换订阅链接、刷新订阅或定时更新。新地址下载或解析失败时保留旧配置。按来源、名称、协议、服务器及远端端口匹配旧节点，以保留启用状态、端口和收藏。
- 控制台的速度与累计流量仅来自本次运行的分流端口，重启后归零。订阅用量来自服务商，可能包含其他设备的使用量。

## 功能

- 为启用的代理节点提供独立 HTTP 与 SOCKS5 本地端口。
- 导入 Clash YAML、V2Ray 分享链接与 Base64 订阅内容。
- 同时管理多个订阅，并自由组合其中的节点。
- 在「订阅管理」点「重命名」，为导入时未填写名称的订阅补上名字，或修改已有名称。无需重新下载，改名会同步到节点列表和系统代理选择器。
- 支持自动测速、定时刷新、菜单栏或托盘驻留。Windows 使用可拖拽的自绘标题栏，可最小化、最大化或还原、全屏和关闭。F11 可切换全屏。
- 内置 mihomo 与 Xray，无需自行安装或选择内核路径。
- 预览版检查 GitHub 正式版与预览版，稳定版仅检查正式版，提供对应下载页面。
- 支持白色、黑色、绿色主题，或跟随系统外观自动切换黑白主题。
- 连接测试显示失败原因，帮助定位节点、网络或本地端口问题。

## 系统代理

1. 在「系统代理」选择来源，展开代理组后选择节点或其他组。支持 `select`、`url-test`、`fallback`、`load-balance` 等内联分组。各订阅独立保存手动选择。只有节点列表时会创建「默认出口」。
2. 在规则模式中，按顺序匹配系统自定义规则、当前订阅的规则覆写、订阅原始规则，未命中时使用默认出口。全局模式只使用默认出口。直连模式跳过所有代理组。未导入的规则或组会提示数量。支持外置 `proxy-providers`、`rule-providers`、`use`、筛选、重命名、HTTP / inline / file 集合、YAML / text / MRS 规则、RULE-SET、GEOIP、GEOSITE、IP-ASN，以及按 SHA-256 校验和缓存回退。
3. 系统代理的资源更新与固定端口的节点选择互不影响。分流端口只为「已选节点」分配端口，代理组由系统代理独立管理。
4. 在「订阅资源」可单项或批量更新集合、刷新地理数据库，点击「检查配置」可在不开启系统代理的情况下运行 mihomo 配置检查，在「实时连接」查看命中的规则、线路、请求流量并断开连接。
5. 点击「开启系统代理」。仅使用系统网络设置的应用会受影响。macOS 修改当前网络服务，Windows 修改当前用户的 WinINet 代理。切换时先启动新线路，已有系统代理连接可能重新建立。关闭系统代理、退出或系统内核异常时尝试恢复原设置。异常关机后下次启动重试恢复。

![深色主题下展开的系统代理组](docs/assets/system.png)

## 外部集合和地理规则

在「订阅管理」导入远程订阅或本地 YAML。使用 `type: file` 时，同时选择同名的集合附件。配置可以只列出 `proxy-providers`，代理组通过 `use` 选择集合。应用按订阅声明顺序合并同名节点。远程集合按各自的 `interval` 刷新，最小周期 60 秒。更新失败且有可用缓存时，界面会标记回退状态。

系统代理使用 `GEOIP`、`GEOSITE` 或 `IP-ASN` 时，首次下载相应数据库并校验 SHA-256。「应用设置」可以打开每日更新，也可以在「订阅资源」逐个下载。详见[配置示例与排错](https://jumeisama.github.io/PortShunt/providers/)。

![代理集合、规则集和地理库](docs/assets/resources.png)

## 网络与备份

- 在「应用设置」选择登录启动、系统代理守卫、DNS、IPv6、TCP 并发、统一延迟和域名嗅探。登录启动只打开应用。守卫只在当前网络恢复到启用前的设置时重新应用，不抢占其他软件设置的代理。
- 实验性 TUN 需要系统网络权限和相应驱动，应用不安装常驻特权服务。先停止固定端口并开启系统代理，在「系统代理」里手动启用。切换线路或规则前请关闭 TUN。
- 在「应用设置 → 加密备份与恢复」用至少 10 个字符的口令生成 `.psbackup` 文件，也可以通过 HTTPS WebDAV 上传和取回。备份使用 PBKDF2-HMAC-SHA256 和 AES-256-GCM，包含订阅、节点、端口、偏好和集合附件。WebDAV 凭据不写入备份。加密文件上限为 64 MiB。
- 恢复前需停止两种代理。应用会用本次口令在数据目录保存 `before-restore-*.psbackup`。地理库优先使用本机缓存，缺少时按需下载。备份不自动开启代理，不同步系统网络恢复记录或登录启动项。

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

稳定版通过 GitHub Releases 查询最新正式版。预览版同时检查预发布和正式版本，按语义版本排序并过滤草稿。检查只负责提示并提供下载页面。发布时使用对应的版本标签，如 `v0.5.0-preview.1`。

若发行仓库需要迁移，设置环境变量 `PORTSHUNT_RELEASES_API` 可覆盖 Releases API 地址。构建完成后，这个地址会从进程环境读取，适用于为指定发行渠道配置独立更新源。

## 内置内核

macOS 安装版直接运行应用包中的辅助程序。Windows 安装版及默认本地开发构建在首次启动服务时解压内核并核对 SHA-256。`resources/cores/manifest.json` 记录目标架构、版本与摘要。

- mihomo：GPL-3.0，许可证见 `resources/cores/mihomo-LICENSE.txt`
- Xray-core：MPL-2.0，许可证见 `resources/cores/xray-LICENSE.txt`

代理内核有各自的上游维护者、版本和许可要求。修改或重新分发内核时，请同时核对其对应源代码与许可证义务。
