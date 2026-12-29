//! 智能组与端口共用默认 204 探测和本地质量历史。固定端口没有显式候选时绝不进入本模块。
//! 评分只决定何时在用户已授权的候选内切换，无候选通过时保持原配置，不引入 DIRECT。
use super::*;
use crate::{
    advanced,
    profile::{Catalog, Mode, alias},
    quality::Summary,
    traffic::Endpoint,
};
use futures_util::{StreamExt, stream};
use std::collections::HashSet;

const INTERVAL: Duration = Duration::from_secs(60);
const HOLD: Duration = Duration::from_secs(300);
const BUDGET: usize = 36;
const CONCURRENT: usize = 6;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Kernel {
    System,
    Fixed,
}
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Target {
    kernel: Kernel,
    name: String,
    id: String,
}
impl Target {
    // 独立前置只适用于对应固定端口。复制终端节点的身份，与相同节点的公共
    // 路径并存，防止一轮内两个请求互相覆盖拨号依赖。
    fn probe_id(&self) -> &str {
        if self.name.starts_with("scout-") {
            &self.name
        } else {
            &self.id
        }
    }

    fn new(kernel: Kernel, id: &str) -> Self {
        Self {
            kernel,
            id: id.into(),
            name: alias(id),
        }
    }
}

// 自动选路只检测本轮的显式候选，最多 36 个目标，使用与手动测速相同的
// 连接复用校验。这里组装临时快照，不会切换系统代理或干扰另一批手动测速。
fn probe_state(state: &AppState, targets: &HashSet<Target>) -> Option<AppState> {
    let mut draft = AppState::default();
    draft.selection.source = "manual".to_owned();
    draft.selection.mode = Mode::Global;
    draft.settings.network = state.settings.network.clone();
    let mut included = HashSet::new();
    for t in targets {
        let exit = state.nodes.iter().find(|n| n.id == t.id)?;
        let via = if t.name.starts_with("scout-") {
            state.advanced.ports.get(&t.id)?.via.as_deref()
        } else {
            None
        };
        let path = advanced::path(state, exit, via).ok()?;
        let mut prior = None;
        for node in path {
            let id = if node.id == t.id {
                t.probe_id()
            } else {
                &node.id
            };
            if included.insert(id.to_owned()) {
                let mut entry = node.clone();
                entry.id = id.to_owned();
                entry.subscription_id = None;
                if let Some(parent) = prior {
                    draft.advanced.links.insert(entry.id.clone(), parent);
                }
                draft.nodes.push(entry);
            }
            prior = Some(id.to_owned());
        }
    }
    Some(draft)
}

struct Policy {
    // 同名组按来源隔离，端口按原绑定而非数字编号隔离冷却时间。
    key: String,
    id: String,
    kernel: Kernel,
    current: Option<Target>,
    candidates: Vec<Target>,
}

fn policies(state: &AppState, system: bool, fixed: bool) -> Vec<Policy> {
    let mut policies = Vec::new();
    let nodes = state
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n))
        .collect::<HashMap<_, _>>();
    let ordinary = |kernel, id: &str| {
        nodes
            .get(id)
            .filter(|n| advanced::path(state, n, None).is_ok())
            .map(|_| Target::new(kernel, id))
    };
    if system
        && state.selection.mode != Mode::Direct
        && state.selection.source.starts_with("custom:")
    {
        let catalog = Catalog::new(state);
        for group in catalog.groups.into_iter().filter(|g| g.kind == "smart") {
            let kernel = Kernel::System;
            let current = ordinary(kernel, &group.selected);
            let candidates = group
                .members
                .iter()
                .filter(|id| **id != group.selected)
                .filter_map(|id| ordinary(kernel, id))
                .collect::<Vec<_>>();
            if !candidates.is_empty() {
                policies.push(Policy {
                    key: format!("{}:{}", catalog.source, group.id),
                    kernel,
                    id: group.id,
                    current,
                    candidates,
                });
            }
        }
    }
    if fixed && state.running {
        for (id, route) in &state.advanced.ports {
            if route.candidates.is_empty() {
                continue;
            }
            let Some(owner) = nodes.get(id.as_str()).filter(|n| n.enabled) else {
                continue;
            };
            let kernel = Kernel::Fixed;
            let primary = advanced::path(state, owner, route.via.as_deref())
                .ok()
                .map(|_| Target {
                    kernel,
                    name: advanced::scout(owner),
                    id: id.clone(),
                });
            let active = route.selected.as_ref().unwrap_or(id);
            let mut choices = primary
                .into_iter()
                .chain(route.candidates.iter().filter_map(|c| ordinary(kernel, c)))
                .collect::<Vec<_>>();
            let current = choices
                .iter()
                .position(|t| &t.id == active)
                .map(|i| choices.remove(i));
            if !choices.is_empty() {
                policies.push(Policy {
                    key: format!("port:{id}"),
                    kernel,
                    id: id.clone(),
                    current,
                    candidates: choices,
                });
            }
        }
    }
    policies
}

