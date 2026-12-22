//! 端口模板只描述本机已经认可的绑定和路径。节点本体始终从最新订阅或手动记录读取，
//! 因此模板不会再保存一份代理密码，也不能让已撤销的节点借由恢复模板重新上线。

use crate::{
    advanced::{self, PortRoute},
    state::{AppState, PortInfo, ProxyNode, new_id},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    net::{TcpListener, UdpSocket},
};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Template {
    id: String,
    name: String,
    entries: Vec<Entry>,
    // 手动编辑地址可以保留节点 ID。记录不含用户名、密码、令牌的地址摘要，
    // 发现同一 ID 指向不同主机时也必须阻断。正常改名和订阅内密码轮换仍然可用。
    endpoints: BTreeMap<String, String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Entry {
    id: String,
    port: u16,
    note: String,
    tags: Vec<String>,
    route: PortRoute,
    // 第一项是主节点，其后按候选顺序保存完整稳定 ID。只保存第一跳会漏掉
    // 共享中转的更换；直接还原全局 links 又会意外改变系统入口和其他端口。
    paths: Vec<Vec<String>>,
}

type Nodes<'a> = HashMap<&'a str, &'a ProxyNode>;

fn index(state: &AppState) -> Result<Nodes<'_>, String> {
    let nodes: Nodes = state.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    if nodes.len() != state.nodes.len() {
        return Err("节点标识重复，请检查订阅".into());
    }
    Ok(nodes)
}

fn endpoint(node: &ProxyNode) -> String {
    crate::resources::hash(
        &serde_json::to_vec(&(
            &node.subscription_id,
            &node.protocol,
            &node.server,
            node.remote_port,
        ))
        .expect("端点仅含文本和端口"),
    )
}

fn revision(state: &AppState, id: &str) -> String {
    // 预览确认绑定这一份模板、当前监听范围及实际出口。测速、收藏等无关更新
    // 不会使用户正在审阅的差异过期。参与计算的字段均不含代理或订阅凭据。
    let nodes: Vec<_> = state
        .nodes
        .iter()
        .map(|n| {
            (
                &n.id,
                &n.name,
                &n.subscription_id,
                &n.protocol,
                &n.server,
                n.remote_port,
                n.enabled,
                n.local_port,
            )
        })
        .collect();
    let subs: Vec<_> = state
        .subscriptions
        .iter()
        .map(|s| (&s.id, &s.name))
        .collect();
    let template = state.port_templates.iter().find(|t| t.id == id);
    crate::resources::hash(
        &serde_json::to_vec(&(
            id,
            template,
            nodes,
            subs,
            &state.ports,
            &state.advanced.links,
            &state.advanced.ports,
            state.running,
            state.settings.allow_lan,
        ))
        .expect("模板预览只包含可序列化的配置字段"),
    )
}

const STALE: &str = "端口或模板已变化，请刷新预览后重试";

impl Entry {
    fn current(state: &AppState, node: &ProxyNode) -> Self {
        let meta = state
            .ports
            .get(&node.local_port)
            .cloned()
            .unwrap_or_default();
        Self {
            id: node.id.clone(),
            port: node.local_port,
            note: meta.note,
            tags: meta.tags,
            route: state
                .advanced
                .ports
                .get(&node.id)
                .cloned()
                .unwrap_or_default(),
            paths: vec![],
        }
    }

    fn resolve(&self, state: &AppState, nodes: &Nodes) -> Result<Vec<Vec<String>>, &'static str> {
        if !(1024..=60000).contains(&self.port) || (23456..=23465).contains(&self.port) {
            return Err("端口范围为 1024–60000，23456–23465 为管理接口保留");
        }
        if self.note.chars().count() > 120
            || self.note.chars().any(char::is_control)
            || self.tags.len() > 12
            || self
                .tags
                .iter()
                .any(|s| s.chars().count() > 32 || s.chars().any(char::is_control))
        {
            return Err("备注最多 120 字，最多 12 个标签，每个 32 字");
        }
        let route = &self.route;
        if route.candidates.len() > 32
            || route
                .selected
                .as_ref()
                .is_some_and(|id| !route.candidates.contains(id))
        {
            return Err("模板中的候选出口配置无效");
        }
        let mut seen = HashSet::new();
        std::iter::once(&self.id)
            .chain(&route.candidates)
            .map(|id| {
                if !seen.insert(id) {
                    return Err("候选出口不能重复或包含主节点");
                }
                let node = nodes.get(id.as_str()).ok_or("主节点或候选出口已不存在")?;
                let via = if id == &self.id {
                    route.via.as_deref()
                } else {
                    None
                };
                let path = advanced::path(state, node, via)?;
                if path
                    .iter()
                    .any(|n| n.protocol == "trojan" && n.proxy["password"] == "")
                {
                    return Err("节点凭据缺失，请重新导入");
                }
                Ok(path.into_iter().map(|n| n.id.clone()).collect())
            })
            .collect()
    }

    fn check(
        &self,
        state: &AppState,
        nodes: &Nodes,
        template: &Template,
    ) -> Result<(), &'static str> {
        if self.resolve(state, nodes)? != self.paths {
            return Err("共享链路已变化，请核对后另存模板");
        }
        for id in self.paths.iter().flatten() {
            if template.endpoints.get(id) != Some(&endpoint(nodes[id.as_str()])) {
                return Err("节点地址已变化，请核对后另存模板");
            }
        }
        Ok(())
    }
}

