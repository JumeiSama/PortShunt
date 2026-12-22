use super::*;
use crate::{core::CoreManager, state::StateStore};
use std::{fs, path::PathBuf, sync::Arc};

struct Fixture {
    root: PathBuf,
    store: Arc<StateStore>,
    manager: Arc<CoreManager>,
    ports: [u16; 3],
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.manager.stop();
        let _ = fs::remove_dir_all(&self.root);
    }
}

// 只允许使用本机短暂探测过的空闲端口，且所有代理均指向回环地址。
// 不依赖默认端口、真实配置或系统代理，不会自动运行智能测速。
fn fixture() -> Fixture {
    let root = std::env::temp_dir().join(new_id());
    let store = StateStore::from_file(root.join("state.json"));
    let manager = CoreManager::new(store.clone());
    let mut held = vec![];
    let ports = std::array::from_fn(|_| {
        loop {
            let tcp = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = tcp.local_addr().unwrap().port();
            if (1024..=60000).contains(&port)
                && !(23456..=23465).contains(&port)
                && let Ok(udp) = UdpSocket::bind(("127.0.0.1", port))
            {
                held.push((tcp, udp));
                break port;
            }
        }
    });
    let mut state = store.data.write().unwrap();
    for i in 0..6 {
        let mut node=crate::parser::parse_import(&format!("proxies: [{{name: '同名节点', type: http, server: 127.0.0.1, port: {}, username: tester, password: private-sample}}]",3000+i),None).unwrap().remove(0);
        node.id = format!("node-{i}");
        if i < 2 {
            node.enabled = true;
            node.local_port = *ports.get(i).unwrap();
        }
        state.nodes.push(node);
    }
    state.nodes[0].name = "同名节点 <b> & 1".into();
    state.ports.insert(
        ports[0],
        PortInfo {
            note: "办公 <img>".into(),
            tags: vec!["内网".into(), "A&B".into()],
            missing: None,
        },
    );
    state
        .advanced
        .links
        .insert("node-2".into(), "node-3".into());
    state.advanced.ports.insert(
        "node-0".into(),
        PortRoute {
            via: Some("node-2".into()),
            candidates: vec!["node-4".into()],
            selected: Some("node-4".into()),
        },
    );
    drop(state);
    Fixture {
        root,
        store,
        manager,
        ports,
    }
}

impl Fixture {
    fn run(&self, request: Value) -> Result<Value, String> {
        self.manager
            .port_templates(serde_json::from_value(request).unwrap())
    }
    fn save(&self, name: &str) -> String {
        let prior = self.run(json!({"action":"list"})).unwrap();
        self.run(json!({"action":"save","revision":prior["revision"],"name":name}))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    }
    fn preview(&self, id: &str) -> Value {
        self.run(json!({"action":"preview","id":id})).unwrap()
    }
    fn apply(&self, review: &Value, start: bool, consent: bool) -> Result<Value, String> {
        self.run(json!({"action":"apply","id":review["id"],"revision":review["revision"],"start":start,"consent":consent}))
    }
    fn mutate(&self) {
        let [first, _, extra] = self.ports;
        self.manager
            .edit_nodes(|s| {
                s.nodes[0].enabled = false;
                s.nodes[0].local_port = 0;
                s.nodes[1].local_port = extra;
                s.nodes[5].enabled = true;
                s.nodes[5].local_port = first;
                s.ports.get_mut(&first).unwrap().tags = vec!["新标签".into()];
                s.nodes[0].favorite = true;
                Ok(())
            })
            .unwrap();
        self.store.save().unwrap();
    }
    fn unchanged_after_error(&self, review: &Value, start: bool, consent: bool) -> String {
        let before = json!(self.store.snapshot());
        let failed = self.apply(review, start, consent).unwrap_err();
        assert_eq!(json!(self.store.snapshot()), before, "{failed}");
        failed
    }
}

