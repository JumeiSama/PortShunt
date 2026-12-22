//! 短时连接记录只在内存中存在，不参与配置、流量历史或备份的序列化。
//! 所有时间都来自内核、实际采样或已收到的错误。连接从快照消失只说明它在两次采样之间
//! 结束过，不能据此计算握手、DNS 或最终传输了多少字节。
use super::{Clients, Connection, Owner, Sample, port};
use crate::{
    advanced,
    state::{AppState, StateStore},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};

const ACTIVE_LIMIT: usize = 2048;
const CLOSED_LIMIT: usize = 384;
const FAIL_LIMIT: usize = 128;
const RETENTION_MS: i64 = 15 * 60 * 1000;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    app: String,
    process: String,
    inferred: bool,
    entry: String,
    inbound: Option<u16>,
    host: String,
    ip: String,
    port: Option<u16>,
    network: String,
    rule: String,
    payload: String,
    route: Vec<String>,
    exit_id: Option<String>,
    upload: u64,
    download: u64,
    start: String,
    first_seen: i64,
    last_seen: i64,
    ended_by: Option<i64>,
    #[serde(skip)]
    tick: u64,
}

#[derive(Default, Serialize)]
struct Failure {
    id: String,
    time: String,
    at: i64,
    target: String,
    cause: &'static str,
    network: &'static str,
    // 与旧的失败摘要一致，port 是入口端口；目标端口单独放在 target 的末尾。
    port: Option<u16>,
}

#[derive(Default)]
struct Scope {
    active: HashMap<String, Entry>,
    closed: VecDeque<Entry>,
    failed: VecDeque<Failure>,
    tick: u64,
    limited: bool,
    paused: bool,
}
#[derive(Default)]
pub struct Journal {
    scopes: [Scope; 2],
}

fn capped(s: &str, limit: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(limit).collect()
}

pub(crate) fn fixed_port(chains: &[String]) -> Option<u16> {
    chains
        .iter()
        .find_map(|s| s.strip_prefix("ps-")?.parse::<u16>().ok())
        .filter(|p| *p != 0)
}

// 同名节点可以代表不同账号。批量断开依据稳定节点 ID；展示名只作文字说明。
// 对没有固定出口的 DIRECT 或 REJECT 不生成可用于“按节点断开”的 ID。
pub(crate) fn fixed_exit(state: &AppState, port: u16) -> Option<&crate::state::ProxyNode> {
    state
        .nodes
        .iter()
        .find(|n| n.enabled && n.local_port == port)
        .filter(|owner| !advanced::port_blocked(state, owner))
        .map(|owner| advanced::port_exit(state, owner))
}
pub(crate) type Labels = HashMap<String, (String, Vec<String>)>;

// 一个大型订阅可能有数千个候选，但同一快照通常只经过几个出口。先去重实际出现的别名，
// 再扫描节点表一次，只为命中的节点展开代理链和复制展示名。不构建全量候选的编码表。
pub(crate) fn labels<'a>(state: &AppState, keys: impl IntoIterator<Item = &'a str>) -> Labels {
    use base64::Engine;
    let mut ids = HashMap::new();
    let mut ports = HashMap::new();
    for key in keys.into_iter().collect::<std::collections::HashSet<_>>() {
        if let Some(port) = key
            .strip_prefix("ps-")
            .and_then(|s| s.parse::<u16>().ok())
            .filter(|p| *p > 0)
        {
            ports.insert(port, key);
        } else if let Some(raw) = key.strip_prefix("sys-")
            && let Ok(bytes) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(raw)
            && let Ok(id) = String::from_utf8(bytes)
        {
            ids.insert(id, key);
        }
    }
    let mut map = HashMap::with_capacity(ports.len() + ids.len());
    let chain = |path: Vec<&crate::state::ProxyNode>| {
        path.into_iter()
            .rev()
            .map(|hop| capped(&hop.name, 128))
            .collect::<Vec<_>>()
    };
    for node in &state.nodes {
        if ids.is_empty() && ports.is_empty() {
            break;
        }
        if let Some(key) = ids.remove(&node.id)
            && let Ok(path) = advanced::path(state, node, None)
        {
            map.insert(key.to_owned(), (node.id.clone(), chain(path)));
        }
        if node.enabled
            && let Some(key) = ports.remove(&node.local_port)
            && let Ok(path) = advanced::port_path(state, node)
        {
            let exit = advanced::port_exit(state, node);
            map.insert(key.to_owned(), (exit.id.clone(), chain(path)));
        }
    }
    map
}
pub(crate) fn route_for(chains: &[String], names: &Labels) -> (Vec<String>, Option<String>) {
    let mut route = Vec::new();
    let mut exit_id = None;
    for key in chains.iter().take(16) {
        if let Some((id, hops)) = names.get(key) {
            if exit_id.is_none() {
                // mihomo 默认只报实际出口及逻辑策略组；中转次序来自构建该出口所用的路径。
                exit_id = Some(id.clone());
                route.extend(hops.iter().cloned());
            }
        } else {
            route.push(display_name(key));
        }
    }
    (route, exit_id)
}

