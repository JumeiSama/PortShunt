//! 使用仅当前用户可进入的短路径目录。macOS 的 Unix 套接字路径有长度限制，
//! 放在用户数据目录里可能超长。控制接口无需另开 TCP 端口，也不向网页返回访问目标。
use serde::{Deserialize, Serialize};
use std::{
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
    #[serde(default, deserialize_with = "count_connections")]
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
        if let Some((at, prev)) = self.last {
            let secs = now.duration_since(at).as_secs_f64().max(0.001);
            next.up = next.upload_total.saturating_sub(prev.upload_total) as f64 / secs;
            next.down = next.download_total.saturating_sub(prev.download_total) as f64 / secs;
        }
        next.available = true;
        self.last = Some((now, next));
    }
}

// 流量卡只需要连接数。逐项跳过连接详情，避免把访问记录复制到仪表盘或长期保存。
fn count_connections<'de, D: serde::Deserializer<'de>>(d: D) -> Result<usize, D::Error> {
    Ok(Option::<Vec<serde::de::IgnoredAny>>::deserialize(d)?
        .unwrap_or_default()
        .len())
}

#[derive(Default)]
struct Reader(Option<(Endpoint, reqwest::Client)>);
impl Reader {
    async fn read(&mut self, path: Option<Endpoint>) -> Option<(Endpoint, Traffic)> {
        let Some(path) = path else {
            self.0 = None;
            return None;
        };
        if self.0.as_ref().is_none_or(|(p, _)| *p != path) {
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
        let data = request
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json()
            .await
            .ok()?;
        Some((path, data))
    }
}
pub async fn sample(manager: std::sync::Arc<crate::core::CoreManager>) {
    let (mut ports, mut system) = (Reader::default(), Reader::default());
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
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
                meter.record(data, Instant::now());
            }
        }
        if let Some((path, data)) = b {
            manager.record_system(&path, data);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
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
