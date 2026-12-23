//! 跑真实的端口分配、mihomo 热重载和检测队列。唯一替换的是回显网址与回显内容，
//! HTTP 代理只监听本机，自己应答每跳 CONNECT，不连接任何上游或外部 DNS。
use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Notify,
};

struct Fixture {
    ctx: AppContext,
    root: std::path::PathBuf,
    primary: TcpListener,
    relay: TcpListener,
    other: TcpListener,
    owner_port: u16,
    other_port: u16,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.ctx.store.port_health.lock().unwrap().cancel();
        let _ = self.ctx.cores.stop();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn listener() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").await.unwrap()
}
fn number(listener: &TcpListener) -> u16 {
    listener.local_addr().unwrap().port()
}

impl Fixture {
    async fn new() -> Self {
        let root = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let ctx = AppContext {
            cores: CoreManager::new(store.clone()),
            store: store.clone(),
        };
        let primary = listener().await;
        let relay = listener().await;
        let other = listener().await;
        let (owner_port, owner) = crate::core::reserve_test_port();
        let (other_port, second) = crate::core::reserve_test_port();
        {
            let mut state = store.data.write().unwrap();
            for (id, server, local) in [
                ("owner", number(&primary), owner_port),
                ("relay", number(&relay), 0),
                ("candidate", 1, 0),
                ("other", number(&other), other_port),
            ] {
                let yaml = format!(
                    "proxies: [{{name: {id}, type: http, server: 127.0.0.1, port: {server}}}]"
                );
                let mut node = parse_import(&yaml, None).unwrap().remove(0);
                node.id = id.into();
                node.enabled = local != 0;
                node.local_port = local;
                state.nodes.push(node);
            }
            state
                .advanced
                .links
                .insert("candidate".into(), "relay".into());
            state.advanced.ports.insert(
                "owner".into(),
                advanced::PortRoute {
                    candidates: vec!["candidate".into()],
                    selected: Some("candidate".into()),
                    via: None,
                },
            );
        }
        drop((owner, second));
        ctx.cores.start().unwrap();
        Self {
            ctx,
            root,
            primary,
            relay,
            other,
            owner_port,
            other_port,
        }
    }
    fn select(&self, candidate: bool) {
        self.ctx
            .cores
            .edit_nodes(|state| {
                state.advanced.ports.get_mut("owner").unwrap().selected =
                    candidate.then(|| "candidate".into());
                Ok(())
            })
            .unwrap();
    }
    fn policy(&self, request: Value) -> Value {
        self.ctx
            .cores
            .port_policy(serde_json::from_value(request).unwrap())
            .unwrap()
    }
    async fn finish(&self) -> Value {
        loop {
            let data = view(&self.ctx);
            if data["progress"]["active"] == false {
                return data;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }
}

async fn headers(socket: &mut TcpStream) -> String {
    let mut data = Vec::new();
    while !data.ends_with(b"\r\n\r\n") {
        assert!(data.len() < 8192);
        data.push(socket.read_u8().await.unwrap());
    }
    String::from_utf8(data).unwrap()
}

// 把“收到回显”和“提交读数”分开，用显式信号重现 A → B → A，而非依赖偶然的定时器顺序。
struct Pending {
    ready: Arc<Notify>,
    release: Arc<Notify>,
}
fn launch_local(ctx: &AppContext, id: &str) -> Result<Pending, String> {
    let ready = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let pending = Pending {
        ready: ready.clone(),
        release: release.clone(),
    };
    launch(
        ctx,
        Some(HashSet::from([id.into()])),
        0,
        move |port: u16, automatic: bool, _| {
            let ready = ready.clone();
            let release = release.clone();
            async move {
                assert!(!automatic);
                let client = exit::diagnostic_client(Some(port)).unwrap();
                let body = exit::fetch(&client, "http://health.invalid/test", 256)
                    .await
                    .unwrap();
                let ip = body.parse::<IpAddr>().unwrap();
                ready.notify_one();
                release.notified().await;
                Some(Probe {
                    addresses: enrich([Some(ip), None], None, None),
                    delay: Some(Ok(43)),
                })
            }
        },
    )?;
    Ok(pending)
}

async fn echo(listener: &TcpListener, chain: bool, value: &str) {
    echo_host(listener, chain, value, "health.invalid").await;
}

async fn echo_host(listener: &TcpListener, chain: bool, value: &str, host: &str) {
    let (mut peer, _) = listener.accept().await.unwrap();
    if chain {
        assert!(headers(&mut peer).await.starts_with("CONNECT 127.0.0.1:1 "));
        peer.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .unwrap();
    }
    assert!(
        headers(&mut peer)
            .await
            .starts_with(&format!("CONNECT {host}:80 "))
    );
    peer.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await
        .unwrap();
    assert!(headers(&mut peer).await.starts_with("GET /test "));
    peer.write_all(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{value}",
            value.len()
        )
        .as_bytes(),
    )
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn real_core_health_ignores_rebound_canceled_or_metered_outcomes() {
    let f = Fixture::new().await;
    let ctx = &f.ctx;
    let owner = f.owner_port.to_string();
    let other = f.other_port.to_string();
    tokio::time::timeout(Duration::from_secs(20), async {
        let stable = ctx.cores.fixed_binding("other").unwrap();
        let original = ctx.cores.fixed_binding("owner").unwrap();
        let first = launch_local(ctx, "owner").unwrap();
        assert!(launch_local(ctx, "other").is_err());
        echo(&f.relay, true, "192.0.2.21").await;
        first.ready.notified().await;
        first.release.notify_one();
        let data = f.finish().await;
        assert_eq!(data["ports"][&owner]["exitId"], "candidate");
        assert_eq!(
            data["ports"][&owner]["reading"]["addresses"][0]["ip"],
            "192.0.2.21"
        );
        assert_eq!(data["scores"]["candidate"]["samples"], 1);
        assert!(data["scores"]["owner"].is_null() && data["ports"][&other]["reading"].is_null());
        assert_eq!(ctx.cores.fixed_binding("owner").unwrap(), original);
        assert!(!ctx.cores.has_system_proxy() && ctx.cores.system_endpoint().is_none());

        let changed = launch_local(ctx, "owner").unwrap();
        echo(&f.relay, true, "192.0.2.22").await;
        changed.ready.notified().await;
        f.select(false);
        assert!(view(ctx)["ports"][&owner]["reading"].is_null());
        f.select(true);
        assert_ne!(ctx.cores.fixed_binding("owner").unwrap(), original);
        changed.release.notify_one();
        let data = f.finish().await;
        assert_eq!(data["progress"]["skipped"], 1);
        assert_eq!(data["scores"]["candidate"]["samples"], 1);
        assert_eq!(data["notice"]["count"], 0);

        // 修改另一个端口时，未动的端口仍保留同一标签、同一回显与正确的质量归属。
        let unaffected = launch_local(ctx, "other").unwrap();
        echo(&f.other, false, "192.0.2.23").await;
        unaffected.ready.notified().await;
        f.select(false);
        assert_eq!(ctx.cores.fixed_binding("other").unwrap(), stable);
        unaffected.release.notify_one();
        let data = f.finish().await;
        assert_eq!(data["scores"]["other"]["samples"], 1);

        let canceled = launch_local(ctx, "owner").unwrap();
        echo(&f.primary, false, "192.0.2.24").await;
        canceled.ready.notified().await;
        let round = view(ctx)["progress"]["round"].clone();
        let _ = handle(
            State(ctx.clone()),
            Json(serde_json::from_value(json!({"action":"cancel","round":round})).unwrap()),
        )
        .await
        .unwrap();
        let next = launch_local(ctx, "owner").unwrap();
        canceled.release.notify_one();
        echo(&f.primary, false, "192.0.2.25").await;
        next.ready.notified().await;
        next.release.notify_one();
        let data = f.finish().await;
        assert_eq!(data["scores"]["owner"]["samples"], 1);
        assert_eq!(data["notice"]["count"], 1);
        assert_eq!(data["changes"][0]["before"], "192.0.2.21");
        assert_eq!(data["changes"][0]["after"], "192.0.2.25");

        // 账单拒绝由本地策略产生。既不能绕过额度，也不能以此降低远端节点成功率。
        let access = f.policy(
            json!({"action":"save","port":f.owner_port,"revision":"","form":{
                "lan":"local","networks":[],"requireAuth":false,"username":"","password":"",
                "limitMiB":1,"warning":80,"cycle":"manual"
            }}),
        );
        let in_flight = launch_local(ctx, "owner").unwrap();
        echo(&f.primary, false, "192.0.2.26").await;
        in_flight.ready.notified().await;
        let gate = ctx.cores.access.gate(f.owner_port).unwrap();
        assert!(gate.claim(1024 * 1024, false).await.unwrap() > 0);
        in_flight.release.notify_one();
        let data = f.finish().await;
        assert_eq!(data["progress"]["skipped"], 1);
        assert_eq!(data["ports"][&owner]["quotaBlocked"], true);
        assert_eq!(data["scores"]["owner"]["samples"], 1);
        assert!(launch_local(ctx, "owner").is_err());
        f.policy(
            json!({"action":"reset","port":f.owner_port,"revision":access[&owner]["revision"]}),
        );
        assert_eq!(view(ctx)["ports"][&owner]["quotaBlocked"], false);
        assert_eq!(ctx.cores.fixed_binding("other").unwrap(), stable);
    })
    .await
    .expect("真实内核端口体检回环超时");
}

// 客户端和上游的两端都留在测试中，既能查询真实的连接表，也能通过继续收发字节证明
// 快照之外的新连接、未切换的端口都没有被批量断开或重载波及。
struct Tunnel(TcpStream, TcpStream);
impl Tunnel {
    async fn open(port: u16, upstream: &TcpListener, chain: bool, host: &str) -> Self {
        let client = async {
            let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            socket
                .write_all(
                    format!("CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n\r\n").as_bytes(),
                )
                .await
                .unwrap();
            assert!(headers(&mut socket).await.contains("200"));
            socket.write_all(b"X").await.unwrap();
            socket
        };
        let peer = async {
            let (mut socket, _) = upstream.accept().await.unwrap();
            if chain {
                assert!(
                    headers(&mut socket)
                        .await
                        .starts_with("CONNECT 127.0.0.1:1 ")
                );
                socket
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await
                    .unwrap();
            }
            assert!(
                headers(&mut socket)
                    .await
                    .starts_with(&format!("CONNECT {host}:443 "))
            );
            socket
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            assert_eq!(socket.read_u8().await.unwrap(), b'X');
            socket
        };
        let (a, b) = tokio::join!(client, peer);
        Self(a, b)
    }
    async fn verify(&mut self) {
        self.0.write_all(&[42u8; 1024]).await.unwrap();
        let mut bytes = [0; 1024];
        self.1.read_exact(&mut bytes).await.unwrap();
        assert_eq!(bytes, [42; 1024]);
        self.1.write_all(b"Y").await.unwrap();
        assert_eq!(self.0.read_u8().await.unwrap(), b'Y');
    }
}

async fn monitor(ctx: &AppContext, request: Value) -> Value {
    crate::api::monitor_api::monitor(
        State(ctx.clone()),
        Json(serde_json::from_value(request).unwrap()),
    )
    .await
    .unwrap()
    .0
}
async fn snapshot(ctx: &AppContext, active: usize, ended: usize) -> Value {
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let data = monitor(ctx, json!({"action":"list","scope":"ports"})).await;
        assert!(
            Instant::now() < deadline,
            "active={active} ended={ended} {data}"
        );
        if data["connections"].as_array().is_some_and(|rows| {
            rows.len() == active && rows.iter().all(|r| r["lastSeen"].is_number())
        }) && data["ended"]
            .as_array()
            .is_some_and(|rows| rows.len() == ended)
        {
            return data;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn real_core_confirmed_connections_and_rebind_keep_the_original_chain() {
    let f = Fixture::new().await;
    let ctx = &f.ctx;
    let sampler = tokio::spawn(crate::traffic::sample(ctx.cores.clone()));
    tokio::time::timeout(Duration::from_secs(18), async {
        let previous = ctx.cores.fixed_binding("owner").unwrap().1;
        let stable = ctx.cores.fixed_binding("other").unwrap().1;
        let _a = Tunnel::open(f.owner_port, &f.relay, true, "a.invalid").await;
        let _b = Tunnel::open(f.owner_port, &f.relay, true, "b.invalid").await;
        let mut other = Tunnel::open(f.other_port, &f.other, false, "other.invalid").await;
        let data = snapshot(ctx, 3, 0).await;
        let ids = data["connections"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["exitId"] == "candidate")
            .map(|row| {
                assert_eq!(row["route"], json!(["candidate", "relay"]));
                assert_eq!(row["inbound"], f.owner_port);
                row["id"].clone()
            })
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 2, "{data}");
        let mut newer = Tunnel::open(f.owner_port, &f.relay, true, "new.invalid").await;
        newer.verify().await;
        let closed = monitor(
            ctx,
            json!({"action":"close-selected","scope":"ports","ids":ids}),
        )
        .await;
        assert_eq!(closed["closed"].as_array().unwrap().len(), 2);
        assert_eq!(closed["failed"], 0);
        let after = snapshot(ctx, 2, 2).await;
        assert!(
            after["ended"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| ids.contains(&row["id"]))
        );
        newer.verify().await;
        other.verify().await;
        // 系统预选直连不影响固定端口，改动候选后旧请求仍须显示当初的实际出口。
        ctx.cores
            .edit_nodes(|state| {
                state.selection.mode = crate::profile::Mode::Direct;
                Ok(())
            })
            .unwrap();
        newer.verify().await;
        f.select(false);
        other.verify().await;
        let mut old_tags = vec![previous, stable.clone()];
        ctx.cores
            .retain_current_bindings(&mut old_tags, |s| Some(s.as_str()));
        assert_eq!(old_tags, [stable]);
        let mut fresh = Tunnel::open(f.owner_port, &f.primary, false, "fresh.invalid").await;
        fresh.verify().await;
        let data = snapshot(ctx, 2, 3).await;
        assert!(
            data["ended"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["exitId"] == "candidate"
                    && row["route"] == json!(["candidate", "relay"])),
            "{data}"
        );
        assert!(
            data["connections"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["exitId"] == "owner" && r["host"] == "fresh.invalid")
        );
        assert!(!data.to_string().contains("listener-"));
        let logs = ctx.store.logs().join("\n");
        assert!(
            !logs.contains(".invalid") && !logs.contains("listener-"),
            "{logs}"
        );
        monitor(ctx, json!({"action":"archive-pause","scope":"ports"})).await;
        let data = monitor(ctx, json!({"action":"list","scope":"ports"})).await;
        assert_eq!(data["archivePaused"], true);
        assert_eq!(data["ended"], json!([]));
        assert_eq!(data["connections"].as_array().unwrap().len(), 2);
        fresh.verify().await;
        other.verify().await;
    })
    .await
    .expect("真实连接切换与批量断开回环测试超时");
    sampler.abort();
}

// 仅回环服务。通过真实转发器、真实内核和两个不同上游，核实运行中保存
// 规则后的流量方向；只检查生成的 JSON 无法发现内核对嵌套规则的解释差异。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fixed_rules_live_reload_preserves_each_exit() {
    let f = Fixture::new().await;
    f.select(false);
    let direct = listener().await;
    let target = format!("http://127.0.0.1:{}/test", number(&direct));
    let rules: Vec<crate::routing::Rule> = serde_json::from_value(json!([
      {"kind":"domain","value":"health.invalid","action":"proxy"},
      {"kind":"suffix","value":"invalid","action":"reject"},
      {"kind":"cidr","value":"127.0.0.0/8","action":"direct"}
    ]))
    .unwrap();
    let old = f.ctx.cores.fixed_binding("owner").unwrap();
    // 使用真实保存处理器，以覆盖旧草稿冲突和事务校验。无效更改不能更换监听标签。
    let save = |previous, rules| {
        crate::api::save_port_rules(
            axum::extract::State(f.ctx.clone()),
            axum::Json(crate::api::PortRuleChange { previous, rules }),
        )
    };
    let invalid = serde_json::from_value(json!([
        {"kind":"process","value":"app","action":"direct"}
    ]))
    .unwrap();
    assert!(save(vec![], invalid).await.is_err());
    assert_eq!(f.ctx.cores.fixed_binding("owner").unwrap(), old);
    assert!(save(vec![], rules.clone()).await.is_ok());
    assert!(save(vec![], vec![]).await.is_err());
    assert_eq!(f.ctx.store.snapshot().port_rules, rules);
    assert_ne!(f.ctx.cores.fixed_binding("owner").unwrap(), old);
    let client = exit::diagnostic_client(Some(f.owner_port)).unwrap();
    let second = exit::diagnostic_client(Some(f.other_port)).unwrap();
    tokio::time::timeout(Duration::from_secs(12), async {
        for (c, peer) in [(&client, &f.primary), (&second, &f.other)] {
            let (result, ()) = tokio::join!(
                c.get("http://health.invalid/test").send(),
                echo(peer, false, "192.0.2.5")
            );
            assert_eq!(result.unwrap().text().await.unwrap(), "192.0.2.5");
        }
        // 未命中时分别收到各自上游的响应。使用精确域名和保留域，避免真实 DNS。
        for (c, peer) in [(&client, &f.primary), (&second, &f.other)] {
            let (result, ()) = tokio::join!(
                c.get("http://other.example/test").send(),
                echo_host(peer, false, "unmatched", "other.example")
            );
            assert_eq!(result.unwrap().text().await.unwrap(), "unmatched");
        }
        let denied = client.get("http://blocked.invalid/test").send().await;
        assert!(!denied.is_ok_and(|r| r.status().is_success()));
        let (result, ()) = tokio::join!(client.get(&target).send(), async {
            let (mut stream, _) = direct.accept().await.unwrap();
            assert!(headers(&mut stream).await.starts_with("GET /test "));
            stream
                .write_all(b"HTTP/1.1 204 OK\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
        });
        assert_eq!(result.unwrap().status(), 204);
    })
    .await
    .unwrap();
    assert!(save(rules, vec![]).await.is_ok());
    assert!(f.ctx.store.snapshot().port_rules.is_empty());
    // 清空规则后，先前被拒绝的目标也应回到绑定出口。
    tokio::time::timeout(Duration::from_secs(10), async {
        let (result, ()) = tokio::join!(
            client.get("http://blocked.invalid/test").send(),
            echo_host(&f.primary, false, "restored", "blocked.invalid")
        );
        assert_eq!(result.unwrap().text().await.unwrap(), "restored");
    })
    .await
    .unwrap();
}
