use super::*;
use crate::profile::{Catalog, alias};
use serde_json::json;

fn fixture(port: u16) -> AppState {
    let mut state = AppState::default();
    for (src, p) in [(Some("A"), port), (Some("B"), 1), (None, 2)] {
        let import = format!("proxies: [{{name: Same, type: http, server: 127.0.0.1, port: {p}}}]");
        let mut n = crate::parser::parse_import(&import, src.map(str::to_owned))
            .unwrap()
            .remove(0);
        n.id = src.unwrap_or("manual-node").into();
        state.nodes.push(n);
    }
    let profile = serde_json::from_value(json!({
        "id":"custom:test", "name":"跨订阅", "groups":[
          {"id":"group:entry","name":"业务","kind":"select","members":["group:smart"]},
          {"id":"group:smart","name":"稳定性优先","kind":"smart","sources":["B","manual"],"include":"^Sa","exclude":"US"}],
        "rules":[{"kind":"suffix","value":"example.org","action":{"group":{"source":"custom:test","id":"group:entry"}}}]
    })).unwrap();
    state.advanced.profiles.push(profile);
    state.selection.source = "custom:test".into();
    state.advanced.links.insert("B".into(), "A".into());
    state
}

#[test]
fn dynamic_sources_duplicate_names_nested_groups_and_rules() {
    let mut state = fixture(5001);
    let profile = &state.advanced.profiles[0];
    let catalog = profile.catalog(&state, true).unwrap();
    assert!(!catalog.contains("A"));
    assert_eq!(catalog.groups[2].members, ["B", "manual-node"]);
    let config = catalog.config(&state, 0).unwrap();
    assert_eq!(
        config["rules"][0],
        format!("DOMAIN-SUFFIX,example.org,{}", alias("group:entry"))
    );
    assert_eq!(config["proxy-groups"][2]["type"], "select");
    assert_eq!(config["proxies"].as_array().unwrap().len(), 3);
    assert_eq!(config["proxies"][1]["dialer-proxy"], alias("A"));
    let mut fresh = state.nodes[1].clone();
    fresh.id = "fresh".into();
    state.nodes.push(fresh);
    assert!(Catalog::new(&state).contains("fresh"));
    state.nodes[3].name = "Same US".into();
    assert!(!Catalog::new(&state).contains("fresh"));
    let data = serde_json::to_string(&state).unwrap();
    let restored: AppState = serde_json::from_str(&data).unwrap();
    assert_eq!(
        Catalog::new(&restored).config(&restored, 0).unwrap(),
        config
    );
}

#[test]
fn broken_links_empty_filters_and_invalid_selections_fail_closed() {
    let mut state = fixture(5001);
    state.nodes.remove(0);
    let cfg = Catalog::new(&state).config(&state, 0).unwrap();
    assert_eq!(
        cfg["proxies"][0],
        json!({"name":alias("B"),"type":"reject"})
    );
    state.nodes.clear();
    let catalog = Catalog::new(&state);
    assert_eq!(catalog.groups[2].members, ["REJECT"]);
    assert_eq!(
        catalog.config(&state, 0).unwrap()["rules"][1],
        format!("MATCH,{}", alias("default"))
    );
    let mut state = fixture(5001);
    state
        .selection
        .choices
        .entry("custom:test".into())
        .or_default()
        .insert("default".into(), "missing".into());
    assert_eq!(Catalog::new(&state).groups[0].selected, "REJECT");
    state.advanced.links.insert("A".into(), "B".into());
    assert_eq!(
        path(&state, &state.nodes[0], None).err(),
        Some("代理链不能循环引用")
    );
    state.advanced.profiles[0].groups[0].members = vec!["group:entry".into()];
    assert!(Catalog::new(&state).config(&state, 0).is_err());
    state.advanced.profiles[0].groups[0].members = vec!["A".into()];
    state.advanced.profiles[0].groups[1].include = "(".into();
    assert!(Catalog::new(&state).config(&state, 0).is_err());
}

