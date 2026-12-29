//! 仅在手动指定时运行浏览器集成测试。测试使用隔离状态和合成链接，所有真实
//! HTTP 写操作在本进程的随机回环地址完成，不读写系统代理、TUN 或用户数据。
use crate::{
    api,
    core::CoreManager,
    state::{StateStore, Subscription, new_id},
};
use std::{fs, process::Command};

// 用不存在的状态文件走正式启动路径。官网截图刻意开启了多个服务和定时任务，
// 不能把演示响应当作新装设置。这里也验证前端实际拿到的字段名和可选值。
#[test]
fn first_run_preferences() {
    let path = std::env::temp_dir().join(new_id()).join("state.json");
    let store = StateStore::from_file(path);
    let state = store.snapshot();
    assert!(!state.running && state.nodes.is_empty() && state.subscriptions.is_empty());
    assert!(!state.resume_system_proxy);
    assert!(
        state.ports.is_empty() && state.port_policies.is_empty() && state.port_templates.is_empty()
    );
    assert_eq!(store.quality.lock().unwrap().watch_minutes(), 0);
    assert!(!state.pac.enabled && state.pac.script.is_empty());
    assert!(state.selection.source.is_empty() && state.selection.choices.is_empty());
    assert_eq!(serde_json::json!(state.selection.mode), "rule");
    assert_eq!(
        serde_json::json!(state.display),
        serde_json::json!({
            "language":"zh-CN",
            "dashboard":["routes","monitor","quality","services","usage","subscription"]
        })
    );
    // wakeRestart 缺省值由界面和守护任务解释为开启，不能按布尔值 false 处理。
    assert_eq!(
        serde_json::json!(state.settings),
        serde_json::json!({
            "theme":"system", "appearance":{"accent":"", "fontSize":14, "blur":18, "glass":65, "shadow":45},
            "hideOnClose":true, "restoreSystemProxy":false,
            "systemPort":7890, "basePort":20001, "allowLan":false,
            "refreshMinutes":0, "testMinutes":0, "rules":[],
            "network":{
                "guard":false, "wakeRestart":null, "ipv6":false, "tcpConcurrent":false,
                "unifiedDelay":false, "sniff":false, "geoAuto":false, "dnsLog":false,
                "bypass":"", "dns":"", "dnsPolicy":"", "fakeIp":false, "fakeFilter":"",
                "tun":{"stack":"mixed", "mtu":1500, "strictRoute":false, "interface":"",
                       "excludeAddress":"", "dnsHijack":true}
            }
        })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "需要本机 Playwright 浏览器，运行 cargo test personalization_live_browser -- --ignored"]
async fn personalization_live_browser() {
    let root = std::env::temp_dir().join(new_id());
    let file = root.join("state.json");
    let store = StateStore::from_file(file.clone());
    {
        let mut state = store.data.write().unwrap();
        let mut nodes = crate::parser::parse_import(
            "proxies:\n - {name: 系统代理, type: http, server: 127.0.0.1, port: 8001}\n - {name: B, type: http, server: 127.0.0.1, port: 8002}",
            Some("sample".into())).unwrap();
        for (i, node) in nodes.iter_mut().enumerate() {
            node.enabled = true;
            node.local_port = 20001 + i as u16;
        }
        state.subscriptions.push(Subscription {
            id: "sample".into(),
            name: "选择订阅".into(),
            url: "https://sub.example/source?token=qr-private-example".into(),
            download_route: Default::default(),
            node_ids: nodes.iter().map(|n| n.id.clone()).collect(),
            updated_at: None,
            profile: Default::default(),
            quota: Default::default(),
        });
        state.nodes = nodes;
    }
    store.save().unwrap();
    // 入口只提交草稿，不含任何下载、系统代理或启动指令。
    crate::import_link::enqueue(
        "portshunt://import?url=https%3A%2F%2Flink.example%2Fsub%3Fkey%3Ddraft-private-example&name=Demo",
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = api::router(
        api::AppContext {
            store: store.clone(),
            cores: CoreManager::new(store.clone()),
        },
        address,
    );
    let service = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let output = tokio::task::spawn_blocking(move || {
        Command::new("node")
            .arg("scripts/check-personalization.cjs")
            .env("PORTSHUNT_PREFS_TEST", format!("http://{address}"))
            .env("PORTSHUNT_PREFS_UI", api::ui_key())
            .env("PORTSHUNT_PREFS_EDITOR", api::document_key())
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    service.abort();
    let data = StateStore::from_file(file.clone()).snapshot();
    let raw = fs::read_to_string(&file).unwrap();
    fs::remove_dir_all(root).unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(data.display.language, "system");
    assert_eq!(data.display.dashboard, crate::state::DisplaySettings::CARDS);
    assert_eq!(data.settings.network.tun.mtu, 1420);
    assert!(data.pac.enabled && data.pac.script.contains("{{PROXY}}"));
    assert_eq!(data.port_policies.len(), 1);
    assert!(!raw.contains("test-password-only"));
    assert!(!raw.contains("draft-private-example"));
    assert!(!data.running);
}
