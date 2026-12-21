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

#[cfg(any(windows, test))]
fn opens_main_window(event: &tauri::tray::TrayIconEvent) -> bool {
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
    matches!(
        event,
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
    )
}

#[test]
fn windows_tray_opens_only_on_left_release() {
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
    // 使用与平台回调相同的事件，macOS 上也能检查左右键分流。
    let click = |button, button_state| TrayIconEvent::Click {
        id: "portshunt".into(),
        position: Default::default(),
        rect: Default::default(),
        button,
        button_state,
    };
    for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
        assert!(!opens_main_window(&click(button, MouseButtonState::Down)));
        assert_eq!(
            opens_main_window(&click(button, MouseButtonState::Up)),
            button == MouseButton::Left
        );
    }
}

pub fn install(app: &tauri::App) -> tauri::Result<()> {
    let item = |id: &str, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let open = item("ps-open", "打开 PortShunt")?;
    let service = item("ps-toggle", "启动多端口代理")?;
    let test = item("ps-test", "测试多端口延迟")?;
    let restore = item("ps-restore", "关闭系统代理")?;
    let tun = item("ps-tun", "开启 TUN")?;
    let rule = item("ps-rule", "规则模式")?;
    let global = item("ps-global", "全局模式")?;
    let direct = item("ps-direct", "直连模式")?;
    let quit = item("ps-exit", "退出 PortShunt")?;
    let line = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &open, &service, &test, &restore, &tun, &rule, &global, &direct, &line, &quit,
        ],
    )?;
    // macOS 使用单色模板的 alpha 通道，系统会按菜单栏明暗和选中状态自动着色。
    // Windows 没有模板模式，继续使用带背景的彩色标识，保证浅色任务栏也清晰。
    #[cfg(target_os = "macos")]
    let pixels = include_bytes!("../icons/tray-template.rgba");
    #[cfg(not(target_os = "macos"))]
    let pixels = include_bytes!("../icons/tray.rgba");
    let image = tauri::image::Image::new(pixels, 36, 36);
    let builder = TrayIconBuilder::with_id("portshunt")
        .menu(&menu)
        .icon_templated(image)
        .tooltip("PortShunt");
    // Windows 默认左右键均会弹出菜单。仅在左键释放时恢复窗口，避免按下和松开重复抢焦点。
    // 右键仍由原生菜单处理，macOS 菜单栏保留系统默认行为。
    #[cfg(windows)]
    let builder = builder
        .show_menu_on_left_click(false)
        .show_menu_on_right_click(true)
        .on_tray_icon_event(|tray, event| {
            if opens_main_window(&event) {
                show(tray.app_handle());
            }
        });
    builder
        .on_menu_event(|handle, event| {
            let id = event.id().as_ref().to_string();
            match id.as_str() {
                "ps-open" => return show(handle),
                "ps-exit" => return handle.exit(0),
                "ps-toggle" | "ps-test" | "ps-tun" | "ps-restore" | "ps-rule" | "ps-global"
                | "ps-direct" => {}
                _ => return,
            }
            let context = handle.state::<AppContext>().inner().clone();
            let handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                let result = if id == "ps-test" {
                    crate::jobs::test(&context).await.map(|_| ())
                } else {
                    let manager = context.cores.clone();
                    let running = context.store.data.read().unwrap().running;
                    tauri::async_runtime::spawn_blocking(move || match id.as_str() {
                        "ps-tun" => manager.set_tun(Some(!manager.tun_active())).map(|_| ()),
                        "ps-restore" if manager.has_system_proxy() => manager.disable_system(),
                        "ps-restore" => manager.apply_system(crate::api::SystemRequest::Enable),
                        "ps-rule" | "ps-global" | "ps-direct" => {
                            manager.apply_system(crate::api::SystemRequest::Mode {
                                mode: match id.as_str() {
                                    "ps-direct" => crate::profile::Mode::Direct,
                                    "ps-global" => crate::profile::Mode::Global,
                                    _ => crate::profile::Mode::Rule,
                                },
                            })
                        }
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
            let tunnel = context.cores.tun_active();
            if previous != Some((running, owned, tunnel)) {
                let _ = tun.set_text(if tunnel { "关闭 TUN" } else { "开启 TUN" });
                let _ = service.set_text(if running {
                    "停止多端口代理"
                } else {
                    "启动多端口代理"
                });
                let _ = test.set_enabled(running);
                let _ = restore.set_text(if owned {
                    "关闭系统代理"
                } else {
                    "开启系统代理"
                });
                previous = Some((running, owned, tunnel));
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    });
    Ok(())
}
