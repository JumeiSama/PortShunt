//! 所有真实套接字仅绑定回环。局域网对端由测试传入公开监听器拿到的同类型地址，
//! 既能验证跨网段拒绝和实际握手，又不需要在开发电脑开放任何可被外部访问的端口。
use super::*;
use crate::{port_access::Request, state::new_id};
use std::path::PathBuf;

struct Fixture {
    manager: Arc<CoreManager>,
    port: u16,
    root: PathBuf,
}
impl Fixture {
    fn open(port: u16) -> Self {
        let root = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let mut nodes = crate::parser::parse_import(
            "proxies:\n - {name: office, type: http, server: 127.0.0.1, port: 9}",
            None,
        )
        .unwrap();
        nodes[0].enabled = true;
        nodes[0].local_port = port;
        store.data.write().unwrap().nodes = nodes;
        Self {
            manager: CoreManager::new(store),
            port,
            root,
        }
    }
    fn post(&self, request: Value) -> Result<Value, String> {
        self.manager
            .port_policy(serde_json::from_value::<Request>(request).unwrap())
    }
    fn save(
        &self,
        rev: &str,
        lan: &str,
        networks: Value,
        auth: bool,
        password: &str,
    ) -> Result<Value, String> {
        self.post(
            json!({"action":"save","port":self.port,"revision":rev,"form":{
                "lan":lan,"networks":networks,"requireAuth":auth,"username":"desk",
                "password":password,"cycle":"month","warning":75,"limitMiB":1
            }}),
        )
    }
    fn gate(&self) -> Arc<Gate> {
        self.manager.access.gate(self.port).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.manager.stop();
        let _ = fs::remove_dir_all(&self.root);
    }
}

async fn pair(policy: Arc<Gate>, backend: u16, source: &str) -> TcpStream {
    let front = AsyncListener::bind("127.0.0.1:0").await.unwrap();
    let user = TcpStream::connect(front.local_addr().unwrap())
        .await
        .unwrap();
    let (client, _) = front.accept().await.unwrap();
    let peer = source.parse::<SocketAddr>().unwrap();
    tokio::spawn(async move {
        let (_tx, route) = watch::channel(Some(backend));
        let _ = forward(
            client,
            peer,
            route,
            Clients::default(),
            Arc::default(),
            Some(policy),
        )
        .await;
    });
    user
}

