//! 仪表盘自动检测与主动测速相互独立。节点延迟走独立的测量内核，出口查询只走选中的在用入口。
use super::*;
use crate::profile::{Catalog, alias};
use std::net::IpAddr;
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
        Some(Host::Ipv4(ip)) => is_public_ip(ip.into()),
        Some(Host::Ipv6(ip)) => is_public_ip(ip.into()),
        None => false,
    };
    public.then_some(url).ok_or(ERROR)
}

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            !(ip.is_private()
                || ip.is_link_local()
                || ip.is_loopback()
                || ip.is_multicast()
                || ip.is_broadcast()
                || ip.octets()[0] == 0
                || ip.octets()[0] >= 240
                || (ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1])))
        }
        IpAddr::V6(ip) => (ip.segments()[0] & 0xe000) == 0x2000,
    }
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
    let cores = context.cores;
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
    Ok(Json(json!({"delay":delay})))
}

#[derive(Deserialize)]
pub(super) struct Exit {
    scope: String,
    id: Option<String>,
}

impl Exit {
    fn port(&self, cores: &CoreManager) -> Result<Option<u16>, ApiError> {
        // 只接受正在监听的节点编号，由后端决定端口。跳转、失败或切换入口都不能回退到本地网络。
        let port = match self.scope.as_str() {
            "local" if !cores.tun_active() && !cores.has_system_proxy() => return Ok(None),
            "system" => cores.system_port(),
            "ports" => self.id.as_ref().and_then(|id| cores.listening_port(id)),
            _ => None,
        };
        port.map(Some)
            .ok_or_else(|| ApiError::bad_request("入口已关闭或发生变化，请重新选择"))
    }
}

// 两个服务各自测量访问它的连接，分流、双栈或负载均衡都可能让它们看到不同 IP。
// 只保留展示需要的字段，让每份风险分和原始地址始终在同一条记录内。
#[derive(Clone, Copy)]
enum Provider {
    IpPure,
    IpQuery,
}

fn report(provider: Provider, data: Value) -> Option<Value> {
    let ip = data["ip"].as_str()?.parse::<IpAddr>().ok()?;
    // 兼容数字与数字字符串。空值、越界和布尔值不参与评分，避免把缺失误认为零风险。
    let risk = |v: &Value| {
        v.as_u64()
            .or_else(|| v.as_str()?.trim().parse().ok())
            .filter(|v| *v <= 100)
    };
    Some(match provider {
        Provider::IpPure => json!({
            "provider":"IPPure", "ip":ip, "country":data["country"].as_str(), "city":data["city"].as_str(),
            "asn":data["asn"].as_u64().map(|n| format!("AS{n}")).or_else(||data["asn"].as_str().map(str::to_owned)), "org":data["asOrganization"].as_str(),
            "score":risk(&data["fraudScore"]), "residential":data["isResidential"].as_bool(),
        }),
        Provider::IpQuery => json!({
            "provider":"IPQuery", "ip":ip, "country":data["location"]["country"].as_str(), "city":data["location"]["city"].as_str(),
            "asn":data["isp"]["asn"].as_str(), "org":data["isp"]["org"].as_str().or(data["isp"]["isp"].as_str()),
            "score":risk(&data["risk"]["risk_score"]), "hosting":data["risk"]["is_datacenter"].as_bool(),
            "mobile":data["risk"]["is_mobile"].as_bool(),
        }),
    })
}

// 只返回可展示的错误分类，网络库的原始错误有可能包含查询地址，不传给页面或日志。
async fn observe(
    client: &reqwest::Client,
    provider: Provider,
    address: Option<IpAddr>,
) -> Result<Value, &'static str> {
    let endpoint = match (provider, address) {
        (Provider::IpPure, None) => "https://my.ippure.com/v1/info".to_owned(),
        (Provider::IpQuery, None) => "https://api.ipquery.io/?format=json".to_owned(),
        (Provider::IpQuery, Some(ip)) if is_public_ip(ip) => {
            format!("https://api.ipquery.io/{ip}?format=json")
        }
        _ => return Err("地址不适用"),
    };
    let response = client.get(endpoint).send().await.map_err(|error| {
        if error.is_timeout() {
            "请求超时"
        } else {
            "连接失败"
        }
    })?;
    if response.status().as_u16() == 429 {
        return Err("请求受限");
    }
    if !response.status().is_success() {
        return Err("服务暂不可用");
    }
    report(provider, response.json().await.map_err(|_| "响应无效")?).ok_or("未返回有效 IP")
}

