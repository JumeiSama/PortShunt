//! 使用仅当前用户可进入的短路径目录。macOS 的 Unix 套接字路径有长度限制，
//! 放在用户数据目录里可能超长。控制接口无需另开 TCP 端口，也不向网页返回访问目标。
#[path = "requests.rs"]
pub mod requests;
use crate::history::{Totals, add};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Clone, PartialEq)]
pub struct Endpoint {
    pub path: PathBuf,
    pub secret: String,
}
pub struct Channel(pub Endpoint);
impl Channel {
    pub fn new() -> Result<Self, String> {
        #[cfg(windows)]
        {
            // Windows 没有 Unix 域套接字时使用随机回环地址，每个进程单独生成控制令牌。
            let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
            let addr = listener.local_addr().map_err(|e| e.to_string())?;
            Ok(Self(Endpoint {
                path: addr.to_string().into(),
                secret: crate::state::new_id(),
            }))
        }
        #[cfg(unix)]
        {
            let dir = PathBuf::from("/tmp").join(format!("yl-{}", crate::state::new_id()));
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder
                .create(&dir)
                .map_err(|e| format!("无法创建流量统计目录：{e}"))?;
            Ok(Self(Endpoint {
                path: dir.join("stats.sock"),
                secret: String::new(),
            }))
        }
    }
}
impl Endpoint {
    pub fn configure(&self, config: &mut serde_json::Value) {
        // 没有按进程分流的规则时，默认模式可能不会查询发起进程，导致排行只有未知应用。
        config["find-process-mode"] = serde_json::json!("always");
        if self.secret.is_empty() {
            config["external-controller-unix"] = serde_json::json!(self.path)
        } else {
            config["external-controller"] = serde_json::json!(self.path);
            config["secret"] = serde_json::json!(self.secret);
        }
    }
}
#[cfg(unix)]
impl Drop for Channel {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0.path);
        if let Some(parent) = self.0.path.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }
}
#[derive(Deserialize, Serialize, Default, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub struct Traffic {
    #[serde(skip_deserializing)]
    connections: usize,
    #[serde(default)]
    pub(crate) memory: u64,
    upload_total: u64,
    download_total: u64,
    #[serde(default)]
    up: f64,
    #[serde(default)]
    down: f64,
    #[serde(default)]
    pub available: bool,
}

impl Traffic {
    // 托盘复用仪表盘的采样窗口；系统代理和 TUN 共用同一个内核，只累计一次。
    pub fn combined_rates(self, ports: Self) -> (f64, f64) {
        (self.down + ports.down, self.up + ports.up)
    }
}

#[derive(Default)]
pub struct Meter {
    pub channel: Option<Channel>,
    last: Option<(Instant, Traffic)>,
    // 速率按真实时间计算。短时分段下载会出现突发，保留五秒内的样本供仪表盘取均值。
    window: std::collections::VecDeque<(Instant, u64, u64)>,
}
impl Meter {
    pub fn snapshot(&self) -> Traffic {
        self.last
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(4))
            .map(|(_, v)| v)
            .unwrap_or_default()
    }
    pub(crate) fn record(&mut self, mut next: Traffic, now: Instant) {
        // 使用真实采样间隔，避免休眠唤醒或系统负载升高时产生虚假峰值。
        if self.last.is_some_and(|(at, prev)| {
            now.duration_since(at) > Duration::from_secs(6)
                || next.upload_total < prev.upload_total
                || next.download_total < prev.download_total
        }) {
            self.window.clear();
        }
        while self
            .window
            .front()
            .is_some_and(|(at, _, _)| now.duration_since(*at) > Duration::from_millis(5200))
        {
            self.window.pop_front();
        }
        if let Some(&(at, up, down)) = self.window.front() {
            let elapsed = now.duration_since(at).as_secs_f64().max(0.001);
            next.up = next.upload_total.saturating_sub(up) as f64 / elapsed;
            next.down = next.download_total.saturating_sub(down) as f64 / elapsed;
        }
        self.window
            .push_back((now, next.upload_total, next.download_total));
        next.available = true;
        self.last = Some((now, next));
    }
}

