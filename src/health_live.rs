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
        let fixed = [listener().await, listener().await];
        let owner_port = number(&fixed[0]);
        let other_port = number(&fixed[1]);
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
        drop(fixed);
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
            .starts_with("CONNECT health.invalid:80 ")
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
