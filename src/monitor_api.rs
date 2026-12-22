//! 当前连接来自内核，短时记录来自采样器。关闭入口后依然可以查看刚结束的连接。
use super::*;
use crate::traffic::requests::route_for;
use futures_util::{StreamExt, stream};

// 监控和主动检测分开。前者只允许查看或关闭本机内核的连接。
#[derive(Deserialize)]
pub(super) struct MonitorRequest {
    action: String,
    scope: String,
    id: Option<String>,
    ids: Option<Vec<String>>,
}
pub(super) async fn monitor(
    State(context): State<AppContext>,
    Json(req): Json<MonitorRequest>,
) -> Result<Json<Value>, ApiError> {
    use crate::profile::{Catalog, alias};
    if req.scope == "system" && matches!(req.action.as_str(), "dns" | "dns-clear") {
        let mut journal = context.store.dns.lock().unwrap();
        if req.action == "dns-clear" {
            *journal = Default::default();
        }
        return Ok(Json(json!({"rows":journal.rows})));
    }
    let system = req.scope == "system";
    if !system && req.scope != "ports" {
        return Err(ApiError::bad_request("未知入口"));
    }
    if matches!(
        req.action.as_str(),
        "archive-clear" | "archive-pause" | "archive-resume"
    ) {
        context
            .store
            .requests
            .lock()
            .unwrap()
            .control(system, &req.action);
        return Ok(Json(json!({"saved":true})));
    }
    let endpoint = match req.scope.as_str() {
        "system" => context.cores.system_endpoint(),
        "ports" => context
            .cores
            .traffic
            .lock()
            .unwrap()
            .channel
            .as_ref()
            .map(|c| c.0.clone()),
        _ => return Err(ApiError::bad_request("未知入口")),
    };
    let Some(ep) = endpoint else {
        if req.action == "close-selected" {
            return Err(ApiError::bad_request("连接入口已关闭"));
        }
        let mut response = json!({"active":false});
        if req.action == "list" {
            context
                .store
                .requests
                .lock()
                .unwrap()
                .append(system, &mut response);
        }
        return Ok(Json(response));
    };
    let builder = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(12));
    #[cfg(unix)]
    let builder = builder.unix_socket(ep.path.clone());
    let client = builder
        .build()
        .map_err(|_| ApiError::internal("无法创建内核连接"))?;
    let base = if ep.secret.is_empty() {
        "http://localhost".to_owned()
    } else {
        format!("http://{}", ep.path.display())
    };
    if req.action == "close-selected" {
        return close_selected(&client, &base, &ep.secret, req.ids.unwrap_or_default()).await;
    }
    let (method, path) = match req.action.as_str() {
        "dns-query" if req.scope == "system" => {
            let host = req.id.as_deref().unwrap_or_default();
            if !crate::dns::plain_domain(host) || host.parse::<std::net::IpAddr>().is_ok() {
                return Err(ApiError::bad_request("请输入需要解析的域名"));
            }
            (
                reqwest::Method::GET,
                format!("dns/query?name={host}&type=A"),
            )
        }
        "dns-flush" if req.scope == "system" => (reqwest::Method::POST, "cache/dns/flush".into()),
        "fake-flush" if req.scope == "system" => {
            (reqwest::Method::POST, "cache/fakeip/flush".into())
        }
        "list" => (reqwest::Method::GET, "connections".into()),
        "groups" if req.scope == "system" => (reqwest::Method::GET, "proxies".into()),
        "close" => {
            let id = req
                .id
                .as_deref()
                .and_then(|v| uuid::Uuid::parse_str(v).ok())
                .ok_or_else(|| ApiError::bad_request("连接编号无效"))?;
            (reqwest::Method::DELETE, format!("connections/{id}"))
        }
        "clear" => (reqwest::Method::DELETE, "connections".into()),
        _ => return Err(ApiError::bad_request("未知操作")),
    };
    let mut request = client.request(method, format!("{base}/{path}"));
    if !ep.secret.is_empty() {
        request = request.bearer_auth(ep.secret)
    }
    let response = request
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| ApiError::bad_request("内核未响应"))?;
    if matches!(
        req.action.as_str(),
        "clear" | "close" | "dns-flush" | "fake-flush"
    ) {
        return Ok(Json(json!({"active":true})));
    }
    let data = response
        .json::<Value>()
        .await
        .map_err(|_| ApiError::internal("内核返回无效数据"))?;
    if req.action == "dns-query" {
        return Ok(Json(
            json!({"result":data["Answer"].as_array().into_iter().flatten().filter_map(|a|a["data"].as_str()).collect::<Vec<_>>(),"status":data["Status"]}),
        ));
    }
    if req.action == "groups" {
        let state = context.store.data.read().unwrap();
        let catalog = Catalog::new(&state);
        let labels = state
            .nodes
            .iter()
            .map(|n| (alias(&n.id), (&n.id, &n.name)))
            .chain(
                catalog
                    .groups
                    .iter()
                    .map(|g| (alias(&g.id), (&g.id, &g.name))),
            )
            .collect::<std::collections::HashMap<_, _>>();

        let mut groups = json!({});
        let mut delays = json!({});
        for (key, (id, _)) in &labels {
            let node = &data["proxies"][key];
            if let Some(now) = node["now"].as_str() {
                groups[id.as_str()] = json!(labels.get(now).map_or(now, |(id, _)| id.as_str()))
            }
            if let Some(last) = node["history"].as_array().and_then(|h| h.last()) {
                delays[id.as_str()] = last["delay"].clone();
            }
        }
        return Ok(Json(
            json!({"active":true,"source":catalog.source,"groups":groups,"delays":delays}),
        ));
    }
    let relay = if system {
        context.cores.relay_clients()
    } else {
        None
    };
    let tun = system && context.cores.tun_active();
    let owners = context.cores.usage.lock().unwrap().owners[system as usize].clone();
    let mut paths = std::collections::HashMap::new();
    let connections = {
        let state = context.store.data.read().unwrap();
        let names = crate::traffic::requests::labels(&state);
        data["connections"].as_array().into_iter().flatten().map(|c|{
            let m=&c["metadata"];
            let chains=c["chains"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>();
            let (route,exit_id)=route_for(&chains,&names);
            let (entry,inbound)=match &relay {
                Some((listen,clients)) if !tun || crate::traffic::port(&m["sourcePort"]).is_some_and(|p|clients.contains_key(&p))=>(format!("系统代理 :{listen}"),Some(*listen)),
                Some(_)=>("TUN".into(),None),
                _=>crate::traffic::requests::fixed_port(&chains).map_or(("固定端口".into(),None),|p|(format!("固定端口 :{p}"),Some(p))),
            };
            // 只有采样器确认过且具有相同 ID 的应用可以归属。路径仅在本机读取图标，绝不交给界面。
            let owner=c["id"].as_str().and_then(|id|owners.get(id));
            if let Some(owner)=owner && !owner.path.is_empty(){paths.insert(owner.app.clone(),owner.path.clone());}
            json!({"id":c["id"],"host":m["host"],"ip":m["destinationIP"],"port":m["destinationPort"],"network":m["network"],
                "app":owner.map(|o|&o.app),"process":owner.map(|o|&o.process),"inferred":owner.is_some_and(|o|o.inferred),
                "entry":entry,"inbound":inbound,"rule":c["rule"],"payload":c["rulePayload"],"route":route,"exitId":exit_id,
                "upload":c["upload"],"download":c["download"],"start":c["start"]})
        }).collect::<Vec<_>>()
    };
    let icons = tokio::task::spawn_blocking(move || crate::app_icon::icons(paths))
        .await
        .unwrap_or_default();
    let mut response = json!({"active":true,"icons":icons,"connections":connections,"upload":data["uploadTotal"],"download":data["downloadTotal"],"memory":data["memory"]});
    context
        .store
        .requests
        .lock()
        .unwrap()
        .append(system, &mut response);
    Ok(Json(response))
}

