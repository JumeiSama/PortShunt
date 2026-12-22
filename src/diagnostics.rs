//! 节点延迟走独立的测量内核，不干扰运行中的代理。
use super::*;
use crate::profile::{Catalog, alias};
use url::{Host, Url};

#[derive(Deserialize)]
pub(super) struct Delay {
    id: String,
    source: String,
    url: String,
    // 未指定时保持新版本的统一延迟口径。显式 false 可与包含建连的首次请求对比。
    unified: Option<bool>,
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
    let mut state = context.store.snapshot();
    // 只改临时实例的快照。网络偏好进入实例的复用标记，切换口径会自动更换实例，
    // 不影响正式代理组的定时健康检查和正在传输的连接。
    state.settings.network.unified_delay = req.unified.unwrap_or(true);
    let catalog = Catalog::new(&state);
    if catalog.source != req.source
        || !state.nodes.iter().any(|n| {
            n.id == req.id && n.subscription_id.as_deref().unwrap_or("manual") == req.source
        })
    {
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
    let builder = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10));
    #[cfg(unix)]
    let builder = builder.unix_socket(ep.path.clone());
    let client = builder
        .build()
        .map_err(|_| ApiError::internal("无法创建测速连接"))?;
    let base = if ep.secret.is_empty() {
        "localhost".to_owned()
    } else {
        ep.path.display().to_string()
    };
    // 通过编码器添加完整目标，网址里的 &、? 不得成为控制接口的参数。
    let mut request = client
        .get(format!("http://{base}/proxies/{}/delay", alias(&req.id)))
        .query(&[("timeout", "7000"), ("url", url.as_str())]);
    if !ep.secret.is_empty() {
        request = request.bearer_auth(ep.secret);
    }
    let response = request
        .send()
        .await
        .map_err(|_| ApiError::bad_request("测速内核未响应"))?;
    // 只统计收到内核确认的外部测速失败。取消、探测内核不可达或数据错误不能归咎于节点。
    if matches!(
        response.status(),
        StatusCode::GATEWAY_TIMEOUT | StatusCode::SERVICE_UNAVAILABLE
    ) {
        record(None);
    }
    if response.status() == StatusCode::GATEWAY_TIMEOUT {
        return Err(ApiError::bad_request("测速超时"));
    }
    let data = response
        .error_for_status()
        .map_err(|_| ApiError::bad_request("节点无法访问测速网址"))?
        .json::<Value>()
        .await
        .map_err(|_| ApiError::bad_request("测速响应无效"))?;
    let delay = data["delay"]
        .as_u64()
        .filter(|v| *v > 0)
        .ok_or_else(|| ApiError::bad_request("未获得有效延迟"))?;
    record(Some(delay));
    context
        .cores
        .tray_delays
        .lock()
        .unwrap()
        .insert(req.id, delay);
    Ok(Json(json!({"delay":delay})))
}

#[cfg(test)]
mod tests {
    use super::*;
    // 本机模拟一个 HTTP 上游，真实内核只与它通信。读取隧道内的请求行，验证自定义
    // 路径与查询字符串保持原样，并确认没有启用系统代理或为候选节点分配固定端口。
    #[cfg(all(
        any(windows, all(target_os = "macos", target_arch = "aarch64")),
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
            // 两次实验唯一变化是统一延迟设置，避免把公网波动或启动内核的开销算进断言。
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
                        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: keep-alive\r\n\r\n")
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
        for unified in [Some(false), None] {
            let req = Delay {
                id: id.clone(),
                source: "manual".into(),
                url: "http://example.org/ok?a=1&b=2".into(),
                unified,
            };
            let result = delay(State(ctx.clone()), Json(req))
                .await
                .map_err(|e| e.message)
                .unwrap();
            samples.push(result.0["delay"].as_u64().unwrap());
        }
        received.await.unwrap();
        println!("first={} ms unified={} ms", samples[0], samples[1]);
        assert!(samples[0] >= 420 && samples[1] >= 40 && samples[1] < samples[0]);
        assert_eq!(store.quality.lock().unwrap().summary(&id).samples, 0);
        assert!(cores.system_endpoint().is_none());
        assert!(!store.snapshot().running);
        assert_eq!(store.snapshot().nodes[0].local_port, 0);
        drop(cores);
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
