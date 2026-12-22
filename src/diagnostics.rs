//! 节点延迟走独立的测量内核，不干扰运行中的代理。
use super::*;
use crate::profile::Catalog;
use url::{Host, Url};

#[derive(Deserialize)]
pub(super) struct Delay {
    id: String,
    source: String,
    url: String,
}

fn public_target(input: &str) -> Result<Url, &'static str> {
    const ERROR: &str = "请填写公开的 HTTP 或 HTTPS 网址，不能包含账号、密码或片段";
    if input.len() > 2048 || input.contains(['\\', '#']) || input.chars().any(char::is_whitespace) {
        return Err(ERROR);
    }
    let url = Url::parse(input).map_err(|_| ERROR)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || !input.contains("://")
    {
        return Err(ERROR);
    }
    let public = match url.host() {
        Some(Host::Domain(d)) => {
            let host = d.trim_end_matches('.');
            host.contains('.')
                && ![".localhost", ".local", ".lan", ".internal", ".home.arpa"]
                    .iter()
                    .any(|end| host.ends_with(end))
        }
        Some(Host::Ipv4(ip)) => {
            !(ip.is_private()
                || ip.is_link_local()
                || ip.is_loopback()
                || ip.is_multicast()
                || ip.is_broadcast()
                || ip.octets()[0] == 0
                || ip.octets()[0] >= 240
                || (ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1])))
        }
        Some(Host::Ipv6(ip)) => (ip.segments()[0] & 0xe000) == 0x2000,
        None => false,
    };
    public.then_some(url).ok_or(ERROR)
}

