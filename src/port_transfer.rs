//! 端口文件只描述号码和本地节点之间的关系。文件中的 IP、协议前缀不参与监听，
//! 文件也不能注入代理参数、访问策略、凭据或规则。编辑和恢复共享同一套写入事务。
use super::*;
use crate::{port_templates, state::PortInfo};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    net::IpAddr,
};

const VERSION: &str = "PortShunt-ports-v1";
// 只有无法用旧版分隔符无损表达的标签才使用此标识，避免把旧 CSV 中形似数组的
// 普通标签（例如 []）误当成 JSON 标签列表而清空它。
const TAGS_PREFIX: &str = "PortShunt-tags-v1:";
const CSV_HEADER: &str = "地址,端口,节点,备注,标签";
const INVALID: &str = "请选择 PortShunt 导出的 TXT、CSV 或端口 JSON 文件";
const BAD_CSV: &str = "请检查端口 CSV 的表头、列数和引号";
const TOO_LARGE: &str = "端口文件不能超过 16 MiB，请分批导出";
const MAX_BYTES: usize = 16 * 1024 * 1024;

// 格式带版本，拒绝将订阅、完整备份或未知版本当成端口表。只列出明确允许写出的字段，
// 不直接序列化 ProxyNode。手动更改服务器后 ID 可能不变，额外比对不含凭据的端点摘要。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: String,
    entries: Vec<Entry>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    port: u16,
    id: String,
    endpoint: String,
    name: String,
    note: String,
    tags: Vec<String>,
}

pub(super) fn encode(
    state: &AppState,
    nodes: &[&ProxyNode],
    format: &str,
    host: IpAddr,
) -> Result<(&'static str, String), &'static str> {
    let mut entries = vec![];
    let mut text = String::new();
    let ext = match format {
        "csv" => {
            text = format!("\u{feff}{CSV_HEADER}\r\n");
            "csv"
        }
        "json" => "json",
        "txt" | "http" | "socks5" => "txt",
        _ => return Err("请选择导出格式"),
    };
    for node in nodes {
        let port = node.local_port;
        let addr = SocketAddr::new(host, port);
        let line = match format {
            "txt" => addr.to_string(),
            "http" | "socks5" => format!("{format}://{addr}"),
            _ => {
                let meta = state.ports.get(&port).cloned().unwrap_or_default();
                if format == "json" {
                    entries.push(Entry {
                        port,
                        id: node.id.clone(),
                        endpoint: port_templates::endpoint(node),
                        name: node.name.clone(),
                        note: meta.note,
                        tags: meta.tags,
                    });
                    continue;
                }
                // 保持原来的五列和常用标签写法。单个标签也可能包含“ | ”，
                // 这种情况用 JSON 数组保留边界，避免读回时被拆成多个标签。
                let tags = meta.tags.join(" | ");
                let tags = if tags.starts_with(TAGS_PREFIX)
                    || meta.tags.iter().any(|s| s.contains(" | ") || s.is_empty())
                {
                    format!(
                        "{TAGS_PREFIX}{}",
                        serde_json::to_string(&meta.tags).expect("标签仅包含文本")
                    )
                } else {
                    tags
                };
                format!(
                    "{host},{port},{},{},{}",
                    ports::csv(&node.name),
                    ports::csv(&meta.note),
                    ports::csv(&tags)
                )
            }
        };
        text.push_str(&line);
        text.push_str("\r\n");
    }
    if format == "json" {
        text = serde_json::to_string_pretty(&Manifest {
            format: VERSION.into(),
            entries,
        })
        .expect("端口文件只包含文本与数字");
    }
    if text.len() > MAX_BYTES {
        return Err(TOO_LARGE);
    }
    Ok((ext, text))
}

#[derive(PartialEq)]
enum Kind {
    Txt,
    Csv,
    Json,
}

// 仅解析五列导出格式。引号内的逗号、成对双引号和换行都属于原字段，
// 不能用 split(',') 或 lines() 直接切割。未闭合引号和多余列统一拒绝。
fn csv_cell(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    last: bool,
) -> Result<String, &'static str> {
    let mut value = String::new();
    if chars.next_if_eq(&'"').is_some() {
        loop {
            let c = chars.next().ok_or(BAD_CSV)?;
            if c == '"' && chars.next_if_eq(&'"').is_none() {
                break;
            }
            value.push(c);
        }
    } else {
        while let Some(c) = chars.next_if(|c| !matches!(c, ',' | '\r' | '\n')) {
            if c == '"' {
                return Err(BAD_CSV);
            }
            value.push(c);
        }
    }
    if last {
        if chars.peek().is_some() {
            chars.next_if_eq(&'\r');
            chars.next_if_eq(&'\n').ok_or(BAD_CSV)?;
        }
    } else {
        chars.next_if_eq(&',').ok_or(BAD_CSV)?;
    }
    if value.strip_prefix('\'').is_some_and(ports::csv_prefix) {
        value.remove(0);
    }
    Ok(value)
}

