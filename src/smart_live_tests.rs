//! 每个中转只接受指定的下一个出口，内层代理端口实际没有服务。这样即使有人误将
//! 测试改成“只看状态 JSON”，真正的路径次序、回滚和失效阻断也无法蒙混过关。
use super::*;
use crate::{advanced::PortRoute, state::new_id};
use std::{net::UdpSocket, path::PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

async fn upstream(exit_port: u16, label: char) -> u16 {
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = socket.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = socket.accept().await {
            let mut reader = BufReader::new(stream);
            for expected in [
                format!("CONNECT 127.0.0.1:{exit_port} "),
                "CONNECT example.invalid:80 ".into(),
                "GET /ok ".into(),
            ] {
                let mut line = String::new();
                if reader.read_line(&mut line).await.unwrap_or_default() == 0 {
                    break;
                }
                assert!(line.starts_with(&expected), "{line}");
                while line != "\r\n" {
                    line.clear();
                    assert!(reader.read_line(&mut line).await.unwrap() > 0);
                }
                if expected.starts_with("CONNECT") {
                    reader
                        .get_mut()
                        .write_all(b"HTTP/1.1 200 OK\r\n\r\n")
                        .await
                        .unwrap();
                } else {
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: 1\r\nConnection: close\r\n\r\n{label}"
                    );
                    reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
                }
            }
        }
    });
    port
}

struct Live {
    root: PathBuf,
    manager: Arc<CoreManager>,
    port: u16,
}
impl Drop for Live {
    fn drop(&mut self) {
        self.manager.system_run.lock().unwrap().take();
        let _ = self.manager.stop();
        let _ = fs::remove_dir_all(&self.root);
    }
}
impl Live {
    async fn start() -> Self {
        let root = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let manager = CoreManager::new(store.clone());
        let a = upstream(1, 'A').await;
        let b = upstream(2, 'B').await;
        let port = loop {
            let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let p = tcp.local_addr().unwrap().port();
            if (1024..=60000).contains(&p)
                && !(23456..=23465).contains(&p)
                && UdpSocket::bind(("127.0.0.1", p)).is_ok()
            {
                break p;
            }
        };
        let mut state = AppState::default();
        for (id, remote) in [("A", 1), ("B", 2), ("transit-A", a), ("transit-B", b)] {
            let raw =
                format!("proxies: [{{name: 同名, type: http, server: 127.0.0.1, port: {remote}}}]");
            let mut n = crate::parser::parse_import(&raw, Some(format!("feed-{id}")))
                .unwrap()
                .remove(0);
            n.id = id.into();
            if id == "A" {
                n.enabled = true;
                n.local_port = port;
            }
            state.nodes.push(n);
        }
        // A 的共享路径故意也用 B 的中转，只有端口专用设置优先时 A 才能到达。
        for id in ["A", "B"] {
            state.advanced.links.insert(id.into(), "transit-B".into());
        }
        state.advanced.ports.insert(
            "A".into(),
            PortRoute {
                via: Some("transit-A".into()),
                candidates: vec!["B".into()],
                selected: None,
            },
        );
        *store.data.write().unwrap() = state;
        let live = Self {
            root,
            manager,
            port,
        };
        live.manager.start().unwrap();
        live
    }

