use base64::{Engine as _, engine::general_purpose};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use url::Url;

use crate::state::{ProxyNode, new_id};

pub fn parse_import(
    input: &str,
    subscription_id: Option<String>,
) -> Result<Vec<ProxyNode>, String> {
    let content = decode_subscription(input.trim());
    let trimmed = content.trim_start_matches('\u{feff}').trim();
    // 先根据 YAML 结构识别 Clash 完整配置，可正确处理注释、常见顶层选项和文档标记。
    if let Ok(yaml) = serde_yaml::from_str::<serde_yaml::Value>(trimmed)
        && yaml.get("proxies").is_some()
    {
        return parse_clash(trimmed, subscription_id);
    }
    if trimmed.starts_with("proxies:") || trimmed.starts_with("---") && trimmed.contains("proxies:")
    {
        return parse_clash(trimmed, subscription_id);
    }
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for line in trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        if !seen.insert(line.to_string()) {
            continue;
        }
        if let Ok(node) = parse_link(line, subscription_id.clone()) {
            result.push(node);
        }
    }
    if result.is_empty() {
        return Err("没有识别到可导入的代理节点，请确认订阅格式或分享链接".into());
    }
    Ok(result)
}

pub(crate) fn decode_subscription(input: &str) -> String {
    if input.contains("://") || input.starts_with("proxies:") {
        return input.to_string();
    }
    let compact: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    for engine in [
        &general_purpose::STANDARD,
        &general_purpose::URL_SAFE,
        &general_purpose::STANDARD_NO_PAD,
        &general_purpose::URL_SAFE_NO_PAD,
    ] {
        if let Ok(bytes) = engine.decode(&compact)
            && let Ok(text) = String::from_utf8(bytes)
            && (text.contains("://") || text.contains("proxies:"))
        {
            return text;
        }
    }
    input.to_string()
}

fn parse_clash(text: &str, subscription_id: Option<String>) -> Result<Vec<ProxyNode>, String> {
    let mut yaml: serde_yaml::Value =
        serde_yaml::from_str(text).map_err(|e| format!("Clash YAML 解析失败：{e}"))?;
    yaml.apply_merge()
        .map_err(|_| "订阅中的 YAML 合并字段无效")?;
    let values = yaml
        .get("proxies")
        .and_then(serde_yaml::Value::as_sequence)
        .ok_or("Clash 配置中没有 proxies 列表")?;
    let mut nodes = Vec::new();
    for raw in values {
        let proxy: Value = serde_json::to_value(raw).map_err(|e| e.to_string())?;
        let Some(object) = proxy.as_object() else {
            continue;
        };
        // 旧版只保留了 Xray 的出站参数。重建时使用受限分享链接重新解析，
        // 不允许将任意 Xray 配置从订阅原样注入本地内核。
        if let Some(link) = object.get("portshunt-xhttp").and_then(Value::as_str) {
            let node = parse_link(link, subscription_id.clone())?;
            if node.xray_outbound.is_none() {
                return Err("重建的 XHTTP 节点无效".into());
            }
            nodes.push(node);
            continue;
        }
        let protocol = object
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let server = object
            .get("server")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let remote_port = object
            .get("port")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(u16::MAX as u64) as u16;
        if server.is_empty() || remote_port == 0 {
            continue;
        }
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("Imported node")
            .to_string();
        nodes.push(ProxyNode {
            id: new_id(),
            name,
            protocol,
            server,
            remote_port,
            local_port: 0,
            enabled: false,
            subscription_id: subscription_id.clone(),
            proxy,
            xray_outbound: None,
            favorite: false,
            delay_ms: None,
        });
    }
    if nodes.is_empty() {
        return Err("Clash 配置中没有可用节点".into());
    }
    Ok(nodes)
}

