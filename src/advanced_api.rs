//! 编辑事务统一走既有的生命周期锁。界面只传 ID 和可视化选项，绝不接受任意代理字典、
//! 控制器 URL 或本地路径。草稿预览与落盘前校验均使用真正要交给内核的同一套编译逻辑。
use super::*;
use crate::{
    advanced::{self, Composite, PortRoute},
    profile::{Catalog, alias},
};
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Route {
    owner: String,
    fixed: bool,
    via: Option<String>,
    #[serde(default)]
    candidates: Vec<String>,
    #[serde(default)]
    reset: bool,
    // 固定入口编辑期间，自动切换可以独立更新当前出口，端口号亦可被另一窗口改动。
    // 只对当前绑定做乐观校验，避免另一条端口选路使所有配置草稿集体失效。
    expected_port: Option<u16>,
    expected_exit: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub(super) enum Command {
    List,
    Preview {
        profile: Composite,
    },
    Save {
        revision: String,
        profile: Composite,
        #[serde(default)]
        activate: bool,
    },
    Remove {
        revision: String,
        id: String,
    },
    Route {
        revision: String,
        route: Route,
    },
    Test {
        revision: String,
        route: Route,
        through: Option<String>,
        candidate: Option<String>,
    },
}

fn guard(state: &AppState, revision: &str) -> Result<(), String> {
    if state.advanced.revision != revision {
        return Err("线路配置已变更，请重新打开编辑器".into());
    }
    Ok(())
}

fn node<'a>(state: &'a AppState, id: &str) -> Result<&'a ProxyNode, String> {
    state
        .nodes
        .iter()
        .find(|n| n.id == id)
        .ok_or_else(|| "该节点已删除，请重新选择".into())
}

fn draft(state: &AppState, profile: &Composite) -> Result<Catalog, String> {
    if state
        .advanced
        .profiles
        .iter()
        .any(|p| p.id != profile.id && p.name.trim() == profile.name.trim())
    {
        return Err("该配置名称已存在".into());
    }
    if serde_json::to_vec(profile)
        .map_err(|_| "无法读取草稿")?
        .len()
        > 1024 * 1024
    {
        return Err("请将每份配置控制在 1 MB 内".into());
    }
    let catalog = profile.catalog(state, true)?;
    crate::routing::compile_for(&state.settings.rules, &alias("default"), Some(&catalog))?;
    Ok(catalog)
}

fn install(
    state: &mut AppState,
    revision: &str,
    profile: Composite,
    activate: bool,
) -> Result<(), String> {
    guard(state, revision)?;
    let catalog = draft(state, &profile)?;
    // 用户明确保存后才允许移除草稿中已撤销的选项。普通订阅刷新时不调用这里，
    // 所以旧手选失效不会被替换成列表中的第一个账号。
    if let Some(saved) = state.selection.choices.get_mut(&profile.id) {
        saved.retain(|id, member| {
            catalog
                .groups
                .iter()
                .any(|g| g.id == *id && g.members.contains(member))
        });
    }
    if activate {
        state.selection.source = profile.id.clone();
    }
    let profiles = &mut state.advanced.profiles;
    if let Some(pos) = profiles.iter().position(|p| p.id == profile.id) {
        profiles[pos] = profile;
    } else if profiles.len() < 64 {
        profiles.push(profile);
    } else {
        return Err("最多可保存 64 份自定义配置".into());
    }
    state.advanced.revision = new_id();
    Ok(())
}

fn edit_route(state: &mut AppState, revision: &str, route: &Route) -> Result<(), String> {
    guard(state, revision)?;
    let owner = node(state, &route.owner)?;
    if route.fixed {
        if !owner.enabled || owner.local_port == 0 {
            return Err("绑定已解除，请重新选择固定端口".into());
        }
        let current = state
            .advanced
            .ports
            .get(&owner.id)
            .and_then(|p| p.selected.as_deref())
            .unwrap_or(&owner.id);
        if route
            .expected_port
            .is_some_and(|port| port != owner.local_port)
            || route
                .expected_exit
                .as_deref()
                .is_some_and(|id| id != current)
        {
            return Err("线路配置已变更，请重新打开编辑器".into());
        }
        if route.candidates.len() > 32 {
            return Err("每个固定端口最多可选 32 个候选出口".into());
        }
        // 仅接收明确选中的候选。用户修改前置时不强制切回主节点；
        // 删除当前候选或明确点选恢复主节点，才重设当前身份。
        let mut seen = HashSet::new();
        for id in &route.candidates {
            if id == &route.owner || !seen.insert(id) {
                return Err("候选出口不能重复或包含主节点".into());
            }
            advanced::path(state, node(state, id)?, None)?;
        }
        advanced::path(state, owner, route.via.as_deref())?;
        let selected = state
            .advanced
            .ports
            .get(&route.owner)
            .and_then(|r| r.selected.clone())
            .filter(|id| !route.reset && route.candidates.contains(id));
        if route.candidates.is_empty() && route.via.is_none() {
            state.advanced.ports.remove(&route.owner);
        } else {
            state.advanced.ports.insert(
                route.owner.clone(),
                PortRoute {
                    via: route.via.clone(),
                    candidates: route.candidates.clone(),
                    selected,
                },
            );
        }
    } else {
        if !route.candidates.is_empty() {
            return Err("请在固定端口中设置候选出口".into());
        }
        if let Some(id) = &route.via {
            state.advanced.links.insert(route.owner.clone(), id.clone());
        } else {
            state.advanced.links.remove(&route.owner);
        }
        advanced::path(state, node(state, &route.owner)?, None)?;
    }
    state.advanced.revision = new_id();
    Ok(())
}

