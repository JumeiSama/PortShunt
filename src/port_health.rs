//! 固定端口的主动体检与后台 IP 变化监控。所有网络操作从已监听的端口出发。
//! 这里只维护会话中的最新观测和变化记录。落盘的节点延迟样本完全独立，不含出口 IP。
use super::{exit_quality as exit, *};
use crate::{advanced, jobs};
use futures_util::{StreamExt, stream};
use maxminddb::{Reader, geoip2::Asn};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    net::IpAddr,
    sync::atomic::Ordering,
    time::Instant,
};
use tokio::task::AbortHandle;

const MAX_CHANGES: usize = 128;
const MAX_AGE: i64 = 86_400_000;

#[derive(Clone, Serialize)]
struct Address {
    ip: IpAddr,
    country: Option<String>,
    asn: Option<u32>,
}

#[derive(Serialize)]
struct Reading {
    round: u64,
    at: i64,
    addresses: Vec<Address>,
    #[serde(skip)]
    owner: String,
    #[serde(skip)]
    route: u64,
    // 某个地址族偶尔不回显时保留上次成功值作比较，但不把旧地址伪装成当前读数。
    #[serde(skip)]
    previous: [Option<(IpAddr, i64)>; 2],
}

#[derive(Serialize)]
struct Change {
    id: u64,
    at: i64,
    port: u16,
    before: IpAddr,
    after: IpAddr,
}

#[derive(Default, Serialize)]
struct Progress {
    round: u64,
    automatic: bool,
    active: bool,
    canceled: bool,
    total: usize,
    done: usize,
    skipped: usize,
}

#[derive(Default)]
pub(crate) struct Health {
    rows: BTreeMap<u16, Reading>,
    changes: VecDeque<Change>,
    sequence: u64,
    read: u64,
    progress: Progress,
    task: Option<AbortHandle>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// 配置变化后不能用旧中转的回显冒充新线路。仅使用进程内的指纹排除过时读数，
// 请求发出前与完成后仍逐跳比对身份和实际配置。指纹与凭据均不序列化。
fn route_stamp(state: &AppState, owner: &ProxyNode) -> Option<u64> {
    let mut fingerprint = DefaultHasher::new();
    state.port_rules.hash(&mut fingerprint);
    for node in advanced::port_path(state, owner).ok()? {
        node.id.hash(&mut fingerprint);
        node.proxy.hash(&mut fingerprint);
    }
    Some(fingerprint.finish())
}

impl Health {
    fn prune(&mut self, at: i64) {
        let window = at - MAX_AGE..=at;
        self.rows.retain(|_, v| window.contains(&v.at));
        self.changes.retain(|c| window.contains(&c.at));
    }

    pub(crate) fn notice(&mut self) -> Value {
        self.prune(now());
        json!({"count":self.changes.iter().filter(|c|c.id>self.read).count(),
            "latest":self.changes.front().map(|c|c.id)})
    }

    pub(crate) fn forget_owner(&mut self, id: &str) {
        self.rows.retain(|_, r| r.owner != id);
    }

    fn cancel(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
        if self.progress.active {
            self.progress.active = false;
            self.progress.canceled = true;
        }
    }

