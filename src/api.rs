#[path = "advanced_api.rs"]
mod advanced_api;
#[path = "bindings.rs"]
mod bindings;
#[path = "config_api.rs"]
pub(crate) mod config_api;
#[path = "subscription_files.rs"]
mod subscription_files;
#[path = "template_api.rs"]
mod template_api;
use crate::{
    core::CoreManager,
    parser::parse_import,
    resources,
    state::{AppSettings, AppState, DownloadRoute, ProxyNode, StateStore, Subscription, new_id},
    update,
};
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::{StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rust_embed::RustEmbed;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc, time::Duration};

#[derive(RustEmbed)]
#[folder = "frontend/"]
struct Frontend;

#[derive(Clone)]
pub struct AppContext {
    pub store: Arc<StateStore>,
    pub cores: Arc<CoreManager>,
}

pub fn router(context: AppContext, address: SocketAddr) -> Router {
    let router = Router::new();
    #[cfg(target_os = "macos")]
    let router = router.route("/api/network-service", post(network_service));
    router
        .route("/api/health", get(health))
        .route("/api/state", get(get_state))
        .route("/api/lan", get(lan_addresses).post(set_lan))
        .route("/api/logs", get(get_logs))
        .route(
            "/api/logs/clear",
            post(|State(ctx): State<AppContext>| async move {
                ctx.store.clear_logs();
                Json(json!({"cleared":true}))
            }),
        )
        .route("/api/import", post(import_nodes))
        .route("/api/import/preview", post(import_preview))
        .route("/api/subscriptions/share", post(share_subscription))
        .route("/api/geo", post(update_geo))
        .route("/api/validate", post(validate_profile))
        .route("/api/monitor", post(monitor_api::monitor))
        .route("/api/history", post(history))
        .route("/api/diagnostics/services", post(exit_quality::services))
        // 离线名单来自用户选择的 JSONL。JSON 传输时引号和换行会转义，原文上限另行检查。
        .route(
            "/api/diagnostics/exit",
            post(exit_quality::exit).layer(axum::extract::DefaultBodyLimit::max(5 * 1024 * 1024)),
        )
        .route("/api/diagnostics/delay", post(diagnostics::delay))
        .route("/api/diagnostics/delays", post(diagnostics::delays))
        .route("/api/tun", post(tun))
        .route("/api/rules", post(rule_list))
        .route("/api/advanced", post(advanced_api::handle))
        .route("/api/overrides", post(save_overrides))
        .route(
            "/api/backup",
            post(backup)
                .layer(axum::extract::DefaultBodyLimit::max(90 * 1024 * 1024))
                .layer(middleware::from_fn(file_request)),
        )
        .route(
            "/api/subscriptions/local",
            post(add_subscription).layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route("/api/assign", post(assign_ports))
        .route("/api/nodes/enabled", post(set_nodes_enabled))
        .route("/api/ports/change", post(ports::change))
        .route(
            "/api/ports/policy",
            post(port_policy).layer(axum::extract::DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/ports/export",
            // 批量导出同时携带节点 ID 与显示时的号码，大列表也能在一个快照中完成核对。
            post(ports::export)
                .layer(axum::extract::DefaultBodyLimit::max(8 * 1024 * 1024))
                .layer(middleware::from_fn(file_request)),
        )
        .route(
            "/api/ports/import",
            // 端口文件以 UTF-8 字符串发送，外层 JSON 会再次转义引号和控制符。
            post(port_transfer::import)
                .layer(axum::extract::DefaultBodyLimit::max(40 * 1024 * 1024))
                .layer(middleware::from_fn(file_request)),
        )
        .route("/api/port-templates", post(template_api::handle))
        .route("/api/ports/ip", post(exit_quality::port_ip))
        .route("/api/ports/health", post(port_health::handle))
        .route("/api/nodes/edit", post(edit_node))
        .route("/api/nodes/favorite", post(favorite))
        .route("/api/traffic", get(traffic))
        .route("/api/nodes/delete", post(delete_nodes))
        .route("/api/start", post(start_service))
        .route("/api/cores/restart", post(restart_cores))
        .route("/api/stop", post(stop_service))
        .route("/api/system-proxy", post(set_system_proxy))
        .route("/api/test", post(test_connections))
        .route("/api/settings", post(save_settings))
        .route("/api/settings/pac", post(pac_settings))
        .route("/api/settings/display", post(display_settings))
        .route(
            "/api/interfaces",
            get(|| async {
                tokio::task::spawn_blocking(crate::tun::TunOptions::interfaces)
                    .await
                    .map_err(|_| ApiError::internal("读取网卡中断"))?
                    .map(Json)
                    .map_err(ApiError::internal)
            }),
        )
        .route("/api/settings/hide-on-close", post(save_hide_on_close))
        .route(
            "/api/settings/restore-system-proxy",
            post(save_proxy_restore),
        )
        .route("/api/settings/theme", post(save_theme))
        .route("/api/settings/rules", post(save_rules))
        .route("/api/settings/port-rules", post(save_port_rules))
        .route("/api/update", get(check_update))
        .route("/api/update/preference", post(update::preference))
        .route("/api/update/prepare", post(update::prepare))
        .route("/api/update/install", post(update::install))
        .route("/api/autostart", post(autostart))
        .route("/api/shortcuts", post(shortcuts))
        .route("/api/subscriptions/add", post(add_subscription))
        .route("/api/subscriptions/rename", post(rename_subscription))
        .route("/api/subscriptions/document", post(document))
        .route("/api/subscriptions/review", post(config_api::review))
        .route(
            "/api/subscriptions/refresh",
            post(config_api::request).layer(axum::extract::DefaultBodyLimit::max(20 * 1024 * 1024)),
        )
        .route("/api/subscriptions/delete", post(delete_subscription))
        .fallback(get(static_file))
        .layer(middleware::from_fn_with_state(address, local_request))
        .with_state(context)
}

// macOS 的网络服务会代为执行已授权的操作。仅检查 Origin 不足以鉴别本机进程，
// 因此每次启动生成新的标识，仅注入自己的主窗口，静态网页和状态接口都不返回它。
pub fn ui_key() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        static KEY: std::sync::LazyLock<String> = std::sync::LazyLock::new(new_id);
        &KEY
    }
    #[cfg(not(target_os = "macos"))]
    {
        "1"
    }
}