// 只反序列化计量必需字段。域名、目标 IP、原始进程路径都不写入用量历史。
#[derive(Deserialize)]
struct Sample {
    #[serde(flatten)]
    totals: Traffic,
    connections: Option<Vec<Connection>>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Connection {
    id: String,
    metadata: AppInfo,
    chains: Vec<String>,
    start: String,
    rule: String,
    #[serde(rename = "rulePayload")]
    rule_payload: String,
    upload: u64,
    download: u64,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct AppInfo {
    #[serde(rename = "type")]
    inbound_type: String,
    process: String,
    process_path: String,
    #[serde(rename = "sourceIP")]
    source_ip: String,
    source_port: serde_json::Value,
    inbound_port: serde_json::Value,
    destination_port: serde_json::Value,
    host: String,
    #[serde(rename = "destinationIP")]
    destination_ip: String,
    network: String,
}

#[path = "socket_owner.rs"]
mod socket_owner;

// 内核以字符串输出端口，兼容不同版本的数字形式。无法确认来源时不猜端口。
pub(crate) fn port(v: &serde_json::Value) -> Option<u16> {
    v.as_str()
        .and_then(|s| s.parse().ok())
        .or_else(|| u16::try_from(v.as_u64()?).ok())
        .filter(|n| *n != 0)
}

fn app_label(process: &str, path: &str) -> Option<String> {
    // 浏览器辅助进程按最外层 .app 汇总。Windows 路径也只取文件名，不向界面传递完整路径。
    let name = path
        .split('/')
        .find_map(|p| p.strip_suffix(".app"))
        .unwrap_or_else(|| {
            if process.trim().is_empty() {
                path
            } else {
                process
            }
        });
    let name = name.rsplit(['/', '\\']).next()?.trim();
    (!name.is_empty()).then(|| name.chars().take(96).collect())
}
impl AppInfo {
    // 两个内核的连接 ID 不互通。仅用相同协议、目标和端口的短期摘要关联，
    // 服务不把原始域名、IP 或进程路径发给日志。多应用共享目标时不推断归属。
    fn destination_key(&self) -> Option<String> {
        let target = if self.host.is_empty() {
            &self.destination_ip
        } else {
            &self.host
        };
        if target.is_empty() || self.network.is_empty() {
            return None;
        }
        Some(crate::resources::hash(
            format!(
                "{}|{}|{}",
                self.network,
                port(&self.destination_port)?,
                target.to_ascii_lowercase()
            )
            .as_bytes(),
        ))
    }

    fn label(&self) -> Option<String> {
        app_label(&self.process, &self.process_path)
    }
    fn source(&self) -> Option<std::net::SocketAddr> {
        let ip = self
            .source_ip
            .parse::<std::net::IpAddr>()
            .ok()?
            .to_canonical();
        Some(std::net::SocketAddr::new(ip, port(&self.source_port)?))
    }
}

type Clients = (u16, HashMap<u16, std::net::SocketAddr>);

// 真实 mihomo 给 dialer-proxy 的每跳中转单列 type=Inner，且总字节不包含这些重复的隧道字节。
// 只排除内核明确标出的内部连接，保留无法识别应用、无源端口或无域名的真实用户流量。
pub(crate) fn client_connection(kind: &str) -> bool {
    !kind.eq_ignore_ascii_case("inner")
}
impl Sample {
    fn retain_clients(&mut self) {
        if let Some(rows) = &mut self.connections {
            rows.retain(|c| client_connection(&c.metadata.inbound_type));
            self.totals.connections = rows.len();
        }
    }
    // 从流量快照复用进程归属。仅为首次看到的连接生成记录，避免每半秒重复打印。
    // 只保留应用名、端口、分组链，不写入访问域名、IP、进程路径或节点凭据。
    fn log_connections(
        &self,
        store: &crate::state::StateStore,
        state: &crate::state::AppState,
        base: &Baseline,
        relay: Option<&Clients>,
        tun: Option<&TunReport>,
    ) {
        let fresh: Vec<_> = self
            .connections
            .iter()
            .flatten()
            .filter(|c| !c.id.is_empty() && !base.active.contains_key(&c.id))
            .collect();
        if fresh.is_empty() {
            return;
        }
        let labels = requests::labels(
            state,
            fresh
                .iter()
                .flat_map(|c| c.chains.iter().map(String::as_str)),
        );
        let mut seen = std::collections::HashSet::new();
        for c in fresh {
            let m = &c.metadata;
            let mut app = m.label();
            let entry = match relay {
                Some((listen, clients))
                    if m.source().is_some_and(|s| clients.contains_key(&s.port())) =>
                {
                    format!("系统代理 :{listen}")
                }
                Some(_) => {
                    if let Some(report) = tun
                        && let Some(key) = m.destination_key()
                    {
                        app = report
                            .owners
                            .get(&key)
                            .cloned()
                            .flatten()
                            .map(|a| format!("{a}（推断）"));
                    }
                    "TUN".to_owned()
                }
                None => format!(
                    "固定端口 :{}",
                    port(&m.inbound_port)
                        .map(|p| p.to_string())
                        .unwrap_or_else(|| "?".into())
                ),
            };
            let dest = port(&m.destination_port)
                .map(|p| format!(" · 目标端口 {p}"))
                .unwrap_or_default();
            // mihomo 将实际节点放在首位。按从入口到出口的顺序展示嵌套组。
            let route = requests::route_for(&c.chains, &labels)
                .0
                .iter()
                .rev()
                .map(|key| match key.as_str() {
                    "DIRECT" => "直连",
                    "REJECT" => "拒绝",
                    "REJECT-DROP" => "丢弃",
                    name => name,
                })
                .collect::<Vec<_>>()
                .join(" → ");
            let app = app.unwrap_or_else(|| "未识别应用".into());
            let line = format!(
                "[连接] {app} → {entry} → {}{dest}",
                if route.is_empty() {
                    "等待选路"
                } else {
                    &route
                }
            );
            if seen.insert(line.clone()) {
                store.log(line);
            }
        }
    }

    fn identify(&mut self, relay: Option<&Clients>, base: &Baseline) {
        let mut owners = socket_owner::Owners::default();
        for c in self.connections.iter_mut().flatten() {
            // 已确认的应用名随连接 ID 缓存到断开，无需每半秒重新枚举长期连接的文件描述符。
            if base.active.get(&c.id).is_some_and(|a| a.2.is_some()) {
                continue;
            }
            let m = &mut c.metadata;
            let udp = m.network.eq_ignore_ascii_case("udp");
            if let Some((listener, clients)) = relay {
                // 系统内核还接收 TUN 的 SOCKS 转发，不能把它记录到 mihomo 或 PortShunt 名下。
                // 只有原始 TCP 连接仍在中继表中，才能在这里归属。TUN 在网卡入口单独归属。
                let client = m
                    .source()
                    .filter(|s| !udp && s.ip().is_loopback())
                    .and_then(|s| clients.get(&s.port()));
                m.process_path.clear();
                m.process.clear();
                m.process_path = client
                    .and_then(|s| owners.lookup(*s, *listener, false))
                    .unwrap_or_default();
            } else if m.label().is_none()
                && let Some(addr) = m.source()
            {
                // 对 TUN 来说 inboundPort 不是本机代理端口，匹配原始连接的本地端点即可。
                m.process_path = owners
                    .lookup(addr, port(&m.inbound_port).unwrap_or_default(), udp)
                    .unwrap_or_default();
            }
        }
    }
}

#[derive(Default, Serialize)]
pub struct Usage {
    // 仅用于当前活动连接，随连接移除。绝不向流量 API 返回可执行文件路径。
    #[serde(skip)]
    pub owners: [HashMap<String, Owner>; 2],
    // 连接结束后历史榜仍需匹配图标。只在当前进程保留已确认的路径，不序列化、
    // 不在流量采样锁内读磁盘，不采纳按域名推断的归属。
    #[serde(skip)]
    pub icon_paths: HashMap<String, String>,
    // 以入口端口累计会话采样值。重绑后的浏览器仍使用同一端口，短连接不猜测归属。
    fixed: HashMap<u16, PortMeter>,
    ports: Counters,
    system: Counters,
    #[cfg(target_os = "macos")]
    device: Option<Traffic>,
}
#[derive(Default, Serialize)]
struct PortMeter {
    upload: u64,
    download: u64,
    active: usize,
    connections: u64,
}
#[derive(Default, Serialize)]
struct Counters {
    total: u64,
    upload: u64,
    download: u64,
    apps: HashMap<String, u64>,
}
#[derive(Default, Clone)]
pub struct Owner {
    pub app: String,
    pub process: String,
    pub path: String,
    pub inferred: bool,
}

#[derive(Default)]
pub(crate) struct Baseline {
    previous: (u64, u64),
    active: HashMap<String, (u64, u64, Option<String>)>,
    // 两次采样并非原子操作，TUN 的归属只从同一内核尚未分配的字节中扣除。
    unassigned: u64,
    pending: HashMap<String, u64>,
}
impl Baseline {
    fn update(&mut self, usage: &mut Counters, sample: &Sample) {
        self.measure(usage, sample, |_, _, _, _, _| {});
    }
    // 复用已按方向限额的增量，历史和仪表盘使用完全相同的内核计数基线。
    fn measure(
        &mut self,
        usage: &mut Counters,
        sample: &Sample,
        mut observe: impl FnMut(&Connection, Option<&str>, u64, u64, bool),
    ) {
        let totals = (sample.totals.upload_total, sample.totals.download_total);
        if totals.0 < self.previous.0 || totals.1 < self.previous.1 {
            *self = Self::default();
        }
        // 全局计数包含两次轮询之间结束的短连接。以其差值为上限，防止不同步的
        // 连接快照或重新出现的连接被重复计费。未能归属的差额由界面单列。
        let mut up = totals.0 - self.previous.0;
        let mut down = totals.1 - self.previous.1;
        usage.upload = usage.upload.saturating_add(up);
        usage.download = usage.download.saturating_add(down);
        usage.total = usage.upload.saturating_add(usage.download);
        self.previous = totals;
        let mut available = up.saturating_add(down);
        let mut active = HashMap::new();
        for c in sample.connections.iter().flatten() {
            if c.id.is_empty() || active.contains_key(&c.id) {
                continue;
            }
            // 连接 ID 在同一个内核里唯一。进程先退出或查询临时失败时沿用已确认的名称。
            let prior = self.active.remove(&c.id);
            let first = prior.is_none();
            let old = prior.unwrap_or_default();
            let label = old.2.or_else(|| c.metadata.label());
            active.insert(c.id.clone(), (c.upload, c.download, label.clone()));
            let sent = c.upload.saturating_sub(old.0).min(up);
            let received = c.download.saturating_sub(old.1).min(down);
            observe(c, label.as_deref(), sent, received, first);
            up -= sent;
            down -= received;
            if let Some(name) = label
                && (sent > 0 || received > 0)
                && (usage.apps.len() < 512 || usage.apps.contains_key(&name))
            {
                available = available.saturating_sub(sent).saturating_sub(received);
                let bytes = usage.apps.entry(name).or_default();
                *bytes = bytes.saturating_add(sent).saturating_add(received);
            }
        }
        self.active = active;
        self.unassigned = self.unassigned.saturating_add(available);
    }

    fn assign_tun(&mut self, usage: &mut Counters, apps: HashMap<String, u64>) {
        for (name, n) in apps {
            if self.pending.len() < 512 || self.pending.contains_key(&name) {
                let count = self.pending.entry(name).or_default();
                *count = count.saturating_add(n);
            }
        }
        self.pending.retain(|name, n| {
            if usage.apps.len() >= 512 && !usage.apps.contains_key(name) {
                return false;
            }
            let grant = (*n).min(self.unassigned);
            if grant > 0 {
                let bytes = usage.apps.entry(name.clone()).or_default();
                *bytes = bytes.saturating_add(grant);
                self.unassigned -= grant;
                *n -= grant;
            }
            *n > 0
        });
    }
}

// 仅对发生流量的出口解析一次显示名。订阅和节点以当时的名称分组，删除订阅后仍可查看之前的用量。
fn classify(
    delta: &mut Totals,
    state: &crate::state::AppState,
    exits: HashMap<String, u64>,
    system: bool,
) {
    use base64::Engine;
    for (key, n) in exits {
        let node = if system {
            let id = key.strip_prefix("sys-").and_then(|s| {
                base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(s)
                    .ok()
            });
            state
                .nodes
                .iter()
                .find(|v| Some(v.id.as_bytes()) == id.as_deref())
        } else {
            let port = key.strip_prefix("ps-").and_then(|s| s.parse::<u16>().ok());
            port.and_then(|p| requests::fixed_exit(state, p))
        };
        if let Some(node) = node {
            let source = match &node.subscription_id {
                Some(id) => state
                    .subscriptions
                    .iter()
                    .find(|s| s.id == *id)
                    .map_or("已移除订阅", |s| s.name.as_str()),
                None => "手动导入",
            };
            add(&mut delta.nodes, &format!("{} · {source}", node.name), n);
            add(&mut delta.subscriptions, source, n);
        } else if key == "DIRECT" {
            add(&mut delta.nodes, "直连", n);
            add(&mut delta.subscriptions, "直连", n);
        }
    }
}

impl Baseline {
    fn capture(
        &mut self,
        manager: &crate::core::CoreManager,
        state: &crate::state::AppState,
        sample: &Sample,
        tun: Option<TunReport>,
    ) -> Totals {
        let system = tun.is_some();
        let track_domains = manager.history.lock().unwrap().track_domains();
        let mut delta = Totals::default();
        let mut exits = HashMap::new();
        let mut usage = manager.usage.lock().unwrap();
        let mut owners = std::mem::take(&mut usage.owners[system as usize]);
        let mut next = HashMap::new();
        let mut fixed = std::mem::take(&mut usage.fixed);
        if !system {
            for v in fixed.values_mut() {
                v.active = 0;
            }
        }
        let current = if system {
            &mut usage.system
        } else {
            &mut usage.ports
        };
        let before = (current.upload, current.download);
        self.measure(current, sample, |c, label, sent, received, first| {
            let amount = sent.saturating_add(received);
            if !system
                && let Some(p) = port(&c.metadata.inbound_port)
                    .filter(|p| *p > 0)
                    .or_else(|| c.chains.first()?.strip_prefix("ps-")?.parse().ok())
            {
                let v = fixed.entry(p).or_default();
                v.active += 1;
                v.connections += u64::from(first);
                v.upload = v.upload.saturating_add(sent);
                v.download = v.download.saturating_add(received);
            }
            let m = &c.metadata;
            let mut owner = owners.remove(&c.id).unwrap_or_default();
            if owner.app.is_empty() || owner.inferred {
                if let Some(name) = label {
                    let process = if m.process.is_empty() {
                        &m.process_path
                    } else {
                        &m.process
                    };
                    owner = Owner {
                        app: name.into(),
                        process: process.rsplit(['/', '\\']).next().unwrap_or("").to_string(),
                        path: m.process_path.clone(),
                        inferred: false,
                    };
                } else if let Some(report) = &tun {
                    // 多个应用同时访问同一目标时撤销推断，不将上次匹配当作确定的进程。
                    owner = Owner::default();
                    if let Some(name) = m
                        .destination_key()
                        .and_then(|k| report.owners.get(&k))
                        .and_then(Option::as_ref)
                    {
                        owner.app = name.clone();
                        owner.inferred = true;
                    }
                }
            }
            if amount > 0 {
                if track_domains {
                    let domain = m.host.trim_end_matches('.');
                    // 原始 IP、URL 路径与异常主机名都不纳入域名榜；不做额外 DNS 查询以猜测归属。
                    if crate::dns::plain_domain(domain)
                        && domain.parse::<std::net::IpAddr>().is_err()
                    {
                        add(&mut delta.domains, &domain.to_ascii_lowercase(), amount);
                    }
                }
                if !owner.app.is_empty() && !owner.inferred {
                    add(&mut delta.apps, &owner.app, amount);
                }
                if let Some(exit) = c.chains.first() {
                    add(&mut exits, exit, amount);
                }
                if !system
                    && let Some(port) = port(&m.inbound_port)
                        .or_else(|| c.chains.first()?.strip_prefix("ps-")?.parse().ok())
                {
                    add(&mut delta.ports, &port.to_string(), amount);
                }
            }
            next.insert(c.id.clone(), owner);
        });
        delta.upload = current.upload - before.0;
        delta.download = current.download - before.1;
        if track_domains {
            delta.tracked_bytes = delta.upload.saturating_add(delta.download);
        }
        if let Some(report) = tun {
            // TUN 历史使用网卡实测的应用增量，不用目标相同这一推断来记账。
            // 两个采样时钟存在偏差，只分配本轮剩余字节，不把跨日或暂停前的余额带入新记录。
            let mut remaining = delta
                .upload
                .saturating_add(delta.download)
                .saturating_sub(delta.apps.values().sum::<u64>());
            for (app, amount) in &report.apps {
                let used = remaining.min(*amount);
                add(&mut delta.apps, app, used);
                remaining -= used;
            }
            self.assign_tun(current, report.apps);
        }
        usage.fixed = fixed;
        for owner in next
            .values()
            .filter(|o| !o.inferred && !o.path.is_empty() && !o.app.is_empty())
        {
            if usage.icon_paths.len() >= 1024 && !usage.icon_paths.contains_key(&owner.app) {
                continue;
            }
            if !usage
                .icon_paths
                .get(&owner.app)
                .is_some_and(|p| p == &owner.path)
            {
                usage
                    .icon_paths
                    .insert(owner.app.clone(), owner.path.clone());
            }
        }
        usage.owners[system as usize] = next;
        drop(usage);
        if !exits.is_empty() {
            classify(&mut delta, state, exits, system);
        }
        delta
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct TunReport {
    apps: HashMap<String, u64>,
    owners: HashMap<String, Option<String>>,
}
// 匹配表只用于本轮日志，不参与精确字节计费，不保存到磁盘。
pub(crate) async fn tun_apps(
    client: &reqwest::Client,
    control: u16,
    secret: &str,
    base: &mut Baseline,
) -> Option<TunReport> {
    let mut sample = client
        .get(format!("http://127.0.0.1:{control}/connections"))
        .bearer_auth(secret)
        .timeout(Duration::from_millis(350))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json::<Sample>()
        .await
        .ok()?;
    sample.retain_clients();
    // 网卡入口没有本地监听端口，连接的对端是原始目的地。
    for c in sample.connections.iter_mut().flatten() {
        c.metadata.inbound_port = serde_json::Value::Null;
    }
    sample.identify(None, base);
    let mut delta = Counters::default();
    base.update(&mut delta, &sample);
    let mut report = TunReport {
        apps: delta.apps,
        ..Default::default()
    };
    for c in sample.connections.iter().flatten() {
        if let Some(key) = c.metadata.destination_key() {
            let label = base.active.get(&c.id).and_then(|v| v.2.clone());
            report
                .owners
                .entry(key)
                .and_modify(|seen| {
                    if *seen != label {
                        *seen = None
                    }
                })
                .or_insert(label);
            // 保证名字或连接过多时不会突破网卡通道的 512 KiB 上限。
            if report.owners.len() > 512 {
                report.owners.clear();
                break;
            }
        }
    }
    Some(report)
}

// Mihomo 的 /connections 只复制上一次 RSS。只有持续订阅 /memory 才会刷新它，
// 而且流的第一帧特意返回 0。两条请求共用鉴权和本地套接字，超时各自独立，
// 这样即便内存流中断，500 ms 一次的流量和进程采样仍能继续。
fn controller(client: &reqwest::Client, ep: &Endpoint, route: &str) -> reqwest::RequestBuilder {
    if ep.secret.is_empty() {
        client.get(format!("http://localhost/{route}"))
    } else {
        client
            .get(format!("http://{}/{route}", ep.path.display()))
            .bearer_auth(&ep.secret)
    }
}

#[derive(Deserialize)]
struct MemoryFrame {
    inuse: u64,
}

// 一次 HTTP 读取可能只包含半行，也可能返回多行。按换行符分帧并限制缓冲区，
// 不把初始占位 0 显示成实际内存，异常帧触发重连。
fn memory_frames(buffer: &mut Vec<u8>, bytes: &[u8]) -> Option<Option<u64>> {
    let mut latest = None;
    for &byte in bytes {
        if byte == b'\n' {
            let frame: MemoryFrame = serde_json::from_slice(buffer).ok()?;
            buffer.clear();
            if frame.inuse > 0 {
                latest = Some(frame.inuse);
            }
        } else if buffer.len() < 4096 {
            buffer.push(byte);
        } else {
            return None;
        }
    }
    Some(latest)
}

async fn read_memory(
    client: &reqwest::Client,
    ep: &Endpoint,
    samples: &tokio::sync::watch::Sender<Option<u64>>,
) -> Option<()> {
    let mut response = controller(client, ep, "memory")
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let mut buffer = Vec::new();
    while let Some(bytes) = response.chunk().await.ok()? {
        if let Some(rss) = memory_frames(&mut buffer, &bytes)? {
            samples.send(Some(rss)).ok()?;
        }
    }
    None
}

struct ControlSession {
    endpoint: Endpoint,
    client: reqwest::Client,
    memory: tokio::sync::watch::Receiver<Option<u64>>,
    // JoinSet 随会话释放时取消任务，即使整个采样器被外部中止也不会遗留后台订阅。
    _tasks: tokio::task::JoinSet<()>,
}

impl ControlSession {
    fn connect(endpoint: &Endpoint) -> Option<Self> {
        let builder = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none());
        #[cfg(unix)]
        let builder = builder.unix_socket(endpoint.path.clone());
        // 流没有固定结束时间，设置两次读取间的上限，不能为整个流设置 2 秒的超时。
        let client = builder
            .connect_timeout(Duration::from_secs(2))
            .read_timeout(Duration::from_secs(4))
            .build()
            .ok()?;
        let (sender, memory) = tokio::sync::watch::channel(None);
        let (transport, ep) = (client.clone(), endpoint.clone());
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(async move {
            loop {
                read_memory(&transport, &ep, &sender).await;
                if sender.send(None).is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        Some(Self {
            endpoint: endpoint.clone(),
            client,
            memory,
            _tasks: tasks,
        })
    }
}

#[derive(Default)]
struct Reader(Option<ControlSession>, Baseline);
impl Reader {
    async fn read(&mut self, path: Option<Endpoint>) -> Option<(Endpoint, Sample)> {
        let Some(path) = path else {
            *self = Self::default();
            return None;
        };
        if self
            .0
            .as_ref()
            .is_none_or(|session| session.endpoint != path)
        {
            self.1 = Baseline::default();
            self.0 = ControlSession::connect(&path);
        }
        let session = self.0.as_ref()?;
        let mut data: Sample = controller(&session.client, &path, "connections")
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json()
            .await
            .ok()?;
        data.totals.memory = session.memory.borrow().unwrap_or_default();
        data.retain_clients();
        Some((path, data))
    }
}
// 独立读取物理网络，避免把回环转发、utun 和原始下载相加。每张网卡以首次观察为零点。
#[cfg(target_os = "macos")]
#[path = "device_traffic.rs"]
mod device;

pub async fn sample(manager: std::sync::Arc<crate::core::CoreManager>) {
    #[cfg(target_os = "macos")]
    let mut device = device::Monitor::default();
    let (mut ports, mut system) = (Reader::default(), Reader::default());
    let mut ticks = tokio::time::interval(Duration::from_millis(500));
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticks.tick().await;
        #[cfg(target_os = "macos")]
        {
            let sample = device.read();
            manager.usage.lock().unwrap().device = sample;
        }
        if manager.store.quality.lock().unwrap().due() {
            // 仅在新样本或过期清理需要时写盘，窗口隐藏后仍按时清理。
            let store = manager.store.clone();
            let _ =
                tokio::task::spawn_blocking(move || store.quality.lock().unwrap().flush()).await;
        }
        if manager.history.lock().unwrap().due() {
            // 文件同步放到阻塞线程，不占用网络执行器，也不持有用量或配置锁。
            let writer = manager.clone();
            let _ =
                tokio::task::spawn_blocking(move || writer.history.lock().unwrap().flush()).await;
        }
        let path = manager
            .traffic
            .lock()
            .unwrap()
            .channel
            .as_ref()
            .map(|c| c.0.clone());
        // TUN 和系统代理共用同一个内核，只采一次。两个计数器各自做差，切换时不会出现流量尖峰。
        let ep = manager.system_endpoint();
        if path.is_none() {
            manager.store.requests.lock().unwrap().stop(false);
            let mut u = manager.usage.lock().unwrap();
            u.owners[0].clear();
            for v in u.fixed.values_mut() {
                v.active = 0;
            }
        }
        if ep.is_none() {
            manager.store.requests.lock().unwrap().stop(true);
            manager.usage.lock().unwrap().owners[1].clear();
        }
        let tun = manager.clone();
        // 授权通道使用阻塞 I/O。单独采集并且只尝试获取锁，避免与网卡切换互相等待。
        let apps = async move {
            if !tun.tun_active() {
                return TunReport::default();
            }
            tokio::task::spawn_blocking(move || tun.read_tun_apps())
                .await
                .unwrap_or_default()
        };
        let (a, b, apps) = tokio::join!(ports.read(path), system.read(ep), apps);
        if let Some((path, mut data)) = a {
            // 回环中继改变了源端口。先恢复真实客户端地址和固定入口，再沿用进程归属、
            // 端口流量及历史统计，不把本程序自己记成浏览器。
            for c in data.connections.iter_mut().flatten() {
                let m = &mut c.metadata;
                let public = c
                    .chains
                    .iter()
                    .find_map(|s| s.strip_prefix("ps-")?.parse::<u16>().ok());
                m.process.clear();
                m.process_path.clear();
                let original = public.and_then(|p| {
                    manager.front.client(
                        p,
                        port(&m.source_port)?,
                        m.network.eq_ignore_ascii_case("udp"),
                    )
                });
                m.inbound_port = serde_json::json!(public);
                m.source_ip = original.map(|a| a.ip().to_string()).unwrap_or_default();
                m.source_port = serde_json::json!(original.map(|a| a.port()));
            }
            data.identify(None, &ports.1);
            // 网络读取和进程枚举都已结束。对本次回包只读一次当前配置，使入站标签校验、
            // 路由名称、流量与短时记录始终使用同一版候选和中转，避免重载夹在两次读锁之间。
            let state = manager.store.data.read().unwrap();
            if let Some(rows) = &mut data.connections {
                manager.retain_current_bindings(rows, |c| Some(&c.rule_payload));
                data.totals.connections = rows.len();
            }
            let mut meter = manager.traffic.lock().unwrap();
            if meter.channel.as_ref().is_some_and(|c| c.0 == path) {
                meter.record(data.totals, Instant::now());
                drop(meter);
                data.log_connections(&manager.store, &state, &ports.1, None, None);
                let delta = ports.1.capture(&manager, &state, &data, None);
                requests::capture(&manager.store, &state, &manager.usage, &data, None, false);
                manager.history.lock().unwrap().record(false, delta);
            }
        }
        if let Some((path, mut data)) = b
            && let Some(clients) = manager.relay_clients()
            && manager.system_endpoint().as_ref() == Some(&path)
        {
            data.identify(Some(&clients), &system.1);
            let state = manager.store.data.read().unwrap();
            if manager.system_endpoint().as_ref() != Some(&path) {
                continue;
            }
            data.log_connections(
                &manager.store,
                &state,
                &system.1,
                Some(&clients),
                Some(&apps),
            );
            let delta = system.1.capture(&manager, &state, &data, Some(apps));
            requests::capture(
                &manager.store,
                &state,
                &manager.usage,
                &data,
                Some(&clients),
                manager.tun_active(),
            );
            manager.history.lock().unwrap().record(true, delta);
            manager.record_system(&path, data.totals);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_stream_handles_zero_partial_and_combined_frames() {
        let mut buffer = Vec::new();
        assert_eq!(
            memory_frames(&mut buffer, b"{\"inuse\":0}\n{\"inu"),
            Some(None)
        );
        assert_eq!(
            memory_frames(&mut buffer, b"se\":4096}\n{\"inuse\":8192}\n"),
            Some(Some(8192))
        );
        assert!(buffer.is_empty());
        assert!(memory_frames(&mut buffer, &[b'x'; 4097]).is_none());
    }

    #[test]
    fn live_client_survives_relay_and_missing_process_metadata() {
        use std::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_accepted, peer) = listener.accept().unwrap();
        let expected = app_label("", std::env::current_exe().unwrap().to_str().unwrap()).unwrap();
        // 使用真实 TCP 连接验证当前系统的套接字结构和 PID 查询，而不是只测模拟路径。
        let mut sample:Sample=serde_json::from_value(serde_json::json!({"uploadTotal":12,"downloadTotal":0,
         "connections":[{"id":"a","upload":10,"metadata":{"sourceIP":"127.0.0.1","sourcePort":"4567","process":"PortShunt"}},
         {"id":"b","upload":2,"metadata":{"sourceIP":"127.0.0.1","sourcePort":"4568","process":"mihomo"}}]})).unwrap();
        sample.identify(
            Some(&(port, HashMap::from([(4567, peer)]))),
            &Baseline::default(),
        );
        let rows = sample.connections.as_mut().unwrap();
        assert_eq!(rows[0].metadata.label(), Some(expected.clone()));
        assert_eq!(rows[1].metadata.label(), None);
        let m = &mut rows[0].metadata;
        m.process.clear();
        m.source_port = serde_json::json!(socket.local_addr().unwrap().port());
        m.inbound_port = serde_json::json!(port.to_string());
        sample.identify(None, &Baseline::default());
        assert_eq!(
            sample.connections.unwrap()[0].metadata.label(),
            Some(expected)
        );
    }

    #[test]
    fn log_records_application_and_group_once_without_private_metadata() {
        let store =
            crate::state::StateStore::from_file(std::env::temp_dir().join(crate::state::new_id()));
        let sample:Sample=serde_json::from_value(serde_json::json!({"uploadTotal":0,"downloadTotal":0,"connections":[{
          "id":"first","metadata":{"sourceIP":"127.0.0.1","sourcePort":"32100","processPath":"/private/Test.app/Contents/Test","host":"private.test","destinationPort":"443"},
          "chains":["DIRECT",crate::profile::alias("group:Office")]
        }]})).unwrap();
        let relay = (
            12080,
            HashMap::from([(32100, "127.0.0.1:33333".parse().unwrap())]),
        );
        let mut base = Baseline::default();
        sample.log_connections(&store, &store.snapshot(), &base, Some(&relay), None);
        base.update(&mut Counters::default(), &sample);
        sample.log_connections(&store, &store.snapshot(), &base, Some(&relay), None);
        let rows = store.logs();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].contains("Test → 系统代理 :12080 → Office → 直连 · 目标端口 443"));
        assert!(!rows[0].contains("private"));
        store.clear_logs();
        assert!(store.logs().is_empty());
    }
    #[test]
    fn daily_delta_excludes_private_metadata_and_repeated_samples() {
        let store =
            crate::state::StateStore::from_file(std::env::temp_dir().join(crate::state::new_id()));
        let manager = crate::core::CoreManager::new(store);
        let sample:Sample=serde_json::from_value(serde_json::json!({"uploadTotal":20,"downloadTotal":30,"connections":[
            {"id":"test","upload":42,"download":12,"chains":["ps-20001"],"metadata":{"host":"private.test","processPath":"/secret/Example.app/Contents/Example","inboundPort":"20001"}}
        ]})).unwrap();
        let mut base = Baseline::default();
        let d = base.capture(&manager, &manager.store.snapshot(), &sample, None);
        assert_eq!(d.apps["Example"], 32);
        assert_eq!(d.ports["20001"], 32);
        assert_eq!(d.upload + d.download, 50);
        let json = serde_json::to_string(&d).unwrap();
        assert!(!json.contains("secret") && !json.contains("private.test"));
        assert!(
            base.capture(&manager, &manager.store.snapshot(), &sample, None)
                .apps
                .is_empty()
        );
        {
            let usage = manager.usage.lock().unwrap();
            // 图标索引可供历史查询使用，下方的序列化断言仍须排除路径。
            assert_eq!(
                usage.icon_paths["Example"],
                "/secret/Example.app/Contents/Example"
            );
            let port = &usage.fixed[&20001];
            assert_eq!(
                (port.upload, port.download, port.active, port.connections),
                (20, 12, 1, 1)
            );
        }
        assert!(
            !serde_json::to_string(&*manager.usage.lock().unwrap())
                .unwrap()
                .contains("secret")
        );
    }
    #[test]
    fn history_uses_actual_exit_and_caps_tun_at_shared_total() {
        let store =
            crate::state::StateStore::from_file(std::env::temp_dir().join(crate::state::new_id()));
        let mut nodes = crate::parser::parse_import(
            "proxies:\n  - {name: Example, type: http, server: 127.0.0.1, port: 9898}",
            None,
        )
        .unwrap();
        let key = crate::profile::alias(&nodes[0].id);
        nodes[0].enabled = true;
        nodes[0].local_port = 20001;
        store.data.write().unwrap().nodes = nodes;
        let manager = crate::core::CoreManager::new(store);
        let sample: Sample = serde_json::from_value(
            serde_json::json!({"uploadTotal":0,"downloadTotal":50,"connections":[
                {"id":"a","download":20,"chains":[key,"group"],"metadata":{"process":"Mail"}},
                {"id":"b","download":30,"chains":["DIRECT"]}
            ]}),
        )
        .unwrap();
        let report = TunReport {
            apps: HashMap::from([("Safari".into(), 55)]),
            ..Default::default()
        };
        let delta =
            Baseline::default().capture(&manager, &manager.store.snapshot(), &sample, Some(report));
        assert_eq!(delta.apps["Safari"], 30);
        assert_eq!(delta.apps["Mail"], 20);
        assert_eq!(delta.nodes["Example · 手动导入"], 20);
        assert_eq!(delta.subscriptions["直连"], 30);
        let mut fixed = Totals::default();
        classify(
            &mut fixed,
            &manager.store.snapshot(),
            HashMap::from([("ps-20001".into(), 16)]),
            false,
        );
        assert_eq!(fixed.nodes["Example · 手动导入"], 16);
    }

    #[test]
    fn mixed_tun_and_system_do_not_double_count() {
        let mut b = Baseline::default();
        let mut usage = Counters::default();
        for (total, name) in [(100, "Safari"), (140, "")] {
            let s =
                serde_json::from_value(serde_json::json!({"uploadTotal":total,"downloadTotal":0,
            "connections":[{"id":"s","upload":total/2,"metadata":{"process":name}}]}))
                .unwrap();
            b.update(&mut usage, &s);
            b.assign_tun(
                &mut usage,
                HashMap::from([("Mail".to_string(), if total == 100 { 70 } else { 0 })]),
            );
            assert_eq!(usage.apps["Safari"], total / 2);
            assert_eq!(usage.apps["Mail"], total / 2);
            assert_eq!(usage.apps.values().sum::<u64>(), usage.total);
            assert_eq!(usage.total, total);
        }
    }

    #[test]
    fn video_bursts_are_averaged_and_session_bytes_survive_engine_restart() {
        let mut meter = Meter::default();
        let mut base = Baseline::default();
        let mut usage = Counters::default();
        let now = Instant::now();
        let mib = 1024 * 1024;
        for (t, download) in [0, 128, 128, 128, 256, 256, 256, 256, 256, 256, 64]
            .into_iter()
            .enumerate()
        {
            let totals = Traffic {
                download_total: download * mib,
                ..Default::default()
            };
            meter.record(totals, now + Duration::from_secs(t as u64));
            base.update(
                &mut usage,
                &Sample {
                    totals,
                    connections: None,
                },
            );
            if t == 5 {
                assert_eq!(meter.snapshot().down, 256.0 * mib as f64 / 5.0);
            }
            if t == 9 {
                assert_eq!(meter.snapshot().down, 0.0);
            }
        }
        assert_eq!(usage.download, 320 * mib);
        assert_eq!(usage.total, 320 * mib);
        assert_eq!(meter.snapshot().down, 0.0);
    }
    #[test]
    fn usage_counts_deltas_and_keeps_short_flows_unattributed() {
        let mut baseline = Baseline::default();
        let mut usage = Counters::default();
        let sample = |n: u64| {
            serde_json::from_value::<Sample>(serde_json::json!({
            "uploadTotal":n, "downloadTotal":50, "connections":[{"id":"a","upload":n,
            "metadata":{"process":"Helper","processPath":"/Applications/Foo.app/Contents/Helper.app/Helper"}}]
        })).unwrap()
        };
        for n in [10, 20, 20] {
            baseline.update(&mut usage, &sample(n));
        }
        assert_eq!(usage.apps["Foo"], 20);
        assert_eq!(usage.total, 70);
        let closed =
            serde_json::from_str(r#"{"uploadTotal":20,"downloadTotal":80,"connections":null}"#)
                .unwrap();
        baseline.update(&mut usage, &closed);
        baseline.update(&mut usage, &sample(8));
        assert_eq!(usage.apps["Foo"], 28);
        assert_eq!(usage.total, 158);
        assert!(baseline.active.len() == 1);
    }
    #[test]
    fn rates_follow_elapsed_time_and_reset() {
        let mut m = Meter::default();
        let now = Instant::now();
        m.record(
            Traffic {
                download_total: 100,
                ..Traffic::default()
            },
            now,
        );
        m.record(
            Traffic {
                download_total: 300,
                upload_total: 50,
                ..Traffic::default()
            },
            now + Duration::from_secs(2),
        );
        assert_eq!(m.snapshot().down, 100.);
        assert_eq!(m.snapshot().up, 25.);
        m.record(Traffic::default(), now + Duration::from_secs(3));
        assert_eq!(m.snapshot().down, 0.);
    }
}
