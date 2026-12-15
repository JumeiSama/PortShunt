//! 使用仅当前用户可进入的短路径目录。macOS 的 Unix 套接字路径有长度限制，
//! 放在用户数据目录里可能超长。控制接口无需另开 TCP 端口，也不向网页返回访问目标。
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
    memory: u64,
    upload_total: u64,
    download_total: u64,
    #[serde(default)]
    up: f64,
    #[serde(default)]
    down: f64,
    #[serde(default)]
    pub available: bool,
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
    upload: u64,
    download: u64,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct AppInfo {
    process: String,
    process_path: String,
}
impl AppInfo {
    fn label(&self) -> Option<String> {
        // macOS 的浏览器会为每个标签页启动 Helper，按最外层 .app 合并。
        let bundle = self
            .process_path
            .split('/')
            .find_map(|p| p.strip_suffix(".app"));
        let name = bundle.unwrap_or_else(|| {
            if self.process.is_empty() {
                &self.process_path
            } else {
                &self.process
            }
        });
        let name = name.rsplit(['/', '\\']).next()?.trim();
        (!name.is_empty()).then(|| name.chars().take(96).collect())
    }
}

#[derive(Default, Serialize)]
pub struct Usage {
    ports: Counters,
    system: Counters,
    #[cfg(target_os = "macos")]
    device: Option<Traffic>,
}
#[derive(Default, Serialize)]
struct Counters {
    total: u64,
    upload: u64,
    download: u64,
    apps: HashMap<String, u64>,
}
#[derive(Default)]
struct Baseline {
    previous: (u64, u64),
    active: HashMap<String, (u64, u64)>,
}
impl Baseline {
    fn update(&mut self, usage: &mut Counters, sample: &Sample) {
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
        let mut active = HashMap::new();
        for c in sample.connections.iter().flatten() {
            if c.id.is_empty()
                || active
                    .insert(c.id.clone(), (c.upload, c.download))
                    .is_some()
            {
                continue;
            }
            let old = self.active.get(&c.id).copied().unwrap_or_default();
            let sent = c.upload.saturating_sub(old.0).min(up);
            let received = c.download.saturating_sub(old.1).min(down);
            up -= sent;
            down -= received;
            if let Some(name) = c.metadata.label()
                && (sent > 0 || received > 0)
                && (usage.apps.len() < 512 || usage.apps.contains_key(&name))
            {
                let bytes = usage.apps.entry(name).or_default();
                *bytes = bytes.saturating_add(sent).saturating_add(received);
            }
        }
        self.active = active;
    }
}

#[derive(Default)]
struct Reader(Option<(Endpoint, reqwest::Client)>, Baseline);
impl Reader {
    async fn read(&mut self, path: Option<Endpoint>) -> Option<(Endpoint, Sample)> {
        let Some(path) = path else {
            self.0 = None;
            self.1 = Baseline::default();
            return None;
        };
        if self.0.as_ref().is_none_or(|(p, _)| *p != path) {
            self.1 = Baseline::default();
            let builder = reqwest::Client::builder().no_proxy();
            #[cfg(unix)]
            let builder = builder.unix_socket(path.path.clone());
            self.0 = Some((
                path.clone(),
                builder.timeout(Duration::from_secs(2)).build().ok()?,
            ));
        }
        let client = &self.0.as_ref()?.1;
        let request = if path.secret.is_empty() {
            client.get("http://localhost/connections")
        } else {
            client
                .get(format!("http://{}/connections", path.path.display()))
                .bearer_auth(&path.secret)
        };
        let mut data: Sample = request
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json()
            .await
            .ok()?;
        data.totals.connections = data.connections.as_ref().map_or(0, Vec::len);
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
        let path = manager
            .traffic
            .lock()
            .unwrap()
            .channel
            .as_ref()
            .map(|c| c.0.clone());
        // TUN 和系统代理共用同一个内核，只采一次。两个计数器各自做差，切换时不会出现流量尖峰。
        let (a, b) = tokio::join!(ports.read(path), system.read(manager.system_endpoint()));
        if let Some((path, data)) = a {
            let mut meter = manager.traffic.lock().unwrap();
            if meter.channel.as_ref().is_some_and(|c| c.0 == path) {
                ports
                    .1
                    .update(&mut manager.usage.lock().unwrap().ports, &data);
                meter.record(data.totals, Instant::now());
            }
        }
        if let Some((path, data)) = b
            && manager.system_endpoint().as_ref() == Some(&path)
        {
            system
                .1
                .update(&mut manager.usage.lock().unwrap().system, &data);
            manager.record_system(&path, data.totals);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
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