async fn expect(stream: &mut TcpStream, bytes: &[u8]) {
    let mut recv = vec![0; bytes.len()];
    tokio::time::timeout(Duration::from_secs(15), stream.read_exact(&mut recv))
        .await
        .unwrap_or_else(|_| panic!("等待固定端口响应超时，预期 {bytes:?}"))
        .unwrap_or_else(|e| panic!("固定端口读取错误 {e}，预期 {bytes:?}"));
    assert_eq!(recv, bytes);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn port_access_http_socks_and_remote_udp_are_enforced() {
    let f = Fixture::open(20010);
    for networks in [
        json!([]),
        json!(["::1"]),
        json!(["10.0.0.5/16"]),
        json!(["0.0.0.0/0"]),
    ] {
        assert!(f.save("", "allow", networks, false, "").is_err());
    }
    let list = f
        .save(
            "",
            "allow",
            json!(["10.2.0.0/16", "192.168.1.2"]),
            true,
            "Example!123",
        )
        .unwrap();
    let rev = list["20010"]["revision"].as_str().unwrap();
    assert!(!list.to_string().contains("Example!123"));
    assert!(!list.to_string().contains("hash"));
    assert!(
        !fs::read_to_string(f.root.join("state.json"))
            .unwrap()
            .contains("Example!123")
    );
    let gate = f.gate();
    assert!(gate.allows("10.2.0.4".parse().unwrap(), false));
    assert!(!gate.allows("10.2.0.4".parse().unwrap(), true));
    assert!(gate.allows("127.0.0.1".parse().unwrap(), true));
    assert!(!gate.allows("10.3.0.1".parse().unwrap(), false));
    let core = AsyncListener::bind("127.0.0.1:0").await.unwrap();
    let dest = core.local_addr().unwrap().port();
    let ip = "10.2.0.8:39001";
    let mut unauthorized = pair(gate.clone(), dest, ip).await;
    unauthorized
        .write_all(b"GET http://local/ HTTP/1.1\r\nHost: local\r\n\r\n")
        .await
        .unwrap();
    expect(&mut unauthorized, b"HTTP/1.1 407").await;
    let mut none = pair(gate.clone(), dest, ip).await;
    none.write_all(&[5, 1, 0]).await.unwrap();
    expect(&mut none, &[5, 255]).await;
    let mut denied = pair(gate.clone(), dest, ip).await;
    denied
        .write_all(b"\x05\x01\x02\x01\x04desk\x08bad-pass")
        .await
        .unwrap();
    expect(&mut denied, &[5, 2, 1, 1]).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(80), core.accept())
            .await
            .is_err()
    );
    let mut http = pair(gate.clone(), dest, ip).await;
    use base64::Engine;
    let auth = base64::engine::general_purpose::STANDARD.encode("desk:Example!123");
    http.write_all(
        format!(
            "CONNECT test:443 HTTP/1.1\r\nProxy-Authorization: Basic {auth}\r\nHost: test\r\n\r\n"
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let (mut upstream, _) = tokio::time::timeout(Duration::from_secs(15), core.accept())
        .await
        .unwrap()
        .unwrap();
    expect(
        &mut upstream,
        b"CONNECT test:443 HTTP/1.1\r\nHost: test\r\n\r\n",
    )
    .await;
    upstream
        .write_all(b"HTTP/1.1 200 OK\r\n\r\n")
        .await
        .unwrap();
    expect(&mut http, b"HTTP/1.1 200 OK\r\n\r\n").await;
    for command in [1, 3] {
        let mut socks = pair(gate.clone(), dest, ip).await;
        socks
            .write_all(b"\x05\x02\x00\x02\x01\x04desk\x0bExample!123")
            .await
            .unwrap();
        expect(&mut socks, &[5, 2]).await;
        let (mut server, _) = tokio::time::timeout(Duration::from_secs(5), core.accept())
            .await
            .unwrap()
            .unwrap();
        expect(&mut server, &[5, 1, 0]).await;
        server.write_all(&[5, 0]).await.unwrap();
        expect(&mut socks, &[1, 0]).await;
        let req = [5, command, 0, 1, 127, 0, 0, 1, 0, 80];
        socks.write_all(&req).await.unwrap();
        if command == 1 {
            expect(&mut server, &req).await;
            server
                .write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
                .await
                .unwrap();
            expect(&mut socks, &[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await;
        } else {
            expect(&mut socks, &[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await;
            assert_eq!(socks.read(&mut [0]).await.unwrap(), 0);
        }
    }
    assert!(f.save("", "inherit", json!([]), false, "").is_err());
    let saved = f.save(rev, "allow", json!(["10.2.0.8"]), true, "").unwrap();
    assert_eq!(saved["20010"]["requireAuth"], true);
    assert!(saved["20010"]["usage"]["used"].as_u64().unwrap() > 0);
    let again = CoreManager::new(StateStore::from_file(f.root.join("state.json")));
    let second = again.port_policy(Request::List).unwrap();
    assert_eq!(second, saved);
    assert!(
        again
            .access
            .gate(20010)
            .unwrap()
            .allows("10.2.0.8".parse().unwrap(), false)
    );
    assert!(
        !again
            .access
            .gate(20010)
            .unwrap()
            .allows("10.2.0.7".parse().unwrap(), false)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn port_access_live_reload_isolates_connections_and_accounts_for_both_directions() {
    // 这里前后两端都能接收已绑定的套接字，直接移交所有权，不留重新抢占的空隙。
    let (port, (tcp, udp)) = crate::core::reserve_test_port();
    let public = tcp.local_addr().unwrap();
    let (_, (listener, packets)) = crate::core::reserve_test_port();
    listener.set_nonblocking(true).unwrap();
    packets.set_nonblocking(true).unwrap();
    let core = AsyncListener::from_std(listener).unwrap();
    let backend = core.local_addr().unwrap();
    let incoming = Datagram::from_std(packets).unwrap();
    let f = Fixture::open(port);
    let front = &f.manager.front;
    let open = front.prepare(vec![(tcp, udp)], &f.manager.access).unwrap();
    front.install(open, &HashMap::from([(port, backend.port())]));
    let mut old = TcpStream::connect(public).await.unwrap();
    old.write_all(b"initial").await.unwrap();
    let (mut peer, _) = core.accept().await.unwrap();
    expect(&mut peer, b"initial").await;
    let list = f.save("", "local", json!([]), false, "").unwrap();
    let rev = list[port.to_string()]["revision"].as_str().unwrap();
    assert!(old.read_u8().await.is_err());
    let packet = [0, 0, 0, 1, 127, 0, 0, 1, 0, 80, 1, 2, 3];
    let remote = Datagram::bind("127.0.0.1:0").await.unwrap();
    remote.send_to(&packet, public).await.unwrap();
    let mut buf = [0; 64];
    let (n, from) = tokio::time::timeout(Duration::from_secs(2), incoming.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(buf[..n], packet);
    incoming.send_to(&packet, from).await.unwrap();
    let n = tokio::time::timeout(Duration::from_secs(2), remote.recv(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(buf[..n], packet);
    let check = || {
        f.post(json!({"action":"list"})).unwrap()[port.to_string()]["usage"]["used"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(check(), 26);
    assert!(f.gate().claim(1_048_576 - 26 - 6, false).await.is_ok());
    assert_eq!(f.manager.access.warnings()[port.to_string()], "warning");
    let mut real = TcpStream::connect(public).await.unwrap();
    real.write_all(b"1234").await.unwrap();
    let (mut server, _) = core.accept().await.unwrap();
    expect(&mut server, b"1234").await;
    server.write_all(b"ABCDEF").await.unwrap();
    expect(&mut real, b"AB").await;
    assert!(real.read_u8().await.is_err());
    assert_eq!(check(), 1_048_576);
    assert_eq!(f.manager.access.warnings()[port.to_string()], "limit");
    remote.send_to(&packet, public).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(200), incoming.recv_from(&mut buf))
            .await
            .is_err()
    );
    // 服务本身的无目标握手仍能进行，因此超额不会触发无意义的内核重启。
    let mut hello = TcpStream::connect(public).await.unwrap();
    hello.write_all(&[5, 1, 0]).await.unwrap();
    let (mut probe, _) = core.accept().await.unwrap();
    expect(&mut probe, &[5, 1, 0]).await;
    probe.write_all(&[5, 0]).await.unwrap();
    expect(&mut hello, &[5, 0]).await;
    f.post(json!({"action":"reset","port":port,"revision":rev}))
        .unwrap();
    assert_eq!(check(), 0);
    f.post(json!({"action":"remove","port":port,"revision":rev}))
        .unwrap();
    assert!(f.manager.access.gate(port).is_none());
}