    fn collect(
        &mut self,
        port: u16,
        owner: &str,
        route: u64,
        mut addresses: Vec<Address>,
        at: i64,
    ) {
        // IP 变化是入口对应账号的信号。重新绑定必须建立新基线；同一账号启用智能切换后，
        // 实际出口换到候选节点引发的 IP 变化依然是用户需要知道的事。
        let prior = self.rows.get(&port).filter(|r| r.owner == owner);
        let mut previous = prior.map(|r| r.previous).unwrap_or_default();
        for addr in &mut addresses {
            let family = usize::from(addr.ip.is_ipv6());
            if let Some((before, seen)) = previous[family]
                && (at - MAX_AGE..=at).contains(&seen)
                && before != addr.ip
            {
                self.sequence += 1;
                self.changes.push_front(Change {
                    id: self.sequence,
                    port,
                    at,
                    before,
                    after: addr.ip,
                });
                self.changes.truncate(MAX_CHANGES);
            }
            previous[family] = Some((addr.ip, at));
            // 监控只请求回显，地区和 ASN 只有在地址逐字相同的情况下才能沿用。
            if let Some(old) = prior.and_then(|r| r.addresses.iter().find(|v| v.ip == addr.ip)) {
                if addr.asn.is_none() {
                    addr.asn = old.asn;
                }
                if addr.country.is_none() {
                    addr.country = old.country.clone();
                }
            }
        }
        self.rows.insert(
            port,
            Reading {
                owner: owner.into(),
                route,
                round: self.progress.round,
                at,
                addresses,
                previous,
            },
        );
    }
}

// IPQuery 只查代理自身的返回信息，从不把其他服务返回的地址放入 URL 发送到第三方。
// 如果出口池在请求之间换了 IP，则这份地区/ASN 不能套用到本轮另一个地址上。
fn ip_info(data: &Value) -> Option<Address> {
    let ip = exit::public_ip(data["ip"].as_str()?)?;
    let country = data["location"]["country_code"]
        .as_str()
        .filter(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_alphabetic()))
        .map(str::to_ascii_uppercase);
    let value = &data["isp"]["asn"];
    let asn = value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .or_else(|| {
            let raw = value.as_str()?;
            raw.strip_prefix("AS").unwrap_or(raw).parse().ok()
        })
        .filter(|n| *n != 0);
    Some(Address { ip, country, asn })
}

async fn network(client: &reqwest::Client) -> Option<Address> {
    let body = exit::fetch(client, "https://api.ipquery.io/?format=json", 32768).await?;
    ip_info(&serde_json::from_str(&body).ok()?)
}

fn enrich(
    ips: [Option<IpAddr>; 2],
    info: Option<&Address>,
    db: Option<&Reader<Vec<u8>>>,
) -> Vec<Address> {
    ips.into_iter()
        .flatten()
        .map(|ip| {
            let related = info.filter(|v| v.ip == ip);
            let local = db
                .and_then(|db| db.lookup(ip).ok()?.decode::<Asn>().ok().flatten())
                .and_then(|v| v.autonomous_system_number);
            Address {
                ip,
                country: related.and_then(|v| v.country.clone()),
                asn: local.or_else(|| related.and_then(|v| v.asn)),
            }
        })
        .collect()
}

struct Probe {
    addresses: Vec<Address>,
    // 监控不测速，明确区分“无测速”和“实测失败”，不影响节点成功率。
    delay: Option<Result<u64, String>>,
}
async fn probe(port: u16, automatic: bool, db: Option<Arc<Reader<Vec<u8>>>>) -> Option<Probe> {
    let client = exit::diagnostic_client(Some(port)).ok()?;
    let (ips, info, delay) = tokio::join!(
        exit::addresses(&client),
        async {
            if automatic {
                None
            } else {
                network(&client).await
            }
        },
        async {
            if automatic {
                None
            } else {
                match jobs::latency(port).await {
                    Ok(sample) => sample.first_ms.map(|_| Ok(sample.ms)),
                    Err(error) => Some(Err(error)),
                }
            }
        }
    );
    Some(Probe {
        addresses: enrich(ips, info.as_ref(), db.as_deref()),
        delay,
    })
}

struct Batch {
    context: AppContext,
    snapshot: AppState,
    generation: u64,
    round: u64,
    automatic: bool,
}

impl Batch {
    fn valid(&self, state: &AppState, target: &jobs::Target) -> bool {
        let owner = &self.snapshot.nodes[target.index];
        self.generation == self.context.cores.generation.load(Ordering::SeqCst)
            && state.running
            && target.current(&self.context, owner)
            && state.nodes.iter().any(|n| {
                n.enabled
                    && n.local_port == owner.local_port
                    && n.id == owner.id
                    && n.proxy == owner.proxy
                    && jobs::same_path(&self.snapshot, owner, state, n)
            })
    }

