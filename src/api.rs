use crate::{
    core::CoreManager,
    parser::parse_import,
    state::{AppSettings, AppState, ProxyNode, StateStore, Subscription, new_id},
    update,
};
use axum::{
    Json, Router,
    body::Body,
    extract::State,
    http::{StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rust_embed::RustEmbed;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::time::timeout;

#[derive(RustEmbed)]
#[folder = "frontend/"]
struct Frontend;

#[derive(Clone)]
pub struct AppContext {
    pub store: Arc<StateStore>,
    pub cores: Arc<CoreManager>,
}

pub fn router(context: AppContext) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/state", get(get_state))
        .route("/api/logs", get(get_logs))
        .route("/api/import", post(import_nodes))
        .route("/api/assign", post(assign_ports))
        .route("/api/nodes/enabled", post(set_nodes_enabled))
        .route("/api/nodes/delete", post(delete_nodes))
        .route("/api/start", post(start_service))
        .route("/api/stop", post(stop_service))
        .route("/api/test", post(test_connections))
        .route("/api/settings", post(save_settings))
        .route("/api/update", get(check_update))
        .route("/api/subscriptions/add", post(add_subscription))
        .route("/api/subscriptions/refresh", post(refresh_subscription))
        .route("/api/subscriptions/delete", post(delete_subscription))
        .fallback(get(static_file))
        .with_state(context)
}

async fn health() -> Json<Value> {
    Json(json!({"name":"PortWeaver","version":env!("CARGO_PKG_VERSION")}))
}

async fn get_state(State(context): State<AppContext>) -> Json<Value> {
    let snapshot: AppState = context.store.snapshot();
    let core_status = serde_json::from_str(include_str!("../resources/cores/manifest.json"))
        .unwrap_or(json!({"target":"unknown","cores":[]}));
    Json(
        json!({"settings":snapshot.settings,"nodes":snapshot.nodes,"subscriptions":snapshot.subscriptions,"running":snapshot.running,"version":env!("CARGO_PKG_VERSION"),"platform":std::env::consts::OS,"cores":core_status}),
    )
}

async fn get_logs(State(context): State<AppContext>) -> Json<Value> {
    Json(json!({"logs":context.store.logs()}))
}

#[derive(Deserialize)]
struct ImportRequest {
    links: String,
}

async fn import_nodes(
    State(context): State<AppContext>,
    Json(payload): Json<ImportRequest>,
) -> Result<Json<Value>, ApiError> {
    let mut nodes = parse_import(&payload.links, None).map_err(ApiError::bad_request)?;
    let count = nodes.len();
    {
        let mut state = context.store.data.write().expect("state lock poisoned");
        state.nodes.append(&mut nodes);
    }
    context.store.save().map_err(ApiError::internal)?;
    context.store.log(format!("[应用] 已导入 {count} 个节点"));
    Ok(Json(json!({"imported":count})))
}

async fn assign_ports(State(context): State<AppContext>) -> Result<Json<Value>, ApiError> {
    let assigned = {
        let mut state = context.store.data.write().expect("state lock poisoned");
        let start = state.settings.base_port.max(1024);
        let used: std::collections::HashSet<u16> = state
            .nodes
            .iter()
            .filter(|n| n.local_port > 0)
            .map(|n| n.local_port)
            .collect();
        let mut next = start;
        let mut count = 0;
        for node in state.nodes.iter_mut().filter(|n| n.local_port == 0) {
            while used.contains(&next) {
                next = next
                    .checked_add(1)
                    .ok_or_else(|| ApiError::bad_request("可分配端口已经用尽"))?;
            }
            if next > 60_000 {
                return Err(ApiError::bad_request("端口分配超出可用范围"));
            }
            node.local_port = next;
            count += 1;
            next += 1;
        }
        count
    };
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
    let changed = {
        let mut state = context.store.data.write().expect("state lock poisoned");
        let mut changed = 0;
        for node in state.nodes.iter_mut().filter(|node| ids.contains(&node.id)) {
            node.enabled = payload.enabled;
            changed += 1;
        }
        changed
    };
    context.store.save().map_err(ApiError::internal)?;
    Ok(Json(json!({"changed":changed})))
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
    let deleted = {
        let mut state = context.store.data.write().expect("state lock poisoned");
        let before = state.nodes.len();
        state.nodes.retain(|node| !ids.contains(&node.id));
        for subscription in &mut state.subscriptions {
            subscription.node_ids.retain(|id| !ids.contains(id));
        }
        before - state.nodes.len()
    };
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

async fn stop_service(State(context): State<AppContext>) -> Result<Json<Value>, ApiError> {
    context.cores.stop();
    context.store.save().map_err(ApiError::internal)?;
    Ok(Json(json!({"running":false})))
}

async fn test_connections(State(context): State<AppContext>) -> Json<Value> {
    let snapshot = context.store.snapshot();
    let nodes = snapshot.nodes;
    let mut outcomes = Vec::new();
    // 未运行时不能把本地端口上其他程序的响应误判成代理连通。
    if !snapshot.running {
        for node in nodes
            .into_iter()
            .filter(|node| node.enabled && node.local_port > 0)
        {
            if let Some(target) = context
                .store
                .data
                .write()
                .expect("state lock poisoned")
                .nodes
                .iter_mut()
                .find(|candidate| candidate.id == node.id)
            {
                target.delay_ms = Some(-1);
            }
            outcomes.push(json!({
                "id": node.id,
                "name": node.name,
                "success": false,
                "delayMs": -1,
                "error": "代理服务未启动，请先启动服务后再测试连接"
            }));
        }
        let _ = context.store.save();
        return Json(json!({"results":outcomes}));
    }
    for node in nodes
        .into_iter()
        .filter(|node| node.enabled && node.local_port > 0)
    {
        let started = std::time::Instant::now();
        let result = async {
            let proxy = reqwest::Proxy::http(format!("http://127.0.0.1:{}", node.local_port))
                .map_err(|e| e.to_string())?;
            let client = reqwest::Client::builder()
                .no_proxy()
                .proxy(proxy)
                .timeout(Duration::from_secs(8))
                .build()
                .map_err(|e| e.to_string())?;
            let response = client
                .get("https://www.gstatic.com/generate_204")
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if response.status().is_success() || response.status().as_u16() == 204 {
                Ok(())
            } else {
                Err(format!("HTTP {}", response.status()))
            }
        };
        let (success, delay, error) = match timeout(Duration::from_secs(9), result).await {
            Ok(Ok(())) => (
                true,
                Some(started.elapsed().as_millis().min(i64::MAX as u128) as i64),
                None,
            ),
            Ok(Err(error)) => (false, Some(-1), Some(error)),
            Err(_) => (false, Some(-1), Some("连接测试超时（9 秒）".to_string())),
        };
        if let Some(target) = context
            .store
            .data
            .write()
            .expect("state lock poisoned")
            .nodes
            .iter_mut()
            .find(|candidate| candidate.id == node.id)
        {
            target.delay_ms = delay;
        }
        outcomes.push(
            json!({"id":node.id,"name":node.name,"success":success,"delayMs":delay,"error":error}),
        );
    }
    let _ = context.store.save();
    Json(json!({"results":outcomes}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsRequest {
    allow_lan: bool,
    base_port: u16,
    theme: String,
}

async fn save_settings(
    State(context): State<AppContext>,
    Json(payload): Json<SettingsRequest>,
) -> Result<Json<Value>, ApiError> {
    if !(1024..=60_000).contains(&payload.base_port) {
        return Err(ApiError::bad_request("起始端口需在 1024 到 60000 之间"));
    }
    if !matches!(
        payload.theme.as_str(),
        "system" | "white" | "black" | "green"
    ) {
        return Err(ApiError::bad_request("界面主题无效"));
    }
    context
        .store
        .data
        .write()
        .expect("state lock poisoned")
        .settings = AppSettings {
        allow_lan: payload.allow_lan,
        base_port: payload.base_port,
        theme: payload.theme,
    };
    context.store.save().map_err(ApiError::internal)?;
    Ok(Json(json!({"saved":true})))
}

async fn check_update() -> Result<Json<Value>, ApiError> {
    update::check_update()
        .await
        .map(|info| {
            Json(
                serde_json::to_value(info)
                    .unwrap_or(json!({"error":"update response encoding failed"})),
            )
        })
        .map_err(ApiError::bad_request)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubscriptionRequest {
    id: Option<String>,
    name: Option<String>,
    url: Option<String>,
}

async fn add_subscription(
    State(context): State<AppContext>,
    Json(payload): Json<SubscriptionRequest>,
) -> Result<Json<Value>, ApiError> {
    let url = payload
        .url
        .filter(|url| !url.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("请填写订阅链接"))?;
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err(ApiError::bad_request("订阅链接需要使用 HTTP 或 HTTPS"));
    }
    let client = subscription_client()?;
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ApiError::bad_request(format!("获取订阅失败：{e}")))?;
    if !response.status().is_success() {
        return Err(ApiError::bad_request(format!(
            "订阅服务器返回 {}",
            response.status()
        )));
    }
    let body = response
        .text()
        .await
        .map_err(|e| ApiError::bad_request(format!("读取订阅失败：{e}")))?;
    let id = new_id();
    let mut nodes = parse_import(&body, Some(id.clone())).map_err(ApiError::bad_request)?;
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
        node_ids,
        updated_at: Some(chrono_now()),
    };
    {
        let mut state = context.store.data.write().expect("state lock poisoned");
        state.nodes.append(&mut nodes);
        state.subscriptions.push(subscription.clone());
    }
    context.store.save().map_err(ApiError::internal)?;
    Ok(Json(
        json!({"subscription":subscription,"imported":subscription.node_ids.len()}),
    ))
}

async fn refresh_subscription(
    State(context): State<AppContext>,
    Json(payload): Json<SubscriptionRequest>,
) -> Result<Json<Value>, ApiError> {
    let id = payload
        .id
        .filter(|id| !id.is_empty())
        .ok_or_else(|| ApiError::bad_request("订阅 ID 缺失"))?;
    let old = context
        .store
        .snapshot()
        .subscriptions
        .into_iter()
        .find(|sub| sub.id == id)
        .ok_or_else(|| ApiError::bad_request("找不到该订阅"))?;
    let response = subscription_client()?
        .get(&old.url)
        .send()
        .await
        .map_err(|e| ApiError::bad_request(format!("更新订阅失败：{e}")))?;
    if !response.status().is_success() {
        return Err(ApiError::bad_request(format!(
            "订阅服务器返回 {}",
            response.status()
        )));
    }
    let body = response
        .text()
        .await
        .map_err(|e| ApiError::bad_request(format!("读取订阅失败：{e}")))?;
    let mut fresh = parse_import(&body, Some(id.clone())).map_err(ApiError::bad_request)?;
    let mut state = context.store.data.write().expect("state lock poisoned");
    let previous: Vec<ProxyNode> = state
        .nodes
        .iter()
        .filter(|node| node.subscription_id.as_deref() == Some(&id))
        .cloned()
        .collect();
    for node in &mut fresh {
        if let Some(existing) = previous.iter().find(|old| {
            old.server == node.server
                && old.remote_port == node.remote_port
                && old.protocol == node.protocol
                && old.name == node.name
        }) {
            node.id = existing.id.clone();
            node.enabled = existing.enabled;
            node.local_port = existing.local_port;
        }
    }
    let count = fresh.len();
    state
        .nodes
        .retain(|node| node.subscription_id.as_deref() != Some(&id));
    let node_ids = fresh.iter().map(|node| node.id.clone()).collect();
    state.nodes.extend(fresh);
    if let Some(subscription) = state.subscriptions.iter_mut().find(|sub| sub.id == id) {
        subscription.node_ids = node_ids;
        subscription.updated_at = Some(chrono_now());
    }
    drop(state);
    context.store.save().map_err(ApiError::internal)?;
    Ok(Json(json!({"updated":count})))
}

async fn delete_subscription(
    State(context): State<AppContext>,
    Json(payload): Json<SubscriptionRequest>,
) -> Result<Json<Value>, ApiError> {
    let id = payload
        .id
        .ok_or_else(|| ApiError::bad_request("订阅 ID 缺失"))?;
    {
        let mut state = context.store.data.write().expect("state lock poisoned");
        state
            .subscriptions
            .retain(|subscription| subscription.id != id);
        state
            .nodes
            .retain(|node| node.subscription_id.as_deref() != Some(&id));
    }
    context.store.save().map_err(ApiError::internal)?;
    Ok(Json(json!({"deleted":true})))
}

fn subscription_client() -> Result<reqwest::Client, ApiError> {
    reqwest::Client::builder()
        .user_agent("PortWeaver/2.0")
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| ApiError::internal(e.to_string()))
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
