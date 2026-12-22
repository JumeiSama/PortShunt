//! 菜单栏与主窗口共用同一套服务控制和恢复逻辑。耗时操作移到工作线程，授权弹窗不会卡住主窗口。
use crate::{
    api::{AppContext, SystemRequest},
    profile::{Catalog, Mode},
    state::AppState,
};
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    time::Duration,
};
use tauri::{
    AppHandle, Manager,
    menu::{Menu, MenuItem, PredefinedMenuItem, Submenu},
    tray::TrayIconBuilder,
};

pub fn hide(app: &AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window("main") {
        // 保留同一个 WebView 和所有监听器。仅在关窗成功后切换为菜单栏应用，
        // 普通最小化和切换应用仍由系统管理，避免误删程序坞里的恢复入口。
        window.hide()?;
        #[cfg(target_os = "macos")]
        app.set_activation_policy(tauri::ActivationPolicy::Accessory)?;
    }
    Ok(())
}

pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        // 菜单、快捷键、Finder 重开和退出失败共用此入口。先恢复普通应用身份，
        // 再激活窗口，让 Dock 和应用菜单一起回来，避免连续开关时的延时竞争。
        #[cfg(target_os = "macos")]
        if let Err(error) = app.set_activation_policy(tauri::ActivationPolicy::Regular) {
            app.state::<AppContext>()
                .store
                .log(format!("[桌面操作] 恢复程序坞失败：{error}"));
        }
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

// 原生菜单的 ID 保存稳定的订阅、组和节点标识，不依赖名称或当前排序。
// 系统页与托盘复用 apply_system 的成员校验，刷新后留在旧菜单中的点击也不会切错节点。
fn choice_id(source: &str, group: &str, member: &str) -> String {
    format!("ps-choice-{}", serde_json::json!([source, group, member]))
}

fn selection(id: &str) -> Option<SystemRequest> {
    let [source, group, member]: [String; 3] =
        serde_json::from_str(id.strip_prefix("ps-choice-")?).ok()?;
    Some(if group.is_empty() {
        SystemRequest::Source { source }
    } else {
        SystemRequest::Select {
            source,
            group,
            member,
        }
    })
}

