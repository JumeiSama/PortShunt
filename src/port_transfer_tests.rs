use super::*;
use std::{fs, path::PathBuf};

// 仅用动态分配的回环端口、临时目录和示例节点，避免触碰默认下载目录或真实代理设置。
struct Sample {
    dir: PathBuf,
    port: u16,
    state: AppState,
}
impl Sample {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(new_id());
        fs::create_dir(&dir).unwrap();
        let (port, _held) = crate::core::reserve_test_port();
        let mut state = AppState {
            nodes: parse_import(
                "proxies: [{name: first, type: http, server: example.invalid, port: 8433, username: tester, password: secret-test-token}, {name: second, type: http, server: example.invalid, port: 8434}]",
                None
            ).unwrap(),
            ..Default::default()
        };
        state.nodes[0].enabled = true;
        state.nodes[0].local_port = port;
        state.nodes[0].name = "=测试，A,\"B\"\r\n<img>".into();
        state.ports.insert(
            port,
            PortInfo {
                note: "'=办公, \"我的\" <script>".into(),
                tags: vec!["一 | 二".into(), "中文".into()],
                missing: None,
            },
        );
        Self { dir, port, state }
    }

    // 使用实际写入器，以同一个导出文件验证 BOM、换行、扩展名、转义和读取路径。
    fn save(&self, format: &str) -> PathBuf {
        let (ext, body) = encode(
            &self.state,
            &[&self.state.nodes[0]],
            format,
            "::1".parse().unwrap(),
        )
        .unwrap();
        let Json(file) = ports::write_export_in(&self.dir, format, ext, &body).unwrap();
        PathBuf::from(file["path"].as_str().unwrap())
    }

    fn request(&self, format: &str) -> Request {
        let text = fs::read_to_string(self.save(format)).unwrap();
        assert!(!text.contains("secret-test-token"));
        assert!(!text.contains("example.invalid"));
        serde_json::from_value(json!({"text":text})).unwrap()
    }
    fn unassign(&self) -> AppState {
        let mut state = self.state.clone();
        state.nodes[0].enabled = false;
        state.nodes[0].local_port = 0;
        state.ports.clear();
        state
    }
}