// 备份与端口文件可能包含凭据或改变转发目标，复用订阅编辑器的窗口标识。
// 在解析大文件前鉴别请求，避免仅凭通用界面请求头就能上传或覆盖配置。
async fn file_request(request: Request, next: Next) -> Response {
    if request
        .headers()
        .get("x-portshunt-editor")
        .is_none_or(|key| key != document_key())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

// 接口会改动 macOS 网络设置。只接受桌面界面自身的写请求，拒绝外部网页提交的表单。
async fn local_request(
    State(address): State<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    let host = address.to_string();
    if headers.get(header::HOST).is_none_or(|h| h != host.as_str())
        || (request.method() == axum::http::Method::POST
            && (headers
                .get(header::ORIGIN)
                .is_none_or(|v| v != format!("http://{address}").as_str())
                || headers.get("x-portshunt-ui").is_none_or(|h| h != ui_key())))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::X_FRAME_OPTIONS,
        header::HeaderValue::from_static("DENY"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

async fn health() -> Json<Value> {
    Json(json!({"name":"PortShunt","version":env!("CARGO_PKG_VERSION")}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LanChoice {
    enabled: bool,
    // 开启时必须确认精确的网卡和端口。关闭无需依赖旧网卡仍然存在。
    ip: Option<std::net::Ipv4Addr>,
    port: Option<u16>,
}

async fn set_lan(
    State(context): State<AppContext>,
    Json(choice): Json<LanChoice>,
) -> Result<Json<Value>, ApiError> {
    let address = if choice.enabled {
        Some((
            choice
                .ip
                .ok_or_else(|| ApiError::bad_request("请先选择局域网网卡"))?,
            choice
                .port
                .ok_or_else(|| ApiError::bad_request("请先确认系统代理端口"))?,
        ))
    } else {
        None
    };
    let manager = context.cores;
    let entry = tokio::task::spawn_blocking(move || {
        manager.set_lan(address)?;
        Ok::<_, String>(manager.system_entry())
    })
    .await
    .map_err(|_| ApiError::internal("局域网设置中断"))?
    .map_err(ApiError::bad_request)?;
    Ok(Json(json!({"systemEntry":entry})))
}

// Windows 枚举网卡可能阻塞，在独立线程按需读取，避免拖慢普通状态轮询。
async fn lan_addresses() -> Result<Json<Vec<crate::lan::Address>>, ApiError> {
    tokio::task::spawn_blocking(crate::lan::addresses)
        .await
        .map_err(|_| ApiError::internal("读取网卡中断"))?
        .map(Json)
        .map_err(ApiError::internal)
}

async fn get_state(State(context): State<AppContext>) -> Json<Value> {
    let snapshot: AppState = context.store.snapshot();
    let (system_proxy, listeners) = context.cores.system_status();
    let ports_health = context.cores.port_health();
    let exit_changes = context.store.port_health.lock().unwrap().notice();
    // 界面只展示来源域名，订阅令牌和内核连接参数无需传给 WebView。
    let subscriptions: Vec<_> = snapshot
        .subscriptions
        .iter()
        .map(|sub| {
            json!({
                "id":sub.id, "name":sub.name, "updatedAt":sub.updated_at,"quota":sub.quota,"groupCount":sub.profile.groups.len(),"localFile":sub.profile.local_file,"rollbackHold":sub.profile.rollback_hold,
                "downloadRoute":sub.download_route,"missingGeo":resources::missing_geo(&sub.profile, &snapshot.databases),
                "assets":sub.profile.assets.iter().map(resources::Asset::view).collect::<Vec<_>>(),"local":sub.url.is_empty(),"host":url::Url::parse(&sub.url).ok().and_then(|u|u.host_str().map(str::to_owned))
            })
        })
        .collect();
    let nodes: Vec<_> = snapshot
        .nodes
        .iter()
        .map(|node| {
            json!({
                "id":node.id,"name":node.name,"protocol":node.protocol,"server":node.server,
                "remotePort":node.remote_port,"localPort":node.local_port,"enabled":node.enabled,
                "subscriptionId":node.subscription_id,"favorite":node.favorite,"delayMs":node.delay_ms,"firstDelayMs":node.first_delay_ms,
                "needsImport":node.check_credentials().is_err(),
                "lanAllowed":snapshot.port_policies.get(&node.local_port).is_none_or(|p|p.permits_lan()),
                "listening":listeners.get(&node.id)==Some(&node.local_port) && ports_health["local"].is_null() && !crate::advanced::port_blocked(&snapshot,node)
            })
        })
        .collect();
    let core_status = serde_json::from_str(crate::core::MANIFEST)
        .unwrap_or(json!({"target":"unknown","cores":[]}));
    Json(
        json!({"portRules":snapshot.port_rules,"portAlerts":context.cores.access.warnings(),"advanced":crate::advanced::summary(&snapshot),"hasImport":crate::import_link::pending(),"display":snapshot.display,"pacEnabled":snapshot.pac.enabled,"exitChanges":exit_changes,"portsHealth":ports_health,"coreHealth":context.cores.recovery_status(),"portInfo":snapshot.ports,"databases":snapshot.databases.values().map(resources::Asset::view).collect::<Vec<_>>(),"catalog":crate::profile::Catalog::new(&snapshot),"pendingRestart":context.cores.pending_restart(&snapshot),"settings":snapshot.settings,"nodes":nodes,"subscriptions":subscriptions,"systemProxy":system_proxy,"systemEntry":context.cores.system_entry(),"tun":context.cores.tun_status(),"running":snapshot.running,"version":env!("CARGO_PKG_VERSION"),"platform":std::env::consts::OS,"cores":core_status}),
    )
}

async fn get_logs(State(context): State<AppContext>) -> Json<Value> {
    Json(json!({"logs":context.store.logs()}))
}

#[derive(Deserialize)]
struct ImportRequest {
    links: String,
}

// 只有原生主窗口能读取二维码与协议里携带的订阅令牌。此入口不访问网络、不落盘，
// 预览后仍需在普通的导入表单里由用户确认，保留下载路线与本地文件的原有边界。
async fn import_preview(
    headers: axum::http::HeaderMap,
    Json(text): Json<Option<String>>,
) -> Result<Json<Value>, ApiError> {
    if headers
        .get("x-portshunt-editor")
        .is_none_or(|h| h != document_key())
    {
        return Err(ApiError::bad_request("请从应用窗口查看导入内容"));
    }
    match text {
        None => Ok(Json(json!(crate::import_link::take()))),
        Some(input) => crate::import_link::preview(input.trim())
            .map(|v| Json(json!(v)))
            .map_err(ApiError::bad_request),
    }
}

// 只在主窗口明确请求生成某条订阅的二维码时返回 URL。不经过公开的状态接口。
async fn share_subscription(
    State(ctx): State<AppContext>,
    headers: axum::http::HeaderMap,
    Json(id): Json<String>,
) -> Result<Json<String>, ApiError> {
    if headers
        .get("x-portshunt-editor")
        .is_none_or(|h| h != document_key())
    {
        return Err(ApiError::bad_request("请从应用窗口分享订阅"));
    }
    let state = ctx.store.data.read().unwrap();
    let source = state
        .subscriptions
        .iter()
        .find(|s| s.id == id && !s.url.is_empty())
        .ok_or_else(|| ApiError::bad_request("此订阅没有远程链接"))?;
    Ok(Json(source.url.clone()))
}

async fn import_nodes(
    State(context): State<AppContext>,
    Json(payload): Json<ImportRequest>,
) -> Result<Json<Value>, ApiError> {
    // 粘贴完整 YAML 时走与文件导入一致的流程。部分订阅只有 proxies 和 hosts，
    // 也必须保留原文，否则相同订阅从剪贴板导入时会丢失入口别名。
    let text = crate::parser::decode_subscription(payload.links.trim());
    if let Ok(doc) = serde_yaml::from_str::<serde_yaml::Value>(&text)
        && [
            "proxy-providers",
            "rule-providers",
            "proxy-groups",
            "rules",
            "hosts",
        ]
        .iter()
        .any(|key| doc.get(*key).is_some())
    {
        return add_subscription(
            State(context),
            Json(SubscriptionRequest {
                text: Some(text),
                name: Some("本地配置".into()),
                ..Default::default()
            }),
        )
        .await;
    }
    let mut nodes = parse_import(&payload.links, None).map_err(ApiError::bad_request)?;
    let count = nodes.len();
    context
        .cores
        .edit_nodes(|state| {
            state.nodes.append(&mut nodes);
            Ok(())
        })
        .map_err(ApiError::bad_request)?;
    context.store.save().map_err(ApiError::internal)?;
    context.store.log(format!("[应用] 已导入 {count} 个节点"));
    Ok(Json(json!({"imported":count})))
}

async fn assign_ports(State(context): State<AppContext>) -> Result<Json<Value>, ApiError> {
    let assigned = context
        .cores
        .edit_nodes(AppState::assign_selected)
        .map_err(ApiError::bad_request)?;
    context.store.save().map_err(ApiError::internal)?;
    Ok(Json(json!({"assigned":assigned})))
}

#[derive(Deserialize)]
struct ToggleRequest {
    ids: Vec<String>,
    enabled: bool,
}

async fn set_nodes_enabled(
    State(context): State<AppContext>,
    Json(payload): Json<ToggleRequest>,
) -> Result<Json<Value>, ApiError> {
    let ids: std::collections::HashSet<String> = payload.ids.into_iter().collect();
    let changed = context
        .cores
        .edit_nodes(|state| {
            let mut changed = 0;
            for node in state.nodes.iter_mut().filter(|node| ids.contains(&node.id)) {
                if payload.enabled {
                    node.check_credentials()?;
                }
                node.enabled = payload.enabled;
                changed += 1;
            }
            state.assign_selected()?;
            Ok(changed)
        })
        .map_err(ApiError::bad_request)?;
    context.store.save().map_err(ApiError::internal)?;
    Ok(Json(json!({"changed":changed})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NodeEdit {
    id: String,
    local_port: Option<u16>,
    name: Option<String>,
    server: Option<String>,
    remote_port: Option<u16>,
}

// 订阅节点的地址和名称由上游维护，修改它们会让刷新时无法识别旧节点。
// 本地端口属于用户，所有已选节点都可以修改。先检查冲突，再一次性应用变更。
async fn edit_node(
    State(context): State<AppContext>,
    Json(change): Json<NodeEdit>,
) -> Result<Json<Value>, ApiError> {
    let manager = context.cores.clone();
    let edited_id = change.id.clone();
    let changed_route = tokio::task::spawn_blocking(move || {
        manager.edit_nodes(|state| {
            let index = state
                .nodes
                .iter()
                .position(|n| n.id == change.id)
                .ok_or("节点已不存在")?;
            if let Some(port) = change.local_port {
                if !state.nodes[index].enabled {
                    return Err("请先将该节点加入端口".into());
                }
                if !(1024..=60000).contains(&port) || (23456..=23465).contains(&port) {
                    return Err("端口范围为 1024–60000，23456–23465 为管理接口保留".into());
                }
                if state.nodes[index].local_port != port {
                    if port == state.settings.system_port {
                        return Err(format!("端口 {port} 已为系统代理保留"));
                    }
                    let bind = if state.settings.allow_lan {
                        "0.0.0.0"
                    } else {
                        "127.0.0.1"
                    };
                    if state
                        .nodes
                        .iter()
                        .any(|n| n.enabled && n.local_port == port)
                        || state.blocked().contains(&port)
                        || std::net::TcpListener::bind((bind, port)).is_err()
                    {
                        return Err(format!("端口 {port} 已占用，请选择其他端口"));
                    }
                    if let Some(meta) = state.ports.remove(&state.nodes[index].local_port) {
                        state.ports.insert(port, meta);
                    }
                    state.nodes[index].local_port = port;
                    state.nodes[index].clear_delay();
                }
            }
            let node = &mut state.nodes[index];
            let mut changed_route = false;
            if change.name.is_some() || change.server.is_some() || change.remote_port.is_some() {
                if node.subscription_id.is_some() {
                    return Err("请在订阅源修改节点参数".into());
                }
                let name = change.name.as_deref().unwrap_or(&node.name).trim();
                let server = change.server.as_deref().unwrap_or(&node.server).trim();
                let port = change.remote_port.unwrap_or(node.remote_port);
                if name.is_empty()
                    || name.chars().count() > 128
                    || name.chars().any(char::is_control)
                    || port == 0
                    || server.is_empty()
                    || server.len() > 253
                    || (server.parse::<std::net::IpAddr>().is_err()
                        && !server
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c)))
                {
                    return Err("请检查名称、主机名或 IP 和远端端口".into());
                }
                changed_route = node.server != server || node.remote_port != port;
                node.name = name.to_owned();
                node.server = server.to_owned();
                node.remote_port = port;
                node.clear_delay();
                node.proxy["name"] = json!(node.name);
                node.proxy["server"] = json!(node.server);
                node.proxy["port"] = json!(port);
            }
            Ok(changed_route)
        })
    })
    .await
    .map_err(|_| ApiError::internal("节点编辑中断"))?
    .map_err(ApiError::bad_request)?;
    if changed_route {
        context.store.quality.lock().unwrap().forget(&edited_id);
        context
            .store
            .port_health
            .lock()
            .unwrap()
            .forget_owner(&edited_id);
    }
    context.store.save().map_err(ApiError::internal)?;
    Ok(Json(json!({"saved":true})))
}

#[derive(Deserialize)]
struct DeleteRequest {
    ids: Vec<String>,
}

async fn delete_nodes(
    State(context): State<AppContext>,
    Json(payload): Json<DeleteRequest>,
) -> Result<Json<Value>, ApiError> {
    let ids: std::collections::HashSet<String> = payload.ids.into_iter().collect();
    let deleted = context
        .cores
        .edit_nodes(|state| {
            let before = state.nodes.len();
            state.nodes.retain(|node| !ids.contains(&node.id));
            for subscription in &mut state.subscriptions {
                subscription.node_ids.retain(|id| !ids.contains(id));
            }
            Ok(before - state.nodes.len())
        })
        .map_err(ApiError::bad_request)?;
    context.store.save().map_err(ApiError::internal)?;
    Ok(Json(json!({"deleted":deleted})))
}

async fn start_service(State(context): State<AppContext>) -> Result<Json<Value>, ApiError> {
    let manager = context.cores.clone();
    let result = tokio::task::spawn_blocking(move || manager.start())
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    if let Err(error) = result {
        // 启动错误同时送回界面并写入日志，用户才能沿提示继续排查内核和端口问题。
        context
            .store
            .log(format!("[错误] 启动代理服务失败：{error}"));
        return Err(ApiError::bad_request(error));
    }
    context.store.save().map_err(ApiError::internal)?;
    Ok(Json(json!({"running":true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestartRequest {
    scope: crate::core::RestartScope,
}
async fn restart_cores(
    State(context): State<AppContext>,
    Json(request): Json<RestartRequest>,
) -> Result<Json<Value>, ApiError> {
    // 复用受保护的本机写接口，只传递目标类型，不接受程序名、路径或外部命令。
    tokio::task::spawn_blocking(move || context.cores.restart_cores(request.scope))
        .await
        .map_err(|_| ApiError::internal("重启任务中断"))?
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({"restarted":true})))
}

async fn stop_service(State(context): State<AppContext>) -> Result<Json<Value>, ApiError> {
    let manager = context.cores.clone();
    let result = tokio::task::spawn_blocking(move || manager.stop())
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    context.store.save().map_err(ApiError::internal)?;
    result.map_err(ApiError::bad_request)?;
    Ok(Json(json!({"running":false})))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum SystemRequest {
    Enable,
    Select {
        source: String,
        group: String,
        member: String,
    },
    Source {
        source: String,
    },
    Mode {
        mode: crate::profile::Mode,
    },
    Disable,
}

async fn set_system_proxy(
    State(context): State<AppContext>,
    Json(request): Json<SystemRequest>,
) -> Result<Json<Value>, ApiError> {
    // 系统授权可能等待用户操作，不能堵住前端其它请求的异步工作线程。
    tokio::task::spawn_blocking(move || context.cores.apply_system(request))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({"saved":true})))
}

async fn traffic(State(context): State<AppContext>) -> Json<Value> {
    let ports = context.cores.traffic.lock().unwrap().snapshot();
    let system = context.cores.system_traffic();
    let usage = context.cores.usage.lock().unwrap();
    Json(json!({"ports":ports, "system":system, "usage":&*usage}))
}
#[derive(Deserialize)]
struct FavoriteRequest {
    id: String,
    favorite: bool,
}
async fn favorite(
    State(context): State<AppContext>,
    Json(payload): Json<FavoriteRequest>,
) -> Result<Json<Value>, ApiError> {
    context
        .cores
        .edit_nodes(|state| {
            let node = state
                .nodes
                .iter_mut()
                .find(|n| n.id == payload.id)
                .ok_or("节点已不存在")?;
            node.favorite = payload.favorite;
            Ok(())
        })
        .map_err(ApiError::bad_request)?;
    context.store.save().map_err(ApiError::internal)?;
    Ok(Json(json!({"saved":true})))
}
async fn test_connections(
    State(context): State<AppContext>,
    headers: axum::http::HeaderMap,
) -> Result<Response, ApiError> {
    // 保留原来的整批 JSON 接口。桌面窗口显式请求逐行结果，只有结束行出现后才算完成，
    // 避免把后半段的服务重启、保存失败或传输中断误报为全部成功。
    if !headers
        .get(header::ACCEPT)
        .is_some_and(|v| v == "application/x-ndjson")
    {
        let results = crate::jobs::test(&context)
            .await
            .map_err(ApiError::bad_request)?;
        return Ok(Json(json!({"results":results})).into_response());
    }
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        // 每个实际监听端口只产生一行，条数受本轮快照限制。慢速读取不阻塞在途请求
        // 计时或持有配置锁；关闭窗口后停止本轮任务，释放独占测速锁。
        let probe = crate::jobs::test_ports(&context, true, |row| {
            let _ = tx.send(format!("{row}\n"));
        });
        let end = tokio::select! {
            _ = tx.closed() => return,
            result = probe => match result {
                Ok(rows) => json!({"done":true,"count":rows.len()}),
                Err(error) => json!({"done":true,"error":error}),
            }
        };
        let _ = tx.send(format!("{end}\n"));
    });
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|line| (Ok::<_, std::convert::Infallible>(line), rx))
    });
    Ok((
        [
            (header::CONTENT_TYPE, "application/x-ndjson"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}

// 标题栏快捷切换仅写主题字段。读取最新状态后局部更新，避免提交用户尚未保存的网络设置。
async fn save_theme(
    State(context): State<AppContext>,
    Json(theme): Json<String>,
) -> Result<Json<Value>, ApiError> {
    if !matches!(theme.as_str(), "white" | "black") {
        return Err(ApiError::bad_request("界面主题无效"));
    }
    context
        .cores
        .edit_nodes(|state| {
            state.settings.theme = theme;
            Ok(())
        })
        .map_err(ApiError::bad_request)?;
    context.store.save().map_err(ApiError::internal)?;
    Ok(Json(json!({"saved":true})))
}

async fn save_hide_on_close(
    State(context): State<AppContext>,
    Json(enabled): Json<bool>,
) -> Result<Json<bool>, ApiError> {
    context
        .store
        .set_hide_on_close(enabled)
        .map_err(ApiError::internal)?;
    Ok(Json(enabled))
}

async fn save_proxy_restore(
    State(context): State<AppContext>,
    Json(enabled): Json<bool>,
) -> Result<Json<bool>, ApiError> {
    tokio::task::spawn_blocking(move || context.cores.set_proxy_restore(enabled))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(ApiError::internal)?;
    Ok(Json(enabled))
}

// 脚本可能带内部域名，单独走已授权的编辑器入口。通用状态接口不返回它，
// 定时刷新和偏好保存也不会覆盖未提交的草稿。
async fn pac_settings(
    State(ctx): State<AppContext>,
    headers: axum::http::HeaderMap,
    Json(request): Json<Option<crate::pac::Settings>>,
) -> Result<Json<Value>, ApiError> {
    if headers
        .get("x-portshunt-editor")
        .is_none_or(|v| v != document_key())
    {
        return Err(ApiError::bad_request("请从应用窗口管理 PAC"));
    }
    if let Some(settings) = request {
        ctx.cores.set_pac(settings).map_err(ApiError::bad_request)?;
    }
    Ok(Json(json!(ctx.store.data.read().unwrap().pac)))
}
// 用户名、CIDR 和口令只允许从受信任的原生窗口读写。校验口令和落盘发生在
// 阻塞线程，不占用负责处理普通轮询与 UI 的异步任务。
async fn port_policy(
    State(ctx): State<AppContext>,
    headers: axum::http::HeaderMap,
    Json(request): Json<crate::port_access::Request>,
) -> Result<Json<Value>, ApiError> {
    if headers
        .get("x-portshunt-editor")
        .is_none_or(|v| v != document_key())
    {
        return Err(ApiError::bad_request("请从应用窗口管理端口策略"));
    }
    tokio::task::spawn_blocking(move || ctx.cores.port_policy(request))
        .await
        .map_err(|_| ApiError::internal("端口策略处理已中断"))?
        .map(Json)
        .map_err(ApiError::bad_request)
}
async fn display_settings(
    State(ctx): State<AppContext>,
    Json(settings): Json<crate::state::DisplaySettings>,
) -> Result<Json<crate::state::DisplaySettings>, ApiError> {
    settings.validate().map_err(ApiError::bad_request)?;
    ctx.store
        .update_preferences(|s| s.display = settings.clone())
        .map_err(ApiError::internal)?;
    Ok(Json(settings))
}
async fn save_settings(
    State(context): State<AppContext>,
    Json(payload): Json<AppSettings>,
) -> Result<Json<Value>, ApiError> {
    if !(1024..=60_000).contains(&payload.base_port) {
        return Err(ApiError::bad_request("起始端口需在 1024 到 60000 之间"));
    }
    if !matches!(
        payload.theme.as_str(),
        "system" | "white" | "black" | "pure-black" | "green"
    ) {
        return Err(ApiError::bad_request("界面主题无效"));
    }
    if !matches!(
        payload.refresh_minutes,
        0 | 15 | 30 | 60 | 180 | 360 | 720 | 1440
    ) || !matches!(payload.test_minutes, 0 | 5 | 15 | 30 | 60 | 180)
    {
        return Err(ApiError::bad_request("请选择有效的时间间隔"));
    }
    payload
        .appearance
        .validate()
        .map_err(ApiError::bad_request)?;
    let logging = payload.network.dns_log;
    payload
        .network
        .apply(&mut json!({}))
        .map_err(ApiError::bad_request)?;
    // 偏好不依赖订阅下载锁。提交时从最新状态保留规则，防止较早的页面快照
    // 在下载完成后覆盖另一页刚保存的分流规则，反方向也一样。
    context
        .cores
        .edit_nodes(|state| {
            if payload.system_port != state.settings.system_port {
                // 调用方已持有生命周期锁，校验到提交期间其它入口无法抢占这个号码。
                context
                    .cores
                    .check_port_change(state, payload.system_port)?;
            }
            let rules = std::mem::take(&mut state.settings.rules);
            // 启动与关窗行为、规则均有独立保存入口，旧表单不能撤销已经生效的选择。
            state.settings = AppSettings {
                rules,
                hide_on_close: state.settings.hide_on_close,
                restore_system_proxy: state.settings.restore_system_proxy,
                ..payload
            };
            Ok(())
        })
        .map_err(ApiError::bad_request)?;
    if !logging {
        *context.store.dns.lock().unwrap() = Default::default();
    }
    context.store.save().map_err(ApiError::internal)?;
    Ok(Json(json!({"saved":true})))
}

// 端口规则按完整草稿一次提交。热重载、保存和回滚共用已有生命周期锁，
// 旧窗口提交时尊重其它窗口已保存的修改，不能在轮询后覆盖新规则。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleChange {
    previous: Vec<crate::routing::Rule>,
    rules: Vec<crate::routing::Rule>,
}

// 同步请求只传系统草稿中的行号。由后端按草稿顺序转换，避免界面传入
// 另一份与已勾选内容不一致的端口规则，也不会让一次同步覆盖原有端口列表。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PortSelection {
    previous: Vec<crate::routing::Rule>,
    indices: Vec<usize>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum SystemRules {
    // 旧版界面提交的是数组，继续支持仅修改系统规则。
    Legacy(Vec<crate::routing::Rule>),
    Edit {
        previous: Vec<crate::routing::Rule>,
        rules: Vec<crate::routing::Rule>,
        ports: Option<PortSelection>,
    },
}

async fn save_port_rules(
    State(context): State<AppContext>,
    Json(change): Json<RuleChange>,
) -> Result<Json<Value>, ApiError> {
    persist_rules(context, None, Some(change)).await
}

async fn save_rules(
    State(context): State<AppContext>,
    Json(draft): Json<SystemRules>,
) -> Result<Json<Value>, ApiError> {
    let (previous, rules, ports) = match draft {
        SystemRules::Legacy(rules) => (context.store.snapshot().settings.rules, rules, None),
        SystemRules::Edit {
            previous,
            rules,
            ports,
        } => (previous, rules, ports),
    };
    let ports = match ports {
        Some(PortSelection { previous, indices }) => {
            let merged = crate::routing::append_selected(&previous, &rules, &indices)
                .map_err(ApiError::bad_request)?;
            Some(RuleChange {
                previous,
                rules: merged,
            })
        }
        None => None,
    };
    persist_rules(context, Some(RuleChange { previous, rules }), ports).await
}

async fn persist_rules(
    context: AppContext,
    system: Option<RuleChange>,
    ports: Option<RuleChange>,
) -> Result<Json<Value>, ApiError> {
    // 先验证全部草稿并一次性准备两组规则需要的地理库。任何一边失败，
    // 都不能提前热更新或落盘。用户未选择同步时不读取或改写另一侧的草稿。
    let mut compiled = Vec::new();
    if let Some(change) = &system {
        compiled =
            crate::routing::compile(&change.rules, "default").map_err(ApiError::bad_request)?;
    }
    if let Some(change) = &ports {
        compiled.extend(
            crate::routing::compile_ports(&change.rules, "bound").map_err(ApiError::bad_request)?,
        );
    }
    let _guard = context.cores.refreshing.lock().await;
    let db = resources::geo(
        context.store.directory(),
        &context.store.snapshot().databases,
        &compiled,
        false,
    )
    .await
    .map_err(ApiError::bad_request)?;
    let cores = context.cores.clone();
    let result = tokio::task::spawn_blocking(move || {
        // 在生命周期锁内再次校验两份基线，防止等待地理库期间其他窗口已经提交。
        // edit_nodes_saved 会预写快照，并在任一入口或磁盘提交失败时回滚。
        cores.edit_nodes_saved(|state| {
            if let Some(change) = system {
                if state.settings.rules != change.previous {
                    return Err("系统规则已变化，请重新载入后再保存".into());
                }
                if state.settings.rules != change.rules || ports.is_some() {
                    crate::routing::compile_for(
                        &change.rules,
                        "default",
                        Some(&crate::profile::Catalog::new(state)),
                    )?;
                }
                state.settings.rules = change.rules;
            }
            if let Some(change) = ports {
                if state.port_rules != change.previous {
                    return Err("端口规则已变化，请重新载入后再保存".into());
                }
                if state.port_rules != change.rules {
                    state.port_rules = change.rules;
                    // 运行中的测试还会校验监听版本，界面不能复用旧分流下的延迟。
                    for node in state.nodes.iter_mut().filter(|n| n.enabled) {
                        node.clear_delay();
                    }
                }
            }
            state.databases = db;
            Ok(json!({"saved":true,"rules":state.settings.rules,"portRules":state.port_rules}))
        })
    })
    .await
    .map_err(|_| ApiError::internal("规则保存中断"))?
    .map_err(ApiError::bad_request)?;
    Ok(Json(result))
}

#[derive(Deserialize)]
struct LoginSetting {
    enable: Option<bool>,
}

#[cfg(target_os = "macos")]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ServiceRequest {
    action: crate::network_service::Action,
}

#[cfg(target_os = "macos")]
async fn network_service(
    State(context): State<AppContext>,
    Json(req): Json<ServiceRequest>,
) -> Result<Json<Value>, ApiError> {
    // 系统授权可能等待用户确认，不能占用 API 的异步执行线程。
    tokio::task::spawn_blocking(move || context.cores.manage_service(req.action))
        .await
        .map_err(|_| ApiError::internal("网络服务操作中断"))?
        .map(Json)
        .map_err(ApiError::bad_request)
}

// 复用桌面写请求校验。注册可能等待系统主线程，文件写入也不占用异步请求线程。
async fn shortcuts(
    axum::Extension(handle): axum::Extension<tauri::AppHandle>,
    Json(request): Json<crate::shortcuts::Request>,
) -> Result<Json<Value>, ApiError> {
    tokio::task::spawn_blocking(move || crate::shortcuts::configure(handle, request))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map(Json)
        .map_err(ApiError::bad_request)
}

// 自启动属于本机的系统设置。只在用户切换时改动注册项，恢复跨设备备份不会改变它。
async fn autostart(
    axum::Extension(handle): axum::Extension<tauri::AppHandle>,
    Json(req): Json<LoginSetting>,
) -> Result<Json<Value>, ApiError> {
    use tauri_plugin_autostart::ManagerExt;
    let login = handle.autolaunch();
    if let Some(enable) = req.enable {
        if enable {
            login.enable()
        } else {
            login.disable()
        }
        .map_err(|_| ApiError::internal("无法修改登录启动项，请检查应用位置和系统权限"))?;
    }
    let enabled = login
        .is_enabled()
        .map_err(|_| ApiError::internal("无法读取系统登录启动项"))?;
    Ok(Json(json!({"enabled":enabled})))
}

async fn check_update(
    axum::Extension(app): axum::Extension<tauri::AppHandle>,
) -> Result<Json<Value>, ApiError> {
    update::check_update(&app)
        .await
        .map(|info| {
            Json(
                serde_json::to_value(info)
                    .unwrap_or(json!({"error":"update response encoding failed"})),
            )
        })
        .map_err(ApiError::bad_request)
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct SubscriptionRequest {
    bundle: bool,
    preview: bool,
    rollback: Option<config_api::Rollback>,
    download_route: Option<DownloadRoute>,
    edit: Option<SectionEdit>,
    discard_file: bool,
    text: Option<String>,
    files: resources::Files,
    resources_only: bool,
    target: Option<(String, String)>,
    scheduled: bool,
    id: Option<String>,
    name: Option<String>,
    url: Option<String>,
}

async fn add_subscription(
    State(context): State<AppContext>,
    Json(mut payload): Json<SubscriptionRequest>,
) -> Result<Json<Value>, ApiError> {
    // 仅用户主动选择的 .pssub 文件走解包入口。远程 URL 保持原来的下载及资源校验。
    if payload.bundle {
        subscription_files::unpack(&mut payload)?;
    }
    let _guard = context.cores.refreshing.lock().await;
    let url = payload.url.unwrap_or_default();
    let download_route = payload.download_route.unwrap_or_default();
    let (body, quota) = if let Some(text) = payload.text.filter(|_| url.is_empty()) {
        (text, Default::default())
    } else {
        fetch_subscription(&url, download_route).await?
    };
    let id = new_id();
    let (mut nodes, profile, db) = resources::Import {
        root: context.store.directory(),
        id: &id,
        state: &context.store.snapshot(),
        files: &payload.files,
        force: true,
        target: None,
    }
    .load(&body)
    .await
    .map_err(ApiError::bad_request)?;

    let missing = resources::missing_geo(&profile, &db);
    let node_ids = nodes.iter().map(|node| node.id.clone()).collect::<Vec<_>>();
    let name = payload
        .name
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| {
            url::Url::parse(&url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_string))
                .unwrap_or_else(|| "订阅".into())
        });
    let subscription = Subscription {
        id: id.clone(),
        name,
        url,
        download_route,
        node_ids,
        updated_at: Some(chrono_now()),
        quota,
        profile,
    };
    context
        .cores
        // 文件导入也需要像确认订阅刷新时一样，在落盘失败时保留原状态。
        .edit_nodes_saved(|state| {
            state.nodes.append(&mut nodes);
            state.databases = db;
            state.subscriptions.push(subscription.clone());
            Ok(())
        })
        .map_err(ApiError::bad_request)?;
    Ok(Json(
        json!({"id":subscription.id,"imported":subscription.node_ids.len(),"missingGeo":missing}),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameRequest {
    download_route: Option<DownloadRoute>,
    id: String,
    name: String,
}

async fn rename_subscription(
    State(context): State<AppContext>,
    Json(payload): Json<RenameRequest>,
) -> Result<Json<Value>, ApiError> {
    context
        .store
        .update_subscription_info(&payload.id, &payload.name, payload.download_route)
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({"saved":true})))
}

#[derive(Deserialize)]
struct SectionEdit {
    #[serde(default)]
    edges: Option<[usize; 2]>,
    // 旧编辑器不传 incremental，仍按整段覆写保存，不能静默改变历史用户的语义。
    #[serde(default)]
    incremental: bool,
    #[serde(default)]
    network: Option<crate::profile_patch::NetworkPatch>,
    section: String,
    revision: String,
    // null 表示恢复订阅原值，空列表表示明确删除全部规则或代理组。
    text: Option<String>,
}
#[derive(Deserialize)]
struct DocumentRequest {
    id: String,
    section: String,
    revision: Option<String>,
}

fn revision(sub: &Subscription) -> String {
    resources::hash(
        &serde_json::to_vec(&(&sub.profile, &sub.updated_at, &sub.url)).unwrap_or_default(),
    )
}

// 原文可能含节点密码，不能通过普通状态轮询或固定来源请求头读取。
pub fn document_key() -> &'static str {
    static KEY: std::sync::LazyLock<String> = std::sync::LazyLock::new(new_id);
    &KEY
}
async fn document(
    State(ctx): State<AppContext>,
    headers: axum::http::HeaderMap,
    Json(req): Json<DocumentRequest>,
) -> Result<Json<Value>, ApiError> {
    if headers
        .get("x-portshunt-editor")
        .is_none_or(|h| h != document_key())
    {
        return Err(ApiError::bad_request("请从应用窗口编辑订阅"));
    }
    let snapshot = ctx.store.snapshot();
    let key = req.section.as_str();
    // 生效配置属于运行时目录，可以来自手动节点、自定义配置或订阅。
    // 这种只读请求仍校验应用窗口令牌；下方所有原文与编辑操作必须命中真实订阅。
    if key == "effective" || key.starts_with("effective-") {
        use crate::profile::Mode;
        let mode = match key {
            "effective" => None,
            "effective-rule" => Some(Mode::Rule),
            "effective-global" => Some(Mode::Global),
            "effective-direct" => Some(Mode::Direct),
            _ => return Err(ApiError::bad_request("未知代理模式")),
        };
        return tokio::task::spawn_blocking(move || {
            crate::profile_patch::preview(snapshot, &req.id, mode)
        })
        .await
        .map_err(|_| ApiError::internal("生成生效配置中断"))?
        .map(Json)
        .map_err(ApiError::bad_request);
    }
    let sub = snapshot
        .subscriptions
        .iter()
        .find(|s| s.id == req.id)
        .ok_or_else(|| ApiError::bad_request("订阅已删除"))?;
    if key == "history" {
        return Ok(Json(json!({
            "revision":revision(sub),"versions":sub.profile.history,"hold":sub.profile.rollback_hold,
            "incomplete":crate::profile_history::incomplete(ctx.store.directory(),sub),
            "limit":crate::profile_history::LIMIT, "maxBytes":crate::profile_history::BYTES,
        })));
    }
    if key == "network" {
        return Ok(Json(json!({
            "revision":revision(sub), "custom":!sub.profile.network_patch.is_empty(),
            "network":sub.profile.network_patch,
            "defaults":crate::profile_patch::NetworkPatch::defaults(&snapshot.settings.network)
        })));
    }
    let raw = ports::local_document(&snapshot, sub)?;
    if matches!(key, "export" | "export-bundle") {
        // 定时刷新可能在确认框停留时更换凭据。只导出用户刚刚审阅过的版本。
        if req.revision.as_deref() != Some(&revision(sub)) {
            return Err(ApiError::bad_request("订阅内容已变化，请重新打开编辑器"));
        }
        let (ext, body) =
            subscription_files::encode(ctx.store.directory(), sub, raw, key == "export-bundle")?;
        return ports::write_export("subscription", ext, &body);
    }
    let mut editor = json!({});
    let text = match key {
        "file" => raw,
        "rules" | "proxy-groups" => {
            let data =
                crate::profile_patch::source_document(&raw).map_err(ApiError::bad_request)?;
            // 必须从这一份快照取名称和覆盖值。另一订阅可以有同名组，系统
            // 代理的全局目录也可能刚刚换源。下拉选项只需名称，无需返回节点凭据。
            let group_names = sub
                .profile
                .groups
                .iter()
                .map(|g| &g.name)
                .collect::<Vec<_>>();
            let nodes = snapshot
                .nodes
                .iter()
                .filter(|n| n.subscription_id.as_deref() == Some(&sub.id))
                .map(|n| &n.name)
                .collect::<Vec<_>>();
            let providers = data
                .get("proxy-providers")
                .and_then(Value::as_object)
                .into_iter()
                .flat_map(|o| o.keys())
                .collect::<Vec<_>>();
            editor = json!({"nodes":nodes, "groups":group_names, "providers":providers,
                "incremental":!sub.profile.sections.contains_key(key),
                "edges":sub.profile.section_edges.get(key)});
            // 恢复操作先在草稿中预览。最终持久化仍通过 revision 校验并传 null。
            if sub.profile.customized(key) {
                editor["original"] = data.get(key).cloned().unwrap_or(json!([]));
            }
            let list = crate::profile_patch::section(&sub.profile, key, &data[key])
                .map_err(ApiError::bad_request)?;
            if key == "rules" {
                list.as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                serde_yaml::to_string(&list)
                    .map_err(|_| ApiError::bad_request("代理组无法转为 YAML"))?
            }
        }
        _ => return Err(ApiError::bad_request("未知编辑类型")),
    };
    Ok(Json(
        json!({"text":text,"editor":editor,"recovered":sub.profile.template.is_empty(),"revision":revision(sub),"custom":sub.profile.customized(key),
            "canBundle":key == "file" && !sub.profile.template.is_empty() && sub.profile.assets.iter().any(|a| a.kind == "file")}),
    ))
}

fn parse_section(key: &str, text: &str) -> Result<Value, String> {
    if key == "rules" {
        let rules = text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
            .map(|s| s.trim_start_matches("- "))
            .collect::<Vec<_>>();
        if rules.len() > 50000 {
            return Err("规则数量过多".into());
        }
        return Ok(json!(rules));
    }
    let mut doc = serde_yaml::from_str::<serde_yaml::Value>(text).map_err(|e| {
        format!(
            "代理组 YAML 格式错误，检查第 {} 行",
            e.location().map_or(1, |l| l.line())
        )
    })?;
    doc.apply_merge().map_err(|_| "无法展开代理组")?;
    let data = serde_json::to_value(doc).map_err(|_| "无法读取代理组")?;
    let list = data
        .get("proxy-groups")
        .unwrap_or(&data)
        .as_array()
        .ok_or("请输入代理组 YAML 列表，清空请填写 []")?;
    let mut seen = std::collections::HashSet::new();
    for g in list {
        let name = g["name"].as_str().unwrap_or_default();
        if name.trim().is_empty()
            || !seen.insert(name)
            || matches!(name, "DIRECT" | "REJECT" | "REJECT-DROP")
        {
            return Err("组名为空、重复或与内置策略冲突".into());
        }
        if !matches!(
            g["type"].as_str().unwrap_or("select"),
            "select" | "fallback" | "url-test" | "load-balance"
        ) {
            return Err(format!("不支持的组类型：{name}"));
        }
    }
    Ok(json!(list))
}

async fn refresh_subscription(
    State(context): State<AppContext>,
    Json(payload): Json<SubscriptionRequest>,
) -> Result<Json<Value>, ApiError> {
    let id = payload
        .id
        .filter(|id| !id.is_empty())
        .ok_or_else(|| ApiError::bad_request("订阅 ID 缺失"))?;
    let _refresh = context.cores.refreshing.lock().await;
    use crate::profile_history::Reason;
    let mut snapshot = context.store.snapshot();
    let old = snapshot
        .subscriptions
        .iter()
        .find(|sub| sub.id == id)
        .cloned()
        .ok_or_else(|| ApiError::bad_request("找不到该订阅"))?;
    if payload.scheduled && old.profile.rollback_hold {
        return Err(ApiError::bad_request(
            "回滚后的自动更新已暂停，请先手动刷新",
        ));
    }
    if let Some(request) = payload.rollback {
        if !payload.preview
            || payload.edit.is_some()
            || payload.resources_only
            || payload.scheduled
            || payload.url.is_some()
            || payload.download_route.is_some()
            || payload.name.is_some()
        {
            return Err(ApiError::bad_request("请先预览要回滚的配置版本"));
        }
        return config_api::Candidate::new(&snapshot, &old, Reason::Rollback)?
            .rollback(&context, old, request)
            .await?
            .submit(context.clone(), true, true)
            .await;
    }
    let reason = match payload.edit.as_ref().map(|edit| edit.section.as_str()) {
        Some("file") => Reason::File,
        Some("rules") => Reason::Rules,
        Some("proxy-groups") => Reason::Groups,
        Some("network") => Reason::Network,
        _ if payload.scheduled => Reason::Scheduled,
        _ if payload.resources_only => Reason::Resources,
        _ => Reason::Refresh,
    };
    let mut candidate = config_api::Candidate::new(&snapshot, &old, reason)?;
    let target = payload
        .target
        .as_ref()
        .map(|(category, name)| (category.as_str(), name.as_str()));
    if let Some((category, name)) = target
        && (!payload.resources_only
            || !old
                .profile
                .assets
                .iter()
                .any(|a| a.kind == "http" && a.category == category && a.name == name))
    {
        return Err(ApiError::bad_request("该远程集合已变更，请刷新页面"));
    }
    // 更换地址要先成功取得并解析订阅，失败时保留原网址、节点、代理组和端口。
    // 不回显含令牌的旧网址，用户主动提供新地址后才允许替换。
    let replacement = payload.url.as_deref().map(str::trim);
    // 手动刷新、定时刷新和旧订阅预览都必须使用已保存的路线。只有明确更换链接
    // 才能在此次请求中指定新路线，并且必须等到解析和校验全部成功后一起提交。
    if payload.download_route.is_some() && replacement.is_none() {
        return Err(ApiError::bad_request("请在编辑信息中保存下载路线"));
    }
    let route = payload.download_route.unwrap_or(old.download_route);
    if replacement.is_some() && (payload.resources_only || payload.scheduled || old.url.is_empty())
    {
        return Err(ApiError::bad_request("仅远程订阅支持手动更换地址"));
    }
    if let Some(name) = &payload.name
        && (name.trim().is_empty()
            || name.chars().count() > 80
            || name.chars().any(char::is_control))
    {
        return Err(ApiError::bad_request("请输入 1 至 80 个字符的订阅名称"));
    }
    let original = if payload.edit.is_some() {
        ports::local_document(&snapshot, &old)?
    } else {
        String::new()
    };
    let profile = &mut snapshot
        .subscriptions
        .iter_mut()
        .find(|s| s.id == id)
        .ok_or_else(|| ApiError::bad_request("订阅已删除"))?
        .profile;
    let mut file = None;
    if let Some(edit) = &payload.edit {
        if edit.revision != revision(&old)
            || replacement.is_some()
            || payload.resources_only
            || payload.scheduled
        {
            return Err(ApiError::bad_request("订阅内容已变化，请重新打开编辑器"));
        }
        let key = edit.section.as_str();
        match key {
            "file" => {
                file = Some(
                    edit.text
                        .as_ref()
                        .filter(|s| !s.trim().is_empty() && s.len() <= 8 * 1024 * 1024)
                        .ok_or_else(|| ApiError::bad_request("文件不能为空或超过 8 MB"))?
                        .clone(),
                )
            }
            "rules" | "proxy-groups" => {
                let rows = edit
                    .text
                    .as_ref()
                    .map(|text| parse_section(key, text))
                    .transpose()
                    .map_err(ApiError::bad_request)?;
                crate::profile_patch::set_section(
                    profile,
                    key,
                    rows,
                    edit.edges,
                    edit.incremental,
                    &original,
                )
                .map_err(ApiError::bad_request)?;
            }
            "network" => {
                profile.network_patch = edit.network.clone().unwrap_or_default();
            }
            _ => return Err(ApiError::bad_request("未知编辑类型")),
        }
    }
    if old.profile.local_file
        && !payload.resources_only
        && payload.edit.is_none()
        && !payload.discard_file
    {
        return Err(ApiError::bad_request("请先确认覆盖手动修改的订阅文件"));
    }
    let partial = payload.resources_only || old.url.is_empty() || payload.edit.is_some();
    let editing_file = file.is_some();
    let (body, quota) = if let Some(text) = file {
        (text, old.quota.clone())
    } else if partial {
        (ports::local_document(&snapshot, &old)?, old.quota.clone())
    } else {
        fetch_subscription(replacement.unwrap_or(&old.url), route).await?
    };
    let import = resources::Import {
        root: context.store.directory(),
        id: &id,
        state: &snapshot,
        files: &payload.files,
        force: !payload.scheduled && payload.edit.is_none(),
        target,
    };
    let (fresh, mut profile, db) = if payload.edit.is_some() {
        import.edit(&body).await
    } else {
        import.load(&body).await
    }
    .map_err(ApiError::bad_request)?;
    profile.local_file =
        !old.url.is_empty() && (editing_file || (partial && old.profile.local_file));
    // 回滚后允许继续编辑覆写。只有用户明确刷新主文件或远程集合才解除后台暂停。
    profile.rollback_hold = old.profile.rollback_hold && payload.edit.is_some();
    if payload
        .edit
        .as_ref()
        .is_some_and(|e| e.section == "proxy-groups")
    {
        crate::profile::check_removed_groups(&old.profile, &profile, &fresh)
            .map_err(ApiError::bad_request)?;
    }
    candidate.stale = profile
        .assets
        .iter()
        .filter(|a| {
            a.stale && target.is_none_or(|key| key == (a.category.as_str(), a.name.as_str()))
        })
        .count();
    candidate.fresh = fresh;
    candidate.profile = profile;
    candidate.quota = quota;
    candidate.db = db;
    candidate.replacement = replacement.map(|url| (url.to_owned(), route));
    candidate.name = payload.name;
    candidate.update_time = !partial || (old.url.is_empty() && payload.edit.is_some());
    // 预览和定时刷新也验证更新后的非活动订阅，避免自动把坏配置写入本地。
    let validate = payload.preview || payload.edit.is_some() || payload.scheduled;
    candidate
        .submit(context.clone(), payload.preview, validate)
        .await
}

async fn delete_subscription(
    State(context): State<AppContext>,
    Json(payload): Json<SubscriptionRequest>,
) -> Result<Json<Value>, ApiError> {
    let _refresh = context.cores.refreshing.lock().await;
    let _history = context.store.history_writes.lock().unwrap();
    let id = payload
        .id
        .ok_or_else(|| ApiError::bad_request("订阅 ID 缺失"))?;
    context
        .cores
        .edit_nodes_saved(|state| {
            // 轮询和确认弹窗之间来源可能已经变化，不能把无效 ID 报告为删除成功。
            if !state.subscriptions.iter().any(|sub| sub.id == id) {
                return Err("找不到该订阅，请刷新列表".into());
            }
            state.selection.choices.remove(&id);
            state
                .subscriptions
                .retain(|subscription| subscription.id != id);
            state
                .nodes
                .retain(|node| node.subscription_id.as_deref() != Some(&id));
            Ok(())
        })
        .map_err(ApiError::bad_request)?;
    context.store.reviews.lock().unwrap().discard(&id);
    if let Err(error) = crate::profile_history::clear(context.store.directory(), &id) {
        context.store.log(format!("[订阅] {error}"));
    }
    Ok(Json(json!({"deleted":true})))
}

async fn fetch_subscription(
    url: &str,
    route: DownloadRoute,
) -> Result<(String, crate::profile::Quota), ApiError> {
    let url = url::Url::parse(url).map_err(|_| ApiError::bad_request("订阅链接无效"))?;
    if !matches!(url.scheme(), "https" | "http") {
        return Err(ApiError::bad_request("订阅链接需使用 HTTP(S)"));
    }
    let client = subscription_client(
        &url,
        route,
        hyper_util::client::proxy::matcher::Matcher::from_system,
    )?;
    let response = client
        .get(url)
        .header(header::ACCEPT_ENCODING, "gzip")
        .send()
        .await
        .map_err(|e| {
            // 不把请求地址、重定向参数或代理认证信息带回界面和日志。
            let cause = if e.is_timeout() {
                "下载超时"
            } else {
                "请求失败"
            };
            let hint = match route {
                DownloadRoute::Direct => "直连，请检查网络或订阅地址",
                DownloadRoute::Proxy => "仅用代理，请检查系统代理是否可用",
                DownloadRoute::System => "跟随系统，请检查网络和代理设置",
            };
            ApiError::bad_request(format!("订阅{cause}（{hint}）"))
        })?;
    match response.status().as_u16() {
        401 => {
            return Err(ApiError::bad_request(
                "HTTP 401 · 订阅鉴权失败，请检查链接是否过期或需要更换令牌。已有本地副本仍可编辑。",
            ));
        }
        403 => {
            return Err(ApiError::bad_request(
                "HTTP 403 · 服务商拒绝访问，请核对订阅权限和下载路线，部分订阅仅允许直连。",
            ));
        }
        407 => {
            return Err(ApiError::bad_request(
                "HTTP 407 · 代理要求身份验证，请检查系统代理。",
            ));
        }
        _ => {}
    }
    let quota = crate::profile::Quota::parse(response.headers());
    let data = resources::bounded(response, 8 * 1024 * 1024)
        .await
        .map_err(ApiError::bad_request)?;
    Ok((subscription_text(data)?, quota))
}

// 部分订阅即使没有协商压缩仍会返回 gzip。压缩前后分别限长，避免异常响应过量占用内存。
fn subscription_text(mut data: Vec<u8>) -> Result<String, ApiError> {
    if data.starts_with(&[0x1f, 0x8b]) {
        use std::io::Read;
        let mut decoded = vec![];
        const LIMIT: usize = 8 * 1024 * 1024;
        flate2::read::MultiGzDecoder::new(&data[..])
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut decoded)
            .map_err(|_| ApiError::bad_request("订阅压缩数据损坏，请重新下载"))?;
        if decoded.len() > LIMIT {
            return Err(ApiError::bad_request("订阅解压后超过 8 MB"));
        }
        data = decoded;
    }
    let text = String::from_utf8(data).map_err(|_| ApiError::bad_request("订阅文本编码无效"))?;
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case("<html"))
        || trimmed
            .get(..14)
            .is_some_and(|p| p.eq_ignore_ascii_case("<!doctype html"))
    {
        return Err(ApiError::bad_request(
            "服务商返回了网页，请检查是否使用了订阅链接，或需要先登录、验证",
        ));
    }
    Ok(text)
}
#[derive(Deserialize)]
struct GeoRequest {
    kind: String,
}
async fn update_geo(
    State(context): State<AppContext>,
    Json(req): Json<GeoRequest>,
) -> Result<Json<Value>, ApiError> {
    let _guard = context.cores.refreshing.lock().await;
    if !resources::GEO.iter().any(|(k, _)| *k == req.kind) {
        return Err(ApiError::bad_request("未知数据库"));
    }
    let db = resources::geo(
        context.store.directory(),
        &context.store.snapshot().databases,
        &[format!("{},", req.kind)],
        true,
    )
    .await
    .map_err(ApiError::bad_request)?;
    context
        .cores
        .edit_nodes(|s| {
            s.databases = db;
            Ok(())
        })
        .map_err(ApiError::bad_request)?;
    context.store.save().map_err(ApiError::internal)?;
    Ok(Json(json!({"updated":true})))
}
fn subscription_client(
    url: &url::Url,
    route: DownloadRoute,
    system: impl FnOnce() -> hyper_util::client::proxy::matcher::Matcher,
) -> Result<reqwest::Client, ApiError> {
    let builder = reqwest::Client::builder()
        .user_agent(concat!("clash.meta PortShunt/", env!("CARGO_PKG_VERSION")))
        .referer(false)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30));
    let builder = match route {
        // 直连不读取环境变量和平台代理。该设置只作用于当前客户端，不会关闭其他应用的代理。
        DownloadRoute::Direct => builder.no_proxy(),
        DownloadRoute::System => builder,
        DownloadRoute::Proxy => {
            // reqwest 默认在没有匹配代理时直连。先按协议和主机匹配，未匹配（包括
            // 系统例外）就停止，再对整条重定向链固定同一代理，不让私有链接意外直连。
            let origin = url
                .origin()
                .ascii_serialization()
                .parse::<Uri>()
                .map_err(|_| ApiError::bad_request("订阅地址无效"))?;
            let selected = system().intercept(&origin).ok_or_else(|| {
                ApiError::bad_request(
                    "此链接没有匹配的系统代理，请先开启系统代理或检查代理例外。未尝试直连。",
                )
            })?;
            if !matches!(selected.uri().scheme_str(), Some("http" | "https")) {
                return Err(ApiError::bad_request(
                    "仅用代理需要 HTTP 或 HTTPS 系统代理，未尝试直连",
                ));
            }
            let mut proxy = reqwest::Proxy::all(selected.uri().to_string())
                .map_err(|_| ApiError::bad_request("系统代理地址无效，未尝试直连"))?;
            if let Some(auth) = selected.basic_auth() {
                proxy = proxy.custom_http_auth(auth.clone());
            }
            builder.no_proxy().proxy(proxy)
        }
    };
    builder
        .build()
        .map_err(|_| ApiError::internal("无法创建订阅下载请求"))
}

fn chrono_now() -> String {
    // 用 UTC ISO-8601 统一标记订阅更新时间，避免因设备时区不同产生歧义。
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    chrono::DateTime::<chrono::Utc>::from_timestamp(seconds as i64, 0)
        .map(|time| time.to_rfc3339())
        .unwrap_or_else(|| seconds.to_string())
}

async fn static_file(uri: Uri) -> Response {
    let requested = uri.path().trim_start_matches('/');
    let path = if requested.is_empty() {
        "index.html"
    } else {
        requested
    };
    let Some(file) = Frontend::get(path).or_else(|| Frontend::get("index.html")) else {
        return (StatusCode::NOT_FOUND, "应用界面资源缺失").into_response();
    };
    let content_type = mime_guess::from_path(path)
        .first_or_octet_stream()
        .to_string();
    (
        [(header::CONTENT_TYPE, content_type)],
        Body::from(file.data),
    )
        .into_response()
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    message: String,
}
impl ApiError {
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }
    fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({"error":self.message}))).into_response()
    }
}