fn parse_link(link: &str, subscription_id: Option<String>) -> Result<ProxyNode, String> {
    let scheme = link
        .split_once("://")
        .map(|(s, _)| s.to_ascii_lowercase())
        .ok_or("无法识别分享链接")?;
    if scheme == "vmess" {
        return parse_vmess(link, subscription_id);
    }
    if scheme == "ss" {
        return parse_shadowsocks(link, subscription_id);
    }
    if !matches!(scheme.as_str(), "vless" | "trojan" | "hysteria2" | "hy2") {
        return Err(format!("暂不支持 {scheme} 协议"));
    }
    let parsed = Url::parse(link).map_err(|e| format!("链接格式无效：{e}"))?;
    let host = parsed
        .host_str()
        .ok_or("分享链接缺少服务器地址")?
        .to_string();
    let port = parsed.port().ok_or("分享链接缺少服务器端口")?;
    let query: std::collections::HashMap<String, String> = parsed
        .query_pairs()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let remark = parsed
        .fragment()
        .filter(|s| !s.is_empty())
        .unwrap_or(&host)
        .to_string();
    let network = query.get("type").map(String::as_str).unwrap_or("tcp");
    let mut proxy = Map::new();
    proxy.insert("name".into(), json!(remark));
    proxy.insert("server".into(), json!(host));
    proxy.insert("port".into(), json!(port));
    let mut protocol = scheme.clone();
    let mut xray_outbound = None;
    match scheme.as_str() {
        "vless" => {
            proxy.insert("type".into(), json!("vless"));
            proxy.insert("uuid".into(), json!(parsed.username()));
            proxy.insert("udp".into(), json!(true));
            if let Some(flow) = query.get("flow").filter(|v| !v.is_empty()) {
                proxy.insert("flow".into(), json!(flow));
            }
            set_transport(&mut proxy, &query);
            set_tls(&mut proxy, &query);
            if network == "xhttp" || network == "splithttp" {
                protocol = "vless-xhttp".into();
                xray_outbound = Some(build_xray_outbound(
                    &host,
                    port,
                    parsed.username(),
                    &query,
                    &remark,
                ));
                let internal = port.saturating_add(1);
                proxy.insert("type".into(), json!("socks5"));
                proxy.insert("server".into(), json!("127.0.0.1"));
                proxy.insert("port".into(), json!(internal));
                proxy.insert("username".into(), json!(null));
            }
        }
        "trojan" => {
            proxy.insert("type".into(), json!("trojan"));
            // 标准链接直接把密码放在 @ 前，也兼容 user:password。用户信息里的 + 是字面量。
            let raw = parsed.password().unwrap_or(parsed.username());
            if raw.is_empty() {
                return Err("Trojan 分享链接缺少密码".into());
            }
            let password = percent_encoding::percent_decode_str(raw)
                .decode_utf8()
                .map_err(|_| "Trojan 密码编码无效")?;
            proxy.insert("password".into(), json!(password));
            proxy.insert("udp".into(), json!(true));
            set_transport(&mut proxy, &query);
            set_tls(&mut proxy, &query);
        }
        "hysteria2" | "hy2" => {
            protocol = "hysteria2".into();
            proxy.insert("type".into(), json!("hysteria2"));
            proxy.insert(
                "password".into(),
                json!(parsed.password().unwrap_or(parsed.username())),
            );
            proxy.insert(
                "sni".into(),
                json!(
                    query
                        .get("sni")
                        .or_else(|| query.get("peer"))
                        .cloned()
                        .unwrap_or_default()
                ),
            );
            proxy.insert(
                "skip-cert-verify".into(),
                json!(query.get("insecure").is_some_and(|v| v == "1")),
            );
            if let Some(obfs) = query.get("obfs") {
                proxy.insert("obfs".into(), json!(obfs));
                proxy.insert(
                    "obfs-password".into(),
                    json!(query.get("obfs-password").cloned().unwrap_or_default()),
                );
            }
        }
        _ => unreachable!(),
    }
    Ok(ProxyNode {
        id: new_id(),
        name: remark,
        protocol,
        server: host,
        remote_port: port,
        local_port: 0,
        enabled: false,
        subscription_id,
        proxy: Value::Object(proxy),
        xray_outbound,
        favorite: false,
        delay_ms: None,
    })
}

fn set_transport(
    proxy: &mut Map<String, Value>,
    query: &std::collections::HashMap<String, String>,
) {
    let kind = query.get("type").map(String::as_str).unwrap_or("tcp");
    if kind == "tcp" || kind == "raw" || kind == "xhttp" || kind == "splithttp" {
        return;
    }
    proxy.insert("network".into(), json!(kind));
    match kind {
        "ws" | "httpupgrade" => {
            let mut opts = Map::new();
            if let Some(path) = query.get("path") {
                opts.insert("path".into(), json!(path));
            }
            if let Some(host) = query.get("host") {
                opts.insert("headers".into(), json!({"Host":host}));
            }
            proxy.insert(format!("{kind}-opts"), Value::Object(opts));
        }
        "grpc" => {
            proxy.insert(
                "grpc-opts".into(),
                json!({"grpc-service-name":query.get("serviceName").cloned().unwrap_or_default()}),
            );
        }
        _ => {}
    }
}