pub(crate) fn list(state: &AppState) -> Value {
    let templates: Vec<_> = state
        .port_templates
        .iter()
        .map(|t| json!({"id":t.id, "name":t.name, "count":t.entries.len()}))
        .collect();
    json!({"templates":templates, "revision":revision(state,""),
        "current": state.nodes.iter().filter(|n| n.enabled).count(),
        "reserved": state.blocked(), "running": state.running})
}

pub(crate) fn save(state: &mut AppState, name: &str, expected: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err("请输入 1 至 64 个字符的单行模板名称".into());
    }
    if state.port_templates.iter().any(|t| t.name == name) {
        return Err("已有同名端口模板，请换一个名称".into());
    }
    if state.port_templates.len() >= 64 {
        return Err("最多可保存 64 份端口模板".into());
    }
    if expected != revision(state, "") {
        return Err(STALE.into());
    }
    let nodes = index(state)?;
    let mut assigned: HashSet<_> = state.blocked().into_iter().collect();
    let mut entries = Vec::new();
    let mut endpoints = BTreeMap::new();
    for node in state.nodes.iter().filter(|n| n.enabled) {
        if !assigned.insert(node.local_port) {
            return Err("端口号重复或已保留，请先检查绑定".into());
        }
        let mut entry = Entry::current(state, node);
        entry.paths = entry
            .resolve(state, &nodes)
            .map_err(|e| format!("{} · {e}", entry.port))?;
        for id in entry.paths.iter().flatten() {
            endpoints
                .entry(id.clone())
                .or_insert_with(|| endpoint(nodes[id.as_str()]));
        }
        entries.push(entry);
    }
    if entries.is_empty() {
        return Err("请先选择要保存的固定端口".into());
    }
    entries.sort_by_key(|e| e.port);
    let id = new_id();
    state.port_templates.push(Template {
        id: id.clone(),
        name: name.into(),
        entries,
        endpoints,
    });
    Ok(id)
}

pub(crate) fn remove(state: &mut AppState, id: &str) -> Result<(), String> {
    let pos = state
        .port_templates
        .iter()
        .position(|t| t.id == id)
        .ok_or(STALE)?;
    state.port_templates.remove(pos);
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    id: String,
    revision: String,
    running: bool,
    allow_lan: bool,
    reserved: Vec<u16>,
    requires_consent: bool,
    rows: Vec<Difference>,
    labels: BTreeMap<String, (String, Option<String>)>,
}

#[derive(Serialize)]
struct Difference {
    port: u16,
    before: Option<Entry>,
    after: Option<Entry>,
    action: &'static str,
    issue: Option<&'static str>,
}

fn available(bind: &str, port: u16) -> bool {
    // 固定入口同时接收 TCP 和 UDP。仅检查 TCP 会让浏览器看似可用，
    // 直到应用时才发现该号码已被另一程序占用。
    let Ok(_tcp) = TcpListener::bind((bind, port)) else {
        return false;
    };
    UdpSocket::bind((bind, port)).is_ok()
}