    async fn run<F: std::future::Future<Output = Option<Probe>>>(
        self,
        indices: Vec<jobs::Target>,
        request: impl Fn(u16, bool, Option<Arc<Reader<Vec<u8>>>>) -> F + Sync,
    ) {
        let asn = if self.automatic {
            None
        } else {
            exit::local_asn(self.context.store.clone()).await
        };
        // 并行上限针对端口，取消任务会直接释放所有在途请求和待处理队列。
        // 绝不在获取 HTTP 响应、读取 ASN 数据库时占用配置或历史记录的锁。
        let batch = &self;
        let db = &asn.map(Arc::new);
        let request = &request;
        let mut results = stream::iter(indices)
            .map(move |target| async move {
                let owner = &batch.snapshot.nodes[target.index];
                let valid = batch.valid(&batch.context.store.data.read().unwrap(), &target);
                let probe = if valid {
                    request(owner.local_port, batch.automatic, db.clone()).await
                } else {
                    None
                };
                (target, probe)
            })
            .buffer_unordered(4);
        let ctx = &self.context;
        while let Some((target, result)) = results.next().await {
            let owner = &self.snapshot.nodes[target.index];
            // 从复核到提交读数保持同一份配置，避免最后一次校验后恰好又切换候选。
            let state = ctx.store.data.read().unwrap();
            let observation = result.filter(|_| self.valid(&state, &target));
            let mut quality = ctx.store.quality.lock().unwrap();
            let mut health = ctx.store.port_health.lock().unwrap();
            if health.progress.round != self.round || !health.progress.active {
                return;
            }
            if ctx.cores.generation.load(Ordering::SeqCst) != self.generation {
                health.progress.canceled = true;
                break;
            }
            health.progress.done += 1;
            let (Some(observation), Some(stamp)) =
                (observation, route_stamp(&self.snapshot, owner))
            else {
                health.progress.skipped += 1;
                continue;
            };
            let exit = advanced::port_exit(&self.snapshot, owner);
            // 与手动测速一致。分流后的实际出口由规则决定，保留端口 IP 观察，
            // 但不把直连或主动拒绝的结果错误归到绑定节点。
            if state.port_rules.is_empty()
                && let Some(delay) = observation.delay
            {
                quality.record(&exit.id, delay.ok());
            }
            health.collect(
                owner.local_port,
                &owner.id,
                stamp,
                observation.addresses,
                now(),
            );
        }
        let mut health = ctx.store.port_health.lock().unwrap();
        if health.progress.round == self.round {
            health.progress.active = false;
            health.task = None;
        }
    }
}

fn start(context: &AppContext, ids: Option<HashSet<String>>, minutes: u16) -> Result<(), String> {
    launch(context, ids, minutes, probe)
}

// 将网络操作与排队、取消、校验分开。生产只调用上述固定的回显接口，回归测试可以向同一
// 队列注入本地 HTTP 回显，复现请求已发出后才修改候选或策略的并发顺序。
fn launch<F: std::future::Future<Output = Option<Probe>> + Send + 'static>(
    context: &AppContext,
    ids: Option<HashSet<String>>,
    minutes: u16,
    request: impl Fn(u16, bool, Option<Arc<Reader<Vec<u8>>>>) -> F + Sync + Send + 'static,
) -> Result<(), String> {
    let generation = context.cores.generation.load(Ordering::SeqCst);
    let (snapshot, indices) = {
        let state = context.store.data.read().unwrap();
        if !state.running {
            return Err("请先启动多端口代理".into());
        }
        if context.cores.pending_restart(&state) {
            return Err("请先重启服务以应用节点和分流变更".into());
        }
        (state.clone(), jobs::targets(context, &state, ids.as_ref()))
    };
    if indices.is_empty() {
        return Err("没有可检测的监听端口".into());
    }
    if ids.as_ref().is_some_and(|ids| ids.len() != indices.len()) {
        return Err("端口列表已变化，请刷新后重新选择".into());
    }
    let automatic = ids.is_none();
    let quality = context.store.quality.lock().unwrap();
    let mut health = context.store.port_health.lock().unwrap();
    if automatic && (minutes == 0 || quality.watch_minutes() != minutes) {
        return Err("监控设置已变化".into());
    }
    if health.progress.active {
        return Err("已有端口检测任务进行中".into());
    }
    health.prune(now());
    let round = health.progress.round + 1;
    health.progress = Progress {
        round,
        active: true,
        automatic,
        total: indices.len(),
        ..Default::default()
    };
    let batch = Batch {
        context: context.clone(),
        snapshot,
        generation,
        round,
        automatic,
    };
    health.task = Some(tokio::spawn(batch.run(indices, request)).abort_handle());
    Ok(())
}

