# Yunlume Proxy

Yunlume Proxy 是一款独立的 Rust 桌面应用，用于把代理节点整理成独立的本地端口，方便指纹浏览器、自动化工具和其他应用分别配置连接。

当前 macOS Apple Silicon 版本内置 mihomo 与 Xray 内核。应用代码、构建配置和 Git 仓库历史均独立维护。项目只复用这两个代理内核的发行程序，并在 `THIRD_PARTY_NOTICES.md` 与 `resources/cores/` 中保留对应许可信息。

[下载 macOS 预览版](https://github.com/JumeiSama/PortWeaver-Rust/releases/tag/v0.3.0-preview.1) · [配置指南](https://jumeisama.github.io/PortWeaver-Rust/)

v0.3.0-preview.1 适用于 Apple Silicon Mac。本次预览包使用本地临时签名，尚未通过 Apple 公证，macOS 可能阻止打开。已有 Rust 版的用户请先退出旧应用。保留原应用标识和数据目录，首次升级默认关闭定时任务和后台驻留。

![控制台与模拟流量示例](docs/assets/dashboard.png)

## 本次新增

- 从 macOS 菜单栏打开主窗口、启停服务、测试节点延迟、关闭系统代理或退出。可在应用设置开启「关闭窗口后留在菜单栏」。
- 在「规则分流」按顺序添加精确域名、域名后缀及 IPv4 / IPv6 网段。可选直连、拒绝和原节点，第一条命中即生效。IP 网段仅匹配 IP，不额外解析域名。规则作用于所有端口，未命中则走原节点。保存后重启服务。
- 控制台显示本次运行累计上传和下载流量以及最近 60 次采样的曲线。服务重启后计数归零。
- 在「应用设置」配置每 15 分钟至 24 小时刷新订阅、每 5 分钟至 3 小时自动测延迟。定时任务在应用运行期间生效。自动测速在启用后首次启动服务时即执行，最多并发 6 个请求。目标是 Google 204，因此结果也会受到分流规则和目标可达性影响。
- 点击星标收藏节点，收藏项优先展示。刷新会保留同一订阅下名称、协议、服务器、远端端口一致的节点的启用状态、端口和收藏。变更正在使用的系统代理节点时会阻止更新并保留旧订阅。

## 功能

- 为启用的代理节点提供独立 HTTP 与 SOCKS5 本地端口。
- 导入 Clash YAML、V2Ray 分享链接与 Base64 订阅内容。
- 同时管理多个订阅，并自由组合其中的节点。
- 在「订阅管理」点「重命名」，为导入时未填写名称的订阅补上名字，或修改已有名称。无需重新下载，改名会同步到节点列表和系统代理选择器。
- 在控制台为 macOS 选择一个系统代理节点，同时保留其他节点的独立端口。
- 内置 mihomo 与 Xray，无需自行安装或选择内核路径。
- 检查 GitHub 稳定版 Release 是否有更新，并打开对应下载页面。
- 支持白色、黑色、绿色主题，或跟随系统外观自动切换黑白主题。
- 连接测试显示失败原因，帮助定位节点、网络或本地端口问题。

目前随附的内核面向 `darwin-arm64`，所以可运行内置代理内核的正式构建目标是 Apple Silicon Mac。其他操作系统和 Intel Mac 尚未随包提供对应内核。

## 从 0.1.0 升级

从 0.2.0 起应用显示为 Yunlume Proxy。请先退出旧版，再将新应用拖进「应用程序」。新版继续使用原有的应用标识、数据目录和更新地址，已有 Rust 版的订阅、端口分配和主题会保留。请勿同时运行两个版本。

## 系统代理

1. 在「代理节点」启用要使用的节点，分配本地端口并启动服务。
2. 在「控制台 → 系统代理」选择正在监听的节点，点「开启系统代理」。如果 macOS 要求授权，请在系统弹窗中操作。
3. 更换出口时选择另一节点再点「切换节点」。原来的独立端口仍然可以单独使用。停用或删除系统正在使用的节点前，请先切换或关闭系统代理。

系统代理默认关闭。开启时只修改当前默认网络服务的 HTTP、HTTPS 和 SOCKS 设置，暂时关闭自动代理配置和自动发现，保留原有例外并排除本机地址。只有遵循 macOS 代理设置的应用会使用该出口。网络切换后，控制台会提醒先关闭旧网络的系统代理，再在新网络开启。

关闭系统代理、停止服务、正常退出或检测到内核退出时，应用会尝试恢复原设置，保留其他程序改写的协议配置。若强制退出或断电，下次打开会尝试恢复。若恢复失败，可在控制台重试，或到「系统设置 → 网络 → 当前网络 → 详细信息 → 代理」核对设置。

## 本机开发

需要安装 Rust stable、Xcode Command Line Tools，以及 Tauri 2 CLI。首次编译时 Cargo 会下载 Rust 依赖。

```sh
cargo install tauri-cli
cargo check
cargo test
cargo tauri dev
```

## 构建 macOS 安装包

在 Apple Silicon Mac 上运行 `python3 scripts/package-macos.py`。此脚本校验内核清单，把内核放入 `Contents/Helpers`，逐层签名，生成并验证 DMG 及其 SHA-256 文件。输出位于 `target/release/bundle/dmg/`。

正式分发时，安装带私钥的 Developer ID Application 证书，用 `xcrun notarytool store-credentials Yunlume` 在本机钥匙串保存公证配置，再运行以下命令，将证书名称替换为本机实际名称。

```sh
python3 scripts/package-macos.py --identity 'Developer ID Application: NAME (TEAMID)' --profile Yunlume
```

正式模式等待 Apple 接受公证后附加并验证票据，检查磁盘镜像。不要将证书、专用密码或私钥提交到仓库。

## 版本更新检查

稳定版通过 GitHub Releases 查询最新正式版。预览版同时检查预发布和正式版本，按语义版本排序并过滤草稿。检查只负责提示并提供下载页面。发布时使用对应的版本标签，如 `v0.3.0-preview.1`。

若发行仓库需要迁移，设置环境变量 `PORTWEAVER_RELEASES_API` 可覆盖 Releases API 地址。构建完成后，这个地址会从进程环境读取，适用于为指定发行渠道配置独立更新源。

## 内置内核

通过脚本打包的安装版直接运行应用包中的辅助程序。默认本地开发构建则在首次启动服务时解压内核并核对 SHA-256。`resources/cores/manifest.json` 记录目标架构、版本与摘要。

- mihomo：GPL-3.0，许可证见 `resources/cores/mihomo-LICENSE.txt`
- Xray-core：MPL-2.0，许可证见 `resources/cores/xray-LICENSE.txt`

代理内核有各自的上游维护者、版本和许可要求。修改或重新分发内核时，请同时核对其对应源代码与许可证义务。
