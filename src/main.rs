#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod api;
mod core;
mod jobs;
mod parser;
mod routing;
mod state;
mod system_proxy;
mod traffic;
mod tray;
mod update;

use api::{AppContext, bind_local_server, router};
use core::CoreManager;
use state::StateStore;
use tauri::Manager;

fn main() {
    // 只有一个进程可以管理同一份恢复记录，避免第二个窗口误还原第一个窗口的系统代理。
    let directory = state::app_dir();
    std::fs::create_dir_all(&directory).expect("无法创建应用目录");
    let instance = std::fs::File::create(directory.join("instance.lock")).expect("无法创建运行锁");
    if instance.try_lock().is_err() {
        eprintln!("Yunlume Proxy 已在运行或无法锁定配置目录");
        return;
    }
    let store = StateStore::load();
    // 一个新进程不继承磁盘里的运行状态，防止崩溃重启后界面误报代理仍在运行。
    store.data.write().expect("state lock poisoned").running = false;
    let cores = CoreManager::new(store.clone());
    if let Err(e) = cores.set_system_proxy(None) {
        store.log(format!("[系统代理] 上次设置未能恢复：{e}"));
    }
    let (listener, address) = bind_local_server().expect("无法启动 Yunlume Proxy 本地接口");
    let context = AppContext {
        store: store.clone(),
        cores: cores.clone(),
    };
    let api_router = router(context.clone(), address);
    let url = format!("http://{address}");

    let app = tauri::Builder::default()
        .setup(move |app| {
            app.manage(context.clone());
            tray::install(app)?;
            #[cfg(unix)]
            tauri::async_runtime::spawn(traffic::sample(context.cores.clone()));
            tauri::async_runtime::spawn(api::schedule_refresh(context.clone()));
            tauri::async_runtime::spawn(jobs::schedule_tests(context.clone()));
            let api_router = api_router.clone();
            tauri::async_runtime::spawn(async move {
                // 在 Tauri 异步运行时内部接管标准监听器，避免在窗口线程上访问 Tokio 句柄。
                let listener = match tokio::net::TcpListener::from_std(listener) {
                    Ok(listener) => listener,
                    Err(error) => {
                        eprintln!("无法创建 Yunlume Proxy 本地接口：{error}");
                        return;
                    }
                };
                if let Err(error) = axum::serve(listener, api_router).await {
                    eprintln!("Yunlume Proxy API stopped: {error}");
                }
            });
            // Rust API 与静态界面由同一回环服务提供，因此前端请求不需要跨域桥接或远程页面权限。
            tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::External(url.parse().expect("local URL is valid")),
            )
            .title("Yunlume Proxy")
            .inner_size(1280.0, 840.0)
            .min_inner_size(920.0, 640.0)
            .resizable(true)
            .build()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("构建 Yunlume Proxy 桌面窗口失败");

    app.run(move |handle, event| {
        #[cfg(target_os = "macos")]
        if matches!(event, tauri::RunEvent::Reopen { .. }) {
            tray::show(handle);
        }
        if let tauri::RunEvent::WindowEvent {
            event: tauri::WindowEvent::CloseRequested { ref api, .. },
            ..
        } = event
        {
            // 关闭和彻底退出分开处理，避免窗口销毁后无法从菜单栏重新打开。
            api.prevent_close();
            if store.data.read().unwrap().settings.hide_on_close {
                if let Some(w) = handle.get_webview_window("main") {
                    let _ = w.hide();
                }
            } else {
                handle.exit(0);
            }
        }
        if let tauri::RunEvent::ExitRequested { api, .. } = event {
            // 用户取消系统弹窗后保留窗口和本地监听，避免退出后系统代理失去可用端口。
            if let Err(error) = cores.stop() {
                api.prevent_exit();
                tray::show(handle);
                store.log(format!("[系统代理] 请恢复原设置后再退出：{error}"));
            }
        } else if matches!(event, tauri::RunEvent::Exit)
            && let Err(e) = cores.stop()
        {
            eprintln!("退出时未能恢复系统代理：{e}");
        }
    });
}
