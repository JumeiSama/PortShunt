# Yunlume Proxy

Yunlume Proxy 是一款独立的 Rust 桌面应用，用于把代理节点整理成独立的本地端口，方便指纹浏览器、自动化工具和其他应用分别配置连接。

当前 macOS Apple Silicon 版本内置 mihomo 与 Xray 内核。应用代码、构建配置和 Git 仓库历史均独立维护。项目只复用这两个代理内核的发行程序，并在 `THIRD_PARTY_NOTICES.md` 与 `resources/cores/` 中保留对应许可信息。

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

在 Apple Silicon Mac 上运行以下命令。Tauri 会生成 `.app` 与 `.dmg` 安装包。

```sh
rustup target add aarch64-apple-darwin
cargo tauri build --target aarch64-apple-darwin --bundles app,dmg
```

打包产物位于 `target/aarch64-apple-darwin/release/bundle/`。正式分发时，应使用自己的 Apple Developer ID 完成签名和公证。

## 版本更新检查

应用访问 `JumeiSama/PortWeaver-Rust` 的 GitHub Releases API 查询最新稳定版本。发布版本时，Release 标签使用语义版本格式，例如 `v0.2.0`。检查功能只负责发现新版本并打开下载页面，不会自动替用户安装更新。

若发行仓库需要迁移，设置环境变量 `PORTWEAVER_RELEASES_API` 可覆盖 Releases API 地址。构建完成后，这个地址会从进程环境读取，适用于为指定发行渠道配置独立更新源。

## 内置内核

内核压缩文件在编译时嵌入应用。首次启动代理服务时，程序会解压到应用数据目录、核对 SHA-256，再赋予执行权限。`resources/cores/manifest.json` 记录目标架构、版本与摘要。

- mihomo：GPL-3.0，许可证见 `resources/cores/mihomo-LICENSE.txt`
- Xray-core：MPL-2.0，许可证见 `resources/cores/xray-LICENSE.txt`

代理内核有各自的上游维护者、版本和许可要求。修改或重新分发内核时，请同时核对其对应源代码与许可证义务。