async fn test(
    context: &AppContext,
    revision: &str,
    route: &Route,
    through: Option<String>,
    candidate: Option<String>,
) -> Result<Value, String> {
    let mut state = context.store.snapshot();
    edit_route(&mut state, revision, route)?;
    let id = match candidate {
        Some(c) if route.fixed && route.candidates.contains(&c) => c,
        None => route.owner.clone(),
        _ => return Err("请先将节点加入候选出口".into()),
    };
    if route.fixed
        && id == route.owner
        && let Some(via) = &route.via
    {
        // 端口专属中转只写入临时快照。不得为了测试直接修改用户的共享线路。
        state.advanced.links.insert(id.clone(), via.clone());
    }
    let ids = advanced::path(&state, node(&state, &id)?, None)?
        .iter()
        .map(|n| n.id.clone())
        .collect::<Vec<_>>();
    if let Some(end) = &through
        && !ids.contains(end)
    {
        return Err("测试节点已不在此链路中".into());
    }
    state.nodes.retain_mut(|n| {
        n.subscription_id = None;
        ids.contains(&n.id)
    });
    let cores = context.cores.clone();
    let ep = tokio::task::spawn_blocking(move || cores.probe_endpoint(state, "manual"))
        .await
        .map_err(|_| "测速任务中断")??;
    // 测一个中转时仍经由其全部前置，不会为定位故障而绕过用户要求的链路直拨末端。
    // 各项是到该跳的累计耗时，不能相减当作点到点 RTT。草稿不污染已保存线路的质量。
    let mut tasks = tokio::task::JoinSet::new();
    for id in ids
        .into_iter()
        .filter(|id| through.as_ref().is_none_or(|end| end == id))
    {
        let ep = ep.clone();
        tasks.spawn(async move {
            let result = match ep.proxy(&id) {
                Ok(proxy) => crate::jobs::probe(proxy, crate::jobs::DEFAULT_TARGET).await,
                Err(error) => Err(error),
            };
            (id, result)
        });
    }
    let mut delays = json!({});
    let mut first = json!({});
    while let Some(result) = tasks.join_next().await {
        let (id, result) = result.map_err(|_| "测速任务中断")?;
        // 有首连无复用依然说明该跳可达。独立返回两列，界面才能区分它和真实连接失败。
        let sample = result.ok();
        delays[&id] = json!(sample.as_ref().and_then(|v| v.first_ms.map(|_| v.ms)));
        first[&id] = json!(sample.map(|v| v.first_ms.unwrap_or(v.ms)));
    }
    Ok(json!({"delays":delays,"firstDelays":first}))
}

