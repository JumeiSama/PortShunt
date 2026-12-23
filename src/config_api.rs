//! 刷新分“获取与模拟”和“原样提交”两步。等待确认期间不持有刷新锁，也不覆盖
//! 任何正在使用的订阅。确认时只使用已经检查过的候选配置，不能重新下载另一份内容。
use super::*;
use crate::{
    profile::{Catalog, Profile, Quota},
    profile_history::{self as history, Reason, Staged},
    profile_patch::node_label,
};
use std::{
    collections::{HashMap, VecDeque},
    time::Instant,
};

const TTL: Duration = Duration::from_secs(300);
#[path = "profile_impact.rs"]
mod impact;

const CONFLICT: &str = "预览后订阅、端口、线路或网络设置已变化，请重新预览";
const EXPIRED: &str = "预览已失效或已处理，请重新预览";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rollback {
    record: String,
    revision: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Review {
    id: String,
    action: String,
    token: Option<String>,
    revision: Option<String>,
}

struct Pending {
    token: String,
    started: Instant,
    candidate: Candidate,
}

#[derive(Default)]
pub(crate) struct Reviews(VecDeque<Pending>);
impl Reviews {
    pub(crate) fn discard(&mut self, id: &str) {
        self.0.retain(|v| v.candidate.id != id);
    }
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
    fn insert(&mut self, token: String, candidate: Candidate) {
        self.discard(&candidate.id);
        // 每份候选可能包含几万条规则和节点凭据。同一来源只保留最后一次，
        // 不同窗口至多同时查看三份，避免反复预览导致内存无界增长。
        while self.0.len() >= 3 {
            self.0.pop_front();
        }
        self.0.push_back(Pending {
            token,
            candidate,
            started: Instant::now(),
        });
    }
    fn take(&mut self, id: &str, token: &str) -> Result<Candidate, String> {
        self.0.retain(|v| v.started.elapsed() < TTL);
        let index = self
            .0
            .iter()
            .position(|v| v.candidate.id == id && v.token == token)
            .ok_or(EXPIRED)?;
        self.0
            .remove(index)
            .map(|v| v.candidate)
            .ok_or_else(|| EXPIRED.into())
    }
}

fn authorized(headers: &axum::http::HeaderMap) -> Result<(), ApiError> {
    if headers
        .get("x-portshunt-editor")
        .is_none_or(|h| h != document_key())
    {
        return Err(ApiError::bad_request("请从应用窗口编辑订阅"));
    }
    Ok(())
}

/// 旧版无预览的脚本仍可正常刷新。涉及查看差异、读取历史或回滚的新增请求
/// 一律校验当前桌面实例的编辑令牌，不能凭已知的订阅 ID 读取历史。
pub(super) async fn request(
    state: State<AppContext>,
    headers: axum::http::HeaderMap,
    body: Json<SubscriptionRequest>,
) -> Result<Json<Value>, ApiError> {
    if body.preview || body.rollback.is_some() {
        authorized(&headers)?;
    }
    refresh_subscription(state, body).await
}

pub(super) async fn review(
    State(context): State<AppContext>,
    headers: axum::http::HeaderMap,
    Json(req): Json<Review>,
) -> Result<Json<Value>, ApiError> {
    authorized(&headers)?;
    let _refresh = context.cores.refreshing.lock().await;
    if req.action == "clear" {
        let _history = context.store.history_writes.lock().unwrap();
        let id = req.id;
        context
            .cores
            .edit_nodes_saved(|state| {
                let sub = state
                    .subscriptions
                    .iter_mut()
                    .find(|s| s.id == id)
                    .ok_or("订阅已删除")?;
                if req.revision.as_deref() != Some(&revision(sub)) {
                    return Err(CONFLICT.into());
                }
                sub.profile.history.clear();
                Ok(())
            })
            .map_err(ApiError::bad_request)?;
        context.store.reviews.lock().unwrap().discard(&id);
        history::clear(context.store.directory(), &id).map_err(ApiError::internal)?;
        return Ok(Json(json!({"cleared":true})));
    }
    if !matches!(req.action.as_str(), "cancel" | "apply") {
        return Err(ApiError::bad_request("未知的预览操作"));
    }
    let token = req.token.ok_or_else(|| ApiError::bad_request(EXPIRED))?;
    // 取走后令牌立即失效。双击确认、取消后重放或跨来源使用都不能再提交。
    let candidate = context.store.reviews.lock().unwrap().take(&req.id, &token);
    if req.action == "cancel" {
        return Ok(Json(json!({"cancelled":true})));
    }
    let candidate = candidate.map_err(ApiError::bad_request)?;
    candidate.commit(context.clone()).await
}

fn previous(state: &AppState, id: &str) -> Vec<ProxyNode> {
    state
        .nodes
        .iter()
        .filter(|n| n.subscription_id.as_deref() == Some(id))
        .cloned()
        .collect()
}
/// 只比较会改变本次提交结果的字段。测速、收藏、备注随时可变，
/// 使用最新状态中的值；不因用户在弹窗中停留而覆盖其间发生的无关编辑。
fn signature(state: &AppState, id: &str) -> Result<String, String> {
    let sub = state
        .subscriptions
        .iter()
        .find(|s| s.id == id)
        .ok_or("订阅已删除")?;
    // 配置代理链后，没有独立端口的中转也可能影响别的订阅。候选切换、端口重绑、
    // 更新动态组条件都会改变用户确认的影响范围。无高级配置时仍只比较本订阅。
    let plans = &state.advanced;
    let linked = !plans.links.is_empty() || !plans.ports.is_empty() || !plans.profiles.is_empty();
    let bindings = state
        .nodes
        .iter()
        .filter(|n| linked || n.subscription_id.as_deref() == Some(id))
        .map(|n| {
            (
                &n.id,
                &n.subscription_id,
                &n.name,
                &n.protocol,
                &n.server,
                n.remote_port,
                n.local_port,
                n.enabled,
                &n.proxy,
            )
        })
        .collect::<Vec<_>>();
    let bytes = serde_json::to_vec(&(
        sub,
        bindings,
        plans,
        state.selection.choices.get(id),
        linked.then_some(&state.selection.choices),
        &state.databases,
        &state.settings.rules,
        &state.settings.network,
    ))
    .map_err(|_| "无法检查订阅版本")?;
    Ok(resources::hash(&bytes))
}

pub(super) struct Candidate {
    id: String,
    expected: String,
    reason: Reason,
    pub(super) fresh: Vec<ProxyNode>,
    pub(super) profile: Profile,
    pub(super) db: resources::Databases,
    pub(super) quota: Quota,
    pub(super) replacement: Option<(String, DownloadRoute)>,
    pub(super) name: Option<String>,
    pub(super) update_time: bool,
    pub(super) stale: usize,
}
impl Candidate {
    pub(super) fn new(
        state: &AppState,
        old: &Subscription,
        reason: Reason,
    ) -> Result<Self, ApiError> {
        Ok(Self {
            id: old.id.clone(),
            expected: signature(state, &old.id).map_err(ApiError::bad_request)?,
            reason,
            fresh: vec![],
            profile: Profile::default(),
            db: resources::Databases::new(),
            quota: old.quota.clone(),
            replacement: None,
            name: None,
            update_time: false,
            stale: 0,
        })
    }

    fn check(&self, state: &AppState) -> Result<(), String> {
        if signature(state, &self.id)? != self.expected {
            return Err(CONFLICT.into());
        }
        Ok(())
    }

    /// 预演与提交共用此函数，同名节点更换身份时两条路径都会阻断原端口。
    /// 从确认时的当前状态克隆，旧版本的选择、备注、端口号均不参与匹配。
    fn apply(&self, state: &mut AppState) -> Result<usize, String> {
        self.check(state)?;
        let id = &self.id;
        let mut fresh = self.fresh.clone();
        for n in &mut fresh {
            if n.subscription_id.as_ref() != Some(id) {
                return Err("节点与订阅来源不符".into());
            }
            n.enabled = false;
            n.local_port = 0;
        }
        let lost = bindings::reconcile(previous(state, id), &mut fresh);
        let sub = state
            .subscriptions
            .iter_mut()
            .find(|s| s.id == *id)
            .ok_or("订阅已删除")?;
        let mut protected = 0;
        for old in lost.into_iter().filter(|n| n.enabled && n.local_port != 0) {
            protected += 1;
            state.ports.entry(old.local_port).or_default().missing =
                Some(format!("{} · {}", sub.name, old.name));
        }
        state
            .nodes
            .retain(|n| n.subscription_id.as_ref() != Some(id));
        sub.node_ids = fresh.iter().map(|n| n.id.clone()).collect();
        state.nodes.extend(fresh);
        state.databases = self.db.clone();
        if let Some((url, route)) = &self.replacement {
            sub.url = url.clone();
            sub.download_route = *route;
        }
        if let Some(name) = &self.name {
            sub.name = name.trim().to_owned()
        }
        sub.profile = self.profile.clone();
        sub.quota = self.quota.clone();
        if self.update_time {
            sub.updated_at = Some(chrono_now())
        }
        // 预演同样清理已失效的主节点策略，反向引用仍然保留并拒绝转发；
        // 与正式写入时 edit_nodes_inner 的清理一致，便于准确列出受影响的候选与中转。
        crate::advanced::prune(state);
        Catalog::check_overrides(state, id)?;
        crate::profile::validate_edit(state, id)?;
        Ok(protected)
    }

    pub(super) async fn rollback(
        mut self,
        ctx: &AppContext,
        old: Subscription,
        rollback: Rollback,
    ) -> Result<Self, ApiError> {
        if rollback.revision != revision(&old) {
            return Err(ApiError::bad_request(CONFLICT));
        }
        let store = ctx.store.clone();
        let held = !old.url.is_empty() || old.profile.assets.iter().any(|a| a.kind == "http");
        let remote = !old.url.is_empty();
        let snapshot = tokio::task::spawn_blocking(move || {
            history::load(store.directory(), &old, &rollback.record)
        })
        .await
        .map_err(|_| ApiError::internal("读取历史中断"))?
        .map_err(ApiError::bad_request)?;
        self.fresh = snapshot.nodes;
        self.profile = snapshot.profile;
        self.profile.rollback_hold = held || self.profile.assets.iter().any(|a| a.kind == "http");
        self.profile.local_file = remote && self.profile.local_file;
        self.db = ctx.store.snapshot().databases;
        Ok(self)
    }

    pub(super) async fn submit(
        self,
        ctx: AppContext,
        preview: bool,
        validate: bool,
    ) -> Result<Json<Value>, ApiError> {
        let missing = resources::missing_geo(&self.profile, &self.db);
        let manager = ctx.cores.clone();
        // 生成差异也使用经过身份匹配和路由验证的结果。内核 -t 在临时目录中运行，
        // 不开启监听，不切换系统代理。缺地理库时允许保存已有的离线编辑。
        let (candidate, details) = tokio::task::spawn_blocking(move || {
            let mut trial = manager.store.snapshot();
            // 仅生成预览时需要保留原始路由图。定时更新和日常编辑无需复制所有来源。
            let before = preview.then(|| trial.clone());
            let protected = self.apply(&mut trial)?;
            let diff = before
                .as_ref()
                .map(|s| diff(s, &trial, &self, protected))
                .transpose()?;
            drop(before);
            if validate && missing.is_empty() {
                manager.validate_snapshot(trial, self.id.clone())?;
            }
            Ok::<_, String>((self, diff))
        })
        .await
        .map_err(|_| ApiError::internal("订阅校验中断"))?
        .map_err(ApiError::bad_request)?;
        let Some(mut review) = details else {
            return candidate.commit(ctx).await;
        };
        let token = new_id();
        review["token"] = json!(&token);
        review["expiresIn"] = json!(TTL.as_secs());
        ctx.store
            .reviews
            .lock()
            .unwrap()
            .insert(token.clone(), candidate);
        // 不持有 AppContext，关闭窗口退出时无需等待五分钟。过期令牌即使尚未
        // 被定时器清除，也会在 take 中按单调时钟独立检查。
        let weak = Arc::downgrade(&ctx.store);
        tokio::spawn(async move {
            tokio::time::sleep(TTL).await;
            if let Some(store) = weak.upgrade() {
                store.reviews.lock().unwrap().0.retain(|v| v.token != token);
            }
        });
        Ok(Json(review))
    }

    async fn commit(self, ctx: AppContext) -> Result<Json<Value>, ApiError> {
        tokio::task::spawn_blocking(move || self.commit_locked(&ctx))
            .await
            .map_err(|_| ApiError::internal("应用订阅中断"))?
            .map_err(ApiError::bad_request)
    }
    fn commit_locked(mut self, ctx: &AppContext) -> Result<Json<Value>, String> {
        // HTTP 客户端断开会释放外层异步锁，阻塞线程仍可能在工作。另以同步锁
        // 保护历史的创建、索引提交和回收，直到整个事务实际结束。
        let _history = ctx.store.history_writes.lock().unwrap();
        let snapshot = ctx.store.snapshot();
        self.check(&snapshot)?;
        let current = snapshot
            .subscriptions
            .iter()
            .find(|s| s.id == self.id)
            .ok_or("订阅已删除")?;
        let previous = previous(&snapshot, &self.id);
        let changed = history::changed(&current.profile, &self.profile, &previous, &self.fresh);
        let staged = if changed {
            Some(Staged::prepare(
                ctx.store.directory(),
                current,
                previous,
                self.reason.clone(),
            )?)
        } else {
            None
        };
        self.profile.history = staged
            .as_ref()
            .map_or_else(|| current.profile.history.clone(), |v| v.versions.clone());
        drop(snapshot);
        // 加密压缩可能耗时。拿到状态写锁后再核对一次身份，避免期间的删除、
        // 改名或手工重绑被较早的副本悄悄覆盖。
        let protected = ctx.cores.edit_nodes_saved(|s| self.apply(s))?;
        if let Some(saved) = staged {
            saved.finish()
        }
        ctx.store.reviews.lock().unwrap().discard(&self.id);
        if protected > 0 {
            ctx.store.log(format!(
                "[订阅] 更新后已保护 {protected} 个端口，请在多端口代理页重新绑定"
            ))
        }
        Ok::<_, String>(Json(
            json!({"updated":self.fresh.len(),"protected":protected,"stale":self.stale,
                "missingGeo":resources::missing_geo(&self.profile,&self.db),"rollbackHold":self.profile.rollback_hold}),
        ))
    }
}

fn summary(mut names: Vec<String>) -> Value {
    let count = names.len();
    names.truncate(200);
    json!({"count":count,"names":names})
}

fn diff(
    prior: &AppState,
    next: &AppState,
    candidate: &Candidate,
    protected: usize,
) -> Result<Value, String> {
    let previous = prior
        .nodes
        .iter()
        .filter(|n| n.subscription_id.as_ref() == Some(&candidate.id));
    let old = &prior
        .subscriptions
        .iter()
        .find(|s| s.id == candidate.id)
        .ok_or("订阅已删除")?
        .profile;
    let current = next
        .nodes
        .iter()
        .filter(|n| n.subscription_id.as_ref() == Some(&candidate.id))
        .collect::<Vec<_>>();
    let before = previous
        .clone()
        .map(|n| (&n.id, n))
        .collect::<HashMap<_, _>>();
    let after = current
        .iter()
        .map(|&n| (&n.id, n))
        .collect::<HashMap<_, _>>();
    let mut added = vec![];
    let mut removed = vec![];
    let mut changed = vec![];
    let mut touched = std::collections::HashSet::new();
    for node in previous {
        match after.get(&node.id) {
            None => {
                removed.push(node_label(node));
            }
            Some(new) if new.proxy != node.proxy || new.name != node.name => {
                changed.push(node_label(new));
            }
            _ => continue,
        }
        touched.insert(node.id.as_str());
    }
    for node in current {
        if !before.contains_key(&node.id) {
            added.push(node_label(node));
        }
    }
    let impact = impact::compare(prior, next, &candidate.id, touched)?;
    let profile = &candidate.profile;
    let list =
        |from: usize, to: usize, changed: bool| json!({"before":from,"after":to,"changed":changed});
    let changed_groups =
        serde_json::to_vec(&old.groups).ok() != serde_json::to_vec(&profile.groups).ok();
    let assets = |p: &Profile| {
        p.assets
            .iter()
            .map(|v| (&v.name, &v.category, &v.sha))
            .map(|v| serde_json::to_string(&v).unwrap_or_default())
            .collect::<Vec<_>>()
    };
    Ok(
        json!({"reason":candidate.reason,"added":summary(added),"removed":summary(removed),"changed":summary(changed),
        "ports":impact.ports,"chains":summary(impact.chains),"customGroups":summary(impact.custom_groups),
        "needsSelection":summary(impact.needs_selection),"interrupted":impact.interrupted,
        "protected":protected,"total":candidate.fresh.len(),"stale":candidate.stale,
        "rules":list(old.rules.len()+old.overrides.len(),profile.rules.len()+profile.overrides.len(),old.rules!=profile.rules||old.overrides!=profile.overrides),
        "groups":list(old.groups.len(),profile.groups.len(),changed_groups),
        "assets":list(old.assets.len(),profile.assets.len(),assets(old)!=assets(profile)),
        "networkChanged":old.network_patch!=profile.network_patch,"rollbackHold":profile.rollback_hold,
        "missingGeo":resources::missing_geo(profile,&candidate.db)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicUsize, Ordering},
    };

    const OLD: &str = "proxies:\n - {name: Account, type: http, server: localhost, port: 8080, username: original, password: secret-old}\n - {name: Kept, type: http, server: localhost, port: 8081, username: owner, password: secret-one}\nrules: ['MATCH,DIRECT']";
    const NEW: &str = "proxies:\n - {name: Account, type: http, server: localhost, port: 8080, username: unrelated, password: secret-new}\n - {name: Kept, type: http, server: localhost, port: 8081, username: owner, password: secret-two}\nrules: ['MATCH,REJECT']";

    fn headers() -> axum::http::HeaderMap {
        let mut h = axum::http::HeaderMap::new();
        h.insert("x-portshunt-editor", document_key().parse().unwrap());
        h
    }
    async fn fixture() -> (AppContext, String) {
        let dir = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(dir.join("state.json"));
        let context = AppContext {
            cores: CoreManager::new(store.clone()),
            store,
        };
        let id = add_subscription(
            State(context.clone()),
            Json(SubscriptionRequest {
                text: Some(OLD.into()),
                ..Default::default()
            }),
        )
        .await
        .unwrap()
        .0["id"]
            .as_str()
            .unwrap()
            .to_owned();
        {
            let mut s = context.store.data.write().unwrap();
            for (index, n) in s.nodes.iter_mut().enumerate() {
                n.enabled = true;
                n.local_port = 20100 + index as u16;
            }
            s.ports.entry(20100).or_default().note = "browser".into();
        }
        (context, id)
    }
    async fn post(ctx: &AppContext, body: Value) -> Result<Value, ApiError> {
        request(
            State(ctx.clone()),
            headers(),
            Json(serde_json::from_value(body).unwrap()),
        )
        .await
        .map(|v| v.0)
    }
    async fn respond(
        ctx: &AppContext,
        id: &str,
        preview: &Value,
        action: &str,
    ) -> Result<Value, ApiError> {
        review(
            State(ctx.clone()),
            headers(),
            Json(Review {
                id: id.into(),
                action: action.into(),
                token: Some(preview["token"].as_str().unwrap().to_owned()),
                revision: None,
            }),
        )
        .await
        .map(|v| v.0)
    }
    async fn versions(ctx: &AppContext, id: &str) -> Value {
        document(
            State(ctx.clone()),
            headers(),
            Json(DocumentRequest {
                id: id.into(),
                section: "history".into(),
                revision: None,
            }),
        )
        .await
        .unwrap()
        .0
    }

    #[tokio::test]
    async fn review_follows_cross_source_routes_candidates_and_manual_selections() {
        use crate::advanced::{PortRoute, port_blocked};
        use crate::profile::alias;
        let (ctx, id) = fixture().await;
        let (first, second) = {
            let mut s = ctx.store.data.write().unwrap();
            let first = s.nodes[0].id.clone();
            let second = s.nodes[1].id.clone();
            // 这几条线路从另一来源借用未必有本地端口的上游。保留一条用独立前置
            // 遮蔽共享链的线路，确认只标记真实经过旧账号的端口。
            for (key, port) in [
                ("chain", 20102),
                ("active", 20103),
                ("standby", 20104),
                ("rotated", 20105),
                ("override", 20106),
                ("mid", 0),
                ("unused", 0),
            ] {
                let mut node = parse_import(
                    &format!(
                        "proxies: [{{name: {key}, type: http, server: 127.0.0.1, port: 8888}}]"
                    ),
                    None,
                )
                .unwrap()
                .remove(0);
                node.id = key.into();
                node.local_port = port;
                node.enabled = port != 0;
                s.nodes.push(node);
            }
            s.advanced.links.insert("mid".into(), first.clone());
            s.advanced.links.insert("chain".into(), "mid".into());
            s.advanced.links.insert("override".into(), first.clone());
            s.advanced.ports.insert(
                "active".into(),
                PortRoute {
                    candidates: vec![first.clone(), second.clone()],
                    selected: Some(first.clone()),
                    ..Default::default()
                },
            );
            s.advanced.ports.insert(
                "standby".into(),
                PortRoute {
                    candidates: vec![first.clone()],
                    ..Default::default()
                },
            );
            s.advanced.ports.insert(
                "rotated".into(),
                PortRoute {
                    via: Some(second.clone()),
                    ..Default::default()
                },
            );
            s.advanced.ports.insert(
                "override".into(),
                PortRoute {
                    via: Some("unused".into()),
                    ..Default::default()
                },
            );
            let profile = json!({
                "id":"custom:work","name":"Office","groups":[
                    {"id":"group:dyn","name":"Dynamic","kind":"select","sources":[id]},
                    {"id":"group:shared","name":"Shared","kind":"select","members":["chain"]},
                    {"id":"group:parent","name":"Nested","kind":"select","members":["group:shared"]}]
            });
            s.advanced
                .profiles
                .push(serde_json::from_value(profile).unwrap());
            // 模拟旧状态文件中另一份已不可用的配置。它不应影响正常订阅的预览。
            let invalid = json!({"id":"custom:broken","name":"Invalid","groups":[]});
            s.advanced
                .profiles
                .push(serde_json::from_value(invalid).unwrap());
            s.selection.source = "custom:work".into();
            s.selection
                .choices
                .entry("custom:work".into())
                .or_default()
                .insert("group:dyn".into(), first.clone());
            s.selection
                .choices
                .entry(id.clone())
                .or_default()
                .insert("default".into(), first.clone());
            (first, second)
        };
        let read = |source: &str, section: &str| {
            document(
                State(ctx.clone()),
                headers(),
                Json(DocumentRequest {
                    id: source.to_string(),
                    section: section.to_string(),
                    revision: None,
                }),
            )
        };
        let compiled = read("custom:work", "effective").await.unwrap().0;
        assert_eq!(compiled["labels"][alias("mid")], "mid");
        assert_eq!(compiled["labels"][alias("chain")], "chain");
        assert!(compiled["labels"].get(alias("unused")).is_none());
        assert!(compiled["text"].as_str().unwrap().contains("dialer-proxy"));
        assert!(read("custom:work", "file").await.is_err());
        assert!(read("manual", "effective").await.is_ok());
        assert!(read("manual", "network").await.is_err());
        let rev = revision(&ctx.store.snapshot().subscriptions[0]);
        let req =
            json!({"id":id,"preview":true,"edit":{"section":"file","revision":rev,"text":NEW}});
        let review = post(&ctx, req.clone()).await.unwrap();
        let statuses = review["ports"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["port"].as_u64().unwrap(),
                    row["status"].as_str().unwrap(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            statuses,
            vec![
                (20100, "blocked"),
                (20101, "updated"),
                (20102, "interrupted"),
                (20103, "interrupted"),
                (20104, "standby"),
                (20105, "route")
            ]
        );
        assert_eq!(review["interrupted"], 2);
        assert_eq!(review["chains"]["count"], 3);
        assert_eq!(review["customGroups"]["count"], 3);
        assert_eq!(review["customGroups"]["names"][2], "Office · Nested");
        assert_eq!(review["needsSelection"]["count"], 2);
        for secret in [
            "secret-",
            "original",
            "127.0.0.1",
            "localhost",
            &first,
            &second,
        ] {
            assert!(!review.to_string().contains(secret));
        }
        // 即使后台切换没有更新编辑版本号，实际候选也必须纳入确认时的签名。
        let change = |target: &str| {
            ctx.store
                .data
                .write()
                .unwrap()
                .advanced
                .ports
                .get_mut("active")
                .unwrap()
                .selected = Some(target.into())
        };
        change(&second);
        assert!(respond(&ctx, &id, &review, "apply").await.is_err());
        change(&first);
        let review = post(&ctx, req).await.unwrap();
        respond(&ctx, &id, &review, "apply").await.unwrap();
        let assert_safe = || {
            let mut current = ctx.store.snapshot();
            for (node, blocked) in [
                ("chain", true),
                ("active", true),
                ("standby", false),
                ("override", false),
            ] {
                let owner = current.nodes.iter().find(|n| n.id == node).unwrap();
                assert_eq!(port_blocked(&current, owner), blocked);
            }
            assert_eq!(Catalog::new(&current).groups[1].selected, "REJECT");
            current.selection.source = id.clone();
            assert_eq!(Catalog::new(&current).groups[0].selected, "REJECT");
            assert!(!current.nodes.iter().any(|n| n.id == first));
        };
        assert_safe();
        let history = versions(&ctx, &id).await;
        let restore = json!({
            "id":id, "preview":true,
            "rollback":{"record":history["versions"][0]["id"],"revision":history["revision"]}
        });
        let rollback = post(&ctx, restore).await.unwrap();
        assert_eq!(rollback["interrupted"], 0);
        respond(&ctx, &id, &rollback, "apply").await.unwrap();
        // 旧账号回归也不凭曾经使用的 ID 复活链路、候选或手选。用户必须重新确认。
        assert_safe();
        assert_eq!(
            ctx.cores.validate_profile("custom:work".into()).unwrap(),
            Catalog::new(&ctx.store.snapshot()).skipped
        );
        fs::remove_dir_all(ctx.store.directory()).unwrap();
    }

    #[tokio::test]
    async fn confirmed_preview_is_single_use_preserves_live_changes_and_rolls_back_offline() {
        let (ctx, id) = fixture().await;
        let count = Arc::new(AtomicUsize::new(0));
        let calls = count.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new().route(
                    "/feed",
                    get(move || async move {
                        calls.fetch_add(1, Ordering::Relaxed);
                        NEW
                    }),
                ),
            )
            .await
            .unwrap();
        });
        ctx.store.data.write().unwrap().subscriptions[0].url =
            format!("http://{addr}/feed?token=HIDDEN");
        ctx.store.save().unwrap();
        let request_body = json!({"id":id,"preview":true});
        let original = ctx.store.snapshot();
        assert!(
            request(
                State(ctx.clone()),
                Default::default(),
                Json(serde_json::from_value(request_body.clone()).unwrap())
            )
            .await
            .is_err()
        );
        assert_eq!(count.load(Ordering::Relaxed), 0);
        let preview = post(&ctx, request_body.clone()).await.unwrap();
        assert_eq!(preview["added"]["count"], 1);
        assert_eq!(preview["removed"]["count"], 1);
        assert_eq!(preview["changed"]["count"], 1);
        assert_eq!(preview["rules"]["changed"], true);
        assert_eq!(preview["ports"][0]["status"], "blocked");
        assert_eq!(preview["ports"][1]["status"], "updated");
        for field in ["secret-", "original", "unrelated", "HIDDEN", "localhost"] {
            assert!(!preview.to_string().contains(field), "{field}");
        }
        assert!(respond(&ctx, "other", &preview, "apply").await.is_err());
        respond(&ctx, &id, &preview, "cancel").await.unwrap();
        assert!(respond(&ctx, &id, &preview, "apply").await.is_err());
        assert_eq!(
            serde_json::to_value(ctx.store.snapshot()).unwrap(),
            serde_json::to_value(original.clone()).unwrap()
        );
        let preview = post(&ctx, request_body.clone()).await.unwrap();
        ctx.store.data.write().unwrap().nodes[0].local_port = 20133;
        assert!(
            respond(&ctx, &id, &preview, "apply")
                .await
                .unwrap_err()
                .message
                .contains("重新预览")
        );
        assert!(
            versions(&ctx, &id).await["versions"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        ctx.store.data.write().unwrap().nodes[0].local_port = 20100;
        let preview = post(&ctx, request_body).await.unwrap();
        server.abort();
        ctx.store.data.write().unwrap().nodes[1].favorite = true;
        let result = respond(&ctx, &id, &preview, "apply").await.unwrap();
        assert_eq!(result["protected"], 1);
        assert_eq!(count.load(Ordering::Relaxed), 3);
        assert!(respond(&ctx, &id, &preview, "apply").await.is_err());
        let state = ctx.store.snapshot();
        assert_eq!(state.blocked(), vec![20100]);
        assert_eq!(state.ports[&20100].note, "browser");
        assert_eq!(state.nodes[1].id, original.nodes[1].id);
        assert_eq!(state.nodes[1].local_port, 20101);
        assert!(state.nodes[1].favorite);
        assert!(!state.nodes[0].enabled);
        let history = versions(&ctx, &id).await;
        assert!(!history.to_string().contains("secret-"));
        assert_eq!(history["versions"][0]["reason"], "refresh");
        let restore = json!({"id":id,"preview":true,"rollback":{"record":history["versions"][0]["id"],"revision":history["revision"]}});
        let preview = post(&ctx, restore).await.unwrap();
        assert_eq!(preview["rollbackHold"], true);
        respond(&ctx, &id, &preview, "apply").await.unwrap();
        let state = StateStore::from_file(ctx.store.directory().join("state.json")).snapshot();
        assert_eq!(state.subscriptions[0].profile.history.len(), 2);
        assert_eq!(state.subscriptions[0].profile.rules, vec!["MATCH,DIRECT"]);
        assert_eq!(state.nodes[0].proxy["password"], "secret-old");
        assert!(state.subscriptions[0].profile.rollback_hold);
        assert_eq!(state.blocked(), vec![20100]);
        assert!(!state.nodes[0].enabled);
        assert_ne!(state.nodes[0].id, original.nodes[0].id);
        assert_eq!(state.nodes[1].local_port, 20101);
        assert_eq!(state.nodes[1].id, original.nodes[1].id);
        let held = post(&ctx, json!({"id":id,"scheduled":true}))
            .await
            .unwrap_err();
        assert!(held.message.contains("已暂停"));
        let history = versions(&ctx, &id).await;
        let _ = review(
            State(ctx.clone()),
            headers(),
            Json(Review {
                id: id.clone(),
                action: "clear".into(),
                token: None,
                revision: Some(history["revision"].as_str().unwrap().to_owned()),
            }),
        )
        .await
        .unwrap();
        assert_eq!(versions(&ctx, &id).await["versions"], json!([]));
        fs::remove_dir_all(ctx.store.directory()).unwrap();
    }

    #[tokio::test]
    async fn scheduled_refresh_replays_incremental_edits_and_failed_persistence_cannot_partially_commit()
     {
        let (ctx, id) = fixture().await;
        let original = ctx.store.snapshot();
        let revision = revision(&original.subscriptions[0]);
        let body = json!({"id":id,"edit":{"section":"rules","revision":revision,"text":"DOMAIN,head.test,DIRECT\nMATCH,DIRECT","incremental":true,"edges":[1,0]}});
        post(&ctx, body).await.unwrap();
        let s = ctx.store.snapshot();
        let mut candidate = Candidate::new(&s, &s.subscriptions[0], Reason::Scheduled).unwrap();
        let raw = NEW.replace(
            "['MATCH,REJECT']",
            "['DOMAIN,fresh.test,DIRECT','MATCH,REJECT']",
        );
        let (nodes, profile, db) = resources::Import {
            root: ctx.store.directory(),
            id: &id,
            state: &s,
            files: &Default::default(),
            force: false,
            target: None,
        }
        .edit(&raw)
        .await
        .unwrap();
        assert_eq!(
            profile.rules,
            [
                "DOMAIN,head.test,DIRECT",
                "DOMAIN,fresh.test,DIRECT",
                "MATCH,REJECT"
            ]
        );
        candidate.profile = profile;
        candidate.fresh = nodes;
        candidate.db = db;
        let root = ctx.store.directory();
        let target = root.join("state.json");
        fs::rename(&target, root.join("backup.json")).unwrap();
        fs::create_dir(&target).unwrap();
        assert!(candidate.commit(ctx.clone()).await.is_err());
        assert_eq!(
            serde_json::to_value(ctx.store.snapshot()).unwrap(),
            serde_json::to_value(&s).unwrap()
        );
        assert!(
            !fs::read_dir(root)
                .unwrap()
                .flatten()
                .any(|f| f.path().extension().is_some_and(|ext| ext == "tmp"))
        );
        fs::remove_dir(&target).unwrap();
        fs::rename(root.join("backup.json"), &target).unwrap();
        let preview = post(&ctx, json!({"id":id,"preview":true})).await.unwrap();
        {
            ctx.store.reviews.lock().unwrap().0[0].started = Instant::now() - TTL;
        }
        assert!(respond(&ctx, &id, &preview, "apply").await.is_err());
        let _ = delete_subscription(
            State(ctx.clone()),
            Json(SubscriptionRequest {
                id: Some(id),
                ..Default::default()
            }),
        )
        .await
        .unwrap();
        assert_eq!(
            fs::read_dir(root.join("profile-history")).unwrap().count(),
            0
        );
        fs::remove_dir_all(root).unwrap();
    }
}
