//! 当前连接来自内核，短时记录来自采样器。关闭入口后依然可以查看刚结束的连接。
use super::*;
use crate::traffic::requests::route_for;
use futures_util::{StreamExt, stream};

// 监控和主动检测分开。前者只允许查看或关闭本机内核的连接。
#[derive(Deserialize)]
pub(super) struct MonitorRequest {
    action: String,
    scope: String,
    id: Option<String>,
    ids: Option<Vec<String>>,
}
pub(super) async fn monitor(
    State(context): State<AppContext>,
    Json(req): Json<MonitorRequest>,
) -> Result<Json<Value>, ApiError> {
    use crate::profile::{Catalog, alias};
    if req.scope == "system" && matches!(req.action.as_str(), "dns" | "dns-clear") {
        // 从备份恢复配置也可能关闭记录。每次读取都以当前设置为准，旧记录不能重新出现。
        let state = context.store.data.read().unwrap();
        let mut journal = context.store.dns.lock().unwrap();
        if req.action == "dns-clear" || !state.settings.network.dns_log {
            *journal = Default::default();
        }
        return Ok(Json(json!({"rows":journal.rows})));
    }
    let system = req.scope == "system";
    if !system && req.scope != "ports" {
        return Err(ApiError::bad_request("未知入口"));
    }
    if matches!(
        req.action.as_str(),
        "archive-clear" | "archive-pause" | "archive-resume"
    ) {
        context
            .store
            .requests
            .lock()
            .unwrap()
            .control(system, &req.action);
        return Ok(Json(json!({"saved":true})));
    }
    let endpoint = || {
        if system {
            context.cores.system_endpoint()
        } else {
            context
                .cores
                .traffic
                .lock()
                .unwrap()
                .channel
                .as_ref()
                .map(|c| c.0.clone())
        }
    };
    let Some(ep) = endpoint() else {
        if req.action == "close-selected" {
            return Err(ApiError::bad_request("连接入口已关闭"));
        }
        let mut response = json!({"active":false});
        if req.action == "list" {
            context
                .store
                .requests
                .lock()
                .unwrap()
                .append(system, &mut response);
        }
        return Ok(Json(response));
    };
    let builder = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(12));
    #[cfg(unix)]
    let builder = builder.unix_socket(ep.path.clone());
    let client = builder
        .build()
        .map_err(|_| ApiError::internal("无法创建内核连接"))?;
    let base = if ep.secret.is_empty() {
        "http://localhost".to_owned()
    } else {
        format!("http://{}", ep.path.display())
    };
    if req.action == "close-selected" {
        return close_selected(&client, &base, &ep.secret, req.ids.unwrap_or_default()).await;
    }
    let (method, path) = match req.action.as_str() {
        "dns-query" if req.scope == "system" => {
            let host = req.id.as_deref().unwrap_or_default();
            if !crate::dns::plain_domain(host) || host.parse::<std::net::IpAddr>().is_ok() {
                return Err(ApiError::bad_request("请输入需要解析的域名"));
            }
            (
                reqwest::Method::GET,
                format!("dns/query?name={host}&type=A"),
            )
        }
        "dns-flush" if req.scope == "system" => (reqwest::Method::POST, "cache/dns/flush".into()),
        "fake-flush" if req.scope == "system" => {
            (reqwest::Method::POST, "cache/fakeip/flush".into())
        }
        "list" => (reqwest::Method::GET, "connections".into()),
        "groups" if req.scope == "system" => (reqwest::Method::GET, "proxies".into()),
        "close" => {
            let id = req
                .id
                .as_deref()
                .and_then(|v| uuid::Uuid::parse_str(v).ok())
                .ok_or_else(|| ApiError::bad_request("连接编号无效"))?;
            (reqwest::Method::DELETE, format!("connections/{id}"))
        }
        "clear" => (reqwest::Method::DELETE, "connections".into()),
        _ => return Err(ApiError::bad_request("未知操作")),
    };
    let mut request = client.request(method, format!("{base}/{path}"));
    if !ep.secret.is_empty() {
        request = request.bearer_auth(&ep.secret)
    }
    let response = request
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| ApiError::bad_request("内核未响应"))?;
    if matches!(
        req.action.as_str(),
        "clear" | "close" | "dns-flush" | "fake-flush"
    ) {
        return Ok(Json(json!({"active":true})));
    }
    let mut data = response
        .json::<Value>()
        .await
        .map_err(|_| ApiError::internal("内核返回无效数据"))?;
    // 切换系统线路会替换控制通道。旧实例返回的组选择和连接不能套用到新来源。
    let still_current = || {
        if endpoint().as_ref() == Some(&ep) {
            Ok(())
        } else {
            Err(ApiError::bad_request("入口已关闭或发生变化，请重新选择"))
        }
    };
    if req.action == "dns-query" {
        still_current()?;
        return Ok(Json(
            json!({"result":data["Answer"].as_array().into_iter().flatten().filter_map(|a|a["data"].as_str()).collect::<Vec<_>>(),"status":data["Status"]}),
        ));
    }
    if req.action == "groups" {
        let state = context.store.data.read().unwrap();
        still_current()?;
        let catalog = Catalog::new(&state);
        let labels = state
            .nodes
            .iter()
            .map(|n| (alias(&n.id), (&n.id, &n.name)))
            .chain(
                catalog
                    .groups
                    .iter()
                    .map(|g| (alias(&g.id), (&g.id, &g.name))),
            )
            .collect::<std::collections::HashMap<_, _>>();

        let mut groups = json!({});
        let mut delays = json!({});
        for (key, (id, _)) in &labels {
            let node = &data["proxies"][key];
            if let Some(now) = node["now"].as_str() {
                groups[id.as_str()] = json!(labels.get(now).map_or(now, |(id, _)| id.as_str()))
            }
            if let Some(last) = node["history"].as_array().and_then(|h| h.last()) {
                delays[id.as_str()] = last["delay"].clone();
            }
        }
        return Ok(Json(
            json!({"active":true,"source":catalog.source,"groups":groups,"delays":delays}),
        ));
    }
    let relay = if system {
        context.cores.relay_clients()
    } else {
        None
    };
    let tun = system && context.cores.tun_active();
    let owners = context.cores.usage.lock().unwrap().owners[system as usize].clone();
    let mut paths = std::collections::HashMap::new();
    let connections = {
        let state = context.store.data.read().unwrap();
        still_current()?;
        if let Some(rows) = data["connections"].as_array_mut() {
            rows.retain(|c| {
                crate::traffic::client_connection(
                    c["metadata"]["type"].as_str().unwrap_or_default(),
                )
            });
            if !system {
                context
                    .cores
                    .retain_current_bindings(rows, |c| c["rulePayload"].as_str());
            }
        }
        let rows = data["connections"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let names = crate::traffic::requests::labels(
            &state,
            rows.iter().flat_map(|c| {
                c["chains"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
            }),
        );
        let mut connections = Vec::with_capacity(rows.len());
        for c in rows {
            let m = &c["metadata"];
            let chains = c["chains"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let (route, exit_id) = route_for(&chains, &names);
            let (entry, inbound) = match &relay {
                Some((listen, clients))
                    if !tun
                        || crate::traffic::port(&m["sourcePort"])
                            .is_some_and(|p| clients.contains_key(&p)) =>
                {
                    (format!("系统代理 :{listen}"), Some(*listen))
                }
                Some(_) => ("TUN".into(), None),
                _ => crate::traffic::requests::fixed_port(&chains)
                    .map_or(("固定端口".into(), None), |p| {
                        (format!("固定端口 :{p}"), Some(p))
                    }),
            };
            // 只有采样器确认过且具有相同 ID 的应用可以归属。路径仅在本机读取图标，绝不交给界面。
            let owner = c["id"].as_str().and_then(|id| owners.get(id));
            if let Some(owner) = owner
                && !owner.path.is_empty()
            {
                paths.insert(owner.app.clone(), owner.path.clone());
            }
            let payload = if !system
                && c["rulePayload"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("listener-"))
            {
                json!(inbound.map(|port| format!(":{port}")))
            } else {
                c["rulePayload"].clone()
            };
            connections.push(json!({
                "id":c["id"],"host":m["host"],"ip":m["destinationIP"],"port":m["destinationPort"],
                "network":m["network"],"app":owner.map(|o|&o.app),"process":owner.map(|o|&o.process),
                "inferred":owner.is_some_and(|o|o.inferred),"entry":entry,"inbound":inbound,
                "rule":c["rule"],"payload":payload,"route":route,"exitId":exit_id,
                "upload":c["upload"],"download":c["download"],"start":c["start"]
            }));
        }
        connections
    };
    let icons = tokio::task::spawn_blocking(move || crate::app_icon::icons(paths))
        .await
        .unwrap_or_default();
    still_current()?;
    // 两个页面使用同一份有效期内的采样，避免显示内核连接快照中已过期的缓存。
    let rss = if system {
        context.cores.system_traffic()
    } else {
        context.cores.traffic.lock().unwrap().snapshot()
    }
    .memory;
    let mut response = json!({"active":true,"icons":icons,"connections":connections,"upload":data["uploadTotal"],"download":data["downloadTotal"],"memory":(rss>0).then_some(rss)});
    context
        .store
        .requests
        .lock()
        .unwrap()
        .append(system, &mut response);
    Ok(Json(response))
}

// 只接受用户确认时列表中那一组 UUID。不能对后续新增连接重新按应用名匹配；搜索框为空、
// 操作失败或输入损坏时更不能退化为 DELETE /connections。先整批校验再发送，避免部分误操作。
fn selected_ids(ids: Vec<String>) -> Result<Vec<uuid::Uuid>, ApiError> {
    if ids.is_empty() || ids.len() > 512 {
        return Err(ApiError::bad_request("每次可断开 1 至 512 条选定连接"));
    }
    let mut selected = ids
        .into_iter()
        .map(|id| uuid::Uuid::parse_str(&id).map_err(|_| ApiError::bad_request("连接编号无效")))
        .collect::<Result<Vec<_>, _>>()?;
    selected.sort_unstable();
    selected.dedup();
    Ok(selected)
}

async fn close_selected(
    client: &reqwest::Client,
    base: &str,
    secret: &str,
    ids: Vec<String>,
) -> Result<Json<Value>, ApiError> {
    let selected = selected_ids(ids)?;
    let count = selected.len();
    let closed = stream::iter(selected)
        .map(|id| async move {
            let mut req = client
                .delete(format!("{base}/connections/{id}"))
                .timeout(Duration::from_secs(3));
            if !secret.is_empty() {
                req = req.bearer_auth(secret)
            }
            req.send()
                .await
                .ok()?
                .status()
                .is_success()
                .then(|| id.to_string())
        })
        .buffer_unordered(8)
        .filter_map(|row| async move { row })
        .collect::<Vec<_>>()
        .await;
    Ok(Json(json!({"closed":closed,"failed":count-closed.len()})))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bulk_close_never_accepts_empty_or_path_fragment() {
        let id = uuid::Uuid::new_v4();
        for invalid in [
            vec![],
            vec![id.to_string(), "../connections".into()],
            vec![id.to_string(); 513],
        ] {
            assert!(selected_ids(invalid).is_err());
        }
        assert_eq!(
            selected_ids(vec![id.to_string(); 2]).ok().unwrap(),
            vec![id]
        );
    }

    // 上游仅绑定回环，接受 CONNECT 后直接回送同一隧道的字节。即使给出文档域名，
    // 也不做外部 DNS、TLS 或上游连接。两个客户端共享端口，检查按 UUID 操作的隔离性。
    #[cfg(all(
        any(windows, all(target_os = "macos", target_arch = "aarch64")),
        not(feature = "signed-helpers")
    ))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn real_core_records_two_connections_and_closes_only_the_confirmed_uuid() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::{TcpListener, TcpStream},
        };
        async fn headers(socket: &mut TcpStream) -> String {
            let mut data = Vec::new();
            while !data.ends_with(b"\r\n\r\n") {
                assert!(data.len() < 8192);
                data.push(socket.read_u8().await.unwrap());
            }
            String::from_utf8(data).unwrap()
        }
        async fn listed(ctx: &AppContext) -> Value {
            monitor(
                State(ctx.clone()),
                Json(MonitorRequest {
                    action: "list".into(),
                    scope: "ports".into(),
                    id: None,
                    ids: None,
                }),
            )
            .await
            .unwrap()
            .0
        }
        let root = std::env::temp_dir().join(crate::state::new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let manager = CoreManager::new(store.clone());
        let context = AppContext {
            store: store.clone(),
            cores: manager.clone(),
        };
        struct Cleanup(Arc<CoreManager>, std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = self.0.stop();
                let _ = std::fs::remove_dir_all(&self.1);
            }
        }
        let _cleanup = Cleanup(manager.clone(), root);
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream = proxy.local_addr().unwrap().port();
        let (local, held) = crate::core::reserve_test_port();
        let yaml = format!(
            "proxies:\n  - {{name: 'loop', type: http, server: 127.0.0.1, port: {upstream}}}"
        );
        let mut node = crate::parser::parse_import(&yaml, None).unwrap().remove(0);
        node.enabled = true;
        node.local_port = local;
        let node_id = node.id.clone();
        store.data.write().unwrap().nodes.push(node);
        let today = chrono::Local::now().date_naive();
        manager
            .history
            .lock()
            .unwrap()
            .query("domains-on", "today", "ports", today)
            .unwrap();
        drop(held);
        manager.start().unwrap();
        let sampler = tokio::spawn(crate::traffic::sample(manager.clone()));
        let echo = tokio::spawn(async move {
            while let Ok((mut peer, _)) = proxy.accept().await {
                tokio::spawn(async move {
                    assert!(headers(&mut peer).await.starts_with("CONNECT "));
                    peer.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                        .await
                        .unwrap();
                    let (mut read, mut write) = peer.split();
                    let _ = tokio::io::copy(&mut read, &mut write).await;
                });
            }
        });
        tokio::time::timeout(Duration::from_secs(14), async {
            let mut clients = Vec::new();
            for host in ["one.invalid", "two.invalid"] {
                let mut client = TcpStream::connect(("127.0.0.1", local)).await.unwrap();
                let command = format!("CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n\r\n");
                client.write_all(command.as_bytes()).await.unwrap();
                assert!(headers(&mut client).await.contains("200"));
                client.write_all(b"test").await.unwrap();
                let mut data = [0u8; 4];
                client.read_exact(&mut data).await.unwrap();
                assert_eq!(&data, b"test");
                clients.push(client);
            }
            let active = loop {
                let data = listed(&context).await;
                if data["connections"].as_array().is_some_and(|rows| {
                    rows.len() == 2 && rows.iter().all(|v| v["lastSeen"].is_number())
                }) {
                    break data;
                }
                tokio::time::sleep(Duration::from_millis(90)).await;
            };
            let rows = active["connections"].as_array().unwrap();
            assert_eq!(rows[0]["payload"], format!(":{local}"));
            assert!(!active.to_string().contains("listener-"));
            assert!(
                rows.iter()
                    .all(|row| row["inbound"] == local && row["exitId"] == node_id),
                "{active}"
            );
            let target = rows.iter().find(|v| v["host"] == "one.invalid").unwrap();
            let id = target["id"].as_str().unwrap().to_owned();
            // 首个总流量快照可能已含上述握手。显式制造新的增量，验证仅追踪开关打开后的流量。
            clients[1].write_all(&[1; 1024]).await.unwrap();
            clients[1].read_exact(&mut [0u8; 1024]).await.unwrap();
            let response = monitor(
                State(context.clone()),
                Json(MonitorRequest {
                    action: "close-selected".into(),
                    scope: "ports".into(),
                    id: None,
                    ids: Some(vec![id.clone()]),
                }),
            )
            .await
            .unwrap()
            .0;
            assert_eq!(response["closed"], json!([id]));
            loop {
                let data = listed(&context).await;
                if let Some(row) = data["ended"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|row| row["id"] == id)
                {
                    assert_eq!(row["host"], "one.invalid");
                    assert!(row["endedBy"].as_i64().unwrap() >= row["lastSeen"].as_i64().unwrap());
                    assert_eq!(data["connections"].as_array().unwrap().len(), 1);
                    assert_eq!(data["connections"][0]["host"], "two.invalid");
                    break;
                }
                tokio::time::sleep(Duration::from_millis(90)).await;
            }
            let mut history = manager.history.lock().unwrap();
            let data = history.query("list", "today", "ports", today).unwrap();
            assert!(
                data["totals"]["domains"]["two.invalid"]
                    .as_u64()
                    .is_some_and(|n| n >= 1024),
                "{data}"
            );
            history.flush().unwrap();
            assert!(
                !std::fs::read_to_string(store.history_path())
                    .unwrap()
                    .contains(".invalid")
            );
        })
        .await
        .expect("回环连接或采样等待超时");
        sampler.abort();
        echo.abort();
    }
}