fn display_name(key: &str) -> String {
    use base64::Engine;
    if let Some(raw) = key.strip_prefix("sys-")
        && let Ok(bytes) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(raw)
        && let Ok(id) = String::from_utf8(bytes)
    {
        if let Some(name) = id.strip_prefix("group:") {
            return capped(name, 128);
        }
        if id == "default" {
            return "默认出口".into();
        }
    }
    match key {
        "DIRECT" | "REJECT" | "REJECT-DROP" => key.to_owned(),
        _ => "未识别线路".into(),
    }
}

impl Entry {
    fn new(c: &Connection, relay: Option<&Clients>, tun: bool, names: &Labels, now: i64) -> Self {
        let m = &c.metadata;
        let (entry, inbound) = if let Some((listen, clients)) = relay {
            if tun && !port(&m.source_port).is_some_and(|p| clients.contains_key(&p)) {
                ("TUN".into(), None)
            } else {
                (format!("系统代理 :{listen}"), Some(*listen))
            }
        } else if let Some(p) = fixed_port(&c.chains) {
            (format!("固定端口 :{p}"), Some(p))
        } else {
            ("固定端口".into(), None)
        };
        let (route, exit_id) = route_for(&c.chains, names);
        Self {
            id: c.id.clone(),
            entry,
            inbound,
            host: capped(&m.host, 254),
            ip: capped(&m.destination_ip, 56),
            port: port(&m.destination_port),
            network: capped(&m.network, 12),
            rule: capped(&c.rule, 64),
            // 随机监听标签用于防止热重载后串线。显示时用公开入口号替代，摘要中不暴露内部 UUID。
            payload: if relay.is_none() && c.rule_payload.starts_with("listener-") {
                inbound.map(|p| format!(":{p}")).unwrap_or_default()
            } else {
                capped(&c.rule_payload, 255)
            },
            route,
            exit_id,
            start: capped(&c.start, 48),
            first_seen: now,
            ..Self::default()
        }
    }
    fn update(&mut self, c: &Connection, owner: Option<&Owner>, now: i64, tick: u64) {
        if let Some(owner) = owner {
            // 进程路径仅供本机实时图标读取。推断在下次采样变得不确定时同样要撤销。
            if owner.app != self.app
                || owner.process != self.process
                || self.inferred != owner.inferred
            {
                self.app = capped(&owner.app, 96);
                self.process = capped(&owner.process, 128);
                self.inferred = owner.inferred;
            }
        }
        if self.host.is_empty() && !c.metadata.host.is_empty() {
            self.host = capped(&c.metadata.host, 254);
        }
        if self.ip.is_empty() && !c.metadata.destination_ip.is_empty() {
            self.ip = capped(&c.metadata.destination_ip, 56);
        }
        self.upload = c.upload;
        self.download = c.download;
        self.last_seen = now;
        self.tick = tick;
    }
}

