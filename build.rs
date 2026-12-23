fn main() {
    // 读取 Cargo 的目标平台，不能根据运行 build.rs 的宿主机猜测。若忘记准备
    // 对应的单个内核，编译即失败，避免用户启用代理时才发现架构不匹配。
    let os = match std::env::var("CARGO_CFG_TARGET_OS").unwrap().as_str() {
        "macos" => "darwin",
        "windows" => "windows",
        "linux" => "linux",
        other => panic!("不支持的目标操作系统 {other}"),
    };
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        // 先检查目标系统，避免旧构建目录里残留的内核让已停发的 macOS 架构重新通过。
        "x86_64" if os == "darwin" => panic!("macOS 仅支持 Apple Silicon (arm64)"),
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => panic!("不支持的目标架构 {other}"),
    };
    let target = format!("{os}-{arch}");
    let mut path = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("resources/cores");
    if target != "darwin-arm64" {
        path.push(&target);
    }
    for file in ["manifest.json", "mihomo.gz"] {
        let file = path.join(file);
        assert!(
            file.is_file(),
            "请先运行 python3 scripts/prepare-core.py {target}"
        );
        println!("cargo:rerun-if-changed={}", file.display());
    }
    println!("cargo:rustc-env=PORTSHUNT_CORE_DIR={}", path.display());

    // Tauri 生成平台资源索引和应用清单，保证调试版与正式安装包使用同一套窗口配置。
    #[cfg(target_os = "macos")]
    {
        // 用目标 SDK 编译 libproc 桥接，避免在 Rust 中手写依赖系统版本的结构偏移。
        println!("cargo:rerun-if-changed=src/socket_owner_macos.cpp");
        println!("cargo:rerun-if-changed=src/network_peer_macos.cpp");
        cc::Build::new()
            .cpp(true)
            .std("c++14")
            .file("src/socket_owner_macos.cpp")
            .file("src/network_peer_macos.cpp")
            .compile("socket_owner");
    }
    #[cfg(target_os = "macos")]
    {
        println!("cargo:rerun-if-changed=src/app_icon_macos.mm");
        println!("cargo:rerun-if-changed=src/status_badges_macos.mm");
        println!("cargo:rustc-link-lib=framework=AppKit");
        cc::Build::new()
            .cpp(true)
            .std("c++14")
            .flag("-fobjc-arc")
            .file("src/app_icon_macos.mm")
            .file("src/status_badges_macos.mm")
            .compile("app_icon");
    }
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=src/app_icon_windows.cpp");
        println!("cargo:rerun-if-changed=src/tun_windows.cpp");
        for lib in ["shell32", "gdi32", "user32", "iphlpapi", "ole32"] {
            println!("cargo:rustc-link-lib={lib}");
        }
        cc::Build::new()
            .cpp(true)
            .std("c++14")
            .flag_if_supported("/utf-8")
            .file("src/app_icon_windows.cpp")
            .file("src/tun_windows.cpp")
            .compile("app_icon");
    }
    tauri_build::build();
}
