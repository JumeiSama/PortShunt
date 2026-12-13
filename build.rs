fn main() {
    // Tauri 生成平台资源索引和应用清单，保证调试版与正式安装包使用同一套窗口配置。
    tauri_build::build();
}