async fn run(context: &AppContext, command: Command) -> Result<Value, String> {
    match command {
        Command::List => return Ok(json!(context.store.data.read().unwrap().advanced)),
        Command::Preview { profile } => {
            let state = context.store.snapshot();
            let catalog = draft(&state, &profile)?;
            let counts=catalog.groups.iter().skip(1).map(|g|json!({"id":g.id,"count":g.members.len(),"sample":g.members.iter().take(8).collect::<Vec<_>>()})).collect::<Vec<_>>();
            let broken = state
                .nodes
                .iter()
                .filter(|n| catalog.contains(&n.id) && advanced::path(&state, n, None).is_err())
                .count();
            return Ok(json!({"groups":counts,"rules":catalog.rules,"broken":broken}));
        }
        Command::Test {
            revision,
            route,
            through,
            candidate,
        } => return test(context, &revision, &route, through, candidate).await,
        Command::Save {
            revision,
            mut profile,
            activate,
        } => {
            let _lock = context.cores.refreshing.lock().await;
            profile.name = profile.name.trim().to_owned();
            for group in &mut profile.groups {
                group.name = group.name.trim().to_owned();
            }
            let mut snapshot = context.store.snapshot();
            install(&mut snapshot, &revision, profile.clone(), activate)?;
            let rules = crate::routing::compile(&profile.rules, &alias("default"))?;
            let databases = resources::geo(
                context.store.directory(),
                &snapshot.databases,
                &rules,
                false,
            )
            .await?;
            snapshot.databases = databases.clone();
            let source = profile.id.clone();
            let cores = context.cores.clone();
            tokio::task::spawn_blocking(move || cores.validate_snapshot(snapshot, source))
                .await
                .map_err(|_| "内核检查中断")??;
            context.cores.edit_nodes_saved(|state| {
                install(state, &revision, profile, activate)?;
                state.databases = databases;
                Ok(())
            })?;
        }
        Command::Remove { revision, id } => {
            context.cores.edit_nodes_saved(|state|{
                guard(state,&revision)?;
                if state.selection.source==id {
                    if context.cores.system_endpoint().is_some() {
                        return Err("系统代理或 TUN 正在使用此配置，请先切换来源".into());
                    }
                    state.selection.source.clear();
                }
                if state.settings.rules.iter().any(|rule|matches!(&rule.action,crate::routing::Action::Group{source,..} if source==&id)){
                    return Err("全局规则仍引用此配置，请先修改相关规则".into());
                }
                let pos=state.advanced.profiles.iter().position(|p| p.id==id).ok_or("配置已删除")?;
                state.advanced.profiles.remove(pos);
                state.selection.choices.remove(&id);
                state.advanced.revision=new_id();
                Ok(())
            })?;
        }
        Command::Route { revision, route } => {
            context.cores.edit_nodes_saved(|state| {
                // 改动上游也可能让使用该节点的下游超过八跳，或使端口特有前置形成环路。
                // 对之前有效的整张依赖图复查，已有失效项允许逐条修复。
                let before = state.clone();
                edit_route(state, &revision, &route)?;
                if !route.fixed {
                    for n in &state.nodes {
                        if let Err(error) = advanced::path(state, n, None)
                            && advanced::path(&before, n, None).is_ok()
                        {
                            return Err(error.into());
                        }
                        if let Some(r) = state.advanced.ports.get(&n.id)
                            && let Err(error) = advanced::path(state, n, r.via.as_deref())
                            && advanced::path(&before, n, r.via.as_deref()).is_ok()
                        {
                            return Err(error.into());
                        }
                    }
                }
                Ok(())
            })?;
            // 原始节点 ID 未变，但其链路已改变，托盘不能继续显示原路径的测速值。
            context.cores.tray_delays.lock().unwrap().clear();
        }
    }
    Ok(json!({"saved":true}))
}

