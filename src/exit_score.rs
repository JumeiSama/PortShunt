//! 按出口地址匹配原始风险信息。名单与回显目标可以分流，绝不借用另一 IP 的属性。
use super::{fetch, public_ip};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    net::IpAddr,
    sync::Arc,
    time::{Duration, Instant},
};

type Addresses = HashSet<IpAddr>;
#[derive(Default)]
struct Cache {
    attempted: Option<Instant>,
    valid: Option<(Instant, Arc<Addresses>)>,
}

// 下载的是整份公开列表，不上传待检查的地址。跨入口共用短期内存缓存，
// 避免用户切换节点时为每条线路重复下载同一份名单。
pub(super) async fn recent(client: &reqwest::Client) -> Option<Arc<Addresses>> {
    static CACHE: std::sync::OnceLock<tokio::sync::Mutex<Cache>> = std::sync::OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().await;
    if cache
        .attempted
        .is_none_or(|t| t.elapsed() >= Duration::from_secs(600))
        && cache
            .valid
            .as_ref()
            .is_none_or(|(t, _)| t.elapsed() >= Duration::from_secs(3600))
    {
        cache.attempted = Some(Instant::now());
        if let Some(raw) = fetch(
            client,
            "https://lists.blocklist.de/lists/all.txt",
            4 * 1024 * 1024,
        )
        .await
            && let Some(list) = parse_list(&raw)
        {
            cache.valid = Some((Instant::now(), Arc::new(list)));
        }
    }
    cache
        .valid
        .as_ref()
        .filter(|(t, _)| t.elapsed() < Duration::from_secs(6 * 3600))
        .map(|(_, v)| v.clone())
}

fn parse_list(raw: &str) -> Option<Addresses> {
    let addresses: Addresses = raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
        .map(|s| s.parse().ok())
        .collect::<Option<_>>()?;
    // 不把限流页、空文件或明显截断的响应当成一份没有风险记录的列表。
    (addresses.len() >= 100).then_some(addresses)
}

#[derive(Deserialize)]
pub(super) struct Network {
    pub(super) ip: IpAddr,
    #[serde(default)]
    location: Value,
    risk: Option<Flags>,
}
impl Network {
    pub(super) fn country(&self) -> Option<&'static str> {
        super::region_code(self.location["country_code"].as_str()?)
    }
}
#[derive(Deserialize)]
struct Flags {
    is_datacenter: bool,
    is_proxy: bool,
    is_vpn: bool,
    is_tor: bool,
}

pub(super) async fn network(client: &reqwest::Client) -> Option<Network> {
    // 只请求访问者自身的分类，不使用服务的 risk_score，缺少任一布尔字段即视为缺源。
    let body = fetch(client, "https://api.ipquery.io/?format=json", 32768).await?;
    let mut data: Value = serde_json::from_str(&body).ok()?;
    public_ip(data["ip"].as_str()?)?;
    // 风险字段可能缺省，仍可使用同一个 IP 的地区。残缺的风险字段不能当成全部为否。
    if serde_json::from_value::<Flags>(data["risk"].clone()).is_err() {
        data["risk"] = Value::Null;
    }
    serde_json::from_value(data).ok()
}

pub(super) fn rating(
    reports: &[Value],
    recent: Option<&Addresses>,
    network: Option<&Network>,
) -> Option<Value> {
    // 一个入口可能观察到多个出口。各 IP 独立评分，首页只取有依据的最低分，
    // 名单只记录部分异常。缺失来源不重分权重，也不把没有命中算成完整信誉证明。
    let mut ratings = Vec::new();
    for row in reports {
        let ip = public_ip(row["ip"].as_str()?)?;
        let mut loss = 0u32;
        let mut deductions = Vec::new();
        let mut sources = Vec::new();
        let mut signals = Vec::new();
        if let Some(hit) = row["listed"].as_bool() {
            sources.push("Spamhaus");
            if hit {
                loss += 55;
                deductions.push("高风险网段 −55");
                signals.push("高风险网段");
            }
        }
        if let Some(list) = recent {
            sources.push("Blocklist.de");
            if list.contains(&ip) {
                loss += 30;
                deductions.push("近期滥用记录 −30");
                signals.push("近期滥用记录");
            }
        }
        if let Some(r) = network.filter(|n| n.ip == ip).and_then(|n| n.risk.as_ref()) {
            sources.push("IPQuery");
            // 同一出口的机房、代理、VPN 标记可能重叠，取最强一项，避免重复扣分。
            if r.is_tor {
                loss += 45;
                deductions.push("Tor 出口 −45");
                signals.push("Tor 出口");
            } else if r.is_proxy || r.is_vpn {
                loss += 35;
                deductions.push("代理或 VPN −35");
                signals.push("代理或 VPN");
            } else if r.is_datacenter {
                loss += 20;
                deductions.push("数据中心 −20");
                signals.push("数据中心");
            }
        }
        // 唯一依据只是两份名单均未命中时不给高分；已有明确风险则必须保留。
        if sources.len() < 2 || (sources.len() < 3 && loss == 0) {
            continue;
        }
        // 90 是当前模型的证据上限，不是概率；第三方没有提供历史信誉的完整证明。
        const MAX_SCORE: u32 = 90;
        let value = MAX_SCORE.saturating_sub(loss);
        ratings.push((
            value,
            sources.len(),
            json!({"value":value,"maximum":MAX_SCORE,"ip":ip,"sources":sources,"signals":signals,"deductions":deductions}),
        ));
    }
    let count = ratings.len();
    let mut result = ratings
        .into_iter()
        .min_by_key(|(n, k, _)| (*n, std::cmp::Reverse(*k)))?
        .2;
    result["rated"] = json!(count);
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_signals_are_not_clean_and_addresses_never_mix() {
        let ip = json!({"ip":"1.1.1.1","listed":false});
        let other = json!({"ip":"2606:4700:4700::1111","listed":true});
        let rows = std::slice::from_ref(&ip);
        let mut net:Network=serde_json::from_value(json!({"ip":"8.8.8.8","risk":{"is_proxy":true,"is_datacenter":true,"is_tor":false,"is_vpn":false,"risk_score":0}})).unwrap();
        assert!(rating(rows, None, Some(&net)).is_none());
        net.ip = "1.1.1.1".parse().unwrap();
        let list = Addresses::from([net.ip]);
        assert_eq!(rating(rows, Some(&list), Some(&net)).unwrap()["value"], 25);
        assert!(rating(rows, Some(&Addresses::new()), None).is_none());
        net.risk.as_mut().unwrap().is_proxy = false;
        assert_eq!(
            rating(rows, Some(&Addresses::new()), Some(&net)).unwrap()["value"],
            70
        );
        net.risk.as_mut().unwrap().is_datacenter = false;
        let clean = rating(rows, Some(&Addresses::new()), Some(&net)).unwrap();
        assert_eq!(clean["maximum"], 90);
        assert_eq!(clean["value"], clean["maximum"]);
        net.risk.as_mut().unwrap().is_datacenter = true;
        assert_eq!(
            rating(&[ip, other], Some(&list), Some(&net)).unwrap()["value"],
            35
        );
        assert!(parse_list("<html>Unavailable</html>").is_none());
    }
}