pub(crate) async fn schedule(context: AppContext) {
    let mut last = None;
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        // 窗口隐藏且监控已关闭时也要淘汰过期地址，不能只在下次查看看板时清理。
        context.store.port_health.lock().unwrap().prune(now());
        let minutes = context.store.quality.lock().unwrap().watch_minutes();
        if minutes == 0 || !context.store.data.read().unwrap().running {
            last = None;
            continue;
        }
        let key = (minutes, context.cores.generation.load(Ordering::SeqCst));
        if last.is_some_and(|(k, at): ((u16, u64), Instant)| {
            k == key && at.elapsed() < Duration::from_secs(u64::from(minutes) * 60)
        }) {
            continue;
        }
        if context.store.port_health.lock().unwrap().progress.active {
            continue;
        }
        // 以首次真正启动的任务建立基线。端口尚未就绪时只按低频重查，不进行直连。
        if start(&context, None, minutes).is_ok() {
            last = Some((key, Instant::now()));
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    action: String,
    ids: Option<Vec<String>>,
    minutes: Option<u16>,
    latest: Option<u64>,
    round: Option<u64>,
}

fn view(context: &AppContext) -> Value {
    let (_, listeners) = context.cores.system_status();
    let apps = context.store.requests.lock().unwrap().port_apps();
    let state = context.store.data.read().unwrap();
    let quality = context.store.quality.lock().unwrap();
    let mut health = context.store.port_health.lock().unwrap();
    let notice = health.notice();
    let mut scores = BTreeMap::new();
    let mut ports = BTreeMap::new();
    for owner in &state.nodes {
        let summary = quality.summary(&owner.id);
        if summary.samples > 0 {
            scores.insert(&owner.id, summary);
        }
        if !owner.enabled {
            continue;
        }
        let port = owner.local_port;
        let blocked = advanced::port_blocked(&state, owner);
        let quota_blocked = context
            .cores
            .access
            .gate(port)
            .is_some_and(|g| g.probe_revision().is_none());
        let reading = health
            .rows
            .get(&port)
            .filter(|row| row.owner == owner.id && route_stamp(&state, owner) == Some(row.route));
        let exit_id = (!blocked).then(|| &advanced::port_exit(&state, owner).id);
        ports.insert(
            port,
            json!({"id":owner.id,"exitId":exit_id,"blocked":blocked,"quotaBlocked":quota_blocked,"reading":reading,
            "listening":state.running&&listeners.get(&owner.id)==Some(&port)&&!blocked}),
        );
    }
    json!({"ports":ports,"apps":apps,"scores":scores,"minutes":quality.watch_minutes(),
        "error":quality.error,"changes":health.changes,"notice":notice,"progress":health.progress})
}

pub(super) async fn handle(
    State(context): State<AppContext>,
    Json(req): Json<Request>,
) -> Result<Json<Value>, ApiError> {
    match req.action.as_str() {
        "list" => {}
        "scan" => {
            let ids = req
                .ids
                .unwrap_or_default()
                .into_iter()
                .collect::<HashSet<_>>();
            // 空选择绝不能解释为全选，防止界面筛选结果变化时发起超出范围的访问。
            if ids.is_empty() {
                return Err(ApiError::bad_request("请先选择要检测的端口"));
            }
            start(&context, Some(ids), 0).map_err(ApiError::bad_request)?;
        }
        "cancel" => {
            let mut health = context.store.port_health.lock().unwrap();
            if req.round == Some(health.progress.round) {
                health.cancel();
            }
        }
        "ack" => {
            let mut health = context.store.port_health.lock().unwrap();
            // 只确认用户已看到的变化。点击后新到的提醒应保留。
            health.read = health
                .read
                .max(req.latest.unwrap_or(0).min(health.sequence));
        }
        "watch" | "clear" => {
            let store = context.store.clone();
            let clear = req.action == "clear";
            tokio::task::spawn_blocking(move || {
                let mut quality = store.quality.lock().unwrap();
                if clear {
                    let mut health = store.port_health.lock().unwrap();
                    if health.progress.active {
                        return Err("请先取消正在进行的检测".to_string());
                    }
                    health.rows.clear();
                    health.changes.clear();
                    health.read = health.sequence;
                    health.progress = Progress {
                        round: health.progress.round,
                        ..Default::default()
                    };
                    drop(health);
                    quality.clear();
                    quality.flush()
                } else {
                    let minutes = req.minutes.ok_or_else(|| "缺少监控间隔".to_string())?;
                    let saved = quality.set_watch(minutes);
                    if minutes == 0 {
                        let mut health = store.port_health.lock().unwrap();
                        if health.progress.automatic {
                            health.cancel();
                        }
                    }
                    saved
                }
            })
            .await
            .map_err(|_| ApiError::internal("保存健康记录中断"))?
            .map_err(ApiError::bad_request)?;
        }
        _ => return Err(ApiError::bad_request("未知操作")),
    }
    Ok(Json(view(&context)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addresses(raw: &[&str]) -> Vec<Address> {
        raw.iter()
            .map(|s| Address {
                ip: s.parse().unwrap(),
                country: None,
                asn: None,
            })
            .collect()
    }

    #[test]
    fn empty_echo_rebinding_and_family_changes_cannot_trigger_false_alarms() {
        let mut h = Health::default();
        let at = now() - 500;
        h.collect(
            20001,
            "a",
            1,
            addresses(&["1.1.1.1", "2606:4700:4700::1111"]),
            at,
        );
        h.collect(20001, "a", 1, vec![], at + 10);
        h.collect(20001, "a", 1, addresses(&["2606:4700:4700::1111"]), at + 20);
        h.collect(20002, "b", 1, addresses(&["1.1.1.1"]), at + 21);
        assert_eq!(h.notice()["count"], 0);
        h.collect(20001, "a", 2, addresses(&["8.8.8.8"]), at + 30);
        assert_eq!(h.notice()["count"], 1);
        assert_eq!(h.changes[0].before.to_string(), "1.1.1.1");
        assert_eq!(h.changes[0].after.to_string(), "8.8.8.8");
        h.collect(20001, "other", 3, addresses(&["4.4.4.4"]), at + 40);
        h.collect(20001, "other", 3, addresses(&["4.4.4.4"]), at + 50);
        assert_eq!(h.notice()["count"], 1);
        h.prune(at + MAX_AGE + 100);
        assert!(h.rows.is_empty() && h.changes.is_empty());
    }

    #[test]
    fn country_and_asn_never_cross_addresses() {
        let sample =
            json!({"ip":"1.1.1.1","isp":{"asn":"AS13335"},"location":{"country_code":"au"}});
        let info = ip_info(&sample).unwrap();
        assert_eq!(info.country.as_deref(), Some("AU"));
        assert_eq!(info.asn, Some(13335));
        let ips = [Some(info.ip), Some("2606:4700:4700::1111".parse().unwrap())];
        let result = enrich(ips, Some(&info), None);
        assert_eq!(result[0].asn, Some(13335));
        assert!(result[1].asn.is_none() && result[1].country.is_none());
        assert!(ip_info(&json!({"ip":"127.0.0.1"})).is_none());
    }

    #[test]
    fn health_change_list_is_bounded_and_never_serializes_identity_or_previous() {
        let mut h = Health::default();
        for i in 0..=MAX_CHANGES + 1 {
            h.collect(
                20001,
                "sensitive-internal-id",
                42,
                addresses(&[if i % 2 == 0 { "1.1.1.1" } else { "8.8.8.8" }]),
                now(),
            );
        }
        assert_eq!(h.changes.len(), MAX_CHANGES);
        let row = serde_json::to_string(&h.rows).unwrap();
        assert!(!row.contains("sensitive") && !row.contains("previous") && !row.contains("route"));
        let latest = h.sequence;
        h.read = latest - 1;
        assert_eq!(h.notice()["count"], 1);
        h.read = latest;
        assert_eq!(h.notice()["count"], 0);
    }
}

#[cfg(all(
    test,
    any(
        windows,
        all(target_os = "macos", target_arch = "aarch64"),
        target_os = "linux"
    ),
    not(feature = "signed-helpers")
))]
#[path = "health_live.rs"]
mod live;