// 每轮最多探测 36 条路径，相同组成员去重。先按组分页，页内再轮换节点，避免一个
// 大订阅占满所有机会，也避免候选列表与轮换步长恰好整除而长期遗漏最后几项。
fn schedule(all: &[Policy], round: usize) -> (Vec<&Policy>, HashSet<Target>) {
    if all.is_empty() {
        return Default::default();
    }
    let page_size = BUDGET / 3;
    let pages = all.len().div_ceil(page_size);
    let policies = all
        .chunks(page_size)
        .nth(round % pages)
        .unwrap()
        .iter()
        .collect::<Vec<_>>();
    let count = BUDGET / policies.len() - 1;
    let tick = round / pages;
    let mut targets = HashSet::new();
    for p in &policies {
        targets.extend(p.current.iter().cloned());
        let len = p.candidates.len();
        let offset = tick.wrapping_mul(count) % len;
        targets.extend(
            p.candidates
                .iter()
                .cycle()
                .skip(offset)
                .take(count.min(len))
                .cloned(),
        );
    }
    (policies, targets)
}

// 分值等同于额外等待的毫秒数。偶发的低延迟不足以盖过持续失败或高抖动。
// 最近一次比均值慢时再小幅惩罚，快速恢复则逐步积累证据，避免按单个低值来回切换。
fn cost(q: &Summary) -> f64 {
    let mean = q.mean_ms.unwrap_or(7000.);
    let last = q.last_ms.map(|v| v as f64).unwrap_or(mean);
    mean + 1.5 * q.jitter_ms.unwrap_or(0.)
        + 1800. * (1. - q.success_rate.unwrap_or_default())
        + 0.25 * (last - mean).max(0.)
}