#[test]
fn independent_port_preserves_identity_and_forbids_implicit_fallback() {
    let mut state = fixture(5001);
    state.nodes[1].enabled = true;
    state.nodes[1].local_port = 20001;
    let owner = &state.nodes[1];
    assert_eq!(port_exit(&state, owner).id, "B");
    state.advanced.ports.insert(
        "B".into(),
        PortRoute {
            via: Some("manual-node".into()),
            ..Default::default()
        },
    );
    assert_eq!(port_path(&state, owner).unwrap()[0].id, "manual-node");
    assert_eq!(path(&state, owner, None).unwrap()[0].id, "A");
    state.advanced.ports.get_mut("B").unwrap().selected = Some("missing".into());
    assert!(port_blocked(&state, owner));
    state.nodes[1].enabled = false;
    prune(&mut state);
    assert!(state.advanced.ports.is_empty());
    state.nodes[0].proxy["type"] = json!("direct");
    assert!(path(&state, &state.nodes[1], None).is_err());
    state.nodes[0].proxy["type"] = json!("http");
    state.nodes[0].proxy["Dialer-Proxy"] = json!("DIRECT");
    assert!(path(&state, &state.nodes[1], None).is_err());
}

// 模拟第一跳并直接在同一 TCP 流中处理下一跳。第二跳地址在本机根本没有代理在监听，
// 若拨号顺序反了或丢失前置，测试就无法收到末端的 HTTP 请求，也不会访问任何公网目标。
#[cfg(all(
    any(windows, all(target_os = "macos", target_arch = "aarch64")),
    not(feature = "signed-helpers")
))]
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn real_core_chained_system_probe_and_fixed_hot_reload() {
    use crate::{
        core::CoreManager,
        state::{StateStore, new_id},
    };
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let root = std::env::temp_dir().join(new_id());
    let store = StateStore::from_file(root.join("state.json"));
    let manager = CoreManager::new(store.clone());
    let mock = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut state = fixture(mock.local_addr().unwrap().port());
    let (local, held) = crate::core::reserve_test_port();
    state.nodes[1].enabled = true;
    state.nodes[1].local_port = local;
    *store.data.write().unwrap() = state.clone();
    manager
        .validate_snapshot(state.clone(), "custom:test".into())
        .unwrap();
    let server = tokio::spawn(async move {
        for hops in [1, 2, 2, 2] {
            let (stream, _) = mock.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            for part in 0..=hops {
                let mut start = String::new();
                assert!(reader.read_line(&mut start).await.unwrap() > 0);
                loop {
                    let mut line = String::new();
                    assert!(reader.read_line(&mut line).await.unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                if part == hops {
                    assert!(start.contains("/ok "));
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    reader
                        .get_mut()
                        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                        .await
                        .unwrap();
                } else {
                    if hops == 2 && part == 0 {
                        assert!(start.starts_with("CONNECT 127.0.0.1:1 "), "{start}");
                    } else {
                        assert!(start.starts_with("CONNECT example.invalid:80 "), "{start}");
                    }
                    reader
                        .get_mut()
                        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                        .await
                        .unwrap();
                }
            }
        }
    });
    let ep = manager
        .probe_endpoint(state.clone(), "custom:test")
        .unwrap();
    let target = "http://example.invalid/ok";
    for id in ["A", "B"] {
        let sample = crate::jobs::probe(ep.proxy(id).unwrap(), target)
            .await
            .unwrap();
        assert!(sample.first_ms.is_none(), "上游明确关闭了连接");
    }
    let fetch = |port| async move {
        let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{port}")).unwrap();
        reqwest::Client::builder()
            .no_proxy()
            .proxy(proxy)
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap()
            .get(target)
            .send()
            .await
            .is_ok_and(|r| r.status().as_u16() == 204)
    };
    let system = manager.prepare_system(&state).unwrap();
    assert!(fetch(system.port).await);
    drop(held);
    manager.start().unwrap();
    assert!(fetch(local).await);
    server.await.unwrap();
    manager
        .edit_nodes(|s| {
            s.nodes.remove(0);
            Ok(())
        })
        .unwrap();
    assert!(port_blocked(&store.snapshot(), &state.nodes[1]));
    assert!(!fetch(local).await);
    assert!(manager.system_endpoint().is_none());
    manager.stop().unwrap();
    drop(system);
    drop(manager);
    let _ = std::fs::remove_dir_all(root);
}