fn set_tls(proxy: &mut Map<String, Value>, query: &std::collections::HashMap<String, String>) {
    let security = query.get("security").map(String::as_str).unwrap_or("");
    if security == "tls" || security == "reality" {
        proxy.insert("tls".into(), json!(true));
    }
    if let Some(sni) = query.get("sni") {
        proxy.insert("servername".into(), json!(sni));
    }
    if let Some(fp) = query.get("fp") {
        proxy.insert("client-fingerprint".into(), json!(fp));
    }
    if security == "reality" {
        proxy.insert(
            "reality-opts".into(),
            json!({"public-key":query.get("pbk"),"short-id":query.get("sid")}),
        );
    }
    if let Some(alpn) = query.get("alpn") {
        proxy.insert("alpn".into(), json!(alpn.split(',').collect::<Vec<_>>()));
    }
    if query.get("allowInsecure").is_some_and(|v| v == "1")
        || query.get("insecure").is_some_and(|v| v == "1")
    {
        proxy.insert("skip-cert-verify".into(), json!(true));
    }
}

fn parse_vmess(link: &str, subscription_id: Option<String>) -> Result<ProxyNode, String> {
    let encoded = link.strip_prefix("vmess://").ok_or("vmess 分享链接无效")?;
    let bytes = general_purpose::STANDARD
        .decode(encoded)
        .or_else(|_| general_purpose::STANDARD_NO_PAD.decode(encoded))
        .map_err(|_| "vmess 链接的 Base64 内容无效")?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("vmess 参数无效：{e}"))?;
    let host = value
        .get("add")
        .and_then(Value::as_str)
        .ok_or("vmess 缺少服务器地址")?
        .to_string();
    let port = value
        .get("port")
        .and_then(|v| {
            v.as_str()
                .and_then(|s| s.parse().ok())
                .or_else(|| v.as_u64().map(|n| n as u16))
        })
        .ok_or("vmess 缺少服务器端口")?;
    let name = value
        .get("ps")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&host)
        .to_string();
    let network = value.get("net").and_then(Value::as_str).unwrap_or("tcp");
    let mut proxy = json!({"name":name,"type":"vmess","server":host,"port":port,"uuid":value.get("id"),"alterId":value.get("aid").and_then(Value::as_str).and_then(|v|v.parse::<u32>().ok()).unwrap_or(0),"cipher":value.get("scy").and_then(Value::as_str).unwrap_or("auto"),"network":network,"udp":true});
    if value
        .get("tls")
        .and_then(Value::as_str)
        .is_some_and(|v| v == "tls")
    {
        proxy["tls"] = json!(true);
        proxy["servername"] = value
            .get("sni")
            .or_else(|| value.get("host"))
            .cloned()
            .unwrap_or(Value::Null);
    }
    if network == "ws" {
        proxy["ws-opts"] = json!({"path":value.get("path"),"headers":{"Host":value.get("host")}});
    }
    let obj = proxy.as_object_mut().expect("vmess config object");
    obj.retain(|_, value| !value.is_null());
    Ok(ProxyNode {
        id: new_id(),
        name,
        protocol: "vmess".into(),
        server: host,
        remote_port: port,
        local_port: 0,
        enabled: false,
        subscription_id,
        proxy,
        xray_outbound: None,
        favorite: false,
        delay_ms: None,
    })
}

fn parse_shadowsocks(link: &str, subscription_id: Option<String>) -> Result<ProxyNode, String> {
    let encoded_part = link
        .trim_start_matches("ss://")
        .split('#')
        .next()
        .unwrap_or("");
    let (auth, address) = if let Some((left, right)) = encoded_part.rsplit_once('@') {
        (decode_ss_auth(left)?, right.to_string())
    } else {
        let decoded = decode_ss_auth(encoded_part)?;
        let (a, b) = decoded.rsplit_once('@').ok_or("SS 链接缺少服务器地址")?;
        (a.to_string(), b.to_string())
    };
    let (method, password) = auth.split_once(':').ok_or("SS 链接缺少加密方式或密码")?;
    let parsed =
        Url::parse(&format!("http://{address}")).map_err(|e| format!("SS 服务器地址无效：{e}"))?;
    let host = parsed
        .host_str()
        .ok_or("SS 链接缺少服务器地址")?
        .to_string();
    let port = parsed.port().ok_or("SS 链接缺少端口")?;
    let name = link
        .split_once('#')
        .map(|(_, s)| s)
        .unwrap_or(&host)
        .to_string();
    let name = percent_decode(&name);
    let proxy = json!({"name":name,"type":"ss","server":host,"port":port,"cipher":method,"password":password,"udp":true});
    Ok(ProxyNode {
        id: new_id(),
        name,
        protocol: "ss".into(),
        server: host,
        remote_port: port,
        local_port: 0,
        enabled: false,
        subscription_id,
        proxy,
        xray_outbound: None,
        favorite: false,
        delay_ms: None,
    })
}