fn choose<'a>(
    policy: &'a Policy,
    samples: &HashMap<Target, Summary>,
    elapsed: Duration,
) -> Option<&'a Target> {
    let baseline = if let Some(current) = &policy.current {
        // 控制通道错误只取消本轮，不能把“无数据”当作代理超时。
        let q = samples.get(current)?;
        if q.streak >= 2 {
            None
        } else if elapsed < HOLD || q.samples < 3 || q.last_ms.is_none() {
            return None;
        } else {
            Some(cost(q))
        }
    } else {
        // 已失效的链由命名 REJECT 接管。只有显式智能策略可在实测成功后接替它。
        None
    };
    let best = policy
        .candidates
        .iter()
        .filter_map(|t| {
            // 需本轮成功，避免选择昨晚尚可用、当前已经下线的节点。连续故障时可快速
            // 切至首次成功的备选，平时需要至少三次记录并且成功率不低于七成。
            let q = samples.get(t)?;
            q.last_ms?;
            if baseline.is_some() && (q.samples < 3 || q.success_rate.unwrap_or_default() < 0.7) {
                return None;
            }
            Some((t, cost(q)))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    if baseline.is_some_and(|prior| prior - best.1 < (prior * 0.20).max(50.)) {
        return None;
    }
    Some(best.0)
}

struct Round {
    system: Option<Endpoint>,
    fixed: Option<Endpoint>,
    generation: u64,
    signature: [u8; 32],
}
impl Round {
    // 样本到达时可能刚完成热更新，固定内核控制地址不一定变更。仅在内存比较订阅
    // 身份与拨号参数，不将指纹、凭据写盘或发给界面；测速值和收藏不应使本轮失效。
    fn signature(state: &AppState) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(
            serde_json::to_vec(&(
                &state.selection,
                &state.advanced.revision,
                &state.advanced.ports,
            ))
            .unwrap(),
        );
        for n in &state.nodes {
            hash.update(
                serde_json::to_vec(&(
                    &n.id,
                    &n.name,
                    &n.subscription_id,
                    n.local_port,
                    n.enabled,
                    &n.proxy,
                ))
                .unwrap(),
            );
        }
        hash.finalize().into()
    }
    fn fixed_endpoint(manager: &CoreManager) -> Option<Endpoint> {
        manager
            .traffic
            .lock()
            .unwrap()
            .channel
            .as_ref()
            .map(|c| c.0.clone())
    }
    fn fresh(&self, manager: &CoreManager, state: &AppState) -> bool {
        self.generation == manager.generation.load(Ordering::SeqCst)
            && self.system == manager.system_endpoint()
            && self.fixed == Self::fixed_endpoint(manager)
            && self.signature == Self::signature(state)
    }
}

#[derive(Clone)]
struct Change {
    key: String,
    kernel: Kernel,
    id: String,
    next: String,
}

pub(super) async fn select(ep: &Endpoint, group: &str, node: &str) -> Result<(), &'static str> {
    advanced::control(ep, reqwest::Method::PUT, &alias(group))?
        .timeout(Duration::from_secs(2))
        .json(&json!({"name":alias(node)}))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map(|_| ())
        .map_err(|_| "代理组切换失败，请检查内核运行状态")
}

impl Change {
    fn apply_port(&self, state: &mut AppState) -> Result<(), String> {
        const STALE: &str = "线路配置已变更，请重新打开编辑器";
        // 即使未来出现其他调度入口，也不能把任意 ID 写到已绑定号码上。只接收用户
        // 明确授权、目前仍可解算完整链路的主节点或候选，缺少任何一跳均拒绝。
        let owner = state
            .nodes
            .iter()
            .position(|n| n.id == self.id && n.enabled && n.local_port != 0)
            .ok_or(STALE)?;
        let route = state.advanced.ports.get(&self.id).ok_or(STALE)?;
        let primary = self.next == self.id;
        if !state.running
            || self.kernel != Kernel::Fixed
            || route.candidates.is_empty()
            || (!primary && !route.candidates.contains(&self.next))
        {
            return Err(STALE.into());
        }
        let exit = state
            .nodes
            .iter()
            .find(|n| n.id == self.next)
            .ok_or(STALE)?;
        advanced::path(
            state,
            exit,
            if primary { route.via.as_deref() } else { None },
        )?;
        state.advanced.ports.get_mut(&self.id).unwrap().selected =
            (!primary).then(|| self.next.clone());
        state.nodes[owner].clear_delay();
        Ok(())
    }
}

