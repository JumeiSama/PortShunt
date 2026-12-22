//! 按应用缓存小尺寸 PNG，查询仅来自采样器。图标按响应去重，路径不进入页面或磁盘。
#[cfg(windows)]
pub fn sync_window(window: &tauri::WebviewWindow) {
    unsafe extern "C" {
        fn portshunt_window_icons(
            window: *mut std::ffi::c_void,
            resource: u16,
            small: i32,
            large: i32,
        );
    }
    let Ok(hwnd) = window.hwnd() else { return };
    let scale = window.scale_factor().unwrap_or(1.0);
    // 资源号跟随编译本安装包的 Tauri。同步调用期间 HWND 属于仍存活的主窗口，
    // C++ 桥接层不保存窗口指针，切换缩放比例时只替换自己拥有的两张位图。
    unsafe {
        portshunt_window_icons(
            hwnd.0,
            tauri::utils::platform::WINDOWS_APP_ICON_RESOURCE_ID,
            (16.0 * scale).round() as i32,
            (32.0 * scale).round() as i32,
        );
    }
}

#[cfg(any(target_os = "macos", windows))]
use base64::Engine;
use std::collections::HashMap;
#[cfg(any(target_os = "macos", windows))]
fn load(path: &str) -> Option<String> {
    use std::ffi::{CString, c_char};
    unsafe extern "C" {
        fn portshunt_icon(path: *const c_char, rgba: *mut u8) -> bool;
    }
    let file = CString::new(path).ok()?;
    let mut rgba = [0u8; 4096];
    // 桥接层只同步写入 32×32×4 字节。将平台预乘颜色还原为 PNG 的非预乘颜色。
    if !unsafe { portshunt_icon(file.as_ptr(), rgba.as_mut_ptr()) } {
        return None;
    }
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3] as u32;
        for c in &mut px[..3] {
            if let Some(value) = ((*c as u32) * 255 + a / 2).checked_div(a) {
                *c = value.min(255) as u8;
            }
        }
    }
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 32, 32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().ok()?.write_image_data(&rgba).ok()?;
    Some(base64::engine::general_purpose::STANDARD.encode(bytes))
}
#[cfg(not(any(target_os = "macos", windows)))]
fn load(_: &str) -> Option<String> {
    None
}

// 旧账本只有应用名。macOS 在系统标准目录按精确包名匹配，拒绝相对路径、
// 路径分隔符与符号链接。不拿历史标签去执行命令，也不按名称全盘搜索。
#[cfg(target_os = "macos")]
fn installed(name: &str) -> Option<String> {
    if name.is_empty()
        || name.len() > 255
        || name.contains(['/', '\\', ':', '\0'])
        || matches!(name, "." | "..")
    {
        return None;
    }
    let mut roots = vec![
        "/Applications".into(),
        "/Applications/Utilities".into(),
        "/System/Applications".into(),
        "/System/Applications/Utilities".into(),
        "/System/Library/CoreServices".into(),
    ];
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join("Applications"));
    }
    roots
        .into_iter()
        .map(|root: std::path::PathBuf| root.join(format!("{name}.app")))
        .find(|app| app.symlink_metadata().is_ok_and(|m| m.is_dir()))
        .map(|app| app.to_string_lossy().into_owned())
}

pub fn history_icons(mut paths: HashMap<String, String>) -> HashMap<String, String> {
    #[cfg(target_os = "macos")]
    for (name, path) in &mut paths {
        if !path.contains(".app/")
            && let Some(bundle) = installed(name)
        {
            *path = bundle;
        }
    }
    paths.retain(|_, p| !p.is_empty());
    icons(paths)
}

pub fn icons(paths: HashMap<String, String>) -> HashMap<String, String> {
    use std::sync::{LazyLock, Mutex};
    static CACHE: LazyLock<Mutex<HashMap<String, Option<String>>>> =
        LazyLock::new(Default::default);
    let mut cache = CACHE.lock().unwrap();
    let mut result = HashMap::new();
    for (name, path) in paths.into_iter().take(128) {
        if path.is_empty() {
            continue;
        }
        if cache.len() >= 256 {
            cache.clear();
        }
        if let Some(icon) = cache.entry(path.clone()).or_insert_with(|| load(&path)) {
            result.insert(name, icon.clone());
        }
    }
    result
}
#[cfg(target_os = "macos")]
#[test]
fn renders_real_finder_icon() {
    let image = load("/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder").unwrap();
    assert!(image.starts_with("iVBOR"));
    assert!(load("/usr/bin/curl").is_none());
    let results = history_icons(HashMap::from([
        ("Finder".to_string(), String::new()),
        ("../Finder".into(), String::new()),
    ]));
    assert!(results["Finder"].starts_with("iVBOR"));
    assert!(!results.contains_key("../Finder"));
}
#[cfg(windows)]
#[test]
fn reads_local_windows_icon_only() {
    let exe =
        std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("explorer.exe");
    assert!(load(exe.to_str().unwrap()).unwrap().starts_with("iVBOR"));
    assert!(load(r"\\server\share\test.exe").is_none());
}