// 只接受用户确认时列表中那一组 UUID。不能对后续新增连接重新按应用名匹配；搜索框为空、
// 操作失败或输入损坏时更不能退化为 DELETE /connections。先整批校验再发送，避免部分误操作。
fn selected_ids(ids: Vec<String>) -> Result<Vec<uuid::Uuid>, ApiError> {
    if ids.is_empty() || ids.len() > 512 {
        return Err(ApiError::bad_request("每次可断开 1 至 512 条选定连接"));
    }
    let mut selected = ids
        .into_iter()
        .map(|id| uuid::Uuid::parse_str(&id).map_err(|_| ApiError::bad_request("连接编号无效")))
        .collect::<Result<Vec<_>, _>>()?;
    selected.sort_unstable();
    selected.dedup();
    Ok(selected)
}

async fn close_selected(
    client: &reqwest::Client,
    base: &str,
    secret: &str,
    ids: Vec<String>,
) -> Result<Json<Value>, ApiError> {
    let selected = selected_ids(ids)?;
    let count = selected.len();
    let closed = stream::iter(selected)
        .map(|id| async move {
            let mut req = client
                .delete(format!("{base}/connections/{id}"))
                .timeout(Duration::from_secs(3));
            if !secret.is_empty() {
                req = req.bearer_auth(secret)
            }
            req.send()
                .await
                .ok()?
                .status()
                .is_success()
                .then(|| id.to_string())
        })
        .buffer_unordered(8)
        .filter_map(|row| async move { row })
        .collect::<Vec<_>>()
        .await;
    Ok(Json(json!({"closed":closed,"failed":count-closed.len()})))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bulk_close_never_accepts_empty_or_path_fragment() {
        let id = uuid::Uuid::new_v4();
        for invalid in [
            vec![],
            vec![id.to_string(), "../connections".into()],
            vec![id.to_string(); 513],
        ] {
            assert!(selected_ids(invalid).is_err());
        }
        assert_eq!(
            selected_ids(vec![id.to_string(); 2]).ok().unwrap(),
            vec![id]
        );
    }
}