pub fn dispatch(handle: &AppHandle, id: &str) {
    match id {
        "ps-open" => return show(handle),
        "ps-exit" => return handle.exit(0),
        "ps-system" | "ps-sources" => {
            show(handle);
            if let Some(w) = handle.get_webview_window("main") {
                let _ = w.eval(if id == "ps-system" {
                    "navigate('system')"
                } else {
                    "navigate('subscriptions')"
                });
            }
            return;
        }
        _ => {}
    }
    let context = handle.state::<AppContext>().inner().clone();
    let handle = handle.clone();
    let id = id.to_owned();
    tauri::async_runtime::spawn(async move {
        let result = if id == "ps-test" {
            crate::jobs::test(&context).await.map(|_| ())
        } else {
            let manager = context.cores.clone();
            tauri::async_runtime::spawn_blocking(move || match id.as_str() {
                "ps-restart-system" => manager.restart_cores(crate::core::RestartScope::System),
                "ps-restart-ports" => manager.restart_cores(crate::core::RestartScope::Ports),
                "ps-tun" => manager.set_tun(Some(!manager.tun_active())).map(|_| ()),
                "ps-restore" => {
                    let (status, _) = manager.system_status();
                    if status.pending || status.node_id.is_some() {
                        manager.disable_system()
                    } else {
                        manager.apply_system(SystemRequest::Enable)
                    }
                }
                "ps-rule" | "ps-global" | "ps-direct" => {
                    manager.apply_system(SystemRequest::Mode {
                        mode: match id.as_str() {
                            "ps-rule" => Mode::Rule,
                            "ps-global" => Mode::Global,
                            _ => Mode::Direct,
                        },
                    })
                }
                "ps-toggle" => {
                    let running = manager.store.data.read().unwrap().running;
                    if running {
                        manager.stop()
                    } else {
                        manager.start()
                    }
                }
                _ => match selection(&id) {
                    Some(request) => manager.apply_system(request),
                    None => Ok(()),
                },
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
        };
        if let Err(e) = result {
            context.store.log(format!("[桌面操作] {e}"));
            show(&handle);
            if let Some(w) = handle.get_webview_window("main") {
                let _ = w.eval(format!("notify({})", serde_json::json!(e)));
            }
        }
    });
}

// 系统语言在启动时解析一次。WebView 和原生菜单共享同一值，防止浏览器首选
// 语言与桌面不同，也避免每次刷新速率提示时都访问系统配置。
pub(crate) fn system_language() -> &'static str {
    static SYSTEM: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    SYSTEM.get_or_init(|| if prefers_chinese() { "zh-CN" } else { "en" })
}

#[cfg(any(windows, target_os = "macos"))]
fn prefers_chinese() -> bool {
    unsafe extern "C" {
        fn portshunt_prefers_chinese() -> bool;
    }
    // SAFETY: Native 端只读取当前用户的显示语言，不接受指针，不返回需释放的资源。
    unsafe { portshunt_prefers_chinese() }
}

#[cfg(target_os = "linux")]
fn prefers_chinese() -> bool {
    // GTK 桌面遵循 LANGUAGE、LC_ALL、LC_MESSAGES 和 LANG 的优先级及回退顺序。
    gio::glib::language_names().first().is_some_and(|tag| {
        tag.split(['-', '_', '.', '@'])
            .next()
            .is_some_and(|code| code.eq_ignore_ascii_case("zh"))
    })
}

#[derive(Clone, Copy)]
struct Language {
    english: bool,
}
impl Language {
    fn new(preference: &str) -> Self {
        let code = if preference == "system" {
            system_language()
        } else {
            preference
        };
        Self {
            english: code == "en",
        }
    }
    fn text(self, zh: &'static str, en: &'static str) -> &'static str {
        if self.english { en } else { zh }
    }
    // 只翻译程序生成的默认组，用户创建的同名组保持原样。
    fn group(self, id: &str, name: &str) -> String {
        if id == "default" {
            self.text("默认出口", "Default exit").to_owned()
        } else {
            label(name)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Services {
    system: bool,
    tun: bool,
    ports: bool,
}
impl Services {
    fn description(self, language: Language) -> String {
        let mut names = Vec::new();
        if self.system {
            names.push(language.text("系统代理", "System proxy"));
        }
        if self.tun {
            names.push("TUN");
        }
        if self.ports {
            names.push(language.text("多端口", "Multi-port"));
        }
        if names.is_empty() {
            language.text("未启动", "Idle").into()
        } else {
            names.join(" + ")
        }
    }

    #[cfg(target_os = "macos")]
    fn image(self) -> tauri::image::Image<'static> {
        // 模板的 alpha 只描述交汇线。AppKit 根据菜单栏背景和选中状态着色，
        // 使用与服务状态无关的模板，即使只改变壁纸也无需轮询深浅色模式。
        const TEMPLATE: &[u8; 44 * 44 * 4] = include_bytes!("../icons/tray-template.rgba");
        tauri::image::Image::new(TEMPLATE, 44, 44)
    }

    #[cfg(not(target_os = "macos"))]
    fn image(self) -> tauri::image::Image<'static> {
        self.windows_image()
    }

    #[cfg(any(target_os = "macos", test))]
    fn badge_mask(self) -> u8 {
        u8::from(self.system) | (u8::from(self.tun) << 1) | (u8::from(self.ports) << 2)
    }

    #[cfg(target_os = "macos")]
    fn update_icon(self, icon: &tauri::tray::TrayIcon) -> tauri::Result<()> {
        use std::ffi::c_void;
        unsafe extern "C" {
            fn portshunt_status_badges(item: *const c_void, mask: u8);
        }
        // with_inner_tray_icon 把回调送到 AppKit 主线程。NSStatusItem 在回调中由
        // Retained 持有，原生层只同步借用指针，绝不跨线程缓存或自行释放它。
        icon.with_inner_tray_icon(move |inner| {
            if let Some(item) = inner.ns_status_item() {
                unsafe {
                    portshunt_status_badges(std::ptr::from_ref(&*item).cast(), self.badge_mask())
                }
            }
        })
    }

    #[cfg(not(target_os = "macos"))]
    fn update_icon(self, icon: &tauri::tray::TrayIcon) -> tauri::Result<()> {
        icon.set_icon(Some(self.windows_image()))
    }

    #[cfg(any(not(target_os = "macos"), test))]
    fn windows_image(self) -> tauri::image::Image<'static> {
        // Windows 待机和运行时使用同一份分层图标的渲染结果，只给已开启的服务加标记。
        const BASE: &[u8; 36 * 36 * 4] = include_bytes!("../icons/tray.rgba");
        if self == Self::default() {
            return tauri::image::Image::new(BASE, 36, 36);
        }
        let mut pixels = BASE.to_vec();
        for (index, px) in pixels.chunks_exact_mut(4).enumerate() {
            let (x, y) = ((index % 36) as f64 + 0.5, (index / 36) as f64 + 0.5);
            // 距离场边缘按像素覆盖率混合，使系统缩放到 16 或 18 点后仍有清楚的轮廓。
            let badge = if self.system && y >= 18.0 {
                ((x - 29.0).hypot(y - 29.0) - 5.7, [41, 236, 151])
            } else if self.tun && y < 18.0 {
                (
                    ((x - 29.0).abs() + (y - 7.0).abs() - 6.6) * 0.707,
                    [218, 165, 255],
                )
            } else {
                (100.0, [0, 0, 0])
            };
            let (distance, color) = if self.ports && x < 19.0 {
                (
                    (x - x.clamp(5.0, 13.0)).hypot(y - 31.0) - 3.0,
                    [255, 194, 60],
                )
            } else {
                badge
            };
            if distance < 2.0 {
                let opacity = (0.5 - distance).clamp(0.0, 1.0);
                for i in 0..3 {
                    px[i] = (14.0 + (color[i] as f64 - 14.0) * opacity) as u8;
                }
                px[3] = 255;
            }
        }
        tauri::image::Image::new_owned(pixels, 36, 36)
    }
}