impl CoreManager {
    // 系统组的 selector 可以原地调整，无需重启规则内核或 TUN。只在所有选项确认、
    // 配置原子替换成功后公布结果，否则回到操作前的选项，不能让重启前后看到两套选择。
    fn apply_smart_groups(&self, round: &mut Round, changes: &[Change]) -> Vec<String> {
        if !changes.iter().any(|c| c.kernel == Kernel::System) {
            return vec![];
        }
        let _guard = self.lifecycle.lock().unwrap();
        let _writes = self.store.lock_writes();
        let mut state = self.store.data.write().unwrap();
        if !round.fresh(self, &state) {
            return vec![];
        }
        let Some(ep) = &round.system else {
            return vec![];
        };
        let catalog = Catalog::new(&state);
        let mut next = state.clone();
        let choices = next
            .selection
            .choices
            .entry(catalog.source.clone())
            .or_default();
        let mut actions = vec![];
        for change in changes.iter().filter(|c| c.kernel == Kernel::System) {
            let Some(group) = catalog.groups.iter().find(|g| {
                g.kind == "smart" && g.id == change.id && g.members.contains(&change.next)
            }) else {
                return vec![];
            };
            choices.insert(change.id.clone(), change.next.clone());
            actions.push((change, group.selected.as_str()));
        }
        let Ok(staged) = self.store.prepare_snapshot(&next) else {
            self.store
                .log("[智能选路] 保存选择失败，请检查可用磁盘空间");
            return vec![];
        };
        let runtime = tokio::runtime::Handle::current();
        let mut attempted = vec![];
        let mut confirmed = true;
        for (change, prior) in actions {
            // 即使是最后一次 PUT 超时，内核也可能已经应用了请求，同样要尝试撤销。
            attempted.push((change, prior));
            if runtime
                .block_on(select(ep, &change.id, &change.next))
                .is_err()
            {
                confirmed = false;
                break;
            }
        }
        if !confirmed || staged.commit().is_err() {
            if confirmed {
                self.store
                    .log("[智能选路] 保存选择失败，请检查可用磁盘空间");
            }
            let mut restored = true;
            for (change, prior) in attempted.into_iter().rev() {
                restored &= runtime.block_on(select(ep, &change.id, prior)).is_ok();
            }
            if !confirmed || !restored {
                self.store
                    .log("[智能选路] 代理组切换未确认，将在下轮重新评估");
            }
            return vec![];
        }
        *state = next;
        // 固定端口另用自身事务提交。只在持锁期间更新指纹；两次提交之间发生的
        // 订阅刷新或用户操作将被下一次 fresh 检出，不能覆盖新状态。
        round.signature = Round::signature(&state);
        attempted
            .into_iter()
            .map(|(change, _)| change.key.clone())
            .collect()
    }

    fn apply_smart(self: &Arc<Self>, mut round: Round, changes: Vec<Change>) -> Vec<String> {
        let mut applied = self.apply_smart_groups(&mut round, &changes);
        let fixed = changes
            .iter()
            .filter(|c| c.kernel == Kernel::Fixed)
            .collect::<Vec<_>>();
        if !fixed.is_empty() {
            // 使用最新设置的副本和与手动编辑相同的落盘事务。配置文件写满、重命名失败
            // 或控制器拒绝时，都由同一处恢复旧端口和旧凭据；不重新应用测速前的旧快照。
            let mut stale = false;
            let result = self.edit_nodes_saved(|next| {
                if !round.fresh(self, next) {
                    stale = true;
                    return Err("线路配置已变更，请重新打开编辑器".into());
                }
                for change in &fixed {
                    change.apply_port(next)?;
                }
                Ok(())
            });
            match result {
                Ok(()) => applied.extend(fixed.into_iter().map(|c| c.key.clone())),
                Err(error) if !stale => self
                    .store
                    .log(format!("[智能选路] 未能提交端口切换：{error}")),
                Err(_) => {}
            }
        }
        if !applied.is_empty() {
            self.store.log(format!(
                "[智能选路] 已根据连通性、成功率和抖动调整 {} 条线路",
                applied.len()
            ));
        }
        applied
    }

