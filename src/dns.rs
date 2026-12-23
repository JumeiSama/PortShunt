//! DNS 是易暴露访问习惯的数据。记录只保存在会话内，且不写入普通日志和备份。
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

pub fn plain_domain(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}
pub fn domain(host: &str) -> bool {
    plain_domain(
        host.strip_prefix("+.")
            .or_else(|| host.strip_prefix("*."))
            .unwrap_or(host),
    )
}
pub fn bypass_valid(host: &str) -> bool {
    host.parse::<std::net::IpAddr>().is_ok()
        || plain_domain(host.strip_prefix("*.").unwrap_or(host))
}

// mihomo 拨号查询 hosts 时只直接采用 IP 结果。域名指向另一个域名时，单纯把 hosts
// 复制给内核仍可能解析原名。只编译本订阅节点实际用到的精确别名，不允许通配符、
// 任意网站重写、DNS 监听地址或解析服务器影响其他节点和本机应用。
pub(crate) fn apply_node_aliases<'a>(
    doc: &Value,
    nodes: impl IntoIterator<Item = &'a mut crate::state::ProxyNode>,
) {
    let Some(hosts) = doc["hosts"].as_object() else {
        return;
    };
    if doc["dns"]["use-hosts"] == false || doc["dns"]["enable"] == false {
        return;
    }
    // 域名忽略大小写并允许一个根标签。规范化后若同名项给出不同目标，
    // 整条链回到原始入口，避免映射随 YAML 字段次序变化而改变。
    let normalized = |name: &str| name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
    let mut aliases = HashMap::new();
    for (name, value) in hosts {
        let target = value.as_str().map(normalized);
        aliases
            .entry(normalized(name))
            .and_modify(|old| {
                if *old != target {
                    *old = None;
                }
            })
            .or_insert(target);
    }
    let resolve = |mut host: String| {
        // 仅解析域名到域名的别名。遇到环、过长链、IP 字面量或非法字段时放弃整条映射。
        for _ in 0..8 {
            let Some(value) = aliases.get(&host) else {
                return Some(host);
            };
            let next = value.as_ref()?;
            if !plain_domain(next)
                || !matches!(
                    crate::jobs::public_target(&format!("https://{next}"))
                        .ok()?
                        .host(),
                    Some(url::Host::Domain(_))
                )
            {
                return None;
            }
            host.clone_from(next);
        }
        None
    };
    let mut resolved = HashMap::new();
    for node in nodes {
        // SS 与 simple-obfs 的伪装 Host 独立于拨号地址。不能盲改依赖 server 推导
        // TLS 证书名、SNI 或 WebSocket Host 的协议，否则原本可用的节点会失效。
        if node.proxy["type"] != "ss"
            || node
                .proxy
                .get("plugin")
                .is_some_and(|v| !matches!(v.as_str(), Some("" | "obfs")))
            || node.proxy["server"] != node.server
        {
            continue;
        }
        let original = normalized(&node.server);
        if !plain_domain(&original)
            || original.parse::<std::net::IpAddr>().is_ok()
            || !aliases.contains_key(&original)
        {
            continue;
        }
        if let Some(target) = resolved
            .entry(original.clone())
            .or_insert_with(|| resolve(original))
        {
            // server 保留展示用原名。原生 proxy 参与链路校验、测速内核复用及绑定比对，
            // 确保固定端口、系统入口和手动测速使用相同的实际拨号目标。
            node.proxy["server"] = json!(target);
            node.clear_delay();
        }
    }
}

// 对旧安装和旧快照在加载时补齐。日常测速直接使用编译结果，避免每次点击都重读
// 包含上万条规则的完整 YAML，也不要求用户重新下载订阅。
pub(crate) fn restore_node_aliases(
    template: &str,
    id: &str,
    nodes: &mut [crate::state::ProxyNode],
) {
    if !template.contains("hosts") {
        return;
    }
    let mut affected = nodes
        .iter_mut()
        .filter(|n| {
            n.subscription_id.as_deref() == Some(id)
                && n.proxy["type"] == "ss"
                && n.proxy["server"] == n.server
        })
        .peekable();
    if affected.peek().is_none() {
        return;
    }
    if let Ok(mut raw) = serde_yaml::from_str::<serde_yaml::Value>(template)
        && raw.apply_merge().is_ok()
        && let Ok(hosts) = serde_json::to_value(raw.get("hosts"))
        && let Ok(dns) = serde_json::to_value(raw.get("dns"))
    {
        apply_node_aliases(&json!({"hosts":hosts, "dns":dns}), affected);
    }
}

