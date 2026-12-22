//! 端口是浏览器使用的稳定地址。元数据与数字端口一起保存，节点 ID 用于并发校验。
use super::*;

pub(super) fn local_document(state: &AppState, sub: &Subscription) -> Result<String, ApiError> {
    if !sub.profile.template.is_empty() {
        return Ok(crate::parser::decode_subscription(&sub.profile.template));
    }
    // 老版本没有保存原文。仅使用本订阅的本地节点和组，不能拼入其他订阅的密钥。
    let proxies = state
        .nodes
        .iter()
        .filter(|n| n.subscription_id.as_ref() == Some(&sub.id))
        .map(recover_node)
        .collect::<Vec<_>>();
    fn recover_node(n: &ProxyNode) -> Value {
        let Some(x) = &n.xray_outbound else {
            return n.proxy.clone();
        };
        let user = &x["settings"]["vnext"][0]["users"][0];
        let stream = &x["streamSettings"];
        let reality = &stream["realitySettings"];
        let tls = if reality.is_object() {
            reality
        } else {
            &stream["tlsSettings"]
        };
        let opts = &stream["xhttpSettings"];
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in [
            ("type", &stream["network"]),
            ("flow", &user["flow"]),
            ("sni", &tls["serverName"]),
            ("fp", &tls["fingerprint"]),
            ("pbk", &reality["publicKey"]),
            ("sid", &reality["shortId"]),
            ("host", &opts["host"]),
            ("path", &opts["path"]),
            ("mode", &opts["mode"]),
        ] {
            if let Some(v) = v.as_str() {
                query.append_pair(k, v);
            }
        }
        if let Some(alpn) = tls["alpn"].as_array() {
            query.append_pair(
                "alpn",
                &alpn
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(","),
            );
        }
        query.append_pair(
            "security",
            if reality.is_object() {
                "reality"
            } else {
                stream["security"].as_str().unwrap_or("none")
            },
        );
        json!({"portshunt-xhttp":format!("vless://{}@{}:{}?{}#{}",user["id"].as_str().unwrap_or_default(),n.server,n.remote_port,query.finish(),n.name)})
    }
    let groups = sub
        .profile
        .groups
        .iter()
        .map(|g| {
            let mut obj = if g.options.is_object() {
                g.options.clone()
            } else {
                json!({})
            };
            obj["name"] = json!(g.name);
            obj["type"] = json!(g.kind);
            obj["proxies"] = json!(g.members);
            obj
        })
        .collect::<Vec<_>>();
    serde_yaml::to_string(
        &json!({"proxies":proxies,"rules":sub.profile.rules,"proxy-groups":groups}),
    )
    .map_err(|_| ApiError::internal("无法重建本地订阅"))
}

pub(super) fn write_export(kind: &str, ext: &str, body: &str) -> Result<Json<Value>, ApiError> {
    use std::io::Write;
    let dir = dirs::download_dir().ok_or_else(|| ApiError::internal("找不到下载目录"))?;
    let file = dir.join(format!(
        "PortShunt-{kind}-{}-{}.{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S"),
        &new_id()[..6],
        ext
    ));
    // 路径、扩展名完全由后端生成，排除订阅名中的路径字符，也不覆盖现有文件。
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options
        .open(&file)
        .map_err(|_| ApiError::internal("无法写入下载目录，请检查权限"))?;
    if f.write_all(body.as_bytes())
        .and_then(|_| f.sync_all())
        .is_err()
    {
        drop(f);
        let _ = std::fs::remove_file(file);
        return Err(ApiError::internal("文件写入失败，请检查磁盘空间"));
    }
    Ok(Json(json!({"path":file})))
}