    async fn smart_round(
        self: &Arc<Self>,
        tick: usize,
        history: &mut HashMap<String, Instant>,
    ) -> bool {
        let (round, all) = {
            let Ok(_guard) = self.lifecycle.try_lock() else {
                return false;
            };
            let system = self.system_endpoint();
            let fixed = Round::fixed_endpoint(self);
            if system.is_none() && fixed.is_none() {
                return false;
            }
            let state = self.store.data.read().unwrap();
            if !(system.is_some() && state.selection.source.starts_with("custom:"))
                && !(fixed.is_some()
                    && state
                        .advanced
                        .ports
                        .values()
                        .any(|p| !p.candidates.is_empty()))
            {
                return false;
            }
            let all = policies(&state, system.is_some(), fixed.is_some());
            if all.is_empty() {
                return false;
            }
            let round = Round {
                system,
                fixed,
                generation: self.generation.load(Ordering::SeqCst),
                signature: Round::signature(&state),
            };
            (round, all)
        };
        let (page, targets) = schedule(&all, tick);
        // 订阅更新或内核重启后放弃旧轮次。内核控制 API 无法证明第二次请求是否
        // 复用连接，因此使用短生命周期的隔离内核；没有智能候选时不会启动它。
        let manager = self.clone();
        let draft = {
            let Ok(_guard) = self.lifecycle.try_lock() else {
                return true;
            };
            let state = self.store.data.read().unwrap();
            if !round.fresh(self, &state) {
                return true;
            }
            probe_state(&state, &targets)
        };
        let Some(draft) = draft else { return true };
        let Ok(Ok(ep)) = tokio::task::spawn_blocking(move || {
            let _guard = manager.lifecycle.lock().unwrap();
            let uplink = manager.uplink.lock().unwrap().clone();
            manager.prepare_probe(&draft, uplink.as_deref())
        })
        .await
        else {
            return true;
        };
        let measured = stream::iter(targets)
            .map(|target| {
                let proxy = ep.proxy(target.probe_id());
                async move {
                    let result = match proxy {
                        Ok(proxy) => {
                            match crate::jobs::probe(proxy, crate::jobs::DEFAULT_TARGET).await {
                                Ok(value) if value.first_ms.is_some() => Ok(Some(value.ms)),
                                Ok(_) => Err("仅首连"),
                                Err(_) => Ok(None),
                            }
                        }
                        Err(_) => Err("测速入口不可用"),
                    };
                    (target, result)
                }
            })
            .buffer_unordered(CONCURRENT)
            .collect::<Vec<_>>()
            .await;
        if !ep.live() {
            return true;
        }
        drop(ep);
        let samples = {
            let Ok(_guard) = self.lifecycle.try_lock() else {
                return true;
            };
            let state = self.store.data.read().unwrap();
            if !round.fresh(self, &state) {
                return true;
            }
            let mut book = self.store.quality.lock().unwrap();
            let mut samples = HashMap::new();
            for (target, result) in measured {
                if let Ok(delay) = result {
                    // 同一节点的端口专用中转与公共路径可能完全不同。专用样本另存，
                    // 避免一个故障的独立中转拖低该出口在系统组内的真实表现。
                    let key = if target.kernel == Kernel::Fixed
                        && target.name.starts_with("scout-")
                        && let Some(via) = state
                            .advanced
                            .ports
                            .get(&target.id)
                            .and_then(|r| r.via.as_ref())
                    {
                        format!("via:{}:{via}", target.id)
                    } else {
                        target.id.clone()
                    };
                    book.record(&key, delay);
                    samples.insert(target, book.summary(&key));
                }
            }
            samples
        };
        history.retain(|_, at| at.elapsed() < HOLD);
        let changes = page
            .into_iter()
            .filter_map(|p| {
                let elapsed = history.get(&p.key).map(Instant::elapsed).unwrap_or(HOLD);
                choose(p, &samples, elapsed).map(|t| Change {
                    kernel: p.kernel,
                    id: p.id.clone(),
                    key: p.key.clone(),
                    next: t.id.clone(),
                })
            })
            .collect::<Vec<_>>();
        if !changes.is_empty() {
            let manager = self.clone();
            if let Ok(applied) =
                tokio::task::spawn_blocking(move || manager.apply_smart(round, changes)).await
            {
                for key in applied {
                    history.insert(key, Instant::now());
                }
            }
        }
        true
    }

