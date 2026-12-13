# Yunlume Proxy

Yunlume Proxy 是一款独立的 Rust 桌面应用，用于把代理节点整理成独立的本地端口，方便指纹浏览器、自动化工具和其他应用分别配置连接。

macOS Apple Silicon 和 Windows x64 版本均内置 mihomo 与 Xray 内核。应用代码、构建配置和 Git 仓库历史均独立维护。项目只复用这两个代理内核的发行程序，并在 `THIRD_PARTY_NOTICES.md` 与 `resources/cores/` 中保留对应许可信息。

[下载 Windows 和 macOS 预览版](https://github.com/JumeiSama/PortWeaver-Rust/releases/tag/v0.4.0-preview.1) · [配置指南](https://jumeisama.github.io/PortWeaver-Rust/)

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

在「分流端口 → 全部节点」选择来源，点开节点开关或勾选后点击「加入端口」。可在「已选节点」复制地址、测试延迟或移出。移出会释放端口并保留节点。运行中增减端口会重载端口服务，现有端口连接可能短暂中断。仅切换系统代理时不会重启固定端口。

![固定端口](docs/assets/ports.png)

## 订阅管理

- 订阅卡片读取服务商的 `Subscription-Userinfo` 响应头，用上传与下载之和计算已用量。剩余量最低显示为 0。未提供的字段显示「未提供」，用量随刷新更新。
- 可重命名、刷新订阅或定时更新。按来源、名称、协议、服务器及远端端口匹配旧节点，以保留启用状态、端口和收藏。
- 控制台的速度与累计流量仅来自本次运行的分流端口，重启后归零。订阅用量来自服务商，可能包含其他设备的使用量。

## 功能

- 为启用的代理节点提供独立 HTTP 与 SOCKS5 本地端口。
- 导入 Clash YAML、V2Ray 分享链接与 Base64 订阅内容。
- 同时管理多个订阅，并自由组合其中的节点。
- 在「订阅管理」点「重命名」，为导入时未填写名称的订阅补上名字，或修改已有名称。无需重新下载，改名会同步到节点列表和系统代理选择器。
- 支持自动测速、定时刷新、菜单栏或托盘驻留。Windows 使用可拖拽的自绘标题栏，可最小化、最大化或还原、全屏和关闭。F11 可切换全屏。
- 内置 mihomo 与 Xray，无需自行安装或选择内核路径。
- 检查 GitHub 稳定版 Release 是否有更新，并打开对应下载页面。
- 支持白色、黑色、绿色主题，或跟随系统外观自动切换黑白主题。
- 连接测试显示失败原因，帮助定位节点、网络或本地端口问题。

## 系统代理

1. 在「系统代理」选择来源，展开代理组后选择节点或其他组。支持 `select`、`url-test`、`fallback`、`load-balance` 等内联分组。各订阅独立保存手动选择。只有节点列表时会创建「默认出口」。
2. 在规则模式中，按顺序匹配系统自定义规则、订阅内联规则，未命中时使用默认出口。全局模式只使用默认出口。直连模式跳过所有代理组。未导入的规则或组会提示数量。当前不下载外置 `proxy-providers` 和 `rule-providers`，不解析依赖外部数据库的 GEOIP、GEOSITE 等规则。
3. 点击「开启系统代理」。仅使用系统网络设置的应用会受影响。macOS 修改当前网络服务，Windows 修改当前用户的 WinINet 代理。切换时先启动新线路，已有系统代理连接可能重新建立。关闭系统代理、退出或系统内核异常时尝试恢复原设置。异常关机后下次启动重试恢复。

![深色主题下展开的系统代理组](docs/assets/system.png)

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

正式分发时，安装带私钥的 Developer ID Application 证书，用 `xcrun notarytool store-credentials Yunlume` 在本机钥匙串保存公证配置，再运行以下命令，将证书名称替换为本机实际名称。

```sh
python3 scripts/package-macos.py --identity 'Developer ID Application: NAME (TEAMID)' --profile Yunlume
```

正式模式等待 Apple 接受公证后附加并验证票据，检查磁盘镜像。不要将证书、专用密码或私钥提交到仓库。

## 版本更新检查

稳定版通过 GitHub Releases 查询最新正式版。预览版同时检查预发布和正式版本，按语义版本排序并过滤草稿。检查只负责提示并提供下载页面。发布时使用对应的版本标签，如 `v0.4.0-preview.1`。

若发行仓库需要迁移，设置环境变量 `PORTWEAVER_RELEASES_API` 可覆盖 Releases API 地址。构建完成后，这个地址会从进程环境读取，适用于为指定发行渠道配置独立更新源。

## 内置内核

macOS 安装版直接运行应用包中的辅助程序。Windows 安装版及默认本地开发构建在首次启动服务时解压内核并核对 SHA-256。`resources/cores/manifest.json` 记录目标架构、版本与摘要。

- mihomo：GPL-3.0，许可证见 `resources/cores/mihomo-LICENSE.txt`
- Xray-core：MPL-2.0，许可证见 `resources/cores/xray-LICENSE.txt`

代理内核有各自的上游维护者、版本和许可要求。修改或重新分发内核时，请同时核对其对应源代码与许可证义务。
