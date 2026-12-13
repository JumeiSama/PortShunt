//! 菜单栏与主窗口共用同一套服务控制和恢复逻辑。耗时操作移到工作线程，授权弹窗不会卡住主窗口。
use crate::api::AppContext;
use tauri::{
    AppHandle, Manager,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
};

pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub fn install(app: &tauri::App) -> tauri::Result<()> {
    let item = |id: &str, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let open = item("yl-open", "打开 Yunlume Proxy")?;
    let service = item("yl-toggle", "启动服务")?;
    let test = item("yl-test", "测试节点延迟")?;
    let restore = item("yl-restore", "关闭系统代理")?;
    let quit = item("yl-exit", "退出 Yunlume Proxy")?;
    let line = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &service, &test, &restore, &line, &quit])?;
    let image = tauri::image::Image::new(include_bytes!("../icons/tray.rgba"), 36, 36);
    TrayIconBuilder::with_id("yunlume")
        .menu(&menu)
        .icon_templated(image)
        .tooltip("Yunlume Proxy")
        .on_menu_event(|handle, event| {
            let id = event.id().as_ref().to_string();
            match id.as_str() {
                "yl-open" => return show(handle),
                "yl-exit" => return handle.exit(0),
                "yl-toggle" | "yl-test" | "yl-restore" => (),
                _ => return,
            }
            let context = handle.state::<AppContext>().inner().clone();
            let handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                let result = if id == "yl-test" {
                    crate::jobs::test(&context).await.map(|_| ())
                } else {
                    let manager = context.cores.clone();
                    let running = context.store.data.read().unwrap().running;
                    tauri::async_runtime::spawn_blocking(move || match id.as_str() {
                        "yl-restore" => manager.set_system_proxy(None),
                        _ if running => manager.stop(),
                        _ => manager.start(),
                    })
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()))
                };
                if let Err(e) = result {
                    context.store.log(format!("[菜单栏] {e}"));
                    show(&handle);
                    if let Some(w) = handle.get_webview_window("main") {
                        let _ = w.eval(format!("notify({})", serde_json::json!(e)));
                    }
                }
            });
        })
        .build(app)?;
    let context = app.state::<AppContext>().inner().clone();
    // 只在状态变化时向原生菜单发送更新，减少主线程上重复的菜单重绘。
    tauri::async_runtime::spawn(async move {
        let mut previous = None;
        loop {
            let running = context.store.data.read().unwrap().running;
            let owned = context.cores.has_system_proxy();
            if previous != Some((running, owned)) {
                let _ = service.set_text(if running {
                    "停止服务"
                } else {
                    "启动服务"
                });
                let _ = test.set_enabled(running);
                let _ = restore.set_enabled(owned);
                previous = Some((running, owned));
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    });
    Ok(())
}