pub fn bind_local_server() -> Result<(std::net::TcpListener, SocketAddr), String> {
    for port in 23_456..23_466 {
        match std::net::TcpListener::bind(("127.0.0.1", port)) {
            Ok(listener) => {
                listener.set_nonblocking(true).map_err(|e| e.to_string())?;
                return Ok((listener, SocketAddr::from(([127, 0, 0, 1], port))));
            }
            Err(_) => continue,
        }
    }
    Err("应用本地端口 23456–23465 都已被占用".into())
}

/// 用每个订阅上一次成功时间来安排刷新。启动和唤醒时只补一次过期请求，失败也不会每秒重试。
pub async fn schedule_refresh(context: AppContext) {
    let mut attempts = std::collections::HashMap::<String, chrono::DateTime<chrono::Utc>>::new();
    loop {
        tokio::time::sleep(Duration::from_secs(20)).await;
        let (interval, subscriptions) = {
            let s = context.store.data.read().unwrap();
            (s.settings.refresh_minutes, s.subscriptions.clone())
        };
        // 集合有独立的秒级更新周期，不依赖整份订阅的刷新开关。失败时限制重试频率。
        let now = chrono::Utc::now();
        for sub in &subscriptions {
            let key = format!("assets-{}", sub.id);
            if !sub.profile.rollback_hold
                && sub.profile.assets.iter().any(resources::Asset::due)
                && !attempts
                    .get(&key)
                    .is_some_and(|at| (now - *at).num_seconds() < 60)
            {
                attempts.insert(key, now);
                let request = SubscriptionRequest {
                    id: Some(sub.id.clone()),
                    resources_only: true,
                    scheduled: true,
                    ..Default::default()
                };
                if refresh_subscription(State(context.clone()), Json(request))
                    .await
                    .is_err()
                {
                    context.store.log("[集合更新] 更新失败，已保留原配置");
                }
            }
        }
        let snap = context.store.snapshot();
        if snap.settings.network.geo_auto {
            for a in snap.databases.values().filter(|a| a.due()) {
                if attempts
                    .get(&a.name)
                    .is_some_and(|at| (now - *at).num_minutes() < 60)
                {
                    continue;
                }
                attempts.insert(a.name.clone(), now);
                if update_geo(
                    State(context.clone()),
                    Json(GeoRequest {
                        kind: a.name.clone(),
                    }),
                )
                .await
                .is_err()
                {
                    context
                        .store
                        .log(format!("[地理库] {} 更新失败，已保留原库", a.name));
                }
            }
        }
        if interval == 0 {
            attempts.retain(|k, _| {
                k.starts_with("assets-") || resources::GEO.iter().any(|(kind, _)| k == kind)
            });
            continue;
        }
        attempts.retain(|id, _| {
            resources::GEO.iter().any(|(kind, _)| kind == id)
                || subscriptions
                    .iter()
                    .any(|s| s.id == id.trim_start_matches("assets-"))
        });
        for sub in subscriptions
            .into_iter()
            .filter(|s| !s.url.is_empty() && !s.profile.local_file && !s.profile.rollback_hold)
        {
            if context.store.data.read().unwrap().settings.refresh_minutes != interval {
                break;
            }
            let last = sub
                .updated_at
                .as_deref()
                .and_then(|s| s.parse::<chrono::DateTime<chrono::Utc>>().ok())
                .max(attempts.get(&sub.id).copied());
            let now = chrono::Utc::now();
            if last
                .is_some_and(|time| time <= now && (now - time).num_minutes() < i64::from(interval))
            {
                continue;
            }
            attempts.insert(sub.id.clone(), now);
            let request = SubscriptionRequest {
                id: Some(sub.id),
                name: None,
                url: None,
                scheduled: true,
                ..Default::default()
            };
            let result = refresh_subscription(State(context.clone()), Json(request)).await;
            // 只记录订阅显示名。服务端错误可能包含令牌和节点原文，不能整段拼入日志。
            match result {
                Ok(_) => context.store.log(format!("[自动刷新] {} 已更新", sub.name)),
                Err(_) => context.store.log(format!(
                    "[自动刷新] {} 更新失败，已保留上次数据，请尝试手动刷新",
                    sub.name
                )),
            }
        }
    }
}