#[derive(Default)]
pub struct Journal {
    // 多路 DNS 同时查询相同主机时按服务器及记录类型分别计时，不把先返回的结果套到其他服务器上。
    starts: HashMap<(String, String, String), Instant>,
    pub rows: VecDeque<Value>,
}
impl Journal {
    pub fn observe(&mut self, event: &str) {
        let now = Instant::now();
        if let Some(q) = event.strip_prefix("resolve ") {
            let Some((name, server)) = q.split_once(" from ") else {
                return;
            };
            let Some((host, kind)) = name.rsplit_once(' ') else {
                return;
            };
            // 拒绝不支持的类型和异常超长行，避免只限制条数却让半条调试记录长期占用内存。
            if !matches!(kind, "A" | "AAAA") || host.len() > 254 || server.len() > 512 {
                return;
            }
            if self.starts.len() >= 512 {
                self.starts
                    .retain(|_, t| t.elapsed() < Duration::from_secs(30));
            }
            if self.starts.len() < 512 {
                self.starts
                    .insert((host.into(), kind.into(), server.into()), now);
            }
            return;
        }
        let cached = event.starts_with("cache hit ");
        let Some((host, body)) = event.trim_start_matches("cache hit ").split_once(" --> ") else {
            return;
        };
        let Some((result, tail)) = body.split_once("] ") else {
            return;
        };
        let (kind, server) = if cached {
            (tail.split(',').next().unwrap_or("?"), "缓存")
        } else {
            let Some(pair) = tail.split_once(" from ") else {
                return;
            };
            pair
        };
        if !matches!(kind, "A" | "AAAA") || host.len() > 254 || server.len() > 512 {
            return;
        }
        let ips = result
            .trim_start_matches('[')
            .split_whitespace()
            .filter_map(|s| s.parse::<std::net::IpAddr>().ok())
            .filter(|ip| ip.is_ipv4() == (kind == "A"))
            .take(128)
            .collect::<Vec<_>>();
        let elapsed = if cached {
            None
        } else {
            self.starts
                .remove(&(host.into(), kind.into(), server.into()))
                .map(|t| now.duration_since(t))
                .filter(|elapsed| *elapsed <= Duration::from_secs(30))
                .map(|elapsed| elapsed.as_millis())
        };
        // 追加绝对时间供短时关联使用，避免午夜跨日时把上一天同名查询误作当前命中。
        let received = chrono::Local::now();
        self.rows.push_front(json!({"at":received.timestamp_millis(),"time":received.format("%H:%M:%S").to_string(),"host":host,"kind":kind,"addresses":ips,"server":server,"ms":elapsed,"cached":cached}));
        self.rows.truncate(200);
    }
}
#[test]
fn actual_server_and_cache_are_distinct() {
    let mut j = Journal::default();
    j.observe("resolve sample.example A from udp://127.0.0.1:5353");
    j.observe("sample.example --> [192.0.2.3] A from udp://127.0.0.1:5353");
    j.observe("cache hit sample.example --> [192.0.2.3] A, expire at 2026-12-22 00:26:52");
    assert_eq!(j.rows[1]["server"], "udp://127.0.0.1:5353");
    assert_eq!(j.rows[1]["addresses"][0], "192.0.2.3");
    assert!(j.rows[1]["ms"].is_number() && j.rows[0]["ms"].is_null());
    j.observe("resolve sample.example AAAA from udp://127.0.0.1:5353");
    j.observe("sample.example --> [2001:db8::3 192.0.2.3] AAAA from udp://127.0.0.1:5353");
    assert_eq!(j.rows[0]["addresses"], json!(["2001:db8::3"]));
    assert!(j.rows[0]["ms"].is_number());
    for i in 0..700 {
        j.observe(&format!("resolve {i}.example A from udp://127.0.0.1:5353"));
        j.observe(&format!(
            "cache hit {i}.example --> [192.0.2.1] A, expire at 0"
        ));
    }
    assert_eq!(j.starts.len(), 512);
    assert_eq!(j.rows.len(), 200);
}

#[test]
fn split_dns_filters_and_validation() {
    let mut config = json!({});
    let mut net = crate::resources::Network {
        dns: "1.1.1.1".into(),
        dns_policy: "+.example.org=udp://127.0.0.1:5353".into(),
        fake_ip: true,
        fake_filter: "*.local".into(),
        dns_log: true,
        ..Default::default()
    };
    net.apply(&mut config).unwrap();
    assert_eq!(
        config["dns"]["nameserver-policy"]["+.example.org"],
        "udp://127.0.0.1:5353"
    );
    assert_eq!(config["dns"]["fake-ip-filter"][0], "*.local");
    assert_eq!(config["dns"]["enhanced-mode"], "fake-ip");
    net.bypass = "localhost;*".into();
    assert!(net.apply(&mut config).is_err());
    net.bypass.clear();
    net.dns_policy = "*.example.org=file:///etc".into();
    assert!(net.apply(&mut config).is_err());
}