fn rate(bytes: f64) -> String {
    if bytes >= 1048576.0 {
        format!("{:.1} MB/s", bytes / 1048576.0)
    } else {
        format!("{:.0} KB/s", bytes / 1024.0)
    }
}

// 控制菜单深度和每组长度；当前选择始终置顶，收藏优先，超出的节点可打开系统代理搜索。
const LIMIT: usize = 18;
fn shortlist<'a>(members: &'a [String], current: &str, favorites: &HashSet<&str>) -> Vec<&'a str> {
    let mut result = Vec::new();
    for rank in 0..3 {
        for id in members {
            let order = if id == current {
                0
            } else if favorites.contains(id.as_str()) {
                1
            } else {
                2
            };
            if rank == order {
                result.push(id.as_str());
            }
            if result.len() == LIMIT {
                return result;
            }
        }
    }
    result
}
fn label(text: &str) -> String {
    // 菜单文本来自订阅；删除控制符并转义 Windows 的助记符，避免出现假的快捷键列。
    let mut value: String = text.chars().filter(|c| !c.is_control()).take(34).collect();
    if text.chars().count() > 34 {
        value.push('…');
    }
    value.replace('&', "&&")
}

struct Row {
    id: String,
    title: String,
    enabled: bool,
}
struct Group {
    title: String,
    rows: Vec<Row>,
}
struct Routes {
    language: Language,
    sources: Group,
    groups: Vec<Group>,
    mode: Mode,
}
fn routes(state: &AppState, delays: &HashMap<String, u64>) -> Routes {
    let language = Language::new(&state.display.language);
    let catalog = Catalog::new(state);
    let mut names = HashMap::new();
    let mut favorites = HashSet::new();
    let mut sources = HashSet::new();
    for node in &state.nodes {
        let source = node.subscription_id.as_deref().unwrap_or("manual");
        sources.insert(source);
        if !catalog.contains(&node.id) {
            continue;
        }
        if node.favorite {
            favorites.insert(node.id.as_str());
        }
        let mut name = label(&node.name);
        if let Some(ms) = delays.get(&node.id) {
            name.push_str(&format!("   {ms} ms"));
        } else if let Some(ms) = node.delay_ms {
            // 只有首连的旧记录不与复用读数混排。
            if ms >= 0 && node.first_delay_ms.is_none() {
                name.push_str(language.text("   仅首连", "   First only"));
            } else if ms >= 0 {
                name.push_str(&format!("   {ms} ms"));
            } else {
                name.push_str(language.text("   超时", "   Timed out"));
            }
        }
        names.insert(node.id.as_str(), name);
    }
    for g in &catalog.groups {
        names.insert(&g.id, format!("▸ {}", language.group(&g.id, &g.name)));
    }
    let mut source_menu = Group {
        title: language.text("选择订阅", "Select source").into(),
        rows: vec![],
    };
    for (source, name) in state
        .subscriptions
        .iter()
        .map(|s| (s.id.as_str(), s.name.as_str()))
        .chain([("manual", language.text("手动导入", "Manual import"))])
        .chain(
            state
                .advanced
                .profiles
                .iter()
                .map(|p| (p.id.as_str(), p.name.as_str())),
        )
    {
        if !sources.contains(source) && !source.starts_with("custom:") {
            continue;
        }
        let chosen = source == catalog.source;
        if chosen {
            source_menu.title = format!("{} · {}", language.text("订阅", "Source"), label(name));
        }
        let row = Row {
            id: choice_id(source, "", ""),
            title: format!("{}{}", if chosen { "✓  " } else { "" }, label(name)),
            enabled: true,
        };
        if chosen {
            source_menu.rows.insert(0, row);
        } else if source_menu.rows.len() < LIMIT {
            source_menu.rows.push(row);
        }
    }
    source_menu.rows.push(Row {
        id: "ps-sources".into(),
        title: language.text("管理订阅…", "Manage subscriptions…").into(),
        enabled: true,
    });
    let mut groups = Vec::new();
    let effective = match catalog.mode {
        Mode::Rule => catalog.catchall.as_deref().unwrap_or("default"),
        _ => "default",
    };
    let mut ordered: Vec<_> = catalog.groups.iter().collect();
    ordered.sort_by_key(|g| (g.id != effective, g.id != "default", g.kind != "select"));
    // 直连模式允许预选组成员，但切换节点不会暗中改变用户的代理模式。
    for g in ordered.into_iter().take(12) {
        let manual = g.kind == "select";
        let mut rows = Vec::new();
        if manual {
            for member in shortlist(&g.members, &g.selected, &favorites) {
                let name = names.get(member).map(String::as_str).unwrap_or(member);
                let marker = if member == g.selected {
                    "✓  "
                } else if favorites.contains(member) {
                    "★  "
                } else {
                    ""
                };
                rows.push(Row {
                    id: choice_id(&catalog.source, &g.id, member),
                    title: format!("{marker}{name}"),
                    enabled: true,
                });
            }
        } else {
            rows.push(Row {
                id: "ps-auto".into(),
                title: if g.kind == "smart" {
                    language
                        .text(
                            "根据延迟、成功率和抖动智能选路",
                            "Smart routing by latency, success rate and jitter",
                        )
                        .into()
                } else {
                    language
                        .text("由内核自动选路", "Automatically selected by the engine")
                        .into()
                },
                enabled: false,
            });
        }
        if !manual || g.members.len() > LIMIT {
            rows.push(Row {
                id: "ps-system".into(),
                title: language
                    .text("在系统代理中查看全部…", "View all in System Proxy…")
                    .into(),
                enabled: true,
            });
        }
        let chosen = names
            .get(g.selected.as_str())
            .map(String::as_str)
            .unwrap_or(&g.selected);
        let title = if manual || g.kind == "smart" {
            format!("{} · {chosen}", language.group(&g.id, &g.name))
        } else {
            format!(
                "{} · {}",
                language.group(&g.id, &g.name),
                language.text("自动", "Auto")
            )
        };
        groups.push(Group { title, rows });
    }
    Routes {
        language,
        sources: source_menu,
        groups,
        mode: catalog.mode,
    }
}

