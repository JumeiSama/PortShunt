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
    tauri_build::build();
}