#[test]
fn exact_restore_with_routes_tags_and_explicit_consent() {
    let fixture = fixture();
    let id = fixture.save("  工作日 ");
    let [first, second, extra] = fixture.ports;
    let saved = fixture.store.snapshot();
    let copy = json!(&saved.port_templates);
    assert!(!copy.to_string().contains("private-sample"));
    assert!(!copy.to_string().contains("127.0.0.1"));
    assert_eq!(copy[0]["name"], "工作日");
    fixture.mutate();
    // 非模板部分的变化不能丢失。待重绑记录仍禁止转发，保留原备注。
    let reserved = (20000..21000).find(|p| !fixture.ports.contains(p)).unwrap();
    fixture.store.data.write().unwrap().ports.insert(
        reserved,
        PortInfo {
            note: "保留".into(),
            tags: vec![],
            missing: Some("失效".into()),
        },
    );
    let review = fixture.preview(&id);
    assert!(review["requiresConsent"].as_bool().unwrap());
    assert!(!review.to_string().contains("private-sample"));
    let find = |port| {
        review["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["port"] == port)
            .unwrap()
    };
    assert_eq!(find(first)["action"], "route");
    assert_eq!(
        find(first)["after"]["paths"],
        json!([["node-3", "node-2", "node-0"], ["node-4"]])
    );
    assert_eq!(find(second)["action"], "add");
    assert_eq!(find(extra)["action"], "remove");
    assert!(
        fixture
            .unchanged_after_error(&review, false, false)
            .contains("先确认")
    );
    fixture.apply(&review, false, true).unwrap();
    let after = StateStore::from_file(fixture.root.join("state.json")).snapshot();
    assert!(after.nodes[0].favorite);
    assert_eq!(after.nodes[0].local_port, first);
    assert_eq!(after.nodes[1].local_port, second);
    assert!(!after.nodes[5].enabled && after.nodes[5].local_port == 0);
    assert_eq!(after.blocked(), [reserved]);
    assert_eq!(after.ports[&reserved].note, "保留");
    assert_eq!(json!(after.ports[&first]), json!(saved.ports[&first]));
    assert_eq!(json!(after.advanced.ports), json!(saved.advanced.ports));
    assert_eq!(advanced::port_exit(&after, &after.nodes[0]).id, "node-4");
    assert_eq!(after.advanced.links, saved.advanced.links);
    assert!(
        fixture
            .unchanged_after_error(&review, false, true)
            .contains("刷新预览")
    );
    fixture.run(json!({"action":"remove","id":id})).unwrap();
    assert!(fixture.store.snapshot().port_templates.is_empty());
    let mut old = json!(after);
    old.as_object_mut().unwrap().remove("portTemplates");
    assert!(
        serde_json::from_value::<AppState>(old)
            .unwrap()
            .port_templates
            .is_empty()
    );
}

#[test]
fn missing_primary_candidate_transit_drift_and_reservation_fail_closed() {
    let fixture = fixture();
    let id = fixture.save("office");
    fixture.mutate();
    let state = fixture.store.snapshot();
    for case in 0..7 {
        let mut next = state.clone();
        match case {
            0..=2 => next
                .nodes
                .retain(|n| n.id != format!("node-{}", [0, 2, 4][case])),
            3 => {
                next.advanced.links.clear();
            }
            4 => next.nodes[0].server = "localhost".into(),
            5 => next.ports.entry(fixture.ports[1]).or_default().missing = Some("已移除".into()),
            6 => next.port_templates[0].entries[0].port = 23456,
            _ => unreachable!(),
        }
        *fixture.store.data.write().unwrap() = next;
        let review = fixture.preview(&id);
        assert!(
            review["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["issue"].is_string()),
            "{review}"
        );
        fixture.unchanged_after_error(&review, false, true);
    }
    let mut duplicate = state;
    let entry = duplicate.port_templates[0].entries[0].clone();
    duplicate.port_templates[0].entries.push(entry);
    *fixture.store.data.write().unwrap() = duplicate;
    assert!(fixture.run(json!({"action":"preview","id":id})).is_err());
}

#[test]
fn stale_preview_conflict_and_invalid_names_do_not_overwrite() {
    let fixture = fixture();
    let list = fixture.run(json!({"action":"list"})).unwrap();
    for name in ["", "临时\n配置"] {
        assert!(
            fixture
                .run(json!({"action":"save","revision":list["revision"],"name":name}))
                .is_err()
        );
    }
    let id = fixture.save("work");
    assert!(
        fixture
            .run(json!({"action":"save","revision":list["revision"],"name":" work "}))
            .is_err()
    );
    assert!(
        serde_json::from_value::<Command>(
            json!({"action":"save","name":"x","revision":"","entries":[]})
        )
        .is_err()
    );
    let review = fixture.preview(&id);
    {
        let _udp = UdpSocket::bind(("127.0.0.1", fixture.ports[0])).unwrap();
        assert!(
            fixture
                .unchanged_after_error(&review, false, true)
                .contains("占用")
        );
    }
    {
        let _tcp = TcpListener::bind(("127.0.0.1", fixture.ports[0])).unwrap();
        assert!(
            fixture
                .unchanged_after_error(&review, false, true)
                .contains("占用")
        );
    }
    fixture
        .store
        .data
        .write()
        .unwrap()
        .advanced
        .ports
        .get_mut("node-0")
        .unwrap()
        .selected = None;
    assert!(
        fixture
            .unchanged_after_error(&review, false, true)
            .contains("刷新预览")
    );
    assert!(fixture.preview(&id)["requiresConsent"].as_bool().unwrap());
}

#[test]
fn failed_save_or_start_keeps_both_memory_and_disk() {
    let fixture = fixture();
    let id = fixture.save("work");
    fixture.mutate();
    let review = fixture.preview(&id);
    // 用同名文件占住运行目录，稳定制造真实启动失败。未使用任何系统接口。
    fs::write(fixture.root.join("runtime"), "occupied").unwrap();
    fixture.unchanged_after_error(&review, true, true);
    let disk = StateStore::from_file(fixture.root.join("state.json")).snapshot();
    assert_eq!(json!(disk), json!(fixture.store.snapshot()));
    fs::remove_file(fixture.root.join("state.json")).unwrap();
    fs::create_dir(fixture.root.join("state.json")).unwrap();
    assert!(
        fixture
            .unchanged_after_error(&review, false, true)
            .contains("替换配置")
    );
    assert!(fixture.run(json!({"action":"remove","id":id})).is_err());
    assert_eq!(fixture.store.snapshot().port_templates.len(), 1);
    assert!(!fs::read_dir(&fixture.root).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")
    }));
}