impl Scope {
    fn expire(&mut self, now: i64) {
        let valid = now - RETENTION_MS..=now;
        // 时钟回拨后不保留来自未来的时间线，避免显示负时间。
        self.closed
            .retain(|r| r.ended_by.is_some_and(|t| valid.contains(&t)));
        self.failed.retain(|f| valid.contains(&f.at));
    }
    fn retire_missing(&mut self, now: i64) {
        let tick = self.tick;
        self.active.retain(|_, row| {
            if row.tick == tick {
                return true;
            }
            if row.last_seen <= now && row.last_seen >= now - RETENTION_MS {
                row.ended_by = Some(now);
                self.closed.push_front(std::mem::take(row));
                self.closed.truncate(CLOSED_LIMIT);
            }
            false
        });
        self.expire(now);
    }
    fn observe(
        &mut self,
        sample: &Sample,
        owners: &HashMap<String, Owner>,
        state: &AppState,
        relay: Option<&Clients>,
        tun: bool,
        now: i64,
    ) {
        if self.paused {
            return;
        }
        self.tick = self.tick.wrapping_add(1);
        let mut names = None;
        self.limited = false;
        for c in sample
            .connections
            .iter()
            .flatten()
            .filter(|c| !c.id.is_empty() && c.id.len() <= 64)
        {
            let entry = if let Some(row) = self.active.get_mut(&c.id) {
                row
            } else {
                if self.active.len() >= ACTIVE_LIMIT {
                    self.limited = true;
                    continue;
                }
                // 仅当有新连接时建立映射，避免长期下载时每 500 ms 重建数千个代理别名。
                let names = names.get_or_insert_with(|| {
                    labels(
                        state,
                        sample
                            .connections
                            .iter()
                            .flatten()
                            .flat_map(|row| row.chains.iter().map(String::as_str)),
                    )
                });
                self.active
                    .entry(c.id.clone())
                    .or_insert_with(|| Entry::new(c, relay, tun, names, now))
            };
            entry.update(c, owners.get(&c.id), now, self.tick);
        }
        self.retire_missing(now);
    }
}

impl Journal {
    pub fn stop(&mut self, system: bool) {
        let scope = &mut self.scopes[system as usize];
        scope.tick = scope.tick.wrapping_add(1);
        scope.retire_missing(chrono::Utc::now().timestamp_millis());
        scope.limited = false;
    }
    // 健康看板只需每个端口当前使用的应用和连接数，绝不把域名、进程路径或
    // 单条记录复制给它。采样暂停时明确返回缺失，不能把“未知”解释为空闲。
    pub fn port_apps(&self) -> Value {
        let scope = &self.scopes[0];
        if scope.paused {
            return Value::Null;
        }
        let mut ports =
            std::collections::BTreeMap::<u16, std::collections::BTreeMap<&str, usize>>::new();
        for entry in scope.active.values() {
            let Some(port) = entry.inbound else {
                continue;
            };
            let app = if entry.inferred {
                ""
            } else {
                entry.app.as_str()
            };
            *ports.entry(port).or_default().entry(app).or_default() += 1;
        }
        json!({"limited":scope.limited,"ports":ports})
    }
    pub fn clear_failures(&mut self) {
        for scope in &mut self.scopes {
            scope.failed.clear()
        }
    }
    pub fn control(&mut self, system: bool, action: &str) {
        let scope = &mut self.scopes[system as usize];
        // 清空时保留当前选择，暂停时一并清掉历史和用于追踪的活动副本。
        let paused = match action {
            "archive-pause" => true,
            "archive-resume" => false,
            _ => scope.paused,
        };
        *scope = Scope {
            paused,
            ..Default::default()
        };
    }
    pub fn append(&mut self, system: bool, result: &mut Value) {
        let scope = &mut self.scopes[system as usize];
        scope.expire(chrono::Utc::now().timestamp_millis());
        result["archivePaused"] = json!(scope.paused);
        result["archiveLimited"] = json!(scope.limited);
        result["ended"] = json!(scope.closed);
        result["failures"] = json!(scope.failed);
        if let Some(active) = result["connections"].as_array_mut() {
            for row in active {
                if let Some(entry) = row["id"].as_str().and_then(|id| scope.active.get(id)) {
                    row["firstSeen"] = json!(entry.first_seen);
                    row["lastSeen"] = json!(entry.last_seen);
                    // 线路切换后仍按建连时记录的节点 ID 分组，不能把旧连接归入新节点。
                    if entry.exit_id.is_some() {
                        row["exitId"] = json!(entry.exit_id);
                        row["route"] = json!(entry.route);
                    }
                }
            }
        }
    }
    // 普通日志只接收已知的原因、协议和固定入口编号。内核原文含有请求域名、内网 IP、
    // 上游地址，偶尔还有认证失败详情。未知格式也必须脱敏，不能在暂停状态下退回原文。
    pub fn on_log(&mut self, message: &str) -> Option<String> {
        let (scope, label, raw) = if let Some(rest) = message.strip_prefix("[系统 mihomo] ") {
            (&mut self.scopes[1], "系统 mihomo", rest)
        } else {
            let rest = message.strip_prefix("[mihomo] ")?;
            (&mut self.scopes[0], "mihomo", rest)
        };
        let Some(failure) = parse_failure(raw) else {
            return Some(format!("[{label}] warning 拨号失败"));
        };
        let port = failure.port.map(|p| format!(" :{p}")).unwrap_or_default();
        let summary = format!(
            "[{label}] warning [{}]{port} {}",
            failure.network, failure.cause
        );
        if !scope.paused {
            scope.failed.push_front(failure);
            scope.failed.truncate(FAIL_LIMIT);
        }
        Some(summary)
    }
}

