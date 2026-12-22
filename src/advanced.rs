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
