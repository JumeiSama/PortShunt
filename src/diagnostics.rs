//! 节点延迟走独立的测量内核，不干扰运行中的代理。
use super::*;
use crate::jobs::public_target;
use crate::profile::Catalog;
use url::Url;

#[derive(Deserialize)]
pub(super) struct Delay {
    id: String,
    source: String,
    url: String,
    #[serde(default)]
    group: Option<String>,
}

// WebView 的 HTTP/1.1 连接池通常只有少数并行槽位。让一个请求承载整轮结果，
// 每轮只创建一次配置快照和测速内核。先控制同时拨号的数量，避免冷启动时
// 一次挤入大量 DNS、TLS 和上游连接，让同一接入点上的线路互相拖慢。
const START_IN_FLIGHT: usize = 8;
const MAX_IN_FLIGHT: usize = 24;

struct ProbeWindow {
    limit: usize,
    completed: usize,
    quick: usize,
}
impl ProbeWindow {
    fn new() -> Self {
        Self {
            limit: START_IN_FLIGHT,
            completed: 0,
            quick: 0,
        }
    }

    // 窗口只影响下一批入队，不改变已记录的时间，不因一条坏线路惩罚所有节点。
    // 以首连（含握手）判断当前负载，避免第二次 HEAD 很快时继续放大拨号压力。
    fn observe(&mut self, first_ms: Option<u64>) {
        self.completed += 1;
        self.quick += usize::from(first_ms.is_some_and(|ms| ms <= 1500));
        if self.completed < START_IN_FLIGHT {
            return;
        }
        if self.quick * 4 >= self.completed * 3 {
            self.limit = (self.limit + 4).min(MAX_IN_FLIGHT);
        } else if self.quick * 2 < self.completed {
            self.limit = (self.limit / 2).max(START_IN_FLIGHT);
        }
        self.completed = 0;
        self.quick = 0;
    }
}
#[derive(Deserialize)]
pub(super) struct Batch {
    source: String,
    url: String,
    targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Target {
    id: String,
    #[serde(default)]
    group: Option<String>,
}

struct Plan {
    indices: Vec<usize>,
    id: String,
    url: Url,
    // 只在默认目标上记录质量。保留探测起点的路由，写回前重新核对代理链。
    expected: Option<Vec<(String, Value)>>,
}

async fn prepare(
    context: &AppContext,
    request: Batch,
) -> Result<(crate::core::ProbeAccess, Vec<Plan>), ApiError> {
    let base = public_target(&request.url).map_err(ApiError::bad_request)?;
    let context = context.clone();
    tokio::task::spawn_blocking(move || {
        let state = context.store.snapshot();
        let catalog = Catalog::new(&state);
        let stale = || ApiError::bad_request("节点或订阅已变更，请刷新后重试");
        if catalog.source != request.source || request.targets.is_empty() {
            return Err(stale());
        }
        let nodes = state
            .nodes
            .iter()
            .map(|node| (node.id.as_str(), node))
            .collect::<std::collections::HashMap<_, _>>();
        let mut seen = std::collections::HashMap::<(String, Url), usize>::new();
        let mut plans: Vec<Plan> = Vec::with_capacity(request.targets.len());
        for (index, Target { id, group }) in request.targets.into_iter().enumerate() {
            let Some(&node) = nodes.get(id.as_str()).filter(|_| catalog.contains(&id)) else {
                return Err(stale());
            };
            // 显式填写的网址优先；组地址只能来自当前配置，并且必须通过相同的公共地址校验。
            let url = match group {
                Some(group) if base.as_str() == crate::jobs::DEFAULT_TARGET => {
                    let value = catalog.delay_url(&group).ok_or_else(stale)?;
                    public_target(value).map_err(ApiError::bad_request)?
                }
                _ => base.clone(),
            };
            // 多个组可以指向同一出口。同一目标只测一次，但每个输入索引都需要收到结果，
            // 否则前面重复的节点会导致后续颜色错位，或在前端永久显示“测速中”。
            if let Some(&pos) = seen.get(&(id.clone(), url.clone())) {
                plans[pos].indices.push(index);
                continue;
            }
            seen.insert((id.clone(), url.clone()), plans.len());
            let expected = (url.as_str() == crate::jobs::DEFAULT_TARGET)
                .then(|| crate::advanced::path(&state, node, None).ok())
                .flatten()
                .map(|path| {
                    path.into_iter()
                        .map(|v| (v.id.clone(), v.proxy.clone()))
                        .collect()
                });
            plans.push(Plan {
                indices: vec![index],
                id,
                url,
                expected,
            });
        }
        let access = context
            .cores
            .probe_endpoint(state, &request.source)
            .map_err(ApiError::bad_request)?;
        Ok((access, plans))
    })
    .await
    .map_err(|_| ApiError::internal("测速任务中断"))?
}

async fn run_one(
    context: &AppContext,
    ep: &crate::core::ProbeAccess,
    plan: Plan,
) -> Result<Value, ApiError> {
    let Plan {
        id, url, expected, ..
    } = plan;
    let record = |delay: Option<u64>| {
        let Some(expected) = &expected else { return };
        let current = context.store.data.read().unwrap();
        let Some(path) = current
            .nodes
            .iter()
            .find(|n| n.id == id)
            .and_then(|n| crate::advanced::path(&current, n, None).ok())
        else {
            return;
        };
        if expected.len() == path.len()
            && expected
                .iter()
                .zip(path)
                .all(|((key, proxy), v)| *key == v.id && *proxy == v.proxy)
        {
            context.store.quality.lock().unwrap().record(&id, delay);
        }
    };
    let proxy = ep.proxy(&id).map_err(ApiError::internal)?;
    context.cores.tray_delays.lock().unwrap().remove(&id);
    let sample = match crate::jobs::manual_probe(proxy, url.as_str()).await {
        Ok(sample) => sample,
        Err(error) => {
            if ep.live() {
                record(None);
            }
            return Err(ApiError::bad_request(error));
        }
    };
    // 手动界面与 FlClash 一样优先显示第二次 HEAD；首次成功后连接关闭时显示回退值。
    // 只有确认复用的默认目标样本可参与自动判优，避免非统一口径污染质量记录。
    if let Some(first) = sample.first_ms {
        record(sample.verified_204.then_some(sample.ms));
        context
            .cores
            .tray_delays
            .lock()
            .unwrap()
            .insert(id, sample.ms);
        Ok(json!({"delay":sample.ms,"firstDelayMs":first}))
    } else {
        Ok(json!({"delay":sample.ms,"fallback":true}))
    }
}

pub(super) async fn delay(
    State(context): State<AppContext>,
    Json(req): Json<Delay>,
) -> Result<Json<Value>, ApiError> {
    let (ep, mut plans) = prepare(
        &context,
        Batch {
            source: req.source,
            url: req.url,
            targets: vec![Target {
                id: req.id,
                group: req.group,
            }],
        },
    )
    .await?;
    let plan = plans
        .pop()
        .ok_or_else(|| ApiError::bad_request("没有匹配的可测节点"))?;
    run_one(&context, &ep, plan).await.map(Json)
}

pub(super) async fn delays(
    State(context): State<AppContext>,
    Json(request): Json<Batch>,
) -> Result<Response, ApiError> {
    use tokio::task::JoinSet;
    let (ep, plans) = prepare(&context, request).await?;
    // 一个节点一个独立任务。即使 WebView 暂停读取，已经在途的 HEAD 仍会及时
    // 收取响应、停止计时。JoinSet 跟随响应释放，用户取消后不会继续排队或重试。
    let batch = (plans.into_iter(), JoinSet::new(), ProbeWindow::new());
    let results =
        futures_util::stream::try_unfold(batch, move |(mut pending, mut tasks, mut window)| {
            let context = context.clone();
            let ep = ep.clone();
            async move {
                while tasks.len() < window.limit {
                    let Some(mut plan) = pending.next() else {
                        break;
                    };
                    let indices = std::mem::take(&mut plan.indices);
                    let context = context.clone();
                    let ep = ep.clone();
                    tasks.spawn(async move {
                        let mut data = run_one(&context, &ep, plan)
                            .await
                            .unwrap_or_else(|error| json!({"error":error.message}));
                        let first = data["firstDelayMs"].as_u64();
                        // 同一目标只拨号一次，返回所有原始索引。慢节点不阻塞先完成的结果。
                        let mut lines = String::new();
                        for index in indices {
                            data["index"] = json!(index);
                            lines.push_str(&data.to_string());
                            lines.push('\n');
                        }
                        (first, lines)
                    });
                }
                let Some(done) = tasks.join_next().await else {
                    return Ok::<_, tokio::task::JoinError>(None);
                };
                let (first, lines) = done?;
                window.observe(first);
                Ok(Some((lines, (pending, tasks, window))))
            }
        });
    Ok((
        [
            (header::CONTENT_TYPE, "application/x-ndjson"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Body::from_stream(results),
    )
        .into_response())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn probe_window_ramps_up_and_backs_off_in_bounded_steps() {
        let mut window = ProbeWindow::new();
        assert_eq!(window.limit, 8);
        for _ in 0..64 {
            window.observe(Some(300));
        }
        assert_eq!(window.limit, 24);
        for first in [
            None,
            None,
            None,
            Some(2000),
            Some(2400),
            Some(1),
            Some(50),
            Some(250),
        ] {
            window.observe(first);
        }
        assert_eq!(window.limit, 12);
        for _ in 0..32 {
            window.observe(None);
        }
        assert_eq!(window.limit, 8);
    }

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
            // 第一轮上游主动断开，明确标为回退值；第二轮才在原连接上收到两个响应。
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
                    assert!(first.starts_with("HEAD ") && first.contains("/ok?a=1&b=2 "));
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
                group: None,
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
        assert_eq!(samples[0]["fallback"], true);
        assert!(samples[0]["delay"].as_u64().unwrap() >= 420);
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

    // 用 48 个独立回环上游穿过真实内核。第一批八个 CONNECT 到齐后才响应，
    // 留一个慢节点到最后，验证扩窗、重复节点合并和流式结果的原始索引。
    #[cfg(all(
        any(windows, target_os = "macos", target_os = "linux"),
        not(feature = "signed-helpers")
    ))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn batch_streams_before_slow_route_and_preserves_indices() {
        use futures_util::StreamExt;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let root = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let ctx = AppContext {
            store: store.clone(),
            cores: CoreManager::new(store.clone()),
        };
        let barrier = Arc::new(tokio::sync::Barrier::new(8));
        let gate = Arc::new(tokio::sync::Notify::new());
        let resume = Arc::new(tokio::sync::Notify::new());
        let reused = Arc::new(tokio::sync::Notify::new());
        const COUNT: usize = 48;
        let mut config = String::from("proxies:\n");
        let mut servers = tokio::task::JoinSet::new();
        for pos in 0..COUNT {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            config.push_str(&format!(
                "  - {{name: p{pos}, type: http, server: 127.0.0.1, port: {port}}}\n"
            ));
            let ready = barrier.clone();
            let start = gate.clone();
            let resume = resume.clone();
            let reused = reused.clone();
            servers.spawn(async move {
                let mut conn = BufReader::new(listener.accept().await.unwrap().0);
                for step in 0..3 {
                    let mut first = String::new();
                    assert!(conn.read_line(&mut first).await.unwrap() > 0);
                    let mut headers = String::new();
                    while !headers.ends_with("\r\n\r\n") && headers != "\r\n" {
                        assert!(conn.read_line(&mut headers).await.unwrap() > 0);
                    }
                    let reply = if step == 0 {
                        assert!(first.starts_with("CONNECT example.org:80 "));
                        if pos < 8 {
                            ready.wait().await;
                        }
                        if pos == 0 {
                            start.notified().await;
                        } else if pos == 2 {
                            resume.notified().await;
                        }
                        "HTTP/1.1 200 Connection Established\r\n\r\n"
                    } else {
                        assert!(first.starts_with("HEAD /probe "));
                        if pos == 2 && step == 2 {
                            reused.notify_one();
                        }
                        assert!(
                            headers
                                .to_lowercase()
                                .contains("user-agent: go-http-client/1.1")
                        );
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n"
                    };
                    conn.get_mut().write_all(reply.as_bytes()).await.unwrap();
                }
            });
        }
        let nodes = parse_import(&config, None).unwrap();
        let targets = [0, 1]
            .into_iter()
            .chain(1..COUNT)
            .map(|i| Target {
                id: nodes[i].id.clone(),
                group: None,
            })
            .collect();
        store.data.write().unwrap().nodes = nodes;
        let request = Batch {
            source: "manual".into(),
            url: "http://example.org/probe".into(),
            targets,
        };
        let response = delays(State(ctx.clone()), Json(request))
            .await
            .map_err(|err| err.message)
            .unwrap();
        let mut body = response.into_body().into_data_stream();
        let mut indices = Vec::new();
        tokio::time::timeout(Duration::from_secs(15), async {
            while let Some(chunk) = body.next().await {
                if indices.is_empty() {
                    // 暂停消费结果。即使 UI 还没有读取第二行，已连接的上游也必须
                    // 能完成第二次 HEAD。旧版所有探测依赖外层流的下一次轮询。
                    resume.notify_one();
                    tokio::time::timeout(Duration::from_secs(5), reused.notified())
                        .await
                        .unwrap();
                }
                for line in std::str::from_utf8(&chunk.unwrap()).unwrap().lines() {
                    let result: Value = serde_json::from_str(line).unwrap();
                    assert!(
                        result["delay"].as_u64().is_some_and(|ms| ms > 0),
                        "{result}"
                    );
                    indices.push(result["index"].as_u64().unwrap());
                }
                if indices.len() == COUNT {
                    gate.notify_one();
                }
            }
            while let Some(result) = servers.join_next().await {
                result.unwrap();
            }
        })
        .await
        .unwrap();
        println!("streamed indices={indices:?}");
        assert_eq!(indices.last(), Some(&0));
        indices.sort_unstable();
        assert_eq!(indices, (0..=COUNT as u64).collect::<Vec<_>>());
        assert!(ctx.cores.system_endpoint().is_none());
        drop((ctx, body));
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
