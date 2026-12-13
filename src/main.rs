mod api;
mod core;
mod parser;
mod state;
mod update;

use api::{AppContext, bind_local_server, router};
use core::CoreManager;
use state::StateStore;
use tauri::Manager;

fn main() {
    let store = StateStore::load();
    // 一个新进程不继承磁盘里的运行状态，防止崩溃重启后界面误报代理仍在运行。
    store.data.write().expect("state lock poisoned").running = false;
    let cores = CoreManager::new(store.clone());
    let (listener, address) = bind_local_server().expect("无法启动 PortWeaver 本地接口");
    let context = AppContext {
        store: store.clone(),
        cores: cores.clone(),
    };
    let api_router = router(context.clone());
    let url = format!("http://{address}");

    let app = tauri::Builder::default()
        .setup(move |app| {
            app.manage(context.clone());
            let api_router = api_router.clone();
            tauri::async_runtime::spawn(async move {
                // 在 Tauri 异步运行时内部接管标准监听器，避免在窗口线程上访问 Tokio 句柄。
                let listener = match tokio::net::TcpListener::from_std(listener) {
                    Ok(listener) => listener,
                    Err(error) => {
                        eprintln!("无法创建 PortWeaver 本地接口：{error}");
                        return;
                    }
                };
                if let Err(error) = axum::serve(listener, api_router).await {
                    eprintln!("PortWeaver API stopped: {error}");
                }
            });
            // Rust API 与静态界面由同一回环服务提供，因此前端请求不需要跨域桥接或远程页面权限。
            tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::External(url.parse().expect("local URL is valid")),
            )
            .title("PortWeaver")
            .inner_size(1280.0, 840.0)
            .min_inner_size(920.0, 640.0)
            .resizable(true)
            .build()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("构建 PortWeaver 桌面窗口失败");

    app.run(move |_handle, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            cores.stop();
        }
    });
}
