//! 快捷键与本机键盘布局和系统占用有关，单独保存在本机，不随订阅备份跨设备导入。
use crate::{api::AppContext, tray};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

const ACTIONS: &[&str] = &[
    "open", "system", "restore", "tun", "toggle", "rule", "global", "direct", "test",
];
type Bindings = BTreeMap<String, String>;

// 录制期间系统会先截获已有组合键。单独同步此标记，主线程回调无需等待注册锁。
#[derive(Default)]
struct Recording(AtomicBool);

#[derive(Default)]
struct Registry {
    // 保存的是用户偏好。系统拒绝注册的组合仍展示在设置里，让用户可以修改或重试。
    bindings: Bindings,
    unavailable: HashSet<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    recording: Option<bool>,
    action: Option<String>,
    binding: Option<String>,
}

fn parse(value: &str) -> Result<Shortcut, String> {
    let mut keys = value.split('+').collect::<Vec<_>>();
    let key = keys.pop().unwrap_or_default();
    let main = matches!(key.as_bytes(), [b'A'..=b'Z'] | [b'0'..=b'9'])
        || (1..=12).any(|i| key == format!("F{i}"));
    // 不允许单键或仅 Shift，避免后台输入文字时误开网络代理。
    if !main
        || keys.len() > 4
        || !keys.iter().any(|k| matches!(*k, "Ctrl" | "Super" | "Alt"))
        || !keys
            .iter()
            .all(|k| matches!(*k, "Ctrl" | "Super" | "Alt" | "Shift"))
        || keys.iter().collect::<HashSet<_>>().len() != keys.len()
    {
        return Err("请选择 Ctrl、Alt 或系统键，再搭配字母、数字或 F1–F12".into());
    }
    value.parse().map_err(|_| "无法识别此快捷键".into())
}

fn validate(bindings: &Bindings) -> Result<(), String> {
    let mut used = HashSet::new();
    for (action, value) in bindings {
        if !ACTIONS.contains(&action.as_str()) {
            return Err("未知的快捷键操作".into());
        }
        if !used.insert(parse(value)?.id()) {
            return Err("这个组合键已绑定其他操作，请先解除原绑定".into());
        }
    }
    Ok(())
}

fn register(handle: &AppHandle, action: &str, key: Shortcut) -> Result<(), String> {
    let command = format!("ps-{action}");
    // 两个平台都只处理按下事件。录制窗口在前台时，将已注册的组合送回编辑器，
    // 不能让用户尝试一个重复按键就立即关闭代理或触发系统授权。
    handle
        .global_shortcut()
        .on_shortcut(key, move |app, _, event| {
            if event.state != ShortcutState::Pressed {
                return;
            }
            if app.state::<Recording>().0.load(Ordering::Acquire)
                && let Some(window) = app.get_webview_window("main")
                && window.is_focused().unwrap_or(false)
            {
                let action = serde_json::json!(&command[3..]);
                let _ = window.eval(format!("window.dispatchEvent(new CustomEvent('portshunt:bound-key',{{detail:{action}}}))"));
                return;
            }
            tray::dispatch(app, &command);
        })
        .map_err(|_| "系统无法注册这个组合键，可能已被占用，请换一个".to_owned())
}

fn path(handle: &AppHandle) -> std::path::PathBuf {
    handle
        .state::<AppContext>()
        .store
        .directory()
        .join("shortcuts.json")
}

pub fn install(handle: &AppHandle) {
    handle.manage(Recording::default());
    let mut registry = Registry::default();
    let store = &handle.state::<AppContext>().store;
    match fs::read(path(handle)) {
        Ok(data) => match serde_json::from_slice::<Bindings>(&data) {
            Ok(saved) if validate(&saved).is_ok() => {
                for (action, value) in &saved {
                    if let Err(e) = parse(value).and_then(|key| register(handle, action, key)) {
                        registry.unavailable.insert(action.clone());
                        store.log(format!("[快捷键] {value} {e}"));
                    }
                }
                registry.bindings = saved;
            }
            _ => store.log("[快捷键] 配置无效，已跳过注册"),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => store.log(format!("[快捷键] 读取失败：{e}")),
    }
    handle.manage(Mutex::new(registry));
}

pub fn configure(handle: AppHandle, request: Request) -> Result<Value, String> {
    if let Some(active) = request.recording {
        handle
            .state::<Recording>()
            .0
            .store(active, Ordering::Release);
        return Ok(json!({}));
    }
    let registry = handle.state::<Mutex<Registry>>();
    let mut current = registry.lock().unwrap();
    if let Some(action) = request.action {
        if !ACTIONS.contains(&action.as_str()) {
            return Err("未知的快捷键操作".into());
        }
        let mut next = current.bindings.clone();
        match request.binding {
            Some(value) => {
                next.insert(action.clone(), value);
            }
            None => {
                next.remove(&action);
            }
        }
        validate(&next)?;
        let old = if current.unavailable.contains(&action) {
            None
        } else {
            current
                .bindings
                .get(&action)
                .map(|v| parse(v))
                .transpose()?
        };
        let new = next.get(&action).map(|v| parse(v)).transpose()?;
        if old != new || current.unavailable.contains(&action) {
            // 新组合先取得系统注册，再撤销旧组合。如果系统拒绝或文件写入失败，保留原绑定。
            let file = path(&handle);
            let tmp = file.with_extension("json.tmp");
            let bytes = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;
            if let Some(key) = new {
                register(&handle, &action, key)?;
            }
            let shortcuts = handle.global_shortcut();
            let change = (|| -> Result<(), String> {
                fs::write(&tmp, bytes).map_err(|_| "快捷键配置写入失败")?;
                if let Some(key) = old {
                    shortcuts.unregister(key).map_err(|_| "无法释放原快捷键")?;
                }
                if fs::rename(&tmp, &file).is_err() {
                    if let Some(key) = old
                        && register(&handle, &action, key).is_err()
                    {
                        current.unavailable.insert(action.clone());
                    }
                    return Err("快捷键配置保存失败，请检查目录权限".into());
                }
                Ok(())
            })();
            if let Err(error) = change {
                let _ = fs::remove_file(tmp);
                if let Some(key) = new {
                    let _ = shortcuts.unregister(key);
                }
                return Err(error);
            }
            current.bindings = next;
            current.unavailable.remove(&action);
        }
    }
    Ok(json!({"bindings":current.bindings,"unavailable":current.unavailable}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_supported_combinations() {
        for value in ["Ctrl+Shift+S", "Super+Alt+1", "Alt+F10", "Ctrl+0"] {
            assert!(parse(value).is_ok(), "{value}");
        }
        for value in [
            "S",
            "Shift+A",
            "Ctrl",
            "Ctrl+Ctrl+N",
            "Alt+F13",
            "Ctrl+Enter",
            "Ctrl+Alt+",
            "Alt++X",
        ] {
            assert!(parse(value).is_err(), "{value}");
        }
    }
    #[test]
    fn duplicate_bindings_and_unknown_actions_are_rejected() {
        let mut bindings = Bindings::from([
            ("open".into(), "Ctrl+Alt+O".into()),
            ("tun".into(), "Alt+Ctrl+O".into()),
        ]);
        assert!(validate(&bindings).is_err());
        bindings.remove("tun");
        assert!(validate(&bindings).is_ok());
        bindings.insert("exit".into(), "Alt+Q".into());
        assert!(validate(&bindings).is_err());
    }
}
