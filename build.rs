fn main() {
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
        for lib in ["shell32", "gdi32", "user32"] {
            println!("cargo:rustc-link-lib={lib}");
        }
        cc::Build::new()
            .cpp(true)
            .std("c++14")
            .file("src/app_icon_windows.cpp")
            .compile("app_icon");
    }
    tauri_build::build();
}