fn decode_ss_auth(input: &str) -> Result<String, String> {
    for engine in [
        &general_purpose::STANDARD,
        &general_purpose::URL_SAFE,
        &general_purpose::STANDARD_NO_PAD,
        &general_purpose::URL_SAFE_NO_PAD,
    ] {
        if let Ok(bytes) = engine.decode(input)
            && let Ok(text) = String::from_utf8(bytes)
        {
            return Ok(text);
        }
    }
    Ok(input.to_string())
}

fn percent_decode(input: &str) -> String {
    url::form_urlencoded::parse(format!("v={input}").as_bytes())
        .next()
        .map(|(_, value)| value.into_owned())
        .unwrap_or_else(|| input.to_string())
}

fn build_xray_outbound(
    host: &str,
    port: u16,
    user: &str,
    query: &std::collections::HashMap<String, String>,
    name: &str,
) -> Value {
    let tls = query.get("security").map(String::as_str).unwrap_or("");
    let network = query.get("type").map(String::as_str).unwrap_or("tcp");
    let mut stream =
        json!({"network":network,"security":if matches!(tls,"tls"|"reality") {tls} else {"none"}});
    if stream["security"] == "tls" {
        stream["tlsSettings"] = json!({"serverName":query.get("sni"),"fingerprint":query.get("fp"),"alpn":query.get("alpn").map(|s|s.split(',').collect::<Vec<_>>())});
    }
    if tls == "reality" {
        stream["realitySettings"] = json!({"serverName":query.get("sni"),"publicKey":query.get("pbk"),"shortId":query.get("sid"),"fingerprint":query.get("fp")});
    }
    if network == "xhttp" || network == "splithttp" {
        stream["xhttpSettings"] =
            json!({"path":query.get("path"),"host":query.get("host"),"mode":query.get("mode")});
    }
    let mut account = json!({"id":user,"encryption":"none"});
    if let Some(flow) = query.get("flow").filter(|v| !v.is_empty()) {
        account["flow"] = json!(flow);
    }
    json!({"tag":format!("out-{name}"),"protocol":"vless","settings":{"vnext":[{"address":host,"port":port,"users":[account]}]},"streamSettings":stream})
}

