//! 本机自定义线路只保存稳定 ID，不再复制或改写订阅中的凭据。
//! 同名节点可来自不同订阅或不同账号。前置节点消失时必须拒绝拨号，不能猜测替代者。

use crate::state::{AppState, ProxyNode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Plans {
    pub revision: String,
    pub profiles: Vec<Composite>,
    /// 出口节点 ID → 负责连接该节点的前置节点 ID。中转可被任意多个出口共享。
    pub links: BTreeMap<String, String>,
    /// 以原始绑定 ID 隔离端口策略。重新分配同一号码时不可继承旧账号的候选出口。
    pub ports: BTreeMap<String, PortRoute>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Composite {
    pub id: String,
    pub name: String,
    pub groups: Vec<Pool>,
    #[serde(default)]
    pub rules: Vec<crate::routing::Rule>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Pool {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub members: Vec<String>,
    /// 固定选项与动态条件取并集。动态条件仅匹配选中的来源，新加订阅不会自动获得授权。
    pub sources: Vec<String>,
    pub include: String,
    pub exclude: String,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PortRoute {
    /// 独立中转只适用于本端口的主节点；候选出口沿用其各自定义的完整链路。
    pub via: Option<String>,
    /// 空列表表示严格固定。不论节点优劣，未明确配置候选时都不会自动换线。
    pub candidates: Vec<String>,
    pub selected: Option<String>,
}

pub fn port_exit<'a>(state: &'a AppState, owner: &'a ProxyNode) -> &'a ProxyNode {
    state
        .advanced
        .ports
        .get(&owner.id)
        .and_then(|route| {
            route
                .selected
                .as_ref()
                .filter(|id| route.candidates.contains(id))
        })
        .and_then(|selected| state.nodes.iter().find(|n| n.id == *selected))
        .unwrap_or(owner)
}

// 同一路径也用于预览、订阅刷新比较、内核编译与测速。向量按实际网络顺序排列，
// 首项是本机连接的中转，最后一项是最终出口；限制长度以免导入损坏配置后无限循环。
pub(crate) fn path<'a>(
    state: &'a AppState,
    exit: &'a ProxyNode,
    via: Option<&str>,
) -> Result<Vec<&'a ProxyNode>, &'static str> {
    let mut order: Vec<&ProxyNode> = Vec::new();
    let mut current = exit;
    loop {
        if order.iter().any(|seen| seen.id == current.id) {
            return Err("代理链不能循环引用");
        }
        if order.len() == 8 {
            return Err("代理链最多包含 8 个节点");
        }
        remote(current)?;
        let next = via
            .filter(|_| order.is_empty())
            .or_else(|| state.advanced.links.get(&current.id).map(String::as_str));
        order.push(current);
        let Some(parent) = next else {
            // 远程文件中的名称不具备跨订阅唯一性，不能让它引用另一份订阅的私有代理。
            if current.proxy.get("dialer-proxy").is_some() {
                return Err("请为订阅中的拨号代理明确选择前置节点");
            }
            break;
        };
        current = state
            .nodes
            .iter()
            .find(|n| n.id == parent)
            .ok_or("前置节点已失效")?;
    }
    order.reverse();
    Ok(order)
}

pub(crate) fn port_path<'a>(
    state: &'a AppState,
    owner: &'a ProxyNode,
) -> Result<Vec<&'a ProxyNode>, &'static str> {
    let route = state.advanced.ports.get(&owner.id);
    let exit = port_exit(state, owner);
    if let Some(id) = route.and_then(|r| r.selected.as_deref())
        && exit.id != id
    {
        return Err("已选的候选出口失效");
    }
    let via = route
        .filter(|_| owner.id == exit.id)
        .and_then(|r| r.via.as_deref());
    path(state, exit, via)
}

pub fn port_blocked(state: &AppState, owner: &ProxyNode) -> bool {
    port_path(state, owner).is_err()
}

// 只有用户选定的具体节点才允许参与链路。对订阅中伪装为代理的 DIRECT、PASS 等内置
// 适配器同样拒绝，避免经过上游后在最后一步回落到本机网络。
fn remote(node: &ProxyNode) -> Result<(), &'static str> {
    // 损坏的迁移占位会经 Proxies::add 生成独立拒绝出口。其它有效节点照常工作，
    // 引用该节点的代理链仍保留原 ID，防止中转消失后绕到其他出口。
    node.check_credentials()?;
    let raw = node.proxy.as_object().ok_or("无效的节点配置")?;
    let kind = node.proxy["type"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if matches!(
        kind.as_str(),
        "" | "direct" | "pass" | "compatible" | "dns" | "rematch" | "reject" | "reject-drop"
    ) || raw.keys().any(|k| {
        ["type", "name", "dialer-proxy"]
            .iter()
            .any(|field| k != field && k.eq_ignore_ascii_case(field))
    }) {
        return Err("代理链需要真实的远端代理节点");
    }
    Ok(())
}

pub(crate) fn scout(owner: &ProxyNode) -> String {
    format!("scout-{}", crate::profile::alias(&owner.id))
}

/// 每个终端有明确的内核别名。前置节点按 ID 共享，主节点的独立拨号设置只写入该端口的
/// ps-* / scout-* 副本。这样同一身份同时做系统出口和固定入口时，两者不会互相覆盖。
#[derive(Default)]
pub(crate) struct Proxies {
    pub values: Vec<serde_json::Value>,
    emitted: std::collections::HashSet<String>,
}
impl Proxies {
    pub fn add(&mut self, name: String, route: Result<Vec<&ProxyNode>, &'static str>) {
        use serde_json::json;
        if self.emitted.contains(&name) {
            return;
        }
        let Ok(hops) = route else {
            // 保留原始别名供规则、组和固定入口引用，断开的链只能命中拒绝代理。
            // 删除规则可能落到允许直连的 MATCH，删除组成员则可能偷偷切到另一个身份。
            self.values.push(json!({"name":name, "type":"reject"}));
            self.emitted.insert(name);
            return;
        };
        let mut via: Option<String> = None;
        for (index, node) in hops.iter().enumerate() {
            let alias = if index + 1 == hops.len() {
                name.clone()
            } else {
                crate::profile::alias(&node.id)
            };
            if self.emitted.insert(alias.clone()) {
                let mut proxy = node.proxy.clone();
                proxy["name"] = json!(alias);
                if let Some(prior) = via {
                    proxy["dialer-proxy"] = json!(prior);
                }
                self.values.push(proxy);
            }
            via = Some(alias);
        }
    }
}

/// 绑定重置、节点删除后丢弃仅属于旧账号的策略。反向引用保留失效 ID，
/// 用户主动修复前不能让原本需要前置的节点突然绕过中转。
pub(crate) fn prune(state: &mut AppState) {
    if state.advanced.ports.is_empty() && state.advanced.links.is_empty() {
        return;
    }
    let nodes = state
        .nodes
        .iter()
        .map(|n| (&n.id, n.enabled))
        .collect::<std::collections::HashMap<_, _>>();
    let before = state.advanced.links.len() + state.advanced.ports.len();
    state
        .advanced
        .ports
        .retain(|id, _| nodes.get(id).copied().unwrap_or_default());
    state.advanced.links.retain(|id, _| nodes.contains_key(id));
    if before != state.advanced.links.len() + state.advanced.ports.len() {
        state.advanced.revision = crate::state::new_id();
    }
}

/// 状态轮询只包含显示所需的稳定标识。大量规则、表达式和手选清单在主动编辑时才读取。
pub(crate) fn summary(state: &AppState) -> serde_json::Value {
    use serde_json::json;
    let plans = &state.advanced;
    let profiles = plans
        .profiles
        .iter()
        .map(|p| json!({"id":p.id,"name":p.name}))
        .collect::<Vec<_>>();
    let broken = state
        .nodes
        .iter()
        .filter_map(|n| path(state, n, None).err().map(|error| (&n.id, error)))
        .collect::<BTreeMap<_, _>>();
    let blocked = state
        .nodes
        .iter()
        .filter(|n| n.enabled)
        .filter_map(|n| port_path(state, n).err().map(|error| (&n.id, error)))
        .collect::<BTreeMap<_, _>>();
    json!({"revision":plans.revision,"profiles":profiles,"links":plans.links,"ports":plans.ports,
           "broken":broken, "blocked":blocked})
}

pub(crate) const TARGET: &str = "https://www.gstatic.com/generate_204";

// 只允许访问由本进程刚创建的控制器。私有套接字 / 随机口令随实例轮换，
// 严禁跟随重定向，避免在系统代理或其它 HTTP 站点中泄露控制信息。
pub(crate) fn control(
    ep: &crate::traffic::Endpoint,
    method: reqwest::Method,
    path: &str,
) -> Result<reqwest::RequestBuilder, &'static str> {
    let builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(9));
    #[cfg(unix)]
    let builder = builder.unix_socket(ep.path.clone());
    let client = builder.build().map_err(|_| "无法创建本地控制连接")?;
    let base = if ep.secret.is_empty() {
        "localhost".to_owned()
    } else {
        ep.path.display().to_string()
    };
    let request = client.request(method, format!("http://{base}/proxies/{path}"));
    Ok(if ep.secret.is_empty() {
        request
    } else {
        request.bearer_auth(&ep.secret)
    })
}

// Ok(None) 是内核明确返回的线路失败；Err 属于控制面问题，不能按失败计入成功率。
pub(crate) async fn measure(
    ep: &crate::traffic::Endpoint,
    alias: &str,
    target: &str,
) -> Result<Option<u64>, &'static str> {
    let response = control(ep, reqwest::Method::GET, &format!("{alias}/delay"))?
        .query(&[("timeout", "7000"), ("url", target), ("expected", "204")])
        .send()
        .await
        .map_err(|_| "测速内核未响应")?;
    match response.status() {
        reqwest::StatusCode::GATEWAY_TIMEOUT | reqwest::StatusCode::SERVICE_UNAVAILABLE => Ok(None),
        reqwest::StatusCode::OK => response
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|v| v["delay"].as_u64())
            .filter(|ms| *ms > 0)
            .map(Some)
            .ok_or("测速响应无效"),
        _ => Err("测速线路已变更，请重新测试"),
    }
}

#[cfg(test)]
#[path = "advanced_tests.rs"]
mod tests;