#[derive(Deserialize)]
struct CheckProfile {
    source: String,
}
async fn validate_profile(
    State(context): State<AppContext>,
    Json(payload): Json<CheckProfile>,
) -> Result<Json<Value>, ApiError> {
    let _lock = context.cores.refreshing.lock().await;
    let manager = context.cores.clone();
    let skipped = tokio::task::spawn_blocking(move || manager.validate_profile(payload.source))
        .await
        .map_err(|_| ApiError::internal("内核检查中断"))?
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({"skipped":skipped})))
}

// 单独按需查询，避免几万条域名规则跟随普通界面轮询重复传输。
async fn rule_list(State(context): State<AppContext>) -> Json<Value> {
    let state = context.store.snapshot();
    let catalog = crate::profile::Catalog::new(&state);
    if catalog.source.starts_with("custom:") {
        let mut rules = catalog.compiled;
        // 还原面向人的所有组名，避免在规则列表中展示内部代理别名。
        for rule in &mut rules {
            let mut fields = rule.split(',').map(str::to_owned).collect::<Vec<_>>();
            if let Some(target) = fields.get_mut(2)
                && let Some(group) = catalog
                    .groups
                    .iter()
                    .find(|g| crate::profile::alias(&g.id) == *target)
            {
                *target = group.name.clone();
                *rule = fields.join(",");
            }
        }
        return Json(json!({"source":catalog.source,"custom":true,"rules":rules}));
    }
    let sub = state.subscriptions.iter().find(|s| s.id == catalog.source);
    Json(
        json!({"source":catalog.source,"overrides":sub.map(|s|&s.profile.overrides),"rules":sub.map(|s|&s.profile.rules)}),
    )
}
async fn backup(
    State(context): State<AppContext>,
    Json(req): Json<crate::backup::Request>,
) -> Result<Json<Value>, ApiError> {
    crate::backup::run(context, req)
        .await
        .map(Json)
        .map_err(ApiError::bad_request)
}
#[derive(Deserialize)]
struct Overrides {
    source: String,
    text: String,
}
async fn save_overrides(
    State(context): State<AppContext>,
    Json(req): Json<Overrides>,
) -> Result<Json<Value>, ApiError> {
    let _lock = context.cores.refreshing.lock().await;
    let rules = req
        .text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
        .map(|s| s.trim_start_matches("- ").to_owned())
        .collect::<Vec<_>>();
    let mut snapshot = context.store.snapshot();
    let before = crate::profile::Catalog::new(&snapshot);
    if before.source != req.source || rules.len() > 2000 {
        return Err(ApiError::bad_request("来源已改变或规则超出 2000 条"));
    }
    let sub = snapshot
        .subscriptions
        .iter_mut()
        .find(|s| s.id == req.source)
        .ok_or_else(|| ApiError::bad_request("请先选择订阅"))?;
    for rule in &rules {
        if let Some(name) = rule
            .strip_prefix("RULE-SET,")
            .and_then(|v| v.split(',').next())
            && !sub
                .profile
                .assets
                .iter()
                .any(|a| a.category == "rule" && a.name == name.trim())
        {
            return Err(ApiError::bad_request("引用的规则集合不存在"));
        }
    }
    let old = sub.clone();
    let mut candidate =
        config_api::Candidate::new(&snapshot, &old, crate::profile_history::Reason::Overrides)?;
    candidate.profile = old.profile;
    candidate.profile.overrides = rules.clone();
    candidate.fresh = snapshot
        .nodes
        .iter()
        .filter(|n| n.subscription_id.as_ref() == Some(&req.source))
        .cloned()
        .collect();
    candidate.db = resources::geo(
        context.store.directory(),
        &snapshot.databases,
        &rules,
        false,
    )
    .await
    .map_err(ApiError::bad_request)?;
    let _ = candidate.submit(context.clone(), false, true).await?;
    Ok(Json(json!({"saved":true})))
}
#[derive(Deserialize)]
struct TunRequest {
    enable: Option<bool>,
}
async fn tun(
    State(context): State<AppContext>,
    Json(req): Json<TunRequest>,
) -> Result<Json<Value>, ApiError> {
    // TUN 由系统内核按会话管理，禁止订阅或上次未退出的状态自行接管系统路由。
    let active = tokio::task::spawn_blocking(move || context.cores.set_tun(req.enable))
        .await
        .map_err(|_| ApiError::internal("虚拟网卡操作中断"))?
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({"enabled":active})))
}
#[path = "diagnostics.rs"]
mod diagnostics;
#[path = "exit_quality.rs"]
mod exit_quality;
#[path = "port_health.rs"]
pub(crate) mod port_health;
#[path = "port_transfer.rs"]
mod port_transfer;
#[path = "ports.rs"]
mod ports;
#[derive(Deserialize)]
struct HistoryRequest {
    action: String,
    period: String,
    scope: String,
}
async fn history(
    State(ctx): State<AppContext>,
    Json(req): Json<HistoryRequest>,
) -> Result<Json<Value>, ApiError> {
    // 变更记录偏好或清空时需要同步落盘，避免阻塞 API 的异步执行器。
    tokio::task::spawn_blocking(move || {
        let mut view = ctx.cores.history.lock().unwrap().query(
            &req.action,
            &req.period,
            &req.scope,
            chrono::Local::now().date_naive(),
        )?;
        if req.action == "clear" {
            ctx.cores.usage.lock().unwrap().icon_paths.clear();
        }
        // 释放历史锁再查询图标，避免慢磁盘、系统图标服务阻塞下一次采样。
        // 输入来自榜单而非前端文件名，接口只发送去重后的 PNG。
        if let Some(apps) = view["totals"]["apps"].as_object() {
            let mut names: Vec<_> = apps.iter().collect();
            names.sort_by_key(|(_, n)| std::cmp::Reverse(n.as_u64().unwrap_or_default()));
            let paths = {
                let usage = ctx.cores.usage.lock().unwrap();
                names
                    .into_iter()
                    .take(128)
                    .map(|(name, _)| {
                        (
                            name.clone(),
                            usage.icon_paths.get(name).cloned().unwrap_or_default(),
                        )
                    })
                    .collect()
            };
            view["icons"] = json!(crate::app_icon::history_icons(paths));
        }
        Ok::<_, String>(view)
    })
    .await
    .map_err(|_| ApiError::internal("历史查询失败"))?
    .map(Json)
    .map_err(ApiError::bad_request)
}