impl Drop for Sample {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn review(state: &AppState, req: &Request) -> Preview {
    preview(
        state,
        state.settings.allow_lan,
        req,
        parse(&req.text).unwrap(),
    )
    .unwrap()
}

#[test]
fn files_round_trip_with_duplicates_quotes_and_manual_txt_matching() {
    let mut sample = Sample::new();
    for format in ["txt", "http", "socks5", "csv", "json"] {
        let mut req = sample.request(format);
        assert_eq!(review(&sample.state, &req).rows[0].action, "keep");
        let mut next = sample.unassign();
        let has_labels = matches!(format, "csv" | "json");
        if !has_labels {
            assert_eq!(
                review(&next, &req).rows[0].issue.as_deref(),
                Some("请指定本地节点")
            );
            req.choices.insert(sample.port, next.nodes[0].id.clone());
        }
        let rev = review(&next, &req).revision;
        review(&next, &req).apply(&mut next, &rev, false).unwrap();
        assert!(next.nodes[0].enabled);
        assert_eq!(next.nodes[0].local_port, sample.port);
        assert!(!next.nodes[1].enabled);
        if has_labels {
            assert_eq!(json!(sample.state.ports), json!(next.ports));
        } else {
            assert!(next.ports.is_empty());
        }
    }

    sample.state.nodes[1].name = sample.state.nodes[0].name.clone();
    let mut csv = sample.request("csv");
    let json = sample.request("json");
    let mut next = sample.unassign();
    assert!(review(&next, &csv).rows[0].issue.is_some());
    csv.choices.insert(sample.port, next.nodes[0].id.clone());
    assert!(review(&next, &csv).rows[0].issue.is_none());
    assert!(review(&next, &json).rows[0].issue.is_none());
    next.nodes[0].server = "other.invalid".into();
    assert!(review(&next, &json).rows[0].issue.is_some());
}

#[test]
fn malformed_files_and_conflicts_do_not_mutate_other_ports() {
    for invalid in [
        "",
        "proxies: []",
        "http://user:pass@127.0.0.1:20004",
        "{\"format\":\"backup\",\"entries\":[]}",
        "127.0.0.1:3000\nsocks5://[::1]:3000",
        "地址,端口,节点,备注,标签\n127.0.0.1,20000,\"x,unfinished,",
        "地址,端口,节点,备注,标签\n127.0.0.1,20000,x,a,b,c",
    ] {
        assert!(parse(invalid).is_err(), "{invalid}");
    }
    let sample = Sample::new();
    let mut req = sample.request("json");
    let mut next = sample.unassign();
    next.nodes[1].local_port = sample.port;
    next.nodes[1].enabled = true;
    assert!(review(&next, &req).rows[0].issue.is_some());

    let mut next = sample.unassign();
    let (in_use, _held) = crate::core::reserve_test_port();
    req.text = format!("127.0.0.1:{}\n127.0.0.1:{in_use}", sample.port);
    req.choices.insert(sample.port, next.nodes[0].id.clone());
    req.choices.insert(in_use, next.nodes[1].id.clone());
    let p = review(&next, &req);
    assert!(p.rows[0].issue.is_none());
    assert_eq!(p.rows[1].issue.as_deref(), Some("端口已被其他程序占用"));
    let rev = p.revision.clone();
    assert!(p.apply(&mut next, &rev, false).is_err());
    assert!(!next.nodes[0].enabled);

    for reserved in [0, 80, 7890, 23456, 23465, 65535] {
        req.text = format!("127.0.0.1:{reserved}");
        req.choices.insert(reserved, next.nodes[0].id.clone());
        assert!(review(&next, &req).rows[0].issue.is_some());
    }
    next.ports.insert(
        sample.port,
        PortInfo {
            missing: Some("旧订阅".into()),
            ..Default::default()
        },
    );
    assert!(
        review(&next, &sample.request("csv")).rows[0]
            .issue
            .is_some()
    );
}

#[test]
fn import_requires_current_preview_and_lan_consent() {
    let sample = Sample::new();
    let req = sample.request("json");
    let mut next = sample.unassign();
    let revision = review(&next, &req).revision;
    next.settings.allow_lan = true;
    let fresh = review(&next, &req);
    assert!(fresh.lan);
    assert!(fresh.apply(&mut next, &revision, true).is_err());
    let revision = review(&next, &req).revision;
    assert!(
        review(&next, &req)
            .apply(&mut next, &revision, false)
            .is_err()
    );
    assert!(!next.nodes[0].enabled);
    review(&next, &req)
        .apply(&mut next, &revision, true)
        .unwrap();
    next.ports.get_mut(&sample.port).unwrap().note = "新的备注".into();
    let now = review(&next, &req);
    assert_eq!(now.rows[0].action, "notes");
    assert_eq!(now.rows[0].before.as_ref().unwrap().note, "新的备注");
    assert!(now.apply(&mut next, &revision, true).is_err());
}

#[test]
fn policy_revisions_and_legacy_csv_preserve_preview_intent() {
    let sample = Sample::new();
    let mut next = sample.unassign();
    next.nodes[0].name = "旧节点".into();
    let req = Request {
        text: format!(
            "{}{CSV_HEADER}\r\n127.0.0.1,{},\"旧节点\",\"示例\",\"[]\"\r\n",
            '\u{feff}', sample.port
        ),
        choices: Default::default(),
        revision: None,
        consent: false,
    };
    let current = review(&next, &req);
    assert!(current.rows[0].selectable);
    assert_eq!(current.rows[0].after.tags, ["[]"]);
    assert_eq!(current.rows[0].label.as_ref().unwrap().0, "旧节点");
    // 修改访问策略时，即使修改前后全局局域网都关闭，也需要让用户重新核对。
    next.port_policies.insert(
        sample.port,
        serde_json::from_value(json!({
            "lan":"local","networks":[],"revision":"new","limitMiB":8,
            "warning":80,"cycle":"month"
        }))
        .unwrap(),
    );
    let updated = review(&next, &req);
    assert_eq!(current.lan, updated.lan);
    assert!(updated.apply(&mut next, &current.revision, true).is_err());
}

#[tokio::test]
#[ignore = "需要本机 Playwright，运行 cargo test port_transfer_live_browser -- --ignored"]
async fn port_transfer_live_browser() {
    let sample = Sample::new();
    let csv = sample.save("csv");
    let txt = sample.save("socks5");
    let store = StateStore::from_file(sample.dir.join("state.json"));
    let ctx = AppContext {
        store: store.clone(),
        cores: CoreManager::new(store.clone()),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = super::super::router(ctx, address);
    let service = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    for engine in ["chromium", "webkit"] {
        *store.data.write().unwrap() = sample.unassign();
        let mut command = std::process::Command::new("node");
        command
            .arg("scripts/check-port-transfer.cjs")
            .env("PORTSHUNT_TRANSFER_URL", format!("http://{address}"))
            .env("PORTSHUNT_TRANSFER_KEY", super::super::ui_key())
            .env("PORTSHUNT_TRANSFER_EDITOR", super::super::document_key())
            .env("PORTSHUNT_TRANSFER_CSV", &csv)
            .env("PORTSHUNT_TRANSFER_TXT", &txt)
            .env("PORTSHUNT_TRANSFER_ENGINE", engine);
        let run = tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap();
        assert!(
            run.status.success(),
            "{engine} {}",
            String::from_utf8_lossy(&run.stderr)
        );
        let saved = StateStore::from_file(sample.dir.join("state.json")).snapshot();
        assert_eq!(saved.nodes[0].local_port, sample.port);
        assert!(saved.nodes[0].enabled);
        assert_eq!(json!(saved.ports), json!(sample.state.ports));
        assert!(!saved.running);
    }
    service.abort();
}