// 独立系统内核本身监听回环，不调用设置系统代理或 TUN 的接口。自建的 UDP 解析器仅返回
// 127.0.0.1，HTTP 服务也只接收本机连接，因此后续成功行、缓存命中、失败行都来自合成数据。
#[cfg(all(
    test,
    any(windows, all(target_os = "macos", target_arch = "aarch64")),
    not(feature = "signed-helpers")
))]
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn real_core_dns_debug_lines_stay_in_the_opt_in_journal() {
    use crate::{core::CoreManager, profile::Mode, state::StateStore};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, UdpSocket},
    };
    let root = std::env::temp_dir().join(crate::state::new_id());
    let store = StateStore::from_file(root.join("state.json"));
    let manager = CoreManager::new(store.clone());
    let dns = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let resolver = format!("udp://{}", dns.local_addr().unwrap());
    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = format!(
        "http://only-in-dns.invalid:{}/",
        http.local_addr().unwrap().port()
    );
    let responder = tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        while let Ok((len, peer)) = dns.recv_from(&mut buf).await {
            let packet = &buf[..len];
            // 复制请求 ID 和唯一的完整问题，丢掉 EDNS 附加段。响应名指针指向首个标签，
            // 避免测试依赖第三方解析库或机器 DNS 设置。
            let end = 12 + packet[12..].iter().position(|b| *b == 0).unwrap() + 5;
            let mut response = packet[..end].to_vec();
            let ipv4 = packet[end - 4..end - 2] == [0, 1];
            response[2..12].copy_from_slice(&[0x81, 0x80, 0, 1, 0, u8::from(ipv4), 0, 0, 0, 0]);
            if ipv4 {
                response.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 127, 0, 0, 1]);
            }
            dns.send_to(&response, peer).await.unwrap();
        }
    });
    let server = tokio::spawn(async move {
        for _ in 0..3 {
            let (mut sock, _) = http.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            assert!(sock.read(&mut buf).await.unwrap() > 0);
            sock.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
        }
    });
    {
        let mut state = store.data.write().unwrap();
        state.selection.mode = Mode::Direct;
        state.settings.network.dns = resolver.clone();
        state.settings.network.dns_log = true;
    }
    let engine = manager.prepare_system(&store.snapshot()).unwrap();
    let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{}", engine.port)).unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .proxy(proxy)
        .timeout(Duration::from_secs(4))
        .build()
        .unwrap();
    for _ in 0..2 {
        let res = client.get(&target).send().await.unwrap();
        assert_eq!(res.status(), 204, "{:?}", store.logs());
    }
    tokio::time::timeout(Duration::from_secs(2), async {
        while store.dns.lock().unwrap().rows.len() < 2 {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    let entries = store.dns.lock().unwrap().rows.clone();
    assert!(
        entries.iter().any(|r| r["host"] == "only-in-dns.invalid"
            && r["server"] == resolver
            && r["addresses"] == json!(["127.0.0.1"])
            && r["ms"].is_number()),
        "{entries:?}"
    );
    assert!(
        entries.iter().any(|r| r["host"] == "only-in-dns.invalid"
            && r["cached"] == true
            && r["ms"].is_null()),
        "{entries:?}"
    );
    // 模拟设置已关闭但旧进程仍有输出的窗口。即使旧进程还在 debug 级别，也不允许回填。
    store.data.write().unwrap().settings.network.dns_log = false;
    *store.dns.lock().unwrap() = Journal::default();
    let late = target.replace("only-in-dns", "late-only-in-dns");
    assert_eq!(client.get(&late).send().await.unwrap().status(), 204);
    server.await.unwrap();
    // 关闭本地 HTTP 服务后，最后一次拨号会失败。错误原因可以显示，原始地址不能泄露。
    let _ = tokio::time::timeout(Duration::from_millis(650), client.get(&target).send()).await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    responder.abort();
    drop(engine);
    let _ = std::fs::remove_dir_all(root);
    assert!(store.dns.lock().unwrap().rows.is_empty());
    let logs = store.logs();
    assert!(
        logs.iter()
            .all(|s| !s.contains("only-in-dns") && !s.contains("[DNS]") && !s.contains(&resolver)),
        "{logs:?}"
    );
    let mut view = json!({});
    store.requests.lock().unwrap().append(true, &mut view);
    assert!(
        view["failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["target"]
                .as_str()
                .is_some_and(|t| t.starts_with("only-in-dns.invalid:"))),
        "{view}"
    );
}