#[cfg(all(
    any(windows, all(target_os = "macos", target_arch = "aarch64")),
    not(feature = "signed-helpers")
))]
#[test]
fn real_start_hot_apply_and_disk_failure_rollback() {
    let fixture = fixture();
    let first = fixture.save("work");
    fixture.mutate();
    let second = fixture.save("home");
    let original = fixture.preview(&first);
    assert_eq!(
        fixture.apply(&original, true, true).unwrap()["running"],
        true
    );
    let [a, b, c] = fixture.ports;
    assert_eq!(fixture.manager.listening_port("node-0"), Some(a));
    assert_eq!(fixture.manager.listening_port("node-1"), Some(b));
    let changed = fixture.preview(&second);
    assert_eq!(
        fixture.apply(&changed, false, true).unwrap()["running"],
        true
    );
    assert_eq!(fixture.manager.listening_port("node-5"), Some(a));
    assert_eq!(fixture.manager.listening_port("node-1"), Some(c));
    // 热更新已在真实内核上完成，但原子替换遇到同名目录。应恢复前一组绑定。
    let review = fixture.preview(&first);
    fs::remove_file(fixture.root.join("state.json")).unwrap();
    fs::create_dir(fixture.root.join("state.json")).unwrap();
    assert!(
        fixture
            .unchanged_after_error(&review, false, true)
            .contains("替换配置")
    );
    assert_eq!(fixture.manager.listening_port("node-5"), Some(a));
    assert_eq!(fixture.manager.listening_port("node-1"), Some(c));
    assert!(std::net::TcpStream::connect(("127.0.0.1", a)).is_ok());
    assert!(std::net::TcpStream::connect(("127.0.0.1", c)).is_ok());
}

// Playwright 从测试进程领取单次回环 API 地址和密钥，其他请求全部在脚本内拦截。
// 测试结束时 Fixture 回收固定入口、内核及整个临时目录。
#[cfg(all(
    any(windows, all(target_os = "macos", target_arch = "aarch64")),
    not(feature = "signed-helpers")
))]
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "需要本机 Playwright 浏览器，运行 cargo test templates_live_browser -- --ignored"]
async fn templates_live_browser() {
    let fixture = fixture();
    let original = fixture.save("工作 <script>");
    fixture.mutate();
    let blocked = fixture.save("已失效");
    {
        let mut s = fixture.store.data.write().unwrap();
        let invalid = &mut s.port_templates[1].entries[0];
        invalid.id = "missing-id".into();
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = crate::api::router(
        crate::api::AppContext {
            store: fixture.store.clone(),
            cores: fixture.manager.clone(),
        },
        address,
    );
    let service = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let output = tokio::task::spawn_blocking(move || {
        std::process::Command::new("node")
            .arg("scripts/check-templates.cjs")
            .env("PORTSHUNT_TEMPLATE_TEST", format!("http://{address}"))
            .env("PORTSHUNT_TEMPLATE_KEY", crate::api::ui_key())
            .env("PORTSHUNT_TEMPLATE_FIRST", original)
            .env("PORTSHUNT_TEMPLATE_BLOCKED", blocked)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    service.abort();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(fixture.store.snapshot().running);
    assert_eq!(
        fixture.manager.listening_port("node-5"),
        Some(fixture.ports[0])
    );
    assert_eq!(fixture.store.snapshot().port_templates.len(), 2);
}