/// 只修复旧解析器留下的可识别格式。原文遗失时，绝不从别的订阅或其他同名账号猜密码。
pub(crate) fn upgrade_nodes(state: &mut crate::state::AppState) {
    for node in &mut state.nodes {
        if let Some(out) = &mut node.xray_outbound {
            if let Some(stream) = out.get_mut("streamSettings")
                && stream["security"] == "tls"
                && stream["realitySettings"].is_object()
            {
                stream["security"] = json!("reality");
                stream.as_object_mut().unwrap().remove("tlsSettings");
            }
            if let Some(account) = out
                .pointer_mut("/settings/vnext/0/users/0")
                .and_then(Value::as_object_mut)
                && account.get("flow").is_some_and(Value::is_null)
            {
                account.remove("flow");
            }
        }
        if node.protocol == "vless"
            && node.proxy["flow"].is_null()
            && let Some(proxy) = node.proxy.as_object_mut()
        {
            proxy.remove("flow");
        }
    }
    for sub in &state.subscriptions {
        let affected = |n: &ProxyNode| {
            n.subscription_id.as_ref() == Some(&sub.id)
                && ((n.protocol == "trojan" && n.proxy["password"] == "")
                    || (n.protocol == "vless" && n.proxy["flow"].is_null()))
        };
        if sub.profile.template.is_empty() || !state.nodes.iter().any(affected) {
            continue;
        }
        let source = decode_subscription(&sub.profile.template);
        if !source
            .lines()
            .any(|line| line.trim().starts_with("trojan://") || line.trim().starts_with("vless://"))
        {
            continue;
        }
        let Ok(parsed) = parse_import(&source, Some(sub.id.clone())) else {
            continue;
        };
        // 新旧两边都必须唯一。按完整旧配置建索引，避免大订阅启动时逐条两两比较。
        let legacy_key = |n: &ProxyNode| {
            let mut proxy = n.proxy.clone();
            if n.protocol == "trojan" {
                proxy["password"] = json!("");
            } else if let Some(obj) = proxy.as_object_mut() {
                obj.remove("flow");
            }
            json!([n.name, n.protocol, n.server, n.remote_port, proxy]).to_string()
        };
        let mut counts = std::collections::HashMap::new();
        for n in state.nodes.iter().filter(|n| {
            n.subscription_id.as_ref() == Some(&sub.id)
                && matches!(n.protocol.as_str(), "trojan" | "vless")
        }) {
            *counts.entry(legacy_key(n)).or_insert(0usize) += 1;
        }
        let mut candidates = std::collections::HashMap::new();
        for n in parsed
            .iter()
            .filter(|n| matches!(n.protocol.as_str(), "trojan" | "vless"))
        {
            candidates
                .entry(legacy_key(n))
                .and_modify(|v| *v = None)
                .or_insert(Some(n));
        }
        for old in state.nodes.iter_mut().filter(|n| affected(n)) {
            let key = legacy_key(old);
            let field = if old.protocol == "trojan" {
                "password"
            } else {
                "flow"
            };
            if counts.get(&key) == Some(&1)
                && let Some(Some(n)) = candidates.get(&key)
                && n.proxy[field].as_str().is_some_and(|v| !v.is_empty())
            {
                old.proxy = n.proxy.clone();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_clash_yaml_with_comments_and_top_level_options() {
        let yaml = r#"# Managed subscription
mixed-port: 7890
proxy-groups:
  - name: Auto
    type: select
    proxies: [US]
proxies:
  - name: US
    type: ss
    server: edge.example
    port: 443
    cipher: aes-128-gcm
    password: secret
"#;
        let nodes = parse_import(yaml, Some("sub-1".into())).unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].server, "edge.example");
        assert_eq!(nodes[0].subscription_id.as_deref(), Some("sub-1"));
    }

    #[test]
    fn imports_base64_encoded_share_links() {
        let links = "vless://00000000-0000-4000-8000-000000000000@edge.example:443?type=ws&security=tls#US\n";
        let encoded = general_purpose::STANDARD.encode(links);
        let nodes = parse_import(&encoded, None).unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].protocol, "vless");
        assert_eq!(nodes[0].name, "US");
    }

    #[test]
    fn ignores_duplicate_links_in_subscription_text() {
        let link = "trojan://secret@edge.example:443#Primary";
        let nodes = parse_import(&format!("{link}\n{link}\n"), None).unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].proxy["password"], "secret");
    }
    #[test]
    fn credentials_transport_and_security_are_independent() {
        for raw in ["a+%26%40%3Ab", "user:a+%26%40%3Ab"] {
            let n = parse_link(&format!("trojan://{raw}@edge.example:443"), None).unwrap();
            assert_eq!(n.proxy["password"], "a+&@:b");
        }
        assert!(parse_link("trojan://@edge.example:443", None).is_err());
        let v = "vless://00000000-0000-4000-8000-000000000000@edge.example:443?";
        assert_eq!(
            parse_link(&format!("{v}flow=xtls-rprx-vision"), None)
                .unwrap()
                .proxy["flow"],
            "xtls-rprx-vision"
        );
        assert!(
            parse_link(&format!("{v}encryption=none"), None)
                .unwrap()
                .proxy
                .get("flow")
                .is_none()
        );
        for mode in ["tls", "reality", "none"] {
            let x = parse_link(
                &format!("{v}type=xhttp&security={mode}&sni=edge.example&fp=chrome&pbk=key"),
                None,
            )
            .unwrap()
            .xray_outbound
            .unwrap();
            let stream = &x["streamSettings"];
            assert_eq!(stream["security"], mode);
            assert_eq!(stream["tlsSettings"].is_object(), mode == "tls");
            assert_eq!(stream["realitySettings"].is_object(), mode == "reality");
        }
    }
}
