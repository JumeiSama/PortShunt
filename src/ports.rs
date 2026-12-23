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
        .map(|node| node.proxy.clone())
        .collect::<Vec<_>>();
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
    let dir = dirs::download_dir().ok_or_else(|| ApiError::internal("找不到下载目录"))?;
    write_export_in(&dir, kind, ext, body)
}

// 将系统下载目录的选取和实际写盘分离。回读测试使用隔离目录，沿用正式的命名、
// 权限和文件同步逻辑，不接触用户自己的下载目录。
pub(super) fn write_export_in(
    dir: &std::path::Path,
    kind: &str,
    ext: &str,
    body: &str,
) -> Result<Json<Value>, ApiError> {
    let file = dir.join(format!(
        "PortShunt-{kind}-{}-{}.{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S"),
        &new_id()[..6],
        ext
    ));
    // 路径、扩展名完全由后端生成，排除订阅名中的路径字符，也不覆盖现有文件。
    resources::write_private_file(&file, body.as_bytes()).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound => {
            ApiError::internal("无法写入下载目录，请检查权限")
        }
        _ => ApiError::internal("文件写入失败，请检查磁盘空间"),
    })?;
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
// 编辑端口与从文件恢复都使用相同限制，防止导入可写入但无法再编辑的值。
pub(super) fn check_labels(note: &str, tags: &[String]) -> Result<(), String> {
    if note.chars().count() > 120
        || note.chars().any(char::is_control)
        || tags.len() > 12
        || tags
            .iter()
            .any(|s| s.chars().count() > 32 || s.chars().any(char::is_control))
    {
        return Err("备注最多 120 字，最多 12 个标签，每个 32 字".into());
    }
    Ok(())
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
    check_labels(&c.note, &c.tags)?;
    let meta = state.ports.entry(c.port).or_default();
    if let Some(target) = c.target {
        let i = state
            .nodes
            .iter()
            .position(|n| n.id == target)
            .ok_or("目标节点已不存在")?;
        if Some(i) != current {
            state.nodes[i].check_credentials()?;
            if state.nodes[i].enabled {
                return Err("此节点已有独立端口，请选择未分配的节点".into());
            }
            if let Some(old) = current {
                let n = &mut state.nodes[old];
                n.enabled = false;
                n.local_port = 0;
                n.clear_delay();
            }
            let n = &mut state.nodes[i];
            n.enabled = true;
            n.local_port = c.port;
            n.clear_delay();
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
    // 兼容原来的导出请求。新界面确认时同时核对预览的号码，防止后台换绑。
    ports: Option<std::collections::BTreeMap<String, u16>>,
}
pub(super) fn csv_prefix(s: &str) -> bool {
    // 来自第三方的节点名可能被电子表格当作公式。转义双引号之外还需阻止公式求值。
    // 若原文已经以单引号开头，再加一个引号，导入时才能区分原文和防公式前缀。
    s.starts_with('\'')
        || s.trim_start().starts_with(['=', '+', '-', '@'])
        || s.starts_with(['\t', '\r', '\n'])
}
pub(super) fn csv(s: &str) -> String {
    let prefix = if csv_prefix(s) { "'" } else { "" };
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
    if req.ports.as_ref().is_some_and(|expected| {
        rows.iter()
            .any(|n| expected.get(&n.id) != Some(&n.local_port))
    }) {
        return Err(ApiError::bad_request("端口列表已变化，请重新选择"));
    }
    rows.sort_by_key(|n| n.local_port);
    let (ext, text) =
        port_transfer::encode(&s, &rows, &req.format, req.host).map_err(ApiError::bad_request)?;
    write_export(&req.format, ext, &text)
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
        let original = state.nodes[0].proxy.clone();
        let mut record = json!(&state.nodes[0]);
        record["proxy"] = json!({"type":"socks5","server":"127.0.0.1","port":444});
        record["xrayOutbound"] = json!({"protocol":"vless","settings":{"vnext":[{"users":[{"id":original["uuid"],"flow":null}]}]},
            "streamSettings":{"network":"xhttp","security":"tls","realitySettings":{"serverName":"example.org","fingerprint":"chrome","publicKey":"sample","shortId":"12"}}});
        state.nodes[0] = serde_json::from_value(record).unwrap();
        state.nodes[0].enabled = true;
        state.nodes[0].local_port = 21003;
        state.nodes[1].proxy["password"] = json!("");
        state.subscriptions.push(sub.clone());
        state.subscriptions[0].profile.template = text.clone();
        crate::parser::upgrade_nodes(&mut state);
        assert_eq!(state.nodes[1].proxy["password"], "a+b");
        assert_eq!(state.nodes[0].proxy, original);
        assert_eq!(state.nodes[0].local_port, 21003);
        assert!(state.nodes[0].enabled);
        assert!(json!(state.nodes[0]).get("xrayOutbound").is_none());
        let doc = local_document(&state, &sub).unwrap();
        let rebuilt = parse_import(&doc, Some("sub".into())).unwrap();
        assert_eq!(rebuilt[0].proxy, original);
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
