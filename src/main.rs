#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod advanced;
mod api;
mod app_icon;
mod backup;
mod core;
mod dns;
mod history;
mod import_link;
mod jobs;
mod lan;
#[cfg(target_os = "macos")]
mod network_service;
mod pac;
mod parser;
mod port_access;
mod port_templates;
mod profile;
mod profile_history;
mod profile_patch;
mod quality;
mod resources;
mod routing;
mod shortcuts;
mod state;
mod system_proxy;
mod traffic;
mod tray;
mod tun;
mod update;

use api::{AppContext, bind_local_server, router};
use core::CoreManager;
use state::StateStore;
use tauri::Manager;

fn main() {
    // launchd 模式必须在创建图形窗口、读取用户目录或启动本地 HTTP 服务之前分流。
    #[cfg(target_os = "macos")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--network-service")) {
        if let Err(reason) = network_service::run() {
            eprintln!("{reason}");
            std::process::exit(1);
        }
        return;
    }
    // 授权进程不进入图形界面、不加载用户目录，也不接受外部文件或命令。
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--tun-session")) {
        if let Err(reason) = tun::helper() {
            eprintln!("{reason}");
            std::process::exit(1);
        }
        return;
    }
    // 桌面协议可能重复启动进程。先把链接交给已运行的实例，再由真正的主实例
    // 取得数据目录锁并读取设置；第二个实例绝不能抢先恢复已有的系统代理。
    let builder = tauri::Builder::default();
    #[cfg(any(windows, target_os = "linux"))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _| {
        if let [_, link] = args.as_slice() {
            import_link::enqueue(link);
        }
        tray::show(app);
    }));
    let app = builder
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(update::Pending::default())
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .app_name("PortShunt")
                .build(),
        )
        .setup(move |app| {
            // 只有一个进程可以管理同一份恢复记录，避免第二个窗口误还原第一个窗口的系统代理。
            let directory = state::app_dir();
            std::fs::create_dir_all(&directory).expect("无法创建应用目录");
            let instance = std::fs::File::create(directory.join("instance.lock")).expect("无法创建运行锁");
            if instance.try_lock().is_err() {
                eprintln!("PortShunt 已在运行或无法锁定配置目录");
                std::process::exit(0);
            }
            app.manage(instance);
            let store = StateStore::load();
            // 一个新进程不继承磁盘里的运行状态，防止崩溃重启后界面误报代理仍在运行。
            store.data.write().expect("state lock poisoned").running = false;
            let cores = CoreManager::new(store.clone());
            let resume_proxy = cores.prepare_proxy_startup().unwrap_or_else(|e| {
                store.log(format!("[系统代理] 上次设置未能恢复：{e}"));
                false
            });
            let (listener, address) = bind_local_server().expect("无法启动 PortShunt 本地接口");
            let context = AppContext {
                store: store.clone(),
                cores: cores.clone(),
            };

            let url = format!("http://{address}");

            app.manage(context.clone());
            #[cfg(any(windows, target_os = "linux"))]
            if let [_, link] = std::env::args().collect::<Vec<_>>().as_slice() {
                import_link::enqueue(link);
            }
            tray::install(app)?;
            // 先初始化本机快捷键状态，再启动处理设置请求的回环服务。
            shortcuts::install(app.handle());
            tauri::async_runtime::spawn(context.cores.clone().watch_system());
            tauri::async_runtime::spawn(context.cores.clone().watch_smart());
            tauri::async_runtime::spawn(traffic::sample(context.cores.clone()));
            tauri::async_runtime::spawn(api::schedule_refresh(context.clone()));
            tauri::async_runtime::spawn(jobs::schedule_tests(context.clone()));
            tauri::async_runtime::spawn(api::port_health::schedule(context.clone()));
            let api_router =
                router(context.clone(), address).layer(axum::Extension(app.handle().clone()));
            #[cfg(windows)]
            let api_router = api_router.route(
                "/window",
                axum::routing::post({
                    let handle = app.handle().clone();
                    move |request: axum::extract::Request| window_action(handle, address, request)
                }),
            );
            tauri::async_runtime::spawn(async move {
                // 在 Tauri 异步运行时内部接管标准监听器，避免在窗口线程上访问 Tokio 句柄。
                let listener = match tokio::net::TcpListener::from_std(listener) {
                    Ok(listener) => listener,
                    Err(error) => {
                        eprintln!("无法创建 PortShunt 本地接口：{error}");
                        return;
                    }
                };
                if let Err(error) = axum::serve(listener, api_router).await {
                    eprintln!("PortShunt API stopped: {error}");
                }
            });
            // Rust API 与静态界面由同一回环服务提供，因此前端请求不需要跨域桥接或远程页面权限。
            let window = tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::External(url.parse().expect("local URL is valid")),
            );
            let window = window.initialization_script(format!(
                "if (window === window.top && location.origin === '{url}') Object.defineProperties(window,{{__PORTSHUNT_UI__:{{value:'{}'}},__PORTSHUNT_EDITOR__:{{value:'{}'}},__PORTSHUNT_LOCALE__:{{value:'{}'}}}});",
                api::ui_key(), api::document_key(), tray::system_language()
            ));
            let _main_window = window
                .title("PortShunt")
                .decorations(!cfg!(windows))
                .inner_size(1280.0, 840.0)
                .min_inner_size(920.0, 640.0)
                .resizable(true)
                .build()?;
            #[cfg(windows)]
            app_icon::sync_window(&_main_window);
            // 窗口和本地接口均已成功建立后才自动接管。启动失败时仍可在界面检查并重试。
            if resume_proxy && let Err(e) = cores.resume_proxy_on_startup() {
                store.log(format!("[系统代理] 启动时未能开启系统代理：{e}"));
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("构建 PortShunt 桌面窗口失败");

    app.run(move |handle, event| {
        let Some(context) = handle.try_state::<AppContext>() else {
            return;
        };
        let store = &context.store;
        let cores = &context.cores;
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Opened { ref urls } = event {
            for url in urls.iter().take(4) {
                import_link::enqueue(url.as_str());
            }
            tray::show(handle);
        }
        #[cfg(target_os = "macos")]
        if matches!(event, tauri::RunEvent::Reopen { .. }) {
            tray::show(handle);
        }
        #[cfg(windows)]
        if let tauri::RunEvent::WindowEvent {
            event: tauri::WindowEvent::ScaleFactorChanged { .. },
            ref label,
            ..
        } = event
            && label == "main"
            && let Some(window) = handle.get_webview_window(label)
        {
            app_icon::sync_window(&window);
        }
        if let tauri::RunEvent::WindowEvent {
            event: tauri::WindowEvent::CloseRequested { ref api, .. },
            ref label,
            ..
        } = event
            && label == "main"
        {
            // 关闭和彻底退出分开处理，避免窗口销毁后无法从菜单栏重新打开。
            api.prevent_close();
            let background = store.data.read().unwrap().settings.hide_on_close;
            if background {
                if let Err(error) = tray::hide(handle) {
                    store.log(format!("[桌面操作] 隐藏主窗口失败：{error}"));
                    tray::show(handle);
                }
            } else {
                handle.exit(0);
            }
        }
        if let tauri::RunEvent::ExitRequested { api, .. } = event {
            // 用户取消系统弹窗后保留窗口和本地监听，避免退出后系统代理失去可用端口。
            if let Err(error) = cores.shutdown() {
                api.prevent_exit();
                tray::show(handle);
                store.log(format!("[系统代理] 请恢复原设置后再退出：{error}"));
            }
        } else if matches!(event, tauri::RunEvent::Exit) {
            if let Err(e) = cores.shutdown() {
                eprintln!("退出时未能恢复系统代理：{e}");
            }
            // 真正退出时提交最后不足 30 秒的增量。隐藏到托盘时采样保持运行。
            if let Err(e) = store.quality.lock().unwrap().flush() {
                eprintln!("{e}");
            }
            if let Err(e) = cores.history.lock().unwrap().flush() {
                eprintln!("{e}");
            }
        }
    });
}

/// 窗口控制只开放给当前回环页面。使用有限动作列表，避免给本地网页开放通用原生调用权限。
#[cfg(windows)]
async fn window_action(
    handle: tauri::AppHandle,
    address: std::net::SocketAddr,
    request: axum::extract::Request,
) -> axum::response::Response {
    use axum::{http::StatusCode, response::IntoResponse};
    let headers = request.headers();
    if headers
        .get("host")
        .is_none_or(|h| h != address.to_string().as_str())
        || headers
            .get("origin")
            .is_none_or(|h| h != format!("http://{address}").as_str())
        || headers.get("x-portshunt-ui").is_none_or(|h| h != "1")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(window) = handle.get_webview_window("main") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let action = request.uri().query().unwrap_or_default();
    let result = match action {
        "drag" => window.start_dragging(),
        "minimize" => window.minimize(),
        "close" => window.close(),
        "maximize" => {
            if window.is_maximized().unwrap_or(false) {
                window.unmaximize()
            } else {
                window.maximize()
            }
        }
        "fullscreen" => window.set_fullscreen(!window.is_fullscreen().unwrap_or(false)),
        "status" => Ok(()),
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    if result.is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    axum::Json(serde_json::json!({
        "visible": window.is_visible().unwrap_or(false),
        "maximized":window.is_maximized().unwrap_or(false),
        "fullscreen":window.is_fullscreen().unwrap_or(false)
    }))
    .into_response()
}

#[cfg(test)]
mod personal_tests;