    async fn exit(&self) -> Option<String> {
        let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{}", self.port)).unwrap();
        reqwest::Client::builder()
            .no_proxy()
            .proxy(proxy)
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap()
            .get("http://example.invalid/ok")
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .text()
            .await
            .ok()
    }
    fn round(&self) -> Round {
        Round {
            system: self.manager.system_endpoint(),
            fixed: Round::fixed_endpoint(&self.manager),
            generation: self.manager.generation.load(Ordering::SeqCst),
            signature: Round::signature(&self.manager.store.snapshot()),
        }
    }
    fn change(&self, round: Round, id: &str) -> bool {
        let change = Change {
            kernel: Kernel::Fixed,
            id: "A".into(),
            next: id.into(),
            key: "port:A".into(),
        };
        !self.manager.apply_smart(round, vec![change]).is_empty()
    }
    fn template(&self, body: Value) -> Result<Value, String> {
        self.manager
            .port_templates(serde_json::from_value(body).unwrap())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn fixed_exit_and_template_rollback_preserve_the_actual_chain() {
    let live = Live::start().await;
    let store = &live.manager.store;
    let current = live.template(json!({"action":"list"})).unwrap();
    let saved = live
        .template(json!({"action":"save","name":"primary","revision":current["revision"]}))
        .unwrap();
    assert_eq!(live.exit().await.as_deref(), Some("A"));

    // 在模板之后设置访问策略和配额。应用旧模板时它们仍按号码生效，不跟随出口移动。
    let form = json!({"action":"save","port":live.port,"revision":"","form":{
        "lan":"local","networks":[],"username":"","password":"","requireAuth":false,
        "limitMiB":2,"warning":80,"cycle":"manual"}});
    let policy = live
        .manager
        .port_policy(serde_json::from_value(form).unwrap())
        .unwrap();
    let key = live.port.to_string();
    assert_eq!(policy[&key]["lan"], "local");

    // 探测途中修改了无关偏好，提交选择绝不能把它覆盖为旧值。
    let round = live.round();
    store
        .update_preferences(|s| s.display.language = "en".into())
        .unwrap();
    assert!(live.change(round, "B"));
    assert_eq!(live.exit().await.as_deref(), Some("B"));
    let file = live.root.join("state.json");
    let disk = StateStore::from_file(file.clone()).snapshot();
    assert_eq!(disk.display.language, "en");
    assert_eq!(disk.advanced.ports["A"].selected.as_deref(), Some("B"));

    // 制造同步临时文件成功、最终重命名失败，分别覆盖后台选择和前台模板两种操作。
    // 两次都必须实际回到 B，经 transit-B 拿到专属响应，不能只保留一个“可连接”的监听。
    let preview = live
        .template(json!({"action":"preview","id":saved["id"]}))
        .unwrap();
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(!live.change(live.round(), "A"));
    assert_eq!(live.exit().await.as_deref(), Some("B"));
    let error = live
        .template(
            json!({"action":"apply","id":saved["id"],"revision":preview["revision"],
        "start":false,"consent":true}),
        )
        .unwrap_err();
    assert!(error.contains("替换配置"), "{error}");
    assert_eq!(live.exit().await.as_deref(), Some("B"));
    fs::remove_dir(&file).unwrap();
    live.template(
        json!({"action":"apply","id":saved["id"],"revision":preview["revision"],
        "start":false,"consent":true}),
    )
    .unwrap();
    assert_eq!(live.exit().await.as_deref(), Some("A"));
    let retained = live
        .manager
        .port_policy(crate::port_access::Request::List)
        .unwrap();
    assert_eq!(retained[&key]["revision"], policy[&key]["revision"]);
    assert!(retained[&key]["usage"]["used"].as_u64().unwrap() > 0);
    assert!(live.change(live.round(), "B"));

    // 刷新后新账号的名称、地址与旧中转完全相同，只有 ID 不同。不能按名称续接、
    // 隐式切回主节点，或让迟到的历史探测改变当前策略。
    let stale = live.round();
    live.manager
        .edit_nodes_saved(|s| {
            s.nodes.iter_mut().find(|n| n.id == "transit-B").unwrap().id = "replacement".into();
            Ok(())
        })
        .unwrap();
    assert!(!live.change(stale, "A"));
    assert!(!live.change(live.round(), "replacement"));
    assert!(!live.change(live.round(), "B"));
    assert!(live.exit().await.is_none());
    let snapshot = store.snapshot();
    assert!(advanced::port_blocked(&snapshot, &snapshot.nodes[0]));
    // 以新探测明确恢复主节点，使用本端口自己的前置，不能继承已经失效的共享前置。
    assert!(live.change(live.round(), "A"));
    assert_eq!(live.exit().await.as_deref(), Some("A"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn shared_round_updates_both_engines_and_reverts_failed_commits() {
    let live = Live::start().await;
    let store = &live.manager.store;
    store
        .update_preferences(|s| {
            s.selection.source = "custom:two".into();
            s.advanced.profiles.push(
                serde_json::from_value(json!({
                    "id":"custom:two", "name":"跨来源", "groups":[{
                        "id":"group:smart", "name":"智能选择", "kind":"smart", "members":["A","B"]
                    }]
                }))
                .unwrap(),
            );
        })
        .unwrap();
    let engine = live.manager.prepare_system(&store.snapshot()).unwrap();
    *live.manager.system_run.lock().unwrap() =
        Some(system_runtime::SystemRun::loopback_for_tests(engine));
    let ep = live.manager.system_endpoint().unwrap();
    let selected = || async {
        let data = advanced::control(&ep, reqwest::Method::GET, &alias("group:smart"))
            .unwrap()
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        data["now"].as_str().unwrap().to_owned()
    };
    let apply = |exit: &'static str| {
        let manager = live.manager.clone();
        let round = live.round();
        tokio::task::spawn_blocking(move || {
            let changes =
                [(Kernel::System, "group:smart"), (Kernel::Fixed, "A")].map(|(kernel, id)| {
                    Change {
                        kernel,
                        id: id.into(),
                        key: id.into(),
                        next: exit.into(),
                    }
                });
            manager.apply_smart(round, changes.into())
        })
    };
    assert_eq!(selected().await, alias("A"));
    assert_eq!(apply("B").await.unwrap(), ["group:smart", "A"]);
    assert_eq!(selected().await, alias("B"));
    assert_eq!(live.exit().await.as_deref(), Some("B"));
    let file = live.root.join("state.json");
    let disk = StateStore::from_file(file.clone()).snapshot();
    assert_eq!(disk.selection.choices["custom:two"]["group:smart"], "B");
    assert_eq!(disk.advanced.ports["A"].selected.as_deref(), Some("B"));

    // 通过两个内核自己的反馈确认回滚，不以 AppState 的结果替代真实 selector 或实际代理流量。
    fs::remove_file(&file).unwrap();
    fs::create_dir(file).unwrap();
    assert!(apply("A").await.unwrap().is_empty());
    assert_eq!(selected().await, alias("B"));
    assert_eq!(live.exit().await.as_deref(), Some("B"));
    assert_eq!(
        store.snapshot().selection.choices["custom:two"]["group:smart"],
        "B"
    );
}