// 日志读取线程与采样线程共享请求记录。先读状态、再读归属、最后写内存历史，
// 期间不读控制接口也不访问磁盘，避免与断开连接、开关代理相互等待。
pub(super) fn capture(
    store: &StateStore,
    state: &AppState,
    usage: &std::sync::Mutex<super::Usage>,
    sample: &Sample,
    relay: Option<&Clients>,
    tun: bool,
) {
    let system = relay.is_some();
    let owners = usage.lock().unwrap();
    store.requests.lock().unwrap().scopes[system as usize].observe(
        sample,
        &owners.owners[system as usize],
        state,
        relay,
        tun,
        chrono::Utc::now().timestamp_millis(),
    );
}

fn parse_failure(message: &str) -> Option<Failure> {
    let (network, tail) = if let Some((_, s)) = message.split_once("[TCP] dial ") {
        ("TCP", s)
    } else if let Some((_, s)) = message.split_once("[UDP] dial ") {
        ("UDP", s)
    } else {
        return None;
    };
    let (target, reason) = tail.split_once(" --> ")?.1.split_once(" error: ")?;
    if target.is_empty()
        || target.len() > 260
        || !target
            .chars()
            .all(|c| c.is_alphanumeric() || ".:-_[]".contains(c))
    {
        return None;
    }
    // 未建立的拨号通常根本没有连接 ID。只保留可确认的目标和有限原因，不把同名活动连接、
    // 上游地址、原始错误、认证字段错误地附到这次失败上。
    let reason = reason.to_ascii_lowercase();
    let cause = if reason.contains(" connect error: ")
        && reason.contains("dial tcp ")
        && reason.contains("timeout")
        && !tail.starts_with("DIRECT ")
    {
        "上游节点 TCP 连接超时"
    } else if reason.contains("no such host")
        || reason.contains("dns")
        || reason.contains("resolve")
    {
        "域名解析失败"
    } else if reason.contains("refused") {
        "连接被拒绝"
    } else if reason.contains("timeout")
        || reason.contains("timed out")
        || reason.contains("deadline exceeded")
    {
        "连接超时"
    } else if reason.contains("unreachable") || reason.contains("no route") {
        "网络不可达"
    } else if reason.contains("certificate") || reason.contains("tls") {
        "TLS 握手或证书错误"
    } else if reason.contains("reset by peer") {
        "对端重置连接"
    } else if reason.contains("eof") {
        "对端提前关闭连接"
    } else {
        "拨号失败"
    };
    let port = tail
        .split_whitespace()
        .next()?
        .strip_prefix("ps-")
        .and_then(|s| s.parse::<u16>().ok());
    let now = chrono::Local::now();
    Some(Failure {
        id: format!("failure-{}", crate::state::new_id()),
        time: now.format("%H:%M:%S").to_string(),
        at: now.timestamp_millis(),
        target: target.into(),
        network,
        cause,
        port,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failure_summary_is_scoped_bounded_and_omits_raw_error() {
        let mut j = Journal::default();
        let event = "[系统 mihomo] warning \"[TCP] dial DIRECT (match Match/) 127.0.0.1:3000 --> test.example:443 error: private:80 connect: connection refused\"";
        for _ in 0..FAIL_LIMIT + 1 {
            j.on_log(event);
        }
        let mut result = json!({});
        j.append(false, &mut result);
        assert_eq!(result["failures"], json!([]));
        j.append(true, &mut result);
        assert_eq!(result["failures"][0]["cause"], "连接被拒绝");
        assert_eq!(result["failures"].as_array().unwrap().len(), FAIL_LIMIT);
        assert!(!result.to_string().contains("private"));
        j.on_log("[mihomo] [UDP] dial ps-22222 (match Match/) 127.0.0.1:45 --> [2001:db8::1]:53 error: network unreachable");
        j.append(false, &mut result);
        assert_eq!(result["failures"][0]["port"], 22222);
        assert_eq!(result["failures"][0]["target"], "[2001:db8::1]:53");
        assert!(
            parse_failure("[TCP] dial bad 1:2 --> https://user:token@test:1 error: foo").is_none()
        );
        j.control(true, "archive-pause");
        let summary = j.on_log(event).unwrap();
        assert!(
            summary.contains("连接被拒绝")
                && !summary.contains("private")
                && !summary.contains("test.example")
        );
        let rejected = j
            .on_log("[系统 mihomo] [TCP] dial bad 1:2 --> https://user:token@test:1 error: foo")
            .unwrap();
        assert_eq!(rejected, "[系统 mihomo] warning 拨号失败");
        j.append(true, &mut result);
        assert_eq!(result["failures"], json!([]));
        assert_eq!(result["archivePaused"], true);
    }

    #[test]
    fn end_is_an_observed_window_not_estimated_handshake_or_final_bytes() {
        let mut scope = Scope::default();
        let state = AppState::default();
        let owners = HashMap::from([(
            "active".to_string(),
            Owner {
                app: "Mail".into(),
                process: "Mail".into(),
                path: "/private/secret".into(),
                inferred: false,
            },
        )]);
        let active:Sample=serde_json::from_value(json!({"uploadTotal":1,"downloadTotal":5,"connections":[{
            "id":"active","metadata":{"host":"mail.example","destinationPort":"443","network":"tcp"},
            "download":5,"chains":["ps-20005"],"rule":"DomainSuffix","rulePayload":"mail.example",
            "start":"2026-01-01T00:00:00Z"
        }]})).unwrap();
        let empty: Sample =
            serde_json::from_value(json!({"uploadTotal":1,"downloadTotal":5,"connections":[]}))
                .unwrap();
        scope.observe(&active, &owners, &state, None, false, 1000);
        scope.observe(&active, &owners, &state, None, false, 1500);
        assert!(scope.closed.is_empty());
        scope.observe(&empty, &owners, &state, None, false, 2000);
        let row = serde_json::to_value(&scope.closed[0]).unwrap();
        assert_eq!(row["firstSeen"], 1000);
        assert_eq!(row["lastSeen"], 1500);
        assert_eq!(row["endedBy"], 2000);
        assert_eq!(row["inbound"], 20005);
        assert_eq!(row["download"], 5);
        assert_eq!(row["app"], "Mail");
        assert_eq!(row["payload"], "mail.example");
        assert!(!row.to_string().contains("secret"));
        scope.expire(RETENTION_MS + 2001);
        assert!(scope.closed.is_empty());
    }
}