    pub(crate) async fn watch_smart(self: Arc<Self>) {
        let mut history = HashMap::new();
        let mut tick = 0usize;
        let mut wait = Duration::from_secs(6);
        loop {
            tokio::time::sleep(wait).await;
            if self.smart_round(tick, &mut history).await {
                tick = tick.wrapping_add(1);
                wait = INTERVAL;
            } else {
                // 没有智能组时只做轻量的本机检查，不产生任何对外流量。
                wait = Duration::from_secs(6);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn record(mean: u64, jitter: f64, rate: f64) -> Summary {
        Summary {
            samples: 6,
            mean_ms: Some(mean as f64),
            last_ms: Some(mean),
            jitter_ms: Some(jitter),
            success_rate: Some(rate),
            ..Default::default()
        }
    }
    fn group(n: usize, size: usize) -> Policy {
        Policy {
            key: n.to_string(),
            id: n.to_string(),
            kernel: Kernel::System,
            current: Some(Target::new(Kernel::System, &format!("{n}:active"))),
            candidates: (0..size)
                .map(|i| Target::new(Kernel::System, &format!("{n}:{i}")))
                .collect(),
        }
    }

    #[test]
    fn switch_requires_stable_success_and_real_improvement() {
        let p = group(0, 3);
        let a = p.current.clone().unwrap();
        let b = p.candidates[0].clone();
        let c = p.candidates[1].clone();
        let d = p.candidates[2].clone();
        let mut samples = HashMap::from([
            (a.clone(), record(180, 6., 1.)),
            (b.clone(), record(170, 2., 1.)),
            (c.clone(), record(20, 2., 0.8)),
            (d.clone(), record(50, 120., 1.)),
        ]);
        assert!(choose(&p, &samples, HOLD).is_none());
        samples.insert(b.clone(), record(75, 2., 1.));
        assert_eq!(choose(&p, &samples, HOLD), Some(&b));
        assert!(choose(&p, &samples, HOLD - Duration::from_secs(1)).is_none());
        samples.get_mut(&b).unwrap().samples = 1;
        assert!(choose(&p, &samples, HOLD).is_none());
        samples.insert(
            a.clone(),
            Summary {
                samples: 3,
                streak: 1,
                ..Default::default()
            },
        );
        assert!(choose(&p, &samples, HOLD).is_none());
        samples.get_mut(&a).unwrap().streak = 2;
        assert_eq!(choose(&p, &samples, Duration::ZERO), Some(&b));
        for sample in samples.values_mut() {
            sample.last_ms = None;
        }
        assert!(choose(&p, &samples, HOLD).is_none());
        samples.remove(&a);
        samples.insert(c, record(60, 3., 1.));
        assert!(choose(&p, &samples, HOLD).is_none());
    }

    #[test]
    fn bounded_rotation_covers_large_overlapping_lists() {
        let groups = (0..25).map(|n| group(n, 45)).collect::<Vec<_>>();
        let mut seen = HashSet::new();
        for tick in 0..80 {
            let (_, targets) = schedule(&groups, tick);
            assert!(targets.len() <= BUDGET);
            seen.extend(targets);
        }
        assert_eq!(seen.len(), 25 * 46);
    }
    #[test]
    fn independent_and_shared_paths_stay_distinct_in_one_round() {
        let mut state=AppState{nodes:crate::parser::parse_import("proxies: [{name: A,type: http,server: 127.0.0.1,port: 1},{name: B,type: http,server: 127.0.0.1,port: 2},{name: C,type: http,server: 127.0.0.1,port: 3}]", None).unwrap(),..Default::default()};
        let id = state.nodes[0].id.clone();
        let relay = state.nodes[1].id.clone();
        let private = state.nodes[2].id.clone();
        state.advanced.links.insert(id.clone(), relay.clone());
        state.advanced.ports.entry(id.clone()).or_default().via = Some(private.clone());
        let shared = Target::new(Kernel::System, &id);
        let dedicated = Target {
            kernel: Kernel::Fixed,
            name: advanced::scout(&state.nodes[0]),
            id,
        };
        let targets = HashSet::from([shared.clone(), dedicated.clone()]);
        let draft = probe_state(&state, &targets).unwrap();
        assert_eq!(draft.advanced.links[shared.probe_id()], relay);
        assert_eq!(draft.advanced.links[dedicated.probe_id()], private);
        assert_eq!(draft.nodes.len(), 4);
        assert!(Catalog::new(&draft).config(&draft, 0).is_ok());
    }

    #[test]
    fn no_automatic_selection_without_explicit_candidates() {
        let mut s=AppState{nodes:crate::parser::parse_import("proxies: [{name: A,type: http,server: 127.0.0.1,port: 1},{name: B,type: http,server: 127.0.0.1,port: 2}]",None).unwrap(),running:true,..Default::default()};
        s.nodes[0].enabled = true;
        let id = s.nodes[0].id.clone();
        assert!(policies(&s, true, true).is_empty());
        s.advanced.ports.entry(id.clone()).or_default().via = Some(s.nodes[1].id.clone());
        assert!(policies(&s, true, true).is_empty());
        s.advanced
            .ports
            .get_mut(&id)
            .unwrap()
            .candidates
            .push(s.nodes[1].id.clone());
        assert_eq!(policies(&s, true, true).len(), 1);
        assert!(policies(&s, true, false).is_empty());
        s.running = false;
        assert!(policies(&s, true, true).is_empty());
    }

    #[cfg(all(
        any(windows, all(target_os = "macos", target_arch = "aarch64")),
        not(feature = "signed-helpers")
    ))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn live_selector_and_fixed_change_stay_on_existing_ports() {
        let root = std::env::temp_dir().join(crate::state::new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let manager = CoreManager::new(store.clone());
        let mut s=AppState{nodes:crate::parser::parse_import("proxies: [{name: A,type: http,server: 127.0.0.1,port: 1},{name: B,type: http,server: 127.0.0.1,port: 2}]",None).unwrap(),..Default::default()};
        let id = s.nodes[0].id.clone();
        let candidate = s.nodes[1].id.clone();
        let (port, held) = crate::core::reserve_test_port();
        s.nodes[0].enabled = true;
        s.nodes[0].local_port = port;
        s.advanced
            .ports
            .entry(id.clone())
            .or_default()
            .candidates
            .push(candidate.clone());
        *store.data.write().unwrap() = s.clone();
        let ep = manager.probe_endpoint(s, "manual").unwrap().control();
        select(&ep, "default", &candidate).await.unwrap();
        let data = advanced::control(&ep, reqwest::Method::GET, &alias("default"))
            .unwrap()
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(data["now"], alias(&candidate));
        drop(held);
        manager.start().unwrap();
        let capture = || Round {
            system: None,
            fixed: Round::fixed_endpoint(&manager),
            generation: manager.generation.load(Ordering::SeqCst),
            signature: Round::signature(&store.snapshot()),
        };
        let stale = capture();
        let fresh = capture();
        let change = Change {
            kernel: Kernel::Fixed,
            id: id.clone(),
            next: candidate.clone(),
            key: "fixed".into(),
        };
        let cores = manager.clone();
        tokio::task::spawn_blocking(move || {
            assert_eq!(cores.apply_smart(fresh, vec![change.clone()]), ["fixed"]);
            assert!(cores.apply_smart(stale, vec![change]).is_empty());
        })
        .await
        .unwrap();
        let updated = store.snapshot();
        assert_eq!(manager.listening_port(&id), Some(port));
        assert_eq!(
            advanced::port_exit(&updated, &updated.nodes[0]).id,
            candidate
        );
        let config = manager.fixed.lock().unwrap().config.clone();
        assert!(
            config["proxies"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["name"] == format!("ps-{port}") && n["port"] == 2)
        );
        manager.stop().unwrap();
        manager.probes.lock().unwrap().take();
        let _ = fs::remove_dir_all(root);
    }
}

#[cfg(all(
    test,
    any(windows, all(target_os = "macos", target_arch = "aarch64")),
    not(feature = "signed-helpers")
))]
#[path = "smart_live_tests.rs"]
mod live_tests;