// 双栈下 IPPure 可能只给出 IPv6 归属，IPQuery 自动检测则走 IPv4。只有后者可用、
// 两个 IP 不同且前者缺少评分时，才用同一入口向 IPQuery 补查一次已观察到的公网地址。
fn missing_address(pure: &Value, query: &Value) -> Option<IpAddr> {
    if !pure["score"].is_null() || pure["ip"] == query["ip"] {
        return None;
    }
    let ip = pure["ip"].as_str()?.parse().ok()?;
    is_public_ip(ip).then_some(ip)
}
fn supplement(pure: &mut Value, lookup: Result<Value, &str>) {
    // 地址由 report 规范化。若上游错误地回显了请求者 IP，不能把别的出口的分数填进来。
    match lookup {
        Ok(record) if record["ip"] != pure["ip"] => pure["lookupError"] = json!("补查地址不符"),
        Ok(record) if record["score"].is_number() => {
            pure["score"] = record["score"].clone();
            pure["scoreProvider"] = json!("IPQuery");
        }
        Ok(_) => pure["lookupError"] = json!("未提供评分"),
        Err(reason) => pure["lookupError"] = json!(reason),
    }
}

pub(super) async fn exit(
    State(context): State<AppContext>,
    Json(req): Json<Exit>,
) -> Result<Json<Value>, ApiError> {
    let port = req.port(&context.cores)?;
    let build_client = || {
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            // 其中一家无法建连时也要尽快返回另一家的结果，避免仪表盘一直停留在检测中。
            .user_agent(concat!("PortShunt/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(8))
    };
    let mut client = build_client();
    if let Some(port) = port {
        client = client.proxy(
            reqwest::Proxy::all(format!("http://127.0.0.1:{port}"))
                .map_err(|_| ApiError::internal("检测入口不可用"))?,
        );
    }
    let client = client
        .build()
        .map_err(|_| ApiError::internal("无法初始化出口检测"))?;
    // 任一来源故障时保留另一份结果。禁止把失败的代理请求改走直连，避免误报本机 IP。
    let (mut pure, query) = tokio::join!(
        observe(&client, Provider::IpPure, None),
        observe(&client, Provider::IpQuery, None)
    );
    let ensure_current = || {
        if req.port(&context.cores)? != port {
            return Err(ApiError::bad_request("检测期间线路已更换，请重新检测"));
        }
        Ok(())
    };
    ensure_current()?;
    // 本机网络有时能解析两种地址，但只有 IPv6 能连到 IPPure。仅在用户选择本机网络且
    // 首次建连失败时再试一次 IPv6。系统入口和固定端口始终交给代理解析和选路。
    if port.is_none()
        && matches!(pure, Err("请求超时" | "连接失败"))
        && let Ok(v6) = build_client()
            .local_address(IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED))
            .build()
        && let Ok(Ok(data)) =
            tokio::time::timeout(Duration::from_secs(3), observe(&v6, Provider::IpPure, None)).await
    {
        pure = Ok(data);
        ensure_current()?;
    }
    if let (Ok(p), Ok(q)) = (&mut pure, &query)
        && let Some(ip) = missing_address(p, q)
    {
        // 补查不能拖住已有数据，也不为补查另建直连客户端。
        let lookup = tokio::time::timeout(
            Duration::from_secs(4),
            observe(&client, Provider::IpQuery, Some(ip)),
        )
        .await
        .unwrap_or(Err("补查超时"));
        ensure_current()?;
        supplement(p, lookup);
    }
    let mut reports = Vec::new();
    let mut errors = Vec::new();
    for (provider, result) in [("IPPure", pure), ("IPQuery", query)] {
        match result {
            Ok(data) => reports.push(data),
            Err(reason) => errors.push(format!("{provider} {reason}")),
        }
    }
    if reports.is_empty() {
        return Err(ApiError::bad_request(errors.join(" · ")));
    }
    Ok(Json(json!({"reports":reports,"errors":errors})))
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
        assert!(cores.system_endpoint().is_none());
        assert!(!store.snapshot().running);
        assert_eq!(store.snapshot().nodes[0].local_port, 0);
        drop(cores);
        let _ = std::fs::remove_dir_all(root);
    }
    #[tokio::test]
    #[ignore = "手动验证 IPPure 与 IPQuery 返回格式和 TLS 连接，服务商会看到本机出口地址"]
    async fn ipquery_schema_and_https() {
        let root = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let ctx = AppContext {
            cores: CoreManager::new(store.clone()),
            store,
        };
        let output = exit(
            State(ctx),
            Json(Exit {
                scope: "local".into(),
                id: None,
            }),
        )
        .await
        .map_err(|e| e.message)
        .unwrap()
        .0;
        eprintln!("Provider status: {}", output["errors"]);
        // 实网测试仅打印字段状态，方便区分双栈补查与原生评分，不把公网地址写入测试日志。
        for row in output["reports"].as_array().unwrap() {
            eprintln!(
                "{} IPv{} score={} lookup={} error={}",
                row["provider"],
                if row["ip"].as_str().unwrap().contains(':') {
                    6
                } else {
                    4
                },
                row["score"].is_number(),
                row["scoreProvider"],
                row["lookupError"]
            );
        }
        assert!(
            output["reports"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["provider"] == "IPQuery"
                    && r["ip"].is_string()
                    && r["asn"].is_string()
                    && r["score"].is_u64())
        );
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
    #[test]
    fn dual_stack_only_uses_a_verified_score_for_the_same_ip() {
        let mut pure = report(Provider::IpPure, json!({"ip":"2001:db8::1","asn":64512})).unwrap();
        let query = report(
            Provider::IpQuery,
            json!({"ip":"192.0.2.1","risk":{"risk_score":45}}),
        )
        .unwrap();
        assert!(missing_address(&pure, &pure).is_none());
        assert_eq!(
            missing_address(&pure, &query),
            Some("2001:db8::1".parse().unwrap())
        );
        supplement(&mut pure, Ok(query.clone()));
        assert!(pure["score"].is_null());
        assert_eq!(pure["lookupError"], "补查地址不符");
        let mut clean = report(Provider::IpPure, json!({"ip":"2001:db8::1","asn":64512})).unwrap();
        let lookup = report(
            Provider::IpQuery,
            json!({"ip":"2001:db8:0:0:0:0:0:1","risk":{"risk_score":"0"}}),
        )
        .unwrap();
        supplement(&mut clean, Ok(lookup));
        assert_eq!(clean["score"], 0);
        assert_eq!(clean["scoreProvider"], "IPQuery");
        assert_eq!(clean["provider"], "IPPure");
        assert_eq!(clean["asn"], "AS64512");
        assert!(missing_address(&clean, &query).is_none());
        for ip in ["127.0.0.1", "192.168.1.4", "fe80::1", "::1", "invalid"] {
            assert!(missing_address(&json!({"ip":ip}), &query).is_none());
        }
    }
    #[test]
    fn missing_risk_is_unknown_and_response_excludes_unneeded_fields() {
        let data = report(
            Provider::IpQuery,
            json!({"ip":"2001:db8::1","location":{"latitude":12},"risk":{"risk_score":123}}),
        )
        .unwrap();
        assert!(data["score"].is_null());
        assert!(!data.to_string().contains("latitude"));
        assert!(report(Provider::IpPure, json!({})).is_none());
        let pure = report(
            Provider::IpPure,
            json!({"ip":"192.0.2.2","asn":64512,"fraudScore":75,"isResidential":false}),
        )
        .unwrap();
        assert_eq!(pure["score"], 75);
        assert_eq!(pure["asn"], "AS64512");
        assert_eq!(pure["residential"], false);
        assert!(report(Provider::IpPure, json!({"ip":"192.0.2.2"})).unwrap()["score"].is_null());
        assert_eq!(
            report(
                Provider::IpQuery,
                json!({"ip":"192.0.2.1","risk":{"risk_score":0}})
            )
            .unwrap()["score"],
            0
        );
    }
}