fn submenu(app: &AppHandle, group: Group) -> tauri::Result<Submenu<tauri::Wry>> {
    let menu = Submenu::new(app, group.title, true)?;
    for row in group.rows {
        menu.append(&MenuItem::with_id(
            app,
            row.id,
            row.title,
            row.enabled,
            None::<&str>,
        )?)?;
    }
    Ok(menu)
}

fn menu(app: &AppHandle, services: Services, model: Routes) -> tauri::Result<Menu<tauri::Wry>> {
    let language = model.language;
    let menu = Menu::new(app)?;
    let item = |id: &str, text: &str, enabled: bool| {
        menu.append(&MenuItem::with_id(app, id, text, enabled, None::<&str>)?)
    };
    let line = || menu.append(&PredefinedMenuItem::separator(app)?);
    item(
        "ps-open",
        language.text("打开 PortShunt", "Open PortShunt"),
        true,
    )?;
    item(
        "ps-system",
        language.text("系统代理页面…", "System Proxy…"),
        true,
    )?;
    line()?;
    menu.append(&submenu(app, model.sources)?)?;
    let mut groups = model.groups.into_iter();
    if let Some(first) = groups.next() {
        menu.append(&submenu(app, first)?)?;
    }
    if groups.len() > 0 {
        let other = Submenu::new(app, language.text("其他代理组", "More proxy groups"), true)?;
        for group in groups {
            other.append(&submenu(app, group)?)?;
        }
        other.append(&PredefinedMenuItem::separator(app)?)?;
        other.append(&MenuItem::with_id(
            app,
            "ps-system",
            language.text("查看全部代理组…", "View all proxy groups…"),
            true,
            None::<&str>,
        )?)?;
        menu.append(&other)?;
    }
    let modes = Submenu::new(app, language.text("代理模式", "Proxy mode"), true)?;
    for (id, name, mode) in [
        ("ps-rule", language.text("规则", "Rule"), Mode::Rule),
        ("ps-global", language.text("全局", "Global"), Mode::Global),
        ("ps-direct", language.text("直连", "Direct"), Mode::Direct),
    ] {
        let title = if mode == model.mode {
            format!("✓  {name}")
        } else {
            name.to_string()
        };
        modes.append(&MenuItem::with_id(app, id, title, true, None::<&str>)?)?;
        if mode == model.mode {
            modes.set_text(format!(
                "{} · {name}",
                language.text("代理模式", "Proxy mode")
            ))?;
        }
    }
    menu.append(&modes)?;
    line()?;
    item(
        "ps-restore",
        if services.system {
            language.text("关闭系统代理", "Disable system proxy")
        } else {
            language.text("开启系统代理", "Enable system proxy")
        },
        true,
    )?;
    item(
        "ps-tun",
        if services.tun {
            language.text("关闭 TUN", "Disable TUN")
        } else {
            language.text("开启 TUN", "Enable TUN")
        },
        true,
    )?;
    item(
        "ps-toggle",
        if services.ports {
            language.text("停止多端口代理", "Stop Multi-port")
        } else {
            language.text("启动多端口代理", "Start Multi-port")
        },
        true,
    )?;
    item(
        "ps-restart-system",
        language.text(
            "重启系统代理 / TUN 内核",
            "Restart system proxy / TUN engine",
        ),
        services.system || services.tun,
    )?;
    item(
        "ps-restart-ports",
        language.text("重启多端口内核", "Restart Multi-port engine"),
        services.ports,
    )?;
    item(
        "ps-test",
        language.text("测试多端口延迟", "Test fixed port latency"),
        services.ports,
    )?;
    line()?;
    item(
        "ps-exit",
        language.text("退出 PortShunt", "Quit PortShunt"),
        true,
    )?;
    Ok(menu)
}