pub(crate) fn preview(state: &AppState, id: &str, lan: bool) -> Result<Preview, String> {
    let template = state
        .port_templates
        .iter()
        .find(|t| t.id == id)
        .ok_or(STALE)?;
    let nodes = index(state)?;
    let reserved = state.blocked();
    let mut current = BTreeMap::new();
    for n in state.nodes.iter().filter(|n| n.enabled) {
        let mut entry = Entry::current(state, n);
        // 当前旧绑定可能正处于阻断中。仍需展示它，以便用户明确地换回有效配置。
        entry.paths = entry.resolve(state, &nodes).unwrap_or_default();
        if current.insert(n.local_port, entry).is_some() {
            return Err("端口号重复或已保留，请先检查绑定".into());
        }
    }
    let mut future = BTreeMap::new();
    let mut keys = HashSet::new();
    for entry in &template.entries {
        if !keys.insert(&entry.id) || future.insert(entry.port, entry.clone()).is_some() {
            return Err("模板中存在重复的端口或节点".into());
        }
    }
    if future.is_empty() {
        return Err("端口模板为空".into());
    }
    let mut preview = Preview {
        id: id.into(),
        revision: format!("{}-{lan}", revision(state, id)),
        running: state.running,
        allow_lan: lan,
        reserved,
        requires_consent: false,
        rows: vec![],
        labels: BTreeMap::new(),
    };
    let ports: BTreeSet<_> = current.keys().chain(future.keys()).copied().collect();
    let bind = if lan { "0.0.0.0" } else { "127.0.0.1" };
    let sources: HashMap<_, _> = state
        .subscriptions
        .iter()
        .map(|s| (&s.id, &s.name))
        .collect();
    for port in ports {
        let before = current.remove(&port);
        let after = future.remove(&port);
        let issue = after.as_ref().and_then(|entry| {
            if preview.reserved.contains(&port) {
                return Some("端口正在等待重新绑定，不能由模板接管");
            }
            if let Err(error) = entry.check(state, &nodes, template) {
                return Some(error);
            }
            if !(state.running && before.is_some()) && !available(bind, port) {
                return Some("端口已被其他程序占用");
            }
            None
        });
        let action = match (&before, &after) {
            (None, Some(_)) => "add",
            (Some(_), None) => "remove",
            (Some(old), Some(new)) if old == new => "keep",
            (Some(old), Some(new))
                if old.id == new.id && old.route == new.route && old.paths == new.paths =>
            {
                "notes"
            }
            _ => "route",
        };
        // 端口被移出、旧身份被替换或原来固定的端口改成自动选择时，单独要求确认。
        // UI 即使使用旧版本，服务端也不会接受缺少确认的写入请求。
        preview.requires_consent |= matches!(action, "remove" | "route")
            || (action == "add"
                && after
                    .as_ref()
                    .is_some_and(|e| !e.route.candidates.is_empty()));
        for item in before.iter().chain(&after) {
            for key in std::iter::once(&item.id).chain(item.paths.iter().flatten()) {
                if let Some(n) = nodes.get(key.as_str()) {
                    preview.labels.entry(key.clone()).or_insert_with(|| {
                        (
                            n.name.clone(),
                            n.subscription_id
                                .as_ref()
                                .and_then(|s| sources.get(s).copied().cloned()),
                        )
                    });
                }
            }
        }
        preview.rows.push(Difference {
            port,
            before,
            after,
            action,
            issue,
        });
    }
    Ok(preview)
}

impl Preview {
    pub(crate) fn apply(
        self,
        state: &mut AppState,
        expected: &str,
        consent: bool,
    ) -> Result<(), String> {
        if self.revision != expected {
            return Err(STALE.into());
        }
        if let Some(row) = self.rows.iter().find(|r| r.issue.is_some()) {
            return Err(format!("{} · {}", row.port, row.issue.unwrap()));
        }
        if self.requires_consent && !consent {
            return Err("请先确认端口移除和出口变更".into());
        }
        let mut selected = HashMap::new();
        let mut routes = BTreeMap::new();
        // 保留待重绑的号码和提示。这里不替换 settings 或任何按号码登记的访问策略，
        // 也不改共享前置、节点收藏及订阅内容。被移除的端口不向下一位使用者泄露原备注。
        state.ports.retain(|_, m| m.missing.is_some());
        let mut changed = false;
        for row in self.rows {
            changed |= matches!(row.action, "add" | "remove" | "route");
            let Some(entry) = row.after else {
                continue;
            };
            selected.insert(entry.id.clone(), (row.port, row.action == "route"));
            if !entry.tags.is_empty() || !entry.note.is_empty() {
                state.ports.insert(
                    row.port,
                    PortInfo {
                        note: entry.note,
                        tags: entry.tags,
                        missing: None,
                    },
                );
            }
            if entry.route != PortRoute::default() {
                routes.insert(entry.id, entry.route);
            }
        }
        for n in &mut state.nodes {
            let (port, rebound) = selected.get(&n.id).copied().unwrap_or_default();
            if n.local_port != port || rebound {
                n.delay_ms = None;
            }
            n.local_port = port;
            n.enabled = port != 0;
        }
        if changed || state.advanced.ports != routes {
            // 使旧的智能探测轮次和出口 IP 缓存失效，防止迟到结果写回新身份。
            state.advanced.revision = new_id();
        }
        state.advanced.ports = routes;
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", tag = "action", deny_unknown_fields)]
pub(crate) enum Command {
    List,
    Save {
        name: String,
        revision: String,
    },
    Remove {
        id: String,
    },
    Preview {
        id: String,
    },
    Apply {
        id: String,
        revision: String,
        start: bool,
        consent: bool,
    },
}

#[cfg(test)]
#[path = "template_tests.rs"]
mod tests;