#[derive(Deserialize)]
pub(super) struct Change {
    port: u16,
    id: Option<String>,
    target: Option<String>,
    release: Option<bool>,
    note: String,
    tags: Vec<String>,
}
fn apply(state: &mut AppState, c: Change) -> Result<(), String> {
    let current = state
        .nodes
        .iter()
        .position(|n| n.enabled && n.local_port == c.port);
    let missing = state
        .ports
        .get(&c.port)
        .is_some_and(|m| m.missing.is_some());
    if current.map(|i| &state.nodes[i].id) != c.id.as_ref() || (current.is_none() && !missing) {
        return Err("端口绑定已变化，请重新打开".into());
    }
    if c.release == Some(true) {
        if !missing {
            return Err("仅可释放待重新绑定的端口".into());
        }
        state.ports.remove(&c.port);
        return Ok(());
    }
    if c.note.chars().count() > 120
        || c.note.chars().any(char::is_control)
        || c.tags.len() > 12
        || c.tags
            .iter()
            .any(|s| s.chars().count() > 32 || s.chars().any(char::is_control))
    {
        return Err("备注最多 120 字，最多 12 个标签，每个 32 字".into());
    }
    let meta = state.ports.entry(c.port).or_default();
    if let Some(target) = c.target {
        let i = state
            .nodes
            .iter()
            .position(|n| n.id == target)
            .ok_or("目标节点已不存在")?;
        if Some(i) != current {
            if state.nodes[i].enabled {
                return Err("此节点已有独立端口，请选择未分配的节点".into());
            }
            if let Some(old) = current {
                let n = &mut state.nodes[old];
                n.enabled = false;
                n.local_port = 0;
                n.delay_ms = None;
            }
            let n = &mut state.nodes[i];
            n.enabled = true;
            n.local_port = c.port;
            n.delay_ms = None;
            meta.missing = None;
        }
    }
    meta.note = c.note.trim().to_owned();
    meta.tags = c.tags;
    Ok(())
}
pub(super) async fn change(
    State(ctx): State<AppContext>,
    Json(c): Json<Change>,
) -> Result<Json<Value>, ApiError> {
    tokio::task::spawn_blocking(move || {
        ctx.cores.edit_nodes(|s| apply(s, c))?;
        ctx.store.save()
    })
    .await
    .map_err(|_| ApiError::internal("端口修改中断"))?
    .map_err(ApiError::bad_request)?;
    Ok(Json(json!({"saved":true})))
}
#[derive(Deserialize)]
pub(super) struct Export {
    format: String,
    ids: Vec<String>,
    host: std::net::IpAddr,
}
fn csv(s: &str) -> String {
    // 来自第三方的节点名可能被电子表格当作公式。转义双引号之外还需阻止公式求值。
    let prefix =
        if s.trim_start().starts_with(['=', '+', '-', '@']) || s.starts_with(['\t', '\r', '\n']) {
            "'"
        } else {
            ""
        };
    format!("\"{prefix}{}\"", s.replace('"', "\"\""))
}
pub(super) async fn export(
    State(ctx): State<AppContext>,
    Json(req): Json<Export>,
) -> Result<Json<Value>, ApiError> {
    let s = ctx.store.snapshot();
    let ids = req
        .ids
        .into_iter()
        .collect::<std::collections::HashSet<_>>();
    let mut rows = s
        .nodes
        .iter()
        .filter(|n| n.enabled && ids.contains(&n.id))
        .collect::<Vec<_>>();
    if rows.is_empty() || ids.len() != rows.len() {
        return Err(ApiError::bad_request("端口列表已变化，请重新选择"));
    }
    rows.sort_by_key(|n| n.local_port);
    let mut text = String::new();
    if req.format == "csv" {
        text.push_str("\u{feff}地址,端口,节点,备注,标签\r\n")
    }
    for n in rows {
        let addr = SocketAddr::new(req.host, n.local_port);
        let line = match req.format.as_str() {
            "txt" => addr.to_string(),
            "http" | "socks5" => format!("{}://{addr}", req.format),
            "csv" => {
                let m = s.ports.get(&n.local_port).cloned().unwrap_or_default();
                format!(
                    "{},{},{},{},{}",
                    req.host,
                    n.local_port,
                    csv(&n.name),
                    csv(&m.note),
                    csv(&m.tags.join(" | "))
                )
            }
            _ => return Err(ApiError::bad_request("请选择导出格式")),
        };
        text.push_str(&line);
        text.push_str("\r\n");
    }
    write_export(
        &req.format,
        if req.format == "csv" { "csv" } else { "txt" },
        &text,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_escaping_and_compressed_subscriptions() {
        use std::io::Write;
        assert_eq!(csv("=1+2"), "\"'=1+2\"");
        assert_eq!(csv("a,\"b\""), "\"a,\"\"b\"\"\"");
        let mut enc = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
        enc.write_all(b"proxies: []").unwrap();
        assert_eq!(
            subscription_text(enc.finish().unwrap()).unwrap(),
            "proxies: []"
        );
        assert!(subscription_text(b"<!DOCTYPE html>private".to_vec()).is_err());
        assert!(subscription_text(vec![0x1f, 0x8b, 0]).is_err());
    }
    #[test]
    fn old_xhttp_document_and_missing_share_credentials_round_trip() {
        let link = "vless://00000000-0000-4000-8000-000000000000@edge.example:443?type=xhttp&security=reality&sni=example.org&fp=chrome&sid=12&pbk=sample#A";
        let text = format!("{link}\ntrojan://a%2Bb@edge.example:443#Primary");
        let mut state = AppState {
            nodes: parse_import(&text, Some("sub".into())).unwrap(),
            ..Default::default()
        };
        let sub: Subscription =
            serde_json::from_value(json!({"id":"sub","url":"","name":"test","nodeIds":[]}))
                .unwrap();
        let original = state.nodes[0].xray_outbound.clone();
        let stream = &mut state.nodes[0].xray_outbound.as_mut().unwrap()["streamSettings"];
        stream["security"] = json!("tls");
        stream["tlsSettings"] = stream["realitySettings"].clone();
        state.nodes[1].proxy["password"] = json!("");
        state.subscriptions.push(sub.clone());
        state.subscriptions[0].profile.template = text.clone();
        crate::parser::upgrade_nodes(&mut state);
        assert_eq!(state.nodes[1].proxy["password"], "a+b");
        assert_eq!(state.nodes[0].xray_outbound, original);
        let doc = local_document(&state, &sub).unwrap();
        let rebuilt = parse_import(&doc, Some("sub".into())).unwrap();
        assert_eq!(rebuilt[0].xray_outbound, original);
        // 两条同名、同主机的原始链接都可能是旧账号，必须保留待确认状态。
        state.nodes[1].proxy["password"] = json!("");
        state.subscriptions[0].profile.template =
            format!("{text}\ntrojan://other@edge.example:443#Primary");
        crate::parser::upgrade_nodes(&mut state);
        assert_eq!(state.nodes[1].proxy["password"], "");
    }
    #[test]
    fn independent_port_rebind_preserves_other_selected_nodes() {
        let nodes=parse_import("proxies:\n  - {name: first, type: http, server: localhost, port: 8443}\n  - {name: second, type: http, server: localhost, port: 8444}\n  - {name: third, type: http, server: localhost, port: 8445}",None).unwrap();
        let mut state = AppState {
            nodes,
            ..Default::default()
        };
        for i in 0..2 {
            state.nodes[i].enabled = true;
            state.nodes[i].local_port = 20001 + i as u16;
        }
        let ids = state.nodes.iter().map(|n| n.id.clone()).collect::<Vec<_>>();
        let replace = |i: usize| Change {
            port: 20001,
            id: Some(ids[0].clone()),
            target: Some(ids[i].clone()),
            note: "account".into(),
            tags: vec!["work".into()],
            release: None,
        };
        assert!(apply(&mut state, replace(1)).is_err());
        apply(&mut state, replace(2)).unwrap();
        assert_eq!(
            state.nodes.iter().map(|n| n.local_port).collect::<Vec<_>>(),
            [0, 20002, 20001]
        );
        assert!(apply(&mut state, replace(2)).is_err());
    }
}
