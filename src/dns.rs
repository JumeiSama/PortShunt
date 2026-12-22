//! DNS 是易暴露访问习惯的数据。记录只保存在会话内，且不写入普通日志和备份。
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

pub fn plain_domain(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}
pub fn domain(host: &str) -> bool {
    plain_domain(
        host.strip_prefix("+.")
            .or_else(|| host.strip_prefix("*."))
            .unwrap_or(host),
    )
}
pub fn bypass_valid(host: &str) -> bool {
    host.parse::<std::net::IpAddr>().is_ok()
        || plain_domain(host.strip_prefix("*.").unwrap_or(host))
}

#[derive(Default)]
pub struct Journal {
    // 多路 DNS 同时查询相同主机时按服务器及记录类型分别计时，不把先返回的结果套到其他服务器上。
    starts: HashMap<(String, String, String), Instant>,
    pub rows: VecDeque<Value>,
}
impl Journal {
    pub fn observe(&mut self, event: &str) {
        let now = Instant::now();
        if let Some(q) = event.strip_prefix("resolve ") {
            let Some((name, server)) = q.split_once(" from ") else {
                return;
            };
            let Some((host, kind)) = name.rsplit_once(' ') else {
                return;
            };
            if self.starts.len() >= 512 {
                self.starts
                    .retain(|_, t| t.elapsed() < Duration::from_secs(30));
            }
            if self.starts.len() < 512 {
                self.starts
                    .insert((host.into(), kind.into(), server.into()), now);
            }
            return;
        }
        let cached = event.starts_with("cache hit ");
        let Some((host, body)) = event.trim_start_matches("cache hit ").split_once(" --> ") else {
            return;
        };
        let Some((result, tail)) = body.split_once("] ") else {
            return;
        };
        let (kind, server) = if cached {
            (tail.split(',').next().unwrap_or("?"), "缓存")
        } else {
            let Some(pair) = tail.split_once(" from ") else {
                return;
            };
            pair
        };
        if !matches!(kind, "A" | "AAAA") || host.len() > 254 || server.len() > 512 {
            return;
        }
        let ips = result
            .trim_start_matches('[')
            .split_whitespace()
            .filter_map(|s| s.parse::<std::net::IpAddr>().ok())
            .collect::<Vec<_>>();
        let elapsed = if cached {
            None
        } else {
            self.starts
                .remove(&(host.into(), kind.into(), server.into()))
                .map(|t| now.duration_since(t).as_millis())
        };
        // 追加绝对时间供短时关联使用，避免午夜跨日时把上一天同名查询误作当前命中。
        let received = chrono::Local::now();
        self.rows.push_front(json!({"at":received.timestamp_millis(),"time":received.format("%H:%M:%S").to_string(),"host":host,"kind":kind,"addresses":ips,"server":server,"ms":elapsed,"cached":cached}));
        self.rows.truncate(200);
    }
}
#[test]
fn actual_server_and_cache_are_distinct() {
    let mut j = Journal::default();
    j.observe("resolve sample.example A from udp://127.0.0.1:5353");
    j.observe("sample.example --> [192.0.2.3] A from udp://127.0.0.1:5353");
    j.observe("cache hit sample.example --> [192.0.2.3] A, expire at 2026-12-22 00:26:52");
    assert_eq!(j.rows[1]["server"], "udp://127.0.0.1:5353");
    assert_eq!(j.rows[1]["addresses"][0], "192.0.2.3");
    assert!(j.rows[1]["ms"].is_number() && j.rows[0]["ms"].is_null());
}

#[test]
fn split_dns_filters_and_validation() {
    let mut config = json!({});
    let mut net = crate::resources::Network {
        dns: "1.1.1.1".into(),
        dns_policy: "+.example.org=udp://127.0.0.1:5353".into(),
        fake_ip: true,
        fake_filter: "*.local".into(),
        dns_log: true,
        ..Default::default()
    };
    net.apply(&mut config).unwrap();
    assert_eq!(
        config["dns"]["nameserver-policy"]["+.example.org"],
        "udp://127.0.0.1:5353"
    );
    assert_eq!(config["dns"]["fake-ip-filter"][0], "*.local");
    assert_eq!(config["dns"]["enhanced-mode"], "fake-ip");
    net.bypass = "localhost;*".into();
    assert!(net.apply(&mut config).is_err());
    net.bypass.clear();
    net.dns_policy = "*.example.org=file:///etc".into();
    assert!(net.apply(&mut config).is_err());
}