pub(super) async fn handle(
    State(context): State<AppContext>,
    Json(command): Json<Command>,
) -> Result<Json<Value>, ApiError> {
    run(&context, command)
        .await
        .map(Json)
        .map_err(ApiError::bad_request)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state() -> AppState {
        let mut s=AppState{nodes:parse_import("proxies: [{name: same,type: http,server: 127.0.0.1,port: 1},{name: same,type: http,server: 127.0.0.1,port: 2}]",None).unwrap(),..Default::default()};
        s.nodes[0].id = "node-a".into();
        s.nodes[0].enabled = true;
        s.nodes[0].local_port = 22001;
        s.nodes[1].id = "node-b".into();
        s
    }
    #[test]
    fn guard_and_fixed_scoping_are_enforced() {
        let mut state = state();
        let mut route = Route {
            owner: "node-a".into(),
            fixed: true,
            via: Some("node-b".into()),
            candidates: vec![],
            reset: false,
            expected_port: Some(22001),
            expected_exit: Some("node-a".into()),
        };
        edit_route(&mut state, "", &route).unwrap();
        assert!(state.advanced.links.is_empty());
        assert!(edit_route(&mut state, "", &route).is_err());
        let rev = state.advanced.revision.clone();
        route.candidates = vec!["node-a".into()];
        assert!(edit_route(&mut state, &rev, &route).is_err());
        route.candidates = vec!["node-b".into()];
        edit_route(&mut state, &rev, &route).unwrap();
        let rev = state.advanced.revision.clone();
        state.advanced.ports.get_mut("node-a").unwrap().selected = Some("node-b".into());
        route.reset = true;
        // 打开草稿后正好发生了一次自动切换。不能让旧的“恢复主节点”操作落到新出口。
        assert!(edit_route(&mut state, &rev, &route).is_err());
        route.expected_exit = Some("node-b".into());
        route.expected_port = Some(22002);
        assert!(edit_route(&mut state, &rev, &route).is_err());
        route.expected_port = Some(22001);
        edit_route(&mut state, &rev, &route).unwrap();
        assert!(state.advanced.ports["node-a"].selected.is_none());
    }

    #[cfg(all(
        any(windows, all(target_os = "macos", target_arch = "aarch64")),
        not(feature = "signed-helpers")
    ))]
    #[tokio::test]
    async fn profile_preview_validate_activate_persist_and_delete() {
        let root = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let ctx = AppContext {
            store: store.clone(),
            cores: CoreManager::new(store.clone()),
        };
        *store.data.write().unwrap() = state();
        let profile = json!({"id":"custom:test","name":"专用配置","groups":[
          {"id":"group:multi","name":"多来源","kind":"smart","sources":["manual"]}],
          "rules":[{"kind":"domain","value":"example.com","action":{"group":{"source":"custom:test","id":"group:multi"}}}]});
        let decode = |v| serde_json::from_value::<Command>(v).unwrap();
        let preview = run(&ctx, decode(json!({"action":"preview","profile":profile})))
            .await
            .unwrap();
        assert_eq!(preview["groups"][0]["count"], 2);
        assert_eq!(preview["rules"], 1);
        run(
            &ctx,
            decode(json!({"action":"save","profile":profile,"revision":"","activate":true})),
        )
        .await
        .unwrap();
        assert_eq!(
            StateStore::from_file(root.join("state.json"))
                .snapshot()
                .selection
                .source,
            "custom:test"
        );
        let list = run(&ctx, Command::List).await.unwrap();
        assert!(!list.to_string().contains("127.0.0.1"));
        assert!(
            run(
                &ctx,
                decode(json!({"action":"remove","revision":"","id":"custom:test"}))
            )
            .await
            .is_err()
        );
        run(
            &ctx,
            decode(json!({"action":"remove","revision":list["revision"],"id":"custom:test"})),
        )
        .await
        .unwrap();
        assert!(store.snapshot().advanced.profiles.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }
}

// 需要安装仓库的前端依赖。此测试始终在临时目录与回环随机端口运行。
// 浏览器用例仅放行读取状态、规则和本模块的 API，不会把测试当作系统代理切换。
#[cfg(all(
    test,
    any(windows, all(target_os = "macos", target_arch = "aarch64")),
    not(feature = "signed-helpers")
))]
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "需要本机 Playwright 浏览器，运行 cargo test routing_live_browser -- --ignored"]
async fn routing_live_browser() {
    let root = std::env::temp_dir().join(new_id());
    let store = StateStore::from_file(root.join("state.json"));
    let ctx = AppContext {
        store: store.clone(),
        cores: CoreManager::new(store.clone()),
    };
    let mut s = AppState::default();
    for id in ["personal", "office", "manual"] {
        let sub = id != "manual";
        let mut ids = vec![];
        for i in 0..if sub { 6 } else { 501 } {
            let mut n = parse_import(
                "proxies: [{name: test, type: http, server: 127.0.0.1, port: 9}]",
                sub.then(|| id.to_owned()),
            )
            .unwrap()
            .remove(0);
            n.id = format!("{id}-{i}");
            n.name = if sub {
                format!("香港 {i}")
            } else {
                format!("同名区域 / 节点 {i}")
            };
            n.proxy["name"] = json!(n.name);
            ids.push(n.id.clone());
            if n.id == "personal-0" || n.id == "office-1" {
                n.enabled = true;
                n.local_port = if id == "personal" { 20001 } else { 20002 };
            }
            s.nodes.push(n);
        }
        if sub {
            s.subscriptions.push(Subscription {
                id: id.into(),
                name: if id == "personal" {
                    "个人网络"
                } else {
                    "办公网络"
                }
                .into(),
                url: String::new(),
                download_route: Default::default(),
                node_ids: ids,
                updated_at: None,
                profile: Default::default(),
                quota: Default::default(),
            });
        }
    }
    s.selection.source = "personal".into();
    *store.data.write().unwrap() = s;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = super::router(ctx, address);
    let service = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let result = tokio::task::spawn_blocking(move || {
        std::process::Command::new("node")
            .arg("scripts/check-routing.cjs")
            .env("PORTSHUNT_ROUTING_TEST", format!("http://{address}"))
            .env("PORTSHUNT_ROUTING_KEY", super::ui_key())
            .env("PORTSHUNT_ROUTING_EDITOR", super::document_key())
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    service.abort();
    let _ = std::fs::remove_dir_all(root);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(store.snapshot().advanced.profiles.is_empty());
    assert_eq!(
        store.snapshot().advanced.ports["personal-0"].candidates,
        ["office-1"]
    );
}