fn parse(text: &str) -> Result<(Kind, Vec<Entry>), &'static str> {
    if text.len() > MAX_BYTES {
        return Err(TOO_LARGE);
    }
    let text = text.trim_start_matches('\u{feff}').trim();
    let mut entries = vec![];
    let kind = if text.starts_with('{') {
        let data: Manifest = serde_json::from_str(text).map_err(|_| INVALID)?;
        if data.format != VERSION {
            return Err(INVALID);
        }
        entries = data.entries;
        Kind::Json
    } else if text.starts_with(CSV_HEADER) {
        let (header, body) = text.split_once('\n').ok_or(BAD_CSV)?;
        if header.trim_end() != CSV_HEADER {
            return Err(BAD_CSV);
        }
        let mut chars = body.chars().peekable();
        while chars.peek().is_some() {
            csv_cell(&mut chars, false)?
                .parse::<IpAddr>()
                .map_err(|_| BAD_CSV)?;
            let port = csv_cell(&mut chars, false)?.parse().map_err(|_| BAD_CSV)?;
            let name = csv_cell(&mut chars, false)?;
            let note = csv_cell(&mut chars, false)?;
            let tags = csv_cell(&mut chars, true)?;
            let tags = if tags.is_empty() {
                vec![]
            } else if let Some(tag_list) = tags.strip_prefix(TAGS_PREFIX) {
                serde_json::from_str(tag_list).map_err(|_| BAD_CSV)?
            } else {
                // 超过 12 个标签会被拒绝，限制分割次数以免坏文件生成过大的临时数组。
                tags.splitn(13, " | ").map(String::from).collect()
            };
            entries.push(Entry {
                port,
                name,
                note,
                tags,
                ..Default::default()
            });
            if entries.len() > 60000 {
                return Err(INVALID);
            }
        }
        Kind::Csv
    } else {
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let address = line
                .strip_prefix("http://")
                .or_else(|| line.strip_prefix("socks5://"))
                .unwrap_or(line);
            let port = address.parse::<SocketAddr>().map_err(|_| INVALID)?.port();
            entries.push(Entry {
                port,
                ..Default::default()
            });
            if entries.len() > 60000 {
                return Err(INVALID);
            }
        }
        Kind::Txt
    };
    if entries.is_empty() || entries.len() > 60000 {
        return Err(INVALID);
    }
    let mut seen = HashSet::new();
    if entries.iter().any(|e| !seen.insert(e.port)) {
        return Err("文件中存在重复端口，请检查后重试");
    }
    Ok((kind, entries))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    text: String,
    #[serde(default)]
    choices: BTreeMap<u16, String>,
    revision: Option<String>,
    #[serde(default)]
    consent: bool,
}

#[derive(Serialize)]
struct Row {
    port: u16,
    original: String,
    id: Option<String>,
    // 与实际匹配结果同时返回展示文字，避免后台轮询到另一个节点快照后显示错名。
    label: Option<(String, Option<String>)>,
    lan: bool,
    selectable: bool,
    before: Option<PortInfo>,
    after: PortInfo,
    action: &'static str,
    issue: Option<String>,
}

#[derive(Serialize)]
struct Preview {
    revision: String,
    running: bool,
    lan: bool,
    rows: Vec<Row>,
}