pub(super) async fn delay(
    State(context): State<AppContext>,
    Json(req): Json<Delay>,
) -> Result<Json<Value>, ApiError> {
    let url = public_target(&req.url).map_err(ApiError::bad_request)?;
    let state = context.store.snapshot();
    let catalog = Catalog::new(&state);
    if catalog.source != req.source || !catalog.contains(&req.id) {
        return Err(ApiError::bad_request("节点或订阅已变更，请刷新后重试"));
    }
    // 独立实例可在系统代理关闭时工作，也不会把自定义网址的延迟写入自动选路的健康记录。
    let sample = (url.as_str() == crate::jobs::DEFAULT_TARGET)
        .then(|| {
            state
                .nodes
                .iter()
                .find(|n| n.id == req.id)
                .and_then(|n| crate::advanced::path(&state, n, None).ok())
                .map(|path| {
                    path.iter()
                        .map(|v| (v.id.clone(), v.proxy.clone()))
                        .collect::<Vec<_>>()
                })
        })
        .flatten();
    let record = |delay: Option<u64>| {
        let Some(expected) = &sample else { return };
        let current = context.store.data.read().unwrap();
        let Some(path) = current
            .nodes
            .iter()
            .find(|n| n.id == req.id)
            .and_then(|n| crate::advanced::path(&current, n, None).ok())
        else {
            return;
        };
        if expected.len() == path.len()
            && expected
                .iter()
                .zip(path)
                .all(|((id, proxy), v)| *id == v.id && *proxy == v.proxy)
        {
            context.store.quality.lock().unwrap().record(&req.id, delay);
        }
    };
    let cores = context.cores.clone();
    context.cores.tray_delays.lock().unwrap().remove(&req.id);
    let ep = tokio::task::spawn_blocking(move || cores.probe_endpoint(state, &req.source))
        .await
        .map_err(|_| ApiError::internal("测速任务中断"))?
        .map_err(ApiError::bad_request)?;
    let proxy = ep.proxy(&req.id).map_err(ApiError::internal)?;
    let sample = match crate::jobs::probe(proxy, url.as_str()).await {
        Ok(sample) => sample,
        Err(error) => {
            // 内核进程退出是本机故障，不把这次失联记为远端节点失败。
            if ep.live() {
                record(None);
            }
            return Err(ApiError::bad_request(error));
        }
    };
    // 只允许确认复用的读数进入排序、托盘和智能选路。未复用不等于节点不可达。
    if let Some(first) = sample.first_ms {
        record(Some(sample.ms));
        context
            .cores
            .tray_delays
            .lock()
            .unwrap()
            .insert(req.id, sample.ms);
        Ok(Json(json!({"delay":sample.ms,"firstDelayMs":first})))
    } else {
        Ok(Json(json!({"delay":null,"firstDelayMs":sample.ms})))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // 本机模拟一个 HTTP 上游，真实内核只与它通信。读取隧道内的请求行，验证自定义
    // 路径与查询字符串保持原样，并确认没有启用系统代理或为候选节点分配固定端口。
    #[cfg(all(
        any(windows, target_os = "macos", target_os = "linux"),
        not(feature = "signed-helpers")
    ))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn custom_delay_via_real_core_without_enabling_system() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let root = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let cores = CoreManager::new(store.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let config =
            format!("proxies:\n  - {{name: test, type: http, server: 127.0.0.1, port: {port}}}");
        let node = parse_import(&config, None).unwrap().remove(0);
        let id = node.id.clone();
        store.data.write().unwrap().nodes.push(node);
        let received = tokio::spawn(async move {
            // 同一个模拟上游的首包需要 430 ms，复用连接后的请求只需 45 ms。
            // 第一轮上游主动断开，不能拿首连代替；第二轮才在原连接上收到两个响应。
            for rounds in [1, 2] {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut i = 0;
                while i < rounds {
                    let mut first = String::new();
                    assert!(reader.read_line(&mut first).await.unwrap() > 0);
                    loop {
                        let mut line = String::new();
                        assert!(reader.read_line(&mut line).await.unwrap() > 0);
                        if line == "\r\n" {
                            break;
                        }
                    }
                    if first.starts_with("CONNECT ") {
                        reader
                            .get_mut()
                            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                            .await
                            .unwrap();
                        continue;
                    }
                    assert!(first.contains("/ok?a=1&b=2 "));
                    tokio::time::sleep(Duration::from_millis(if i == 0 { 430 } else { 45 })).await;
                    reader
                        .get_mut()
                        .write_all(if rounds == 1 {
                            b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n"
                        } else {
                            b"HTTP/1.1 204 No Content\r\nConnection: keep-alive\r\n\r\n"
                        })
                        .await
                        .unwrap();
                    i += 1;
                }
            }
        });
        let ctx = AppContext {
            store: store.clone(),
            cores: cores.clone(),
        };
        let mut samples = Vec::new();
        for _ in 0..2 {
            let req = Delay {
                id: id.clone(),
                source: "manual".into(),
                url: "http://example.org/ok?a=1&b=2".into(),
            };
            let result = delay(State(ctx.clone()), Json(req))
                .await
                .map_err(|e| e.message)
                .unwrap();
            samples.push(result.0);
        }
        received.await.unwrap();
        println!("samples={samples:?}");
        assert!(samples[0]["delay"].is_null());
        let first = samples[1]["firstDelayMs"].as_u64().unwrap();
        let reused = samples[1]["delay"].as_u64().unwrap();
        assert!(first >= 420 && reused >= 40 && reused < first);
        assert_eq!(store.quality.lock().unwrap().summary(&id).samples, 0);
        assert!(cores.system_endpoint().is_none());
        assert!(!store.snapshot().running);
        assert_eq!(store.snapshot().nodes[0].local_port, 0);
        drop(cores);
        let _ = std::fs::remove_dir_all(root);
    }
    // 两个上游各只接受一条连接，并在同一条连接上读取两次不同阶段的 HEAD。
    // 请求路径按节点分配，如果认证路由串线或误用默认代理，服务端会立即报错。
    #[cfg(all(
        any(windows, target_os = "macos", target_os = "linux"),
        not(feature = "signed-helpers")
    ))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn concurrent_probes_keep_their_own_authenticated_route() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;
        async fn serve(listener: TcpListener, path: &str) {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            for stage in 0..3 {
                let mut first = String::new();
                assert!(reader.read_line(&mut first).await.unwrap() > 0);
                if stage == 0 {
                    assert!(first.starts_with("CONNECT example.org:80 "), "{first}");
                } else {
                    assert!(first.starts_with(&format!("HEAD /{path} ")), "{first}");
                }
                loop {
                    let mut line = String::new();
                    assert!(reader.read_line(&mut line).await.unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                let reply = if stage == 0 {
                    "HTTP/1.1 200 Connection Established\r\n\r\n"
                } else {
                    "HTTP/1.1 204 No Content\r\nConnection: keep-alive\r\n\r\n"
                };
                reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
            }
        }
        let root = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let manager = CoreManager::new(store.clone());
        let a = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let b = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = format!(
            "proxies:\n  - {{name: a, type: http, server: 127.0.0.1, port: {}}}\n  - {{name: b, type: http, server: 127.0.0.1, port: {}}}",
            a.local_addr().unwrap().port(),
            b.local_addr().unwrap().port()
        );
        let nodes = parse_import(&config, None).unwrap();
        store.data.write().unwrap().nodes = nodes.clone();
        let ep = manager.probe_endpoint(store.snapshot(), "manual").unwrap();
        let pa = ep.proxy(&nodes[0].id).unwrap();
        let pb = ep.proxy(&nodes[1].id).unwrap();
        // 更换缓存后，已经取到句柄的请求应仍能正确完成。
        let mut other = store.snapshot();
        other.nodes.pop();
        let _other = manager.probe_endpoint(other, "manual").unwrap();
        let (ra, rb, (), ()) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(
                crate::jobs::probe(pa, "http://example.org/one"),
                crate::jobs::probe(pb, "http://example.org/two"),
                serve(a, "one"),
                serve(b, "two")
            )
        })
        .await
        .unwrap();
        assert!(ra.unwrap().first_ms.is_some() && rb.unwrap().first_ms.is_some());
        assert!(
            crate::jobs::probe(ep.proxy("missing").unwrap(), "http://example.invalid/")
                .await
                .is_err()
        );
        drop((ep, _other, manager));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn reject_ambiguous_targets_and_private_literals() {
        for input in [
            "file:///tmp/a",
            "https://user:pass@example.org",
            "http://localhost./",
            "http://127.1",
            "http://[::ffff:127.0.0.1]",
            "http://10.2.4.5",
            "https://foo.local/",
            "https://example.org/#foo",
        ] {
            assert!(public_target(input).is_err(), "{input}");
        }
        assert!(public_target("https://example.org/test?a=1&b=2").is_ok());
    }
}
