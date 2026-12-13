# PortWeaver

PortWeaver 是一款独立的 Rust 桌面应用，用于把代理节点整理成独立的本地端口，方便指纹浏览器、自动化工具和其他应用分别配置连接。

当前 macOS Apple Silicon 版本内置 mihomo 与 Xray 内核。应用代码、构建配置和 Git 仓库历史均独立维护。项目只复用这两个代理内核的发行程序，并在 `THIRD_PARTY_NOTICES.md` 与 `resources/cores/` 中保留对应许可信息。

## 功能

- 为启用的代理节点提供独立 HTTP 与 SOCKS5 本地端口。
- 导入 Clash YAML、V2Ray 分享链接与 Base64 订阅内容。
- 同时管理多个订阅，并自由组合其中的节点。
- 内置 mihomo 与 Xray，无需自行安装或选择内核路径。
- 检查 GitHub 稳定版 Release 是否有更新，并打开对应下载页面。
- 支持白色、黑色、绿色主题，或跟随系统外观自动切换黑白主题。
- 连接测试显示失败原因，帮助定位节点、网络或本地端口问题。

目前随附的内核面向 `darwin-arm64`，所以可运行内置代理内核的正式构建目标是 Apple Silicon Mac。其他操作系统和 Intel Mac 尚未随包提供对应内核。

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

应用访问 `JumeiSama/PortWeaver-Rust` 的 GitHub Releases API 查询最新稳定版本。发布版本时，Release 标签使用语义版本格式，例如 `v0.1.0`。检查功能只负责发现新版本并打开下载页面，不会自动替用户安装更新。

若发行仓库需要迁移，设置环境变量 `PORTWEAVER_RELEASES_API` 可覆盖 Releases API 地址。构建完成后，这个地址会从进程环境读取，适用于为指定发行渠道配置独立更新源。

## 内置内核

内核压缩文件在编译时嵌入应用。首次启动代理服务时，程序会解压到应用数据目录、核对 SHA-256，再赋予执行权限。`resources/cores/manifest.json` 记录目标架构、版本与摘要。

- mihomo：GPL-3.0，许可证见 `resources/cores/mihomo-LICENSE.txt`
- Xray-core：MPL-2.0，许可证见 `resources/cores/xray-LICENSE.txt`

代理内核有各自的上游维护者、版本和许可要求。修改或重新分发内核时，请同时核对其对应源代码与许可证义务。