fn preview(
    state: &AppState,
    lan: bool,
    req: &Request,
    (kind, entries): (Kind, Vec<Entry>),
) -> Result<Preview, String> {
    let mut ids = HashMap::new();
    let mut bound = HashMap::new();
    let mut names = HashMap::new();
    // 同名节点跨订阅很常见。旧 CSV 只能在名称唯一时推荐目标，绝不按文件顺序配对。
    for n in &state.nodes {
        if ids.insert(&n.id, n).is_some() {
            return Err("节点标识重复，请检查订阅".into());
        }
        if n.enabled && bound.insert(n.local_port, n).is_some() {
            return Err("端口号重复或已保留，请先检查绑定".into());
        }
        names
            .entry(&n.name)
            .and_modify(|v| *v = None)
            .or_insert(Some(n));
    }
    let mut result = Preview {
        revision: String::new(),
        running: state.running,
        lan: false,
        rows: vec![],
    };
    let mut seen = HashSet::new();
    let mut policies = Vec::new();
    let sources: HashMap<_, _> = state
        .subscriptions
        .iter()
        .map(|s| (&s.id, &s.name))
        .collect();
    for entry in entries {
        let port = entry.port;
        let current = bound.get(&port).copied();
        let node = if let Some(chosen) = req.choices.get(&port) {
            ids.get(chosen).copied()
        } else {
            match kind {
                Kind::Txt => current,
                Kind::Csv => names.get(&entry.name).copied().flatten(),
                Kind::Json => ids
                    .get(&entry.id)
                    .copied()
                    .filter(|n| port_templates::endpoint(n) == entry.endpoint),
            }
        };
        let before = state.ports.get(&port).cloned().unwrap_or_default();
        let after = if kind == Kind::Txt {
            before.clone()
        } else {
            PortInfo {
                note: entry.note,
                tags: entry.tags,
                missing: None,
            }
        };
        let action = if current.is_none() {
            "add"
        } else if before.note != after.note || before.tags != after.tags {
            "notes"
        } else {
            "keep"
        };
        let policy = state.port_policies.get(&port);
        policies.push((port, policy.map(|p| p.revision())));
        let mut row_lan = false;
        let mut selectable = false;
        let issue = (|| -> Result<(), String> {
            if !(1024..=60000).contains(&port) || (23456..=23465).contains(&port) {
                return Err("端口范围为 1024–60000，23456–23465 为管理接口保留".into());
            }
            if port == state.settings.system_port {
                return Err("此端口已为系统代理保留".into());
            }
            if before.missing.is_some() {
                return Err("端口正在等待重新绑定".into());
            }
            ports::check_labels(&after.note, &after.tags)?;
            // CSV 没有稳定 ID，名称唯一也可能属于其他订阅，允许明确改选。
            // 已有号码仅能选回当前节点，绝不通过导入替换现有出口。
            selectable = kind == Kind::Csv || node.is_none() || req.choices.contains_key(&port);
            let n = node.ok_or("请指定本地节点")?;
            if current.is_some_and(|old| old.id != n.id) {
                return Err("端口已绑定其他节点".into());
            }
            if n.enabled && n.local_port != port {
                selectable = true;
                return Err("此节点已有独立端口，请选择未分配的节点".into());
            }
            if !seen.insert(&n.id) {
                selectable = true;
                return Err("同一节点不能重复分配端口".into());
            }
            if action == "add" {
                crate::advanced::port_path(state, n).inspect_err(|_| selectable = true)?;
                if !crate::core::mixed_port_available(lan, port) {
                    selectable = false;
                    return Err("端口已被其他程序占用".into());
                }
                // 仅新增端口可能扩大监听范围，同时考虑运行中和重启后的局域网偏好。
                row_lan =
                    (lan || state.settings.allow_lan) && policy.is_none_or(|p| p.permits_lan());
                result.lan |= row_lan;
            }
            Ok(())
        })()
        .err();
        result.rows.push(Row {
            port,
            original: entry.name,
            id: node.map(|n| n.id.clone()),
            label: node.map(|n| {
                (
                    n.name.clone(),
                    n.subscription_id
                        .as_ref()
                        .and_then(|s| sources.get(s).copied().cloned()),
                )
            }),
            selectable,
            lan: row_lan,
            before: (action == "notes").then_some(before),
            after,
            action,
            issue,
        });
    }
    // 预览和应用分别在最新状态上计算。文件、手选节点、旧绑定或监听范围变更后，
    // 必须让用户审阅新的差异。测速、流量等持续变化的数据不参与校验。
    result.revision = resources::hash(
        &serde_json::to_vec(&(
            port_templates::revision(state, ""),
            lan,
            &req.text,
            &req.choices,
            policies,
            &result,
        ))
        .expect("预览只包含配置数据"),
    );
    Ok(result)
}

impl Preview {
    fn apply(self, state: &mut AppState, expected: &str, consent: bool) -> Result<(), String> {
        if self.revision != expected {
            return Err("端口或文件已变化，请重新预览".into());
        }
        if self.lan && !consent {
            return Err("请确认新增端口的局域网访问范围".into());
        }
        if let Some(issue) = self.rows.iter().find_map(|r| r.issue.as_ref()) {
            return Err(issue.clone());
        }
        let indices: HashMap<_, _> = state
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), i))
            .collect();
        for row in self.rows {
            // 不动未列出的端口、已绑定的出口、路由和访问策略。只有新增节点要重置旧延迟。
            if row.action == "keep" {
                continue;
            }
            if row.action == "add" {
                let id = row.id.ok_or("请指定本地节点")?;
                let n = &mut state.nodes[indices[&id]];
                n.enabled = true;
                n.local_port = row.port;
                n.clear_delay();
            }
            if row.after.note.is_empty() && row.after.tags.is_empty() {
                state.ports.remove(&row.port);
            } else {
                state.ports.insert(row.port, row.after);
            }
        }
        Ok(())
    }
}

pub(super) async fn import(
    State(ctx): State<AppContext>,
    Json(req): Json<Request>,
) -> Result<Json<Value>, ApiError> {
    tokio::task::spawn_blocking(move || -> Result<Value, String> {
        // 文件解析不占用生命周期锁。确认时在与内核重载、磁盘写入相同的事务内再次校验，
        // 任何一行失败都会放弃整个副本，不会留下部分导入的端口。
        let data = parse(&req.text)?;
        if let Some(expected) = &req.revision {
            ctx.cores.edit_nodes_saved(|s| {
                preview(s, ctx.cores.effective_fixed_lan(s), &req, data)?.apply(
                    s,
                    expected,
                    req.consent,
                )
            })?;
            Ok(json!({"saved":true}))
        } else {
            let s = ctx.store.snapshot();
            Ok(json!(preview(
                &s,
                ctx.cores.effective_fixed_lan(&s),
                &req,
                data
            )?))
        }
    })
    .await
    .map_err(|_| ApiError::internal("端口导入中断"))?
    .map(Json)
    .map_err(ApiError::bad_request)
}

#[cfg(test)]
#[path = "port_transfer_tests.rs"]
mod tests;