// 只检查菜单实际使用的字段。网络采样或日志变化不会触发规则重编译和原生菜单重建。
fn revision(state: &AppState, delays: &HashMap<String, u64>) -> u64 {
    let mut hash = DefaultHasher::new();
    state.display.language.hash(&mut hash);
    state.advanced.revision.hash(&mut hash);
    for node in &state.nodes {
        (
            &node.id,
            &node.name,
            &node.subscription_id,
            node.favorite,
            node.delay_ms,
            node.first_delay_ms,
            delays.get(&node.id),
        )
            .hash(&mut hash);
    }
    for sub in &state.subscriptions {
        (&sub.id, &sub.name, &sub.updated_at).hash(&mut hash);
        for g in &sub.profile.groups {
            (&g.name, &g.kind, &g.members).hash(&mut hash);
        }
        for rules in [&sub.profile.rules, &sub.profile.overrides] {
            rules
                .iter()
                .find(|s| s.starts_with("MATCH,") || s.starts_with("FINAL,"))
                .hash(&mut hash);
        }
    }
    serde_json::to_string(&state.selection)
        .unwrap_or_default()
        .hash(&mut hash);
    hash.finish()
}

pub fn install(app: &tauri::App) -> tauri::Result<()> {
    let context = app.state::<AppContext>().inner().clone();
    let (initial, initial_revision) = {
        let state = context.store.data.read().unwrap();
        let delays = HashMap::new();
        (routes(&state, &delays), revision(&state, &delays))
    };
    let builder = TrayIconBuilder::with_id("portshunt")
        .menu(&menu(app.handle(), Services::default(), initial)?)
        .icon_templated(Services::default().image())
        .tooltip("PortShunt");
    // Windows 左键只恢复主窗口。右键菜单和 macOS 菜单栏交给系统处理。
    #[cfg(windows)]
    let builder = builder
        .show_menu_on_left_click(false)
        .show_menu_on_right_click(true)
        .on_tray_icon_event(|tray, event| {
            if opens_main_window(&event) {
                show(tray.app_handle());
            }
        });
    let icon = builder
        .on_menu_event(|app, event| dispatch(app, event.id().as_ref()))
        .build(app)?;
    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        let mut last = Some((Services::default(), initial_revision));
        let mut previous_tip = String::new();
        loop {
            let services = Services {
                system: context.cores.has_system_proxy(),
                tun: context.cores.tun_active(),
                ports: context.store.data.read().unwrap().running,
            };
            let (next, language) = {
                let state = context.store.data.read().unwrap();
                let mut delays = context.cores.tray_delays.lock().unwrap();
                if delays.len() > state.nodes.len() {
                    let ids: HashSet<_> = state.nodes.iter().map(|n| &n.id).collect();
                    delays.retain(|id, _| ids.contains(id));
                }
                let key = (services, revision(&state, &delays));
                (
                    (last != Some(key)).then(|| (key, routes(&state, &delays))),
                    Language::new(&state.display.language),
                )
            };
            if let Some((key, model)) = next {
                // 先释放数据锁再调用原生菜单，避免在系统弹窗或点击回调期间阻塞配置写入。
                let result = menu(&handle, services, model)
                    .and_then(|menu| icon.set_menu(Some(menu)))
                    .and_then(|_| {
                        if last.map(|v| v.0) == Some(services) {
                            return Ok(());
                        }
                        services.update_icon(&icon)
                    });
                match result {
                    Ok(()) => last = Some(key),
                    Err(error) => context.store.log(format!("[托盘] 更新失败：{error}")),
                }
            }
            let mut tip = format!("PortShunt · {}", services.description(language));
            if services != Services::default() {
                let ports = context.cores.traffic.lock().unwrap().snapshot();
                let (down, up) = context.cores.system_traffic().combined_rates(ports);
                tip.push_str(&format!("\n↓ {}    ↑ {}", rate(down), rate(up)));
            }
            if previous_tip != tip && icon.set_tooltip(Some(&tip)).is_ok() {
                previous_tip = tip;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_service_combination_has_its_own_badge_and_tooltip() {
        let mut images = HashSet::new();
        let mut tips = HashSet::new();
        for mask in 0..8 {
            let state = Services {
                system: mask & 1 != 0,
                tun: mask & 2 != 0,
                ports: mask & 4 != 0,
            };
            let image = state.windows_image();
            assert_eq!(image.rgba().len(), 36 * 36 * 4);
            assert!(images.insert(image.rgba().to_vec()));
            assert!(tips.insert(state.description(Language::new("zh-CN"))));
            assert_eq!(state.badge_mask(), mask);
            #[cfg(target_os = "macos")]
            assert_eq!(state.image().rgba(), Services::default().image().rgba());
        }
        assert_eq!(
            Services::default().windows_image().rgba(),
            include_bytes!("../icons/tray.rgba")
        );
        let template = include_bytes!("../icons/tray-template.rgba");
        assert_eq!(template.len(), 44 * 44 * 4);
        let ink = template
            .chunks_exact(4)
            .filter(|p| p[3] > 0)
            .collect::<Vec<_>>();
        assert!((250..850).contains(&ink.len()));
        assert!(ink.iter().all(|p| p[..3] == [0, 0, 0]));
        // 底部 8 个像素是独立状态标记的位置，不能覆盖主图形的线路。
        assert!(template[36 * 44 * 4..].chunks_exact(4).all(|p| p[3] == 0));
        assert_eq!(rate(1536.0 * 1024.0), "1.5 MB/s");
    }

    #[test]
    fn shortlist_pins_current_then_favorites() {
        let ids = (0..500).map(|i| i.to_string()).collect::<Vec<_>>();
        let list = shortlist(&ids, "499", &HashSet::from(["300", "499"]));
        assert_eq!(list.len(), LIMIT);
        assert_eq!(&list[..3], &["499", "300", "0"]);
        assert_eq!(list.iter().filter(|&&id| id == "499").count(), 1);
    }

    #[test]
    fn tray_choices_use_stable_ids_and_match_the_active_rule() {
        use crate::profile::Profile;
        use crate::state::Subscription;
        let yaml = "proxies:\n - {name: A, type: http, server: localhost, port: 9000}\n - {name: B, type: http, server: localhost, port: 9001}\nproxy-groups:\n - {name: Smart, type: url-test, proxies: [A,B]}\n - {name: Main, type: select, proxies: [A,B,Smart]}\nrules:\n - MATCH,Main";
        let mut state = AppState::default();
        for id in ["one", "two"] {
            let nodes = crate::parser::parse_import(yaml, Some(id.into())).unwrap();
            state.subscriptions.push(Subscription {
                id: id.into(),
                name: "A & B".into(),
                url: String::new(),
                updated_at: None,
                download_route: Default::default(),
                node_ids: nodes.iter().map(|n| n.id.clone()).collect(),
                profile: Profile::parse(yaml, &nodes),
                quota: Default::default(),
            });
            state.nodes.extend(nodes);
        }
        let expected = state.nodes[1].id.clone();
        let delays = HashMap::from([(expected.clone(), 88)]);
        let model = routes(&state, &delays);
        assert!(model.groups[0].title.starts_with("Main"));
        assert!(model.groups[0].rows[1].title.contains("88 ms"));
        assert!(!model.groups.last().unwrap().rows[0].enabled);
        let action = selection(&model.groups[0].rows[1].id).unwrap();
        assert!(
            matches!(action,SystemRequest::Select{source,group,member} if source=="one" && group=="group:Main" && member==expected)
        );
        assert!(
            matches!(selection(&model.sources.rows[1].id),Some(SystemRequest::Source{source}) if source=="two")
        );
        let before = revision(&state, &delays);
        state.selection.mode = Mode::Global;
        assert_ne!(before, revision(&state, &delays));
        assert!(
            routes(&state, &delays).groups[0]
                .title
                .starts_with("默认出口")
        );
        let before = revision(&state, &delays);
        state.display.language = "en".into();
        assert_ne!(before, revision(&state, &delays));
        let english = routes(&state, &delays);
        assert!(english.groups[0].title.starts_with("Default exit"));
        assert_eq!(english.sources.title, "Source · A && B");
        assert_eq!(
            english.language.group("group:默认出口", "默认出口"),
            "默认出口"
        );
        assert_eq!(Services::default().description(english.language), "Idle");
        assert_eq!(Language::new("system").english, system_language() == "en");
        assert!(selection("ps-choice-broken").is_none());
        assert!(
            matches!(selection(&choice_id("id","group: a , 🛰","a/b")),Some(SystemRequest::Select{group,..}) if group=="group: a , 🛰")
        );
    }
}