#[path = "monitor_api.rs"]
mod monitor_api;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pasted_hosts_and_proxies_keep_the_dial_target_across_restarts() {
        // 没有代理组和规则的 YAML 也要作为一个独立来源处理，确保重启和再次解析
        // 不会替换掉展示域名，也不会对已经编译的别名再次执行重写。
        let root = std::env::temp_dir().join(new_id());
        let file = root.join("state.json");
        let store = StateStore::from_file(file.clone());
        let ctx = AppContext {
            cores: CoreManager::new(store.clone()),
            store,
        };
        let text = "hosts: {edge.example: relay.example}\nproxies: [{name: test, type: ss, server: edge.example, port: 443, cipher: aes-128-gcm, password: fixture}]";
        let result = import_nodes(State(ctx), Json(ImportRequest { links: text.into() }))
            .await
            .unwrap();
        let state = StateStore::from_file(file).snapshot();
        assert_eq!(result.0["id"], state.subscriptions[0].id);
        assert_eq!(state.subscriptions[0].profile.template, text);
        assert_eq!(state.nodes[0].server, "edge.example");
        assert_eq!(state.nodes[0].proxy["server"], "relay.example");
        let _ = std::fs::remove_dir_all(root);
    }

    // 两个出口只在回环接收 CONNECT 并拒绝转发，不会连接公网。让第二项等待第一行
    // 已被界面读取的信号，确保快端口无需等整批，错误结果也严格归属原来的监听端口。
    #[cfg(not(feature = "signed-helpers"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn fixed_ports_stream_before_the_last_upstream_finishes() {
        use futures_util::StreamExt;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let root = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let ctx = AppContext {
            cores: CoreManager::new(store.clone()),
            store,
        };
        let mut held = vec![];
        let mut peers = tokio::task::JoinSet::new();
        let gate = Arc::new(tokio::sync::Notify::new());
        for index in 0..2 {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let remote = listener.local_addr().unwrap().port();
            let (port, pair) = crate::core::reserve_test_port();
            held.push(pair);
            let mut node = parse_import(
                &format!(
                    "proxies: [{{name: p{index}, type: http, server: 127.0.0.1, port: {remote}}}]"
                ),
                None,
            )
            .unwrap()
            .remove(0);
            node.enabled = true;
            node.local_port = port;
            ctx.store.data.write().unwrap().nodes.push(node);
            let gate = gate.clone();
            peers.spawn(async move {
                let mut input = BufReader::new(listener.accept().await.unwrap().0);
                let mut request = String::new();
                while !request.ends_with("\r\n\r\n") {
                    assert!(input.read_line(&mut request).await.unwrap() > 0);
                }
                assert!(request.starts_with("CONNECT www.gstatic.com:443 "));
                if index == 1 {
                    gate.notified().await;
                }
                input
                    .get_mut()
                    .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                    .await
                    .unwrap();
            });
        }
        drop(held);
        ctx.cores.start().unwrap();
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            header::ACCEPT,
            header::HeaderValue::from_static("application/x-ndjson"),
        );
        let response = test_connections(State(ctx.clone()), headers).await.unwrap();
        let mut stream = response.into_body().into_data_stream();
        for index in 0..3 {
            let line = tokio::time::timeout(Duration::from_secs(6), stream.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let row: Value = serde_json::from_slice(&line).unwrap();
            if index < 2 {
                let node = &ctx.store.snapshot().nodes[index];
                assert_eq!(row["port"], node.local_port);
                assert_eq!(row["id"], node.id);
                assert_eq!(row["success"], false);
                if index == 0 {
                    gate.notify_one();
                }
            } else {
                assert_eq!(row, json!({"done":true,"count":2}));
            }
        }
        assert!(stream.next().await.is_none());
        while let Some(result) = peers.join_next().await {
            result.unwrap();
        }
        ctx.cores.stop().unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn preferences_save_while_refreshing_without_overwriting_rules() {
        let file = std::env::temp_dir().join(format!("{}.json", new_id()));
        let store = StateStore::from_file(file.clone());
        let context = AppContext {
            cores: CoreManager::new(store.clone()),
            store,
        };
        let mut stale = context.store.snapshot().settings;
        let _ = save_hide_on_close(State(context.clone()), Json(false))
            .await
            .unwrap();
        let _ = save_proxy_restore(State(context.clone()), Json(true))
            .await
            .unwrap();
        let rules = vec![crate::routing::Rule {
            kind: crate::routing::Kind::Domain,
            value: "example.org".into(),
            action: crate::routing::Action::Direct,
        }];
        let _ = save_rules(
            State(context.clone()),
            Json(SystemRules::Legacy(rules.clone())),
        )
        .await
        .unwrap();
        // 模拟订阅在网络上等待。偏好保存必须先返回，且旧表单中的空规则不能清掉新规则。
        let _downloading = context.cores.refreshing.lock().await;
        stale.network.geo_auto = true;
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            save_settings(State(context.clone()), Json(stale)),
        )
        .await
        .unwrap()
        .unwrap();
        let result = StateStore::from_file(file.clone()).snapshot();
        assert!(result.settings.network.geo_auto);
        assert!(!result.settings.hide_on_close);
        assert!(result.settings.restore_system_proxy);
        assert!(!result.resume_system_proxy);
        assert!(result.close_preference_set);
        assert_eq!(result.settings.rules, rules);
        drop(_downloading);
        let _ = save_rules(State(context.clone()), Json(SystemRules::Legacy(vec![])))
            .await
            .unwrap();
        assert!(
            StateStore::from_file(file.clone())
                .snapshot()
                .settings
                .network
                .geo_auto
        );
        std::fs::remove_file(file).unwrap();
    }

    #[tokio::test]
    async fn selected_rules_commit_together_and_reject_stale_windows() {
        let file = std::env::temp_dir().join(format!("{}.json", new_id()));
        let store = StateStore::from_file(file.clone());
        let ctx = AppContext {
            cores: CoreManager::new(store.clone()),
            store,
        };
        let change = |previous: Value, index: usize| {
            serde_json::from_value::<SystemRules>(json!({
                "previous":[],
                "rules":[{"kind":"domain","value":"local.example","action":"direct"},
                         {"kind":"suffix","value":"private.example","action":"reject"}],
                "ports":{"previous":previous,"indices":[index]}
            }))
            .unwrap()
        };
        // 端口已被另一个窗口修改，系统侧也必须保持不变。
        let stale = change(json!([{"kind":"port","value":"53","action":"drop"}]), 1);
        assert!(save_rules(State(ctx.clone()), Json(stale)).await.is_err());
        assert!(ctx.store.snapshot().settings.rules.is_empty());
        assert!(
            save_rules(State(ctx.clone()), Json(change(json!([]), 9)))
                .await
                .is_err()
        );
        let _ = save_rules(State(ctx.clone()), Json(change(json!([]), 1)))
            .await
            .unwrap();
        let saved = StateStore::from_file(file.clone()).snapshot();
        assert_eq!(saved.settings.rules.len(), 2);
        assert_eq!(saved.port_rules, saved.settings.rules[1..]);
        assert!(
            save_rules(State(ctx.clone()), Json(change(json!(saved.port_rules), 0)))
                .await
                .is_err()
        );
        assert_eq!(ctx.store.snapshot().port_rules, saved.port_rules);
        std::fs::remove_file(file).unwrap();
    }

    #[tokio::test]
    async fn toolbar_sets_only_the_theme() {
        let file = std::env::temp_dir().join(format!("{}.json", new_id()));
        let store = StateStore::from_file(file.clone());
        let context = AppContext {
            cores: CoreManager::new(store.clone()),
            store,
        };
        let mut expected = context.store.snapshot().settings;
        expected.base_port = 24321;
        let _ = save_settings(State(context.clone()), Json(expected.clone()))
            .await
            .unwrap();
        for theme in ["black", "white"] {
            let _ = save_theme(State(context.clone()), Json(theme.into()))
                .await
                .unwrap();
            expected.theme = theme.into();
            let saved = StateStore::from_file(file.clone()).snapshot();
            assert_eq!(json!(saved.settings), json!(expected));
        }
        assert!(
            save_theme(State(context), Json("invalid".into()))
                .await
                .is_err()
        );
        std::fs::remove_file(file).unwrap();
    }

    // 直接走保存接口并从磁盘重新加载，确保纯黑和旧版深蓝不会在重启时互相覆盖。
    #[tokio::test]
    async fn dark_themes_round_trip_independently() {
        let file = std::env::temp_dir().join(format!("{}.json", new_id()));
        let store = StateStore::from_file(file.clone());
        let context = AppContext {
            cores: CoreManager::new(store.clone()),
            store,
        };
        for theme in ["black", "pure-black", "black"] {
            let mut settings = context.store.snapshot().settings;
            settings.theme = theme.into();
            let _ = save_settings(State(context.clone()), Json(settings))
                .await
                .unwrap();
            let saved = StateStore::from_file(file.clone()).snapshot();
            assert_eq!(saved.settings.theme, theme);
        }
        std::fs::remove_file(file).unwrap();
    }

    #[tokio::test]
    async fn subscription_download_routes_do_not_fall_back() {
        use hyper_util::client::proxy::matcher::Matcher;
        // 两个本地监听分别扮演订阅源和代理。代理不转发，返回独立标记，
        // 因此能区分应用真正连接了谁，而不触碰操作系统的代理设置。
        let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = url::Url::parse(&format!(
            "http://{}/sub?token=fixture",
            origin.local_addr().unwrap()
        ))
        .unwrap();
        let proxy_addr = proxy.local_addr().unwrap();
        let destination = url.join("/result").unwrap().to_string();
        let direct_server = tokio::spawn(async move {
            let app = Router::new()
                .route("/sub", get(|| async { "direct" }))
                .route("/result", get(|| async { "wrong" }));
            axum::serve(origin, app).await.unwrap()
        });
        let proxy_server = tokio::spawn(async move {
            let app = Router::new()
                .route(
                    "/sub",
                    get(move |uri: Uri| async move {
                        assert!(uri.authority().is_some());
                        axum::response::Redirect::temporary(&destination)
                    }),
                )
                .route("/result", get(|| async { "proxy" }));
            axum::serve(proxy, app).await.unwrap()
        });
        let direct =
            subscription_client(&url, DownloadRoute::Direct, || panic!("直连无需读取代理"))
                .unwrap();
        assert_eq!(
            direct
                .get(url.clone())
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
            "direct"
        );
        let configured = || {
            Matcher::builder()
                .all(format!("http://{proxy_addr}"))
                .build()
        };
        let via = subscription_client(&url, DownloadRoute::Proxy, configured).unwrap();
        assert_eq!(
            via.get(url.clone())
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
            "proxy"
        );
        for matcher in [
            Matcher::builder().build(),
            Matcher::builder()
                .all(format!("http://{proxy_addr}"))
                .no("127.0.0.1")
                .build(),
        ] {
            let err = subscription_client(&url, DownloadRoute::Proxy, || matcher).unwrap_err();
            assert!(err.message.contains("未尝试直连"));
            assert!(!err.message.contains("fixture"));
        }
        proxy_server.abort();
        let _ = proxy_server.await;
        let unavailable = subscription_client(&url, DownloadRoute::Proxy, configured).unwrap();
        assert!(unavailable.get(url).send().await.is_err());
        direct_server.abort();
    }

    #[test]
    fn legacy_subscriptions_keep_system_route_and_invalid_choices_are_rejected() {
        let old: Subscription = serde_json::from_value(
            json!({"id":"old","name":"old","url":"https://example.org","nodeIds":[]}),
        )
        .unwrap();
        assert_eq!(old.download_route, DownloadRoute::System);
        assert!(
            serde_json::from_value::<SubscriptionRequest>(json!({"downloadRoute":"invalid"}))
                .is_err()
        );
    }

    // 用临时文件和本机订阅源走一遍完整接口，确认改名无需重新下载，刷新后还能留住名称及端口。
    #[tokio::test]
    async fn offline_edit_after_unauthorized_and_port_recovery() {
        let dir = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(dir.join("state.json"));
        let context = AppContext {
            cores: CoreManager::new(store.clone()),
            store: store.clone(),
        };
        let sock = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = sock.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(
                sock,
                Router::new().route("/expired", get(|| async { StatusCode::UNAUTHORIZED })),
            )
            .await
            .unwrap();
        });
        let body = "proxies:\n  - {name: Sample, type: http, server: localhost, port: 8443}\nproxy-groups:\n  - {name: Main, type: select, proxies: [Sample, DIRECT]}\nrules: [\"MATCH,Main\"]";
        let added = add_subscription(
            State(context.clone()),
            Json(SubscriptionRequest {
                text: Some(body.into()),
                ..Default::default()
            }),
        )
        .await
        .unwrap()
        .0;
        let id = added["id"].as_str().unwrap().to_string();
        {
            let mut s = store.data.write().unwrap();
            s.subscriptions[0].profile.template.clear();
            s.subscriptions[0].url = format!("http://{addr}/expired?secret=private");
            s.nodes[0].enabled = true;
            s.nodes[0].local_port = 20001;
            s.ports.entry(20001).or_default().note = "browser".into();
        }
        let err = refresh_subscription(
            State(context.clone()),
            Json(SubscriptionRequest {
                id: Some(id.clone()),
                ..Default::default()
            }),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("401") && !err.message.contains("private"));
        server.abort();
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("x-portshunt-editor", document_key().parse().unwrap());
        for (key, expected) in [
            ("file", "Sample"),
            ("rules", "MATCH,Main"),
            ("proxy-groups", "Main"),
        ] {
            let doc = document(
                State(context.clone()),
                headers.clone(),
                Json(DocumentRequest {
                    id: id.clone(),
                    section: key.into(),
                    revision: None,
                }),
            )
            .await
            .unwrap()
            .0;
            assert!(doc["text"].as_str().unwrap().contains(expected));
            assert_eq!(doc["recovered"], true);
        }
        for (key, text) in [
            ("rules", "MATCH,DIRECT"),
            ("file", &body.replace("Sample", "New")),
        ] {
            let req=serde_json::from_value(json!({"id":id,"edit":{"section":key,"revision":revision(&store.snapshot().subscriptions[0]),"text":text}})).unwrap();
            let _ = refresh_subscription(State(context.clone()), Json(req))
                .await
                .unwrap();
        }
        let mut state = StateStore::from_file(dir.join("state.json")).snapshot();
        assert_eq!(state.blocked(), vec![20001]);
        state.nodes[0].enabled = true;
        state.assign_selected().unwrap();
        assert_ne!(state.nodes[0].local_port, 20001);
        let req = serde_json::from_value(
            json!({"port":20001,"note":"browser","tags":["work"],"target":state.nodes[0].id}),
        )
        .unwrap();
        let _ = ports::change(State(context), Json(req)).await.unwrap();
        let state = store.snapshot();
        assert!(state.blocked().is_empty());
        assert_eq!(state.nodes[0].local_port, 20001);
        assert_eq!(state.ports[&20001].tags, ["work"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn unnamed_import_rename_refresh_and_restart() {
        let file = std::env::temp_dir().join(format!("{}.json", new_id()));
        let store = StateStore::from_file(file.clone());
        // 正在运行的客户端可能已监听 20001。先为这份临时配置预留独立的
        // TCP 和 UDP 端口，既不干扰真实代理，也能精确验证刷新前后的端口值。
        let (initial_port, reservation) = crate::core::reserve_test_port();
        store.data.write().unwrap().settings.base_port = initial_port;
        let cores = CoreManager::new(store.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app=router(AppContext{store,cores},addr).route("/fixture",get(||async {
            ([("Subscription-Userinfo","upload=1024; download=3072; total=8192; expire=1800000000")],"proxies:\n  - {name: Sample, type: ss, server: localhost, port: 8443, cipher: aes-128-gcm, password: fixture}\nproxy-groups:\n  - {name: Main, type: select, proxies: [Sample, DIRECT]}\nrules: [\"MATCH,DIRECT\"]\n")
        }));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let origin = format!("http://{addr}");
        let post = |path: &str, body: Value| {
            client
                .post(format!("{origin}/api/{path}"))
                .header("Origin", &origin)
                .header("X-PortShunt-UI", crate::api::ui_key())
                .json(&body)
                .send()
        };
        // 模拟非应用窗口请求，确认文件操作在读取请求体之前就会被拒绝。
        for path in ["backup", "ports/export", "ports/import"] {
            let denied = post(path, json!({})).await.unwrap();
            assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        }
        #[cfg(target_os = "macos")]
        {
            // 即使本机进程仿造了网页来源和旧版固定请求头，也不能调用网络服务。
            let denied = client
                .post(format!("{origin}/api/network-service"))
                .header("Origin", &origin)
                .header("X-PortShunt-UI", "1")
                .json(&json!({"action":"status"}))
                .send()
                .await
                .unwrap();
            assert_eq!(denied.status(), StatusCode::FORBIDDEN);
            let invalid = post("network-service", json!({"action":"status","path":"/tmp"}))
                .await
                .unwrap();
            assert_eq!(invalid.status(), StatusCode::UNPROCESSABLE_ENTITY);
        }
        let imported = post(
            "subscriptions/add",
            json!({"url":format!("{origin}/fixture?example=private")}),
        )
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
        let id = &imported["id"];
        let initial = StateStore::from_file(file.clone()).snapshot();
        assert_eq!(initial.subscriptions[0].name, "127.0.0.1");
        assert_eq!(
            initial.subscriptions[0].download_route,
            DownloadRoute::Direct
        );
        // 单改路线不用重新请求订阅，也不会改变已有节点或触发更新时间。
        for route in [DownloadRoute::Proxy, DownloadRoute::Direct] {
            post(
                "subscriptions/rename",
                json!({"id":id,"name":"Demo","downloadRoute":route}),
            )
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
            let saved = StateStore::from_file(file.clone()).snapshot();
            assert_eq!(saved.subscriptions[0].download_route, route);
            assert_eq!(
                saved.subscriptions[0].updated_at,
                initial.subscriptions[0].updated_at
            );
            assert_eq!(saved.nodes[0].id, initial.nodes[0].id);
        }
        let node = &initial.nodes[0].id;
        post("assign", json!({}))
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert_eq!(
            StateStore::from_file(file.clone()).snapshot().nodes[0].local_port,
            0
        );
        // 只有启用节点时才应分配端口。此时才归还预留，让真实分配逻辑探测它。
        drop(reservation);
        post("nodes/enabled", json!({"ids":[node],"enabled":true}))
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert_eq!(
            StateStore::from_file(file.clone()).snapshot().nodes[0].local_port,
            initial_port
        );
        post("nodes/favorite", json!({"id":node,"favorite":true}))
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        post("subscriptions/rename", json!({"id":id,"name":" 家庭网络 "}))
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        post("subscriptions/refresh", json!({"id":id}))
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let view = client
            .get(format!("{origin}/api/state"))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(view["subscriptions"][0]["name"], "家庭网络");
        assert_eq!(view["subscriptions"][0]["downloadRoute"], "direct");
        assert_eq!(view["subscriptions"][0]["quota"]["total"], 8192);
        assert_eq!(view["catalog"]["groups"][1]["selected"], *node);
        assert!(!view.to_string().contains("example=private"));
        assert!(view["nodes"][0].get("proxy").is_none());
        assert_eq!(
            post(
                "system-proxy",
                json!({"action":"select","source":id,"group":"default","member":"missing"})
            )
            .await
            .unwrap()
            .status(),
            StatusCode::BAD_REQUEST
        );
        let saved = StateStore::from_file(file.clone()).snapshot();
        assert_eq!(saved.subscriptions[0].name, "家庭网络");
        assert_eq!(&saved.nodes[0].id, node);
        assert!(saved.nodes[0].enabled && saved.nodes[0].favorite);
        assert_eq!(saved.nodes[0].local_port, initial_port);
        // 地址失效必须保留原订阅和端口。等待新订阅完整解析后，才能替换旧链接。
        assert!(
            post(
                "subscriptions/refresh",
                json!({"id":id,"url":"invalid", "downloadRoute":"proxy"})
            )
            .await
            .unwrap()
            .status()
            .is_client_error()
        );
        let saved = StateStore::from_file(file.clone()).snapshot();
        assert!(saved.subscriptions[0].url.ends_with("example=private"));
        assert_eq!(saved.subscriptions[0].download_route, DownloadRoute::Direct);
        assert!(
            post(
                "subscriptions/refresh",
                json!({"id":id,"url":format!("{origin}/missing")})
            )
            .await
            .unwrap()
            .status()
            .is_client_error()
        );
        assert!(
            post("nodes/edit", json!({"id":node,"localPort":23456}))
                .await
                .unwrap()
                .status()
                .is_client_error()
        );
        let (chosen, held) = crate::core::reserve_test_port();
        drop(held);
        post("nodes/edit", json!({"id":node,"localPort":chosen}))
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        post(
            "subscriptions/refresh",
            json!({"id":id,"url":format!("{origin}/fixture?replaced")}),
        )
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
        let saved = StateStore::from_file(file.clone()).snapshot();
        assert!(saved.subscriptions[0].url.ends_with("?replaced"));
        assert_eq!(saved.nodes[0].local_port, chosen);
        // 所有区块通过同一份订阅 ID 和版本校验保存。验证跨刷新保留、失效草稿与失败回滚。
        let read = |section: &str| {
            client
                .post(format!("{origin}/api/subscriptions/document"))
                .header("Origin", &origin)
                .header("X-PortShunt-UI", ui_key())
                .header("X-PortShunt-Editor", document_key())
                .json(&json!({"id":id,"section":section}))
                .send()
        };
        assert!(
            post("subscriptions/document", json!({"id":id,"section":"file"}))
                .await
                .unwrap()
                .status()
                .is_client_error()
        );
        let get = |section| async move {
            read(section)
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        };
        let group = get("proxy-groups").await;
        assert!(group["text"].as_str().unwrap().contains("Main"));
        let change = |section: &str, revision: &Value, text: &str| {
            post(
                "subscriptions/refresh",
                json!({"id":id,"edit":{"section":section,"revision":revision,"text":text}}),
            )
        };
        assert!(
            change(
                "proxy-groups",
                &group["revision"],
                "- {name: Loop, proxies: [Loop]}"
            )
            .await
            .unwrap()
            .status()
            .is_client_error()
        );
        change(
            "proxy-groups",
            &group["revision"],
            "- {name: Work, type: select, proxies: [Sample]}",
        )
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
        assert!(
            change("rules", &group["revision"], "MATCH,DIRECT")
                .await
                .unwrap()
                .status()
                .is_client_error()
        );
        let rules = get("rules").await;
        assert!(
            change("rules", &rules["revision"], "MATCH,Missing")
                .await
                .unwrap()
                .status()
                .is_client_error()
        );
        assert_eq!(rules["editor"]["groups"], json!(["Work"]));
        assert_eq!(rules["editor"]["nodes"], json!(["Sample"]));
        assert!(!rules["editor"].to_string().contains("fixture"));
        // 越界分区不得写入；同一 revision 随后仍可重试。
        let ordered = |edges: [usize; 2]| {
            post(
                "subscriptions/refresh",
                json!({"id":id,
            "edit":{"section":"rules","revision":rules["revision"],"text":"DOMAIN,work.example,Work\nMATCH,Work","edges":edges}}),
            )
        };
        assert!(ordered([3, 0]).await.unwrap().status().is_client_error());
        ordered([1, 0]).await.unwrap().error_for_status().unwrap();
        post("subscriptions/refresh", json!({"id":id}))
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let persisted = get("rules").await;
        assert_eq!(persisted["text"], "DOMAIN,work.example,Work\nMATCH,Work");
        assert_eq!(persisted["editor"]["edges"], json!([1, 0]));
        assert_eq!(persisted["editor"]["original"], json!(["MATCH,DIRECT"]));
        change("rules", &persisted["revision"], "MATCH,Work")
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert!(get("rules").await["editor"]["edges"].is_null());
        let raw = get("file").await;
        let content = raw["text"].as_str().unwrap();
        change("file", &raw["revision"], &format!("# local\n{content}"))
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert!(
            post("subscriptions/refresh", json!({"id":id}))
                .await
                .unwrap()
                .status()
                .is_client_error()
        );
        let mut stored = StateStore::from_file(file.clone()).snapshot();
        assert_eq!(stored.nodes[0].local_port, chosen);
        assert!(stored.subscriptions[0].profile.local_file);
        stored.settings.rules=serde_json::from_value(json!([
            {"kind":"domain","value":"blocked.example","action":"drop"},
            {"kind":"suffix","value":"app.example","action":{"group":{"source":id,"id":"group:Work"}}},
            {"kind":"suffix","value":"ignored.example","action":{"group":{"source":"other","id":"group:Work"}}}
        ])).unwrap();
        let menu = crate::profile::Catalog::new(&stored);
        let compiled =
            crate::routing::compile_for(&stored.settings.rules, "default", Some(&menu)).unwrap();
        assert_eq!(
            compiled,
            vec![
                "DOMAIN,blocked.example,REJECT-DROP".to_string(),
                format!(
                    "DOMAIN-SUFFIX,app.example,{}",
                    crate::profile::alias("group:Work")
                )
            ]
        );
        // 重新读盘，确认删除同时释放持久化的节点、端口和分组选择，重复删除须返回错误。
        post("subscriptions/delete", json!({"id":id}))
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let deleted = StateStore::from_file(file.clone()).snapshot();
        assert!(deleted.subscriptions.is_empty());
        assert!(deleted.nodes.is_empty());
        assert!(!deleted.selection.choices.contains_key(id.as_str().unwrap()));
        assert!(
            post("subscriptions/delete", json!({"id":id}))
                .await
                .unwrap()
                .status()
                .is_client_error()
        );
        server.abort();
        std::fs::remove_file(file).unwrap();
    }
}
