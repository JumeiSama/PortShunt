//! 订阅只提供节点、组和路由数据。应用自己决定监听地址和控制接口，不能直接执行整份远程配置。
#[path = "composite.rs"]
mod composite;

use crate::state::{AppState, ProxyNode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Default, Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Quota {
    pub upload: Option<u64>,
    pub download: Option<u64>,
    pub total: Option<u64>,
    pub expire: Option<u64>,
}
impl Quota {
    pub fn parse(headers: &reqwest::header::HeaderMap) -> Self {
        let mut quota = Self::default();
        // 保留字段是否存在。未上报下载量不能当作已用 0，时间统一为 Unix 秒。
        for raw in headers
            .get_all("subscription-userinfo")
            .iter()
            .filter_map(|v| v.to_str().ok())
        {
            for field in raw.split([';', ',']) {
                let Some((key, value)) = field.split_once('=') else {
                    continue;
                };
                let Ok(number) = value.trim().parse::<u64>() else {
                    continue;
                };
                match key.trim().to_ascii_lowercase().as_str() {
                    "upload" => quota.upload = Some(number),
                    "download" => quota.download = Some(number),
                    "total" if number > 0 => quota.total = Some(number),
                    "expire" if number > 0 => {
                        let seconds = if number >= 1_000_000_000_000 {
                            number / 1000
                        } else {
                            number
                        };
                        if seconds < 253402300800 {
                            quota.expire = Some(seconds)
                        }
                    }
                    _ => (),
                }
            }
        }
        quota
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Profile {
    // 只有不含敏感内容的索引进入状态文件。快照按订阅单独加密限量保存，
    // 不随设备备份迁移，避免导入后覆盖另一台机器同名的历史。
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::profile_history::read_index"
    )]
    pub history: Vec<crate::profile_history::Version>,
    #[serde(default)]
    pub overrides: Vec<String>,
    #[serde(default)]
    pub assets: Vec<crate::resources::Asset>,
    #[serde(default)]
    pub template: String,
    // 将手动修改的两个区块与服务商原文分开保存，刷新节点时仍可沿用本地修改。
    #[serde(default)]
    pub sections: serde_json::Map<String, Value>,
    // 已发布的整段覆盖继续使用原字段。每个区块的两种模式互斥，
    // 服务器原文始终保留，可随时重新计算增量或恢复整个区块。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub incremental: BTreeMap<String, crate::profile_patch::Delta>,
    #[serde(
        default,
        skip_serializing_if = "crate::profile_patch::NetworkPatch::is_empty"
    )]
    pub network_patch: crate::profile_patch::NetworkPatch,
    // 前置、后置条数只描述编辑器分区。内核仍按 sections 中实际顺序执行，
    // 避免把显示元数据作为代理配置导出，也兼容尚未记录分区的旧版。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub section_edges: BTreeMap<String, [usize; 2]>,
    #[serde(default)]
    pub local_file: bool,
    /// 回滚可能同时恢复旧的远程集合。手动刷新前不让后台任务立即把它换回去。
    #[serde(default)]
    pub rollback_hold: bool,
    pub groups: Vec<Group>,
    pub rules: Vec<String>,
    #[serde(default)]
    pub skipped: usize,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Group {
    pub name: String,
    pub kind: String,
    pub members: Vec<String>,
    #[serde(default)]
    pub options: Value,
}
impl Profile {
    pub fn customized(&self, key: &str) -> bool {
        self.sections.contains_key(key) || self.incremental.contains_key(key)
    }

    pub fn parse(text: &str, nodes: &[ProxyNode]) -> Self {
        let mut result = Self::default();
        let content = crate::parser::decode_subscription(text.trim());
        let Ok(mut doc) = serde_yaml::from_str::<serde_yaml::Value>(&content) else {
            return result;
        };
        if doc.apply_merge().is_err() {
            return result;
        }
        if let Some(groups) = doc.get("proxy-groups").and_then(|g| g.as_sequence()) {
            for raw in groups {
                let Some(name) = raw.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                let kind = raw.get("type").and_then(|v| v.as_str()).unwrap_or("select");
                if !matches!(kind, "select" | "url-test" | "fallback" | "load-balance")
                    || name.is_empty()
                    || result.groups.iter().any(|g| g.name == name)
                {
                    result.skipped += 1;
                    continue;
                }
                let mut members: Vec<_> = raw
                    .get("proxies")
                    .and_then(|v| v.as_sequence())
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect();
                if ["include-all", "include-all-proxies"]
                    .iter()
                    .any(|k| raw.get(*k).and_then(|v| v.as_bool()) == Some(true))
                {
                    let pattern = |key: &str| {
                        raw.get(key)
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .map(regex::Regex::new)
                            .transpose()
                    };
                    if let (Ok(include), Ok(exclude)) =
                        (pattern("filter"), pattern("exclude-filter"))
                    {
                        members.extend(
                            nodes
                                .iter()
                                .filter(|n| {
                                    include.as_ref().is_none_or(|r| r.is_match(&n.name))
                                        && exclude.as_ref().is_none_or(|r| !r.is_match(&n.name))
                                })
                                .map(|n| n.name.clone()),
                        );
                    } else {
                        result.skipped += 1;
                    }
                }
                let mut options = json!({});
                for key in [
                    "url",
                    "interval",
                    "tolerance",
                    "strategy",
                    "lazy",
                    "timeout",
                    "expected-status",
                    "disable-udp",
                ] {
                    if let Some(v) = raw.get(key)
                        && (v.is_string() || v.is_number() || v.is_bool())
                    {
                        options[key] = json!(v);
                    }
                }
                result.groups.push(Group {
                    name: name.into(),
                    kind: kind.into(),
                    members,
                    options,
                });
            }
        }
        if let Some(rules) = doc.get("rules").and_then(|v| v.as_sequence()) {
            result.rules = rules
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        }
        result
    }
}

#[derive(Default, Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Rule,
    Global,
    Direct,
}
#[derive(Default, Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Selection {
    pub source: String,
    pub mode: Mode,
    // 以来源隔离同名分组，订阅刷新即使改变排序，已选节点仍按稳定 ID 还原。
    pub choices: HashMap<String, HashMap<String, String>>,
}
#[derive(Serialize, Clone)]
pub struct Menu {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub members: Vec<String>,
    pub selected: String,
}
#[derive(Default, Serialize)]
pub struct Catalog {
    pub source: String,
    pub mode: Mode,
    pub groups: Vec<Menu>,
    // 自定义配置与普通订阅共享一个入口。只把允许作为出口的节点传给测速和托盘；
    // 仅用作拨号中转的节点即使在同一内核内，也不自动出现在默认出口列表。
    #[serde(skip)]
    exits: HashSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
    pub skipped: usize,
    pub rules: usize,
    // UI 要定位规则真正的兜底目标，不能把全局选择器当成每条订阅的 MATCH。
    // 只传回原始 ID，避免前端重复解析带逗号的组名与内核专用别名。
    pub catchall: Option<String>,
    #[serde(skip)]
    pub compiled: Vec<String>,
    #[serde(skip)]
    pub invalid_override: Option<usize>,
    #[serde(skip)]
    options: HashMap<String, Value>,
    // 前端只要知道哪些组使用相同目标。仅发地址摘要，不把可能含参数的 URL 暴露给状态接口。
    #[serde(
        rename = "delayKeys",
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    delay_keys: std::collections::BTreeMap<String, String>,
}
fn group_id(name: &str) -> String {
    format!("group:{name}")
}
pub(crate) fn alias(id: &str) -> String {
    // 不把订阅名称直接拼进规则。组名可含逗号、空格、emoji，内核只看到无歧义的内部标识。
    use base64::Engine;
    match id {
        "DIRECT" | "REJECT" | "REJECT-DROP" => id.to_owned(),
        _ => format!(
            "sys-{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(id)
        ),
    }
}
fn source(n: &ProxyNode) -> &str {
    n.subscription_id.as_deref().unwrap_or("manual")
}
impl Catalog {
    pub(crate) fn delay_url(&self, id: &str) -> Option<&str> {
        self.options.get(id)?.get("url")?.as_str()
    }
    pub fn contains(&self, id: &str) -> bool {
        self.exits.contains(id)
    }
    pub fn new(state: &AppState) -> Self {
        let sel = &state.selection;
        if sel.source.starts_with("custom:") {
            // 旧备份缺少引用时也不可退回第一条订阅，否则会把原本限制在特定来源的流量送错出口。
            return state
                .advanced
                .profiles
                .iter()
                .find(|p| p.id == sel.source)
                .ok_or_else(|| "自定义配置已不存在，请重新选择来源".to_owned())
                .and_then(|p| p.catalog(state, false))
                .unwrap_or_else(|error| Self {
                    source: sel.source.clone(),
                    mode: sel.mode.clone(),
                    issue: Some(error),
                    ..Default::default()
                });
        }
        let current = state
            .nodes
            .iter()
            .find(|n| source(n) == sel.source)
            // 刷新会把该来源的节点移动到向量末尾。默认订阅按来源创建顺序选取，不能跟着节点排序漂移。
            .or_else(|| {
                state
                    .subscriptions
                    .iter()
                    .find_map(|s| state.nodes.iter().find(|n| source(n) == s.id))
            })
            .or_else(|| state.nodes.first())
            .map(source)
            .unwrap_or("");
        let nodes: Vec<_> = state
            .nodes
            .iter()
            .filter(|n| source(n) == current)
            .collect();
        let empty = Profile::default();
        let profile = state
            .subscriptions
            .iter()
            .find(|s| s.id == current)
            .map(|s| &s.profile)
            .unwrap_or(&empty);
        let mut names = HashMap::new();
        for node in &nodes {
            names.entry(node.name.clone()).or_insert(node.id.clone());
        }
        for group in &profile.groups {
            names.insert(group.name.clone(), group_id(&group.name));
        }
        for name in ["DIRECT", "REJECT", "REJECT-DROP"] {
            names.insert(name.into(), name.into());
        }
        let mut skipped = profile.skipped;
        let mut groups = Vec::new();
        let mut options = HashMap::new();
        for raw in &profile.groups {
            let id = group_id(&raw.name);
            let mut seen = HashSet::new();
            let members = raw
                .members
                .iter()
                .filter_map(|m| names.get(m))
                .filter(|m| **m != id && seen.insert(*m))
                .cloned()
                .collect::<Vec<_>>();
            if members.len() < raw.members.len() {
                skipped += 1;
            }
            options.insert(id.clone(), raw.options.clone());
            groups.push(Menu {
                id,
                name: raw.name.clone(),
                kind: raw.kind.clone(),
                members,
                selected: String::new(),
            });
        }
        // 删除无可用成员的组，并递归清理对空组的引用，防止静默切到直连。
        loop {
            // 账号消失后保留有明确手选记录的空组。删除这种组会连带移除指向
            // 它的规则，原本应拒绝的流量就可能穿过下一条 MATCH,DIRECT。
            for g in &mut groups {
                if g.members.is_empty()
                    && g.kind == "select"
                    && sel
                        .choices
                        .get(current)
                        .is_some_and(|choices| choices.contains_key(&g.id))
                {
                    g.members.push("REJECT".into());
                }
            }
            let invalid = groups
                .iter()
                .filter(|g| g.members.is_empty())
                .map(|g| g.id.clone())
                .collect::<HashSet<_>>();
            if invalid.is_empty() {
                break;
            }
            groups.retain(|g| !invalid.contains(&g.id));
            names.retain(|_, id| !invalid.contains(id));
            for g in &mut groups {
                g.members.retain(|id| !invalid.contains(id));
            }
        }
        let mut all = groups.iter().map(|g| g.id.clone()).collect::<Vec<_>>();
        all.extend(nodes.iter().map(|n| n.id.clone()));
        if !all.is_empty() {
            groups.insert(
                0,
                Menu {
                    id: "default".into(),
                    name: "默认出口".into(),
                    kind: "select".into(),
                    members: all,
                    selected: String::new(),
                },
            );
        }
        for g in &mut groups {
            let saved = sel.choices.get(current).and_then(|map| map.get(&g.id));
            // 手选的账号被撤销后，即使同名的新节点排在首位，也不可静默换用新身份。
            // 与跨订阅配置一致，明确拒绝该组流量，直到用户重新选择合法的成员。
            if g.kind == "select" && saved.is_some_and(|s| !g.members.contains(s)) {
                skipped += 1;
                if !g.members.iter().any(|m| m == "REJECT") {
                    g.members.insert(0, "REJECT".into());
                }
                g.selected = "REJECT".into();
            } else {
                g.selected = saved
                    .filter(|s| g.members.contains(s))
                    .unwrap_or(&g.members[0])
                    .clone();
            }
        }
        let mut compiled = vec![];
        let mut invalid_override = None;
        for (i, rule) in profile.overrides.iter().chain(&profile.rules).enumerate() {
            if let Some(rule) = compile_rule(rule, &names) {
                compiled.push(rule)
            } else {
                skipped += 1;
                if i < profile.overrides.len() {
                    invalid_override.get_or_insert(i + 1);
                }
            }
        }
        let catchall = compiled
            .iter()
            .find_map(|rule| rule.strip_prefix("MATCH,"))
            .and_then(|target| names.values().find(|id| alias(id) == target).cloned());
        Self {
            exits: nodes.iter().map(|n| n.id.clone()).collect(),
            issue: None,
            catchall,
            invalid_override,
            source: current.into(),
            mode: sel.mode.clone(),
            groups,
            skipped,
            rules: compiled.len(),
            compiled,
            delay_keys: options
                .iter()
                .filter_map(|(id, options)| {
                    let value = crate::jobs::public_target(options.get("url")?.as_str()?).ok()?;
                    (value.as_str() != crate::jobs::DEFAULT_TARGET).then(|| {
                        (
                            id.clone(),
                            crate::resources::hash(value.as_str().as_bytes()),
                        )
                    })
                })
                .collect(),
            options,
        }
    }
    // 以即将写入的节点和代理组重新解析目标。更新其他订阅时也要校验对应的覆写，
    // 不能依赖正在使用的来源或整份配置跳过的规则总数。
    pub fn check_overrides(state: &AppState, source: &str) -> Result<(), String> {
        if !state
            .subscriptions
            .iter()
            .any(|s| s.id == source && !s.profile.overrides.is_empty())
        {
            return Ok(());
        }
        let mut candidate = state.clone();
        candidate.selection.source = source.to_owned();
        let catalog = Self::new(&candidate);
        if catalog.source != source {
            return Err("订阅覆写缺少可用节点".into());
        }
        if let Some(line) = catalog.invalid_override {
            return Err(format!(
                "第 {line} 条订阅覆写的语法或目标无效，请检查节点与组名"
            ));
        }
        Ok(())
    }
    pub fn config(&self, state: &AppState, port: u16) -> Result<Value, String> {
        let mut groups = vec![];
        let mut proxies = crate::advanced::Proxies::default();
        let mut rules = vec![];
        if self.mode != Mode::Direct {
            if let Some(issue) = &self.issue {
                return Err(issue.clone());
            }
            let root = self.groups.first().ok_or("请先导入订阅或节点")?;
            for n in state.nodes.iter().filter(|n| self.contains(&n.id)) {
                proxies.add(alias(&n.id), crate::advanced::path(state, n, None));
            }
            for g in &self.groups {
                let mut opts = self.options.get(&g.id).cloned().unwrap_or(json!({}));
                opts["name"] = json!(alias(&g.id));
                opts["type"] = json!(g.kind);
                let mut members = g.members.clone();
                // select 以首项作为初始选择。每次启动禁用内核缓存，保证界面保存的选择优先。
                if matches!(g.kind.as_str(), "select" | "smart") {
                    // 智能组使用本机 24 小时记录决策，内核只负责立即执行选择，
                    // 不再叠加另一套 url-test 选择逻辑或发送第二轮定时请求。
                    opts["type"] = json!("select");
                    members.sort_by_key(|id| id != &g.selected)
                } else {
                    if opts.get("url").is_none() {
                        opts["url"] = json!("https://www.gstatic.com/generate_204")
                    }
                    if opts.get("interval").is_none() {
                        opts["interval"] = json!(300)
                    }
                }
                opts["proxies"] = json!(members.iter().map(|m| alias(m)).collect::<Vec<_>>());
                groups.push(opts);
            }
            // 节点已展开成内联代理。给启用健康检查的 provider 建立独立测速组，
            // 保留订阅的测试周期，并避免为它生成会改变用户默认选择的菜单项。
            if let Some(sub) = state.subscriptions.iter().find(|s| s.id == self.source) {
                for (index, a) in sub
                    .profile
                    .assets
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| a.health.is_object())
                {
                    let names = a.members.iter().collect::<HashSet<_>>();
                    let targets = state
                        .nodes
                        .iter()
                        .filter(|n| source(n) == self.source && names.contains(&n.name))
                        .map(|n| alias(&n.id))
                        .collect::<Vec<_>>();
                    if targets.is_empty() {
                        continue;
                    }
                    let mut health = a.health.clone();
                    health["name"] = json!(format!("probe-{index}"));
                    health["type"] = json!("url-test");
                    health["proxies"] = json!(targets);
                    health["hidden"] = json!(true);
                    health["lazy"] = json!(false);
                    if health["url"].is_null() {
                        health["url"] = json!("https://www.gstatic.com/generate_204")
                    }
                    if health["interval"].is_null() {
                        health["interval"] = json!(300)
                    }
                    groups.push(health);
                }
            }
            let default = alias(&root.id);
            if self.mode == Mode::Rule {
                rules = crate::routing::compile_for(&state.settings.rules, &default, Some(self))?;
                rules.extend(self.compiled.iter().cloned());
            }
            if !rules.iter().any(|r| r.starts_with("MATCH,")) {
                rules.push(format!("MATCH,{default}"));
            }
        } else {
            rules.push("MATCH,DIRECT".into());
        }
        let mut cfg = json!({"mixed-port":port,"allow-lan":false,"mode":"rule","profile":{"store-selected":false},"log-level":"warning","proxies":proxies.values,"proxy-groups":groups,"rules":rules});
        // 只给该订阅的系统代理/TUN 规则引擎合并本地覆写。固定端口不继承其他来源设置。
        crate::profile_patch::effective_network(state, &self.source)?.apply(&mut cfg)?;
        if self.mode == Mode::Rule {
            crate::resources::configure(state, &self.source, &mut cfg, None)?;
        }
        Ok(cfg)
    }
}

fn compile_rule(rule: &str, names: &HashMap<String, String>) -> Option<String> {
    // 逻辑条件的括号内也有逗号，只有最外层逗号才分隔目标和 no-resolve。
    let mut level = 0i32;
    let mut start = 0;
    let mut parts = Vec::new();
    for (i, c) in rule.char_indices() {
        match c {
            '(' => level += 1,
            ')' => level -= 1,
            ',' if level == 0 => {
                parts.push(rule[start..i].trim());
                start = i + 1;
            }
            _ => (),
        }
    }
    parts.push(rule[start..].trim());
    let (kind, value, dest, flag) = match parts.as_slice() {
        ["MATCH" | "FINAL", dest] => return Some(format!("MATCH,{}", alias(names.get(*dest)?))),
        [kind, value, dest] => (*kind, *value, *dest, ""),
        [kind, value, dest, "src"] => (*kind, *value, *dest, ",src"),
        [kind, value, dest, "src", "no-resolve"] => (*kind, *value, *dest, ",src,no-resolve"),
        [kind, value, dest, "no-resolve"] => (*kind, *value, *dest, ",no-resolve"),
        _ => return None,
    };
    // 此处只编译匹配条件。资源由独立加载器验证后写入本次运行目录。
    if !matches!(
        kind,
        "AND"
            | "OR"
            | "NOT"
            | "PROCESS-PATH-WILDCARD"
            | "PROCESS-NAME-WILDCARD"
            | "IN-NAME"
            | "IN-USER"
            | "GEOIP"
            | "GEOSITE"
            | "IP-ASN"
            | "SRC-GEOIP"
            | "SRC-IP-ASN"
            | "RULE-SET"
            | "PROCESS-NAME-REGEX"
            | "PROCESS-PATH-REGEX"
            | "IN-TYPE"
            | "IN-PORT"
            | "DSCP"
            | "SRC-IP-SUFFIX"
            | "DOMAIN"
            | "DOMAIN-SUFFIX"
            | "DOMAIN-KEYWORD"
            | "DOMAIN-REGEX"
            | "DOMAIN-WILDCARD"
            | "IP-CIDR"
            | "IP-CIDR6"
            | "DST-PORT"
            | "SRC-PORT"
            | "SRC-IP-CIDR"
            | "PROCESS-NAME"
            | "PROCESS-PATH"
            | "NETWORK"
            | "IP-SUFFIX"
    ) || value.is_empty()
    {
        return None;
    }
    Some(format!("{kind},{value},{}{flag}", alias(names.get(dest)?)))
}

// 删除或重命名组时，也要保护来自原始订阅的有效规则。只检查本次消失的目标，
// 复用规则编译器处理逻辑条件和 no-resolve，避免已有的扩展语法阻塞无关修改。
pub(crate) fn check_removed_groups(
    old: &Profile,
    new: &Profile,
    nodes: &[ProxyNode],
) -> Result<(), String> {
    let remaining = new
        .groups
        .iter()
        .map(|g| &g.name)
        .chain(nodes.iter().map(|n| &n.name))
        .collect::<HashSet<_>>();
    let removed = old
        .groups
        .iter()
        .filter(|g| !remaining.contains(&g.name))
        .map(|g| (g.name.clone(), group_id(&g.name)))
        .collect::<HashMap<_, _>>();
    if !removed.is_empty() {
        for (i, rule) in new.rules.iter().enumerate() {
            if compile_rule(rule, &removed).is_some() {
                return Err(format!(
                    "第 {} 条规则仍在使用已删除或改名的代理组，请先修改代理策略",
                    i + 1
                ));
            }
        }
    }
    Ok(())
}

// 在写入前按被编辑订阅构造目录，避免误用当前系统代理选中的另一份配置。
// 只严格检查主动编辑的区块，兼容服务商原始配置中未受支持的扩展规则。
pub(crate) fn validate_edit(state: &AppState, source_id: &str) -> Result<(), String> {
    let sub = state
        .subscriptions
        .iter()
        .find(|s| s.id == source_id)
        .ok_or("订阅已删除")?;
    let mut candidate = state.clone();
    candidate.selection.source = source_id.to_owned();
    let menu = Catalog::new(&candidate);
    let mut names = state
        .nodes
        .iter()
        .filter(|n| source(n) == source_id)
        .map(|n| (n.name.clone(), n.id.clone()))
        .collect::<HashMap<_, _>>();
    for g in menu.groups.iter().skip(1) {
        names.insert(g.name.clone(), g.id.clone());
    }
    for key in ["DIRECT", "REJECT", "REJECT-DROP"] {
        names.insert(key.into(), key.into());
    }
    crate::profile_patch::effective_network(state, source_id)?.apply(&mut json!({}))?;
    if sub.profile.customized("proxy-groups") {
        let mut pending = HashMap::new();
        for g in &sub.profile.groups {
            // 运行时给手选失效的组补了 REJECT。编辑校验仍看原始成员列表，
            // 不能把这个安全兜底误当作用户配置的有效成员。
            if g.members.is_empty() || !menu.groups.iter().any(|m| m.id == group_id(&g.name)) {
                return Err(format!("代理组「{}」没有可用成员", g.name));
            }
            if let Some(bad) = g.members.iter().find(|m| !names.contains_key(*m)) {
                return Err(format!("代理组「{}」引用了不存在的成员：{bad}", g.name));
            }
            pending.insert(g.name.as_str(), &g.members);
        }
        // 逐层移除没有组依赖的节点，不对用户输入做无上限递归。
        while !pending.is_empty() {
            let ready = pending
                .iter()
                .filter(|(_, members)| !members.iter().any(|m| pending.contains_key(m.as_str())))
                .map(|(k, _)| *k)
                .collect::<Vec<_>>();
            if ready.is_empty() {
                return Err("代理组不能循环引用".into());
            }
            for name in ready {
                pending.remove(name);
            }
        }
    }
    if sub.profile.customized("rules") {
        let edited = sub
            .profile
            .incremental
            .get("rules")
            .map(|delta| delta.edited_rules());
        for (i, r) in sub.profile.rules.iter().enumerate() {
            if edited.as_ref().is_none_or(|set| set.contains(r.as_str()))
                && compile_rule(r, &names).is_none()
            {
                return Err(format!("第 {} 条规则的语法或目标无效", i + 1));
            }
        }
    }
    crate::routing::compile_for(&state.settings.rules, "default", Some(&menu))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Subscription;
    #[test]
    fn group_targets_are_stable_private_and_public_only() {
        // 组地址可能带有个性化参数。页面只需要知道两个组能否合并探测，
        // 无效地址与默认地址都回退到全局目标，不能阻止其他组测试。
        let raw = r#"proxies: [{name: A, type: http, server: localhost, port: 9000}]
proxy-groups:
  - {name: One, type: url-test, proxies: [A], url: 'https://example.org/a?private=redact'}
  - {name: Two, type: fallback, proxies: [A], url: 'https://example.org/a?private=redact'}
  - {name: Local, type: url-test, proxies: [A], url: 'http://127.0.0.1/'}
  - {name: Default, type: url-test, proxies: [A], url: 'https://www.gstatic.com/generate_204'}
"#;
        let nodes = crate::parser::parse_import(raw, Some("feed".into())).unwrap();
        let mut state = AppState {
            nodes,
            ..Default::default()
        };
        state.subscriptions.push(serde_json::from_value(json!({
            "id":"feed","name":"Test","url":"","nodeIds":[],"profile":Profile::parse(raw,&state.nodes)
        })).unwrap());
        let menu = Catalog::new(&state);
        assert_eq!(menu.delay_keys.len(), 2);
        assert_eq!(menu.delay_keys["group:One"], menu.delay_keys["group:Two"]);
        assert_eq!(menu.delay_keys, Catalog::new(&state).delay_keys);
        assert!(!serde_json::to_string(&menu).unwrap().contains("redact"));
    }

    #[test]
    fn extensions_remain_skippable_but_new_invalid_targets_are_rejected() {
        let raw = "proxies: [{name: A, type: http, server: localhost, port: 9000}]\nrules: ['VENDOR,feature,A','MATCH,DIRECT']";
        let nodes = crate::parser::parse_import(raw, Some("feed".into())).unwrap();
        let mut s = AppState {
            nodes,
            ..Default::default()
        };
        s.subscriptions.push(serde_json::from_value(json!({
            "id":"feed","name":"Test","url":"","nodeIds":[],"profile":Profile::parse(raw,&s.nodes)
        })).unwrap());
        for (target, incremental, expected) in [
            ("A", true, true),
            ("missing", true, false),
            ("A", false, false),
        ] {
            let p = &mut s.subscriptions[0].profile;
            p.rules = vec![
                format!("DOMAIN,local.example,{target}"),
                "VENDOR,feature,A".into(),
                "MATCH,DIRECT".into(),
            ];
            crate::profile_patch::set_section(
                p,
                "rules",
                Some(json!(p.rules)),
                Some([1, 0]),
                incremental,
                raw,
            )
            .unwrap();
            assert_eq!(validate_edit(&s, "feed").is_ok(), expected);
        }
    }

    #[test]
    fn empty_selected_group_cannot_fall_through_to_direct() {
        let raw = "proxies: [{name: A,type: http,server: localhost,port: 9000}]\nproxy-groups: [{name: Work,type: select,proxies: [Gone]}]\nrules: ['DOMAIN,work.test,Work','MATCH,DIRECT']";
        let nodes = crate::parser::parse_import(raw, Some("feed".into())).unwrap();
        let mut s = AppState {
            nodes,
            ..Default::default()
        };
        s.subscriptions.push(serde_json::from_value(json!({
            "id":"feed","name":"Test","url":"","nodeIds":[],"profile":Profile::parse(raw,&s.nodes)
        })).unwrap());
        s.selection
            .choices
            .entry("feed".into())
            .or_default()
            .insert("group:Work".into(), "gone".into());
        let cfg = Catalog::new(&s).config(&s, 0).unwrap();
        assert_eq!(cfg["proxy-groups"][1]["proxies"], json!(["REJECT"]));
        assert_eq!(
            cfg["rules"][0],
            format!("DOMAIN,work.test,{}", alias("group:Work"))
        );
        let profile = &mut s.subscriptions[0].profile;
        profile.groups[0].members.clear();
        profile.sections.insert(
            "proxy-groups".into(),
            json!([{"name":"Work","type":"select","proxies":[]}]),
        );
        assert!(
            validate_edit(&s, "feed")
                .unwrap_err()
                .contains("没有可用成员")
        );
    }

    #[test]
    fn removed_group_cannot_break_original_rules() {
        let old = Profile::parse("proxy-groups: [{name: Work, proxies: [DIRECT]}]", &[]);
        for rule in [
            "MATCH,Work",
            "IP-CIDR,10.0.0.0/8,Work,no-resolve",
            "AND,((NETWORK,TCP),(DST-PORT,443)),Work",
        ] {
            let mut new = Profile::default();
            new.rules.push(rule.into());
            assert!(check_removed_groups(&old, &new, &[]).is_err());
            new.rules = vec!["DOMAIN,Work,DIRECT".into(), "UNKNOWN,service,Work".into()];
            assert!(check_removed_groups(&old, &new, &[]).is_ok());
        }
    }
    #[test]
    fn keeps_group_choices_scoped_to_each_source_after_refresh() {
        let mut state = AppState::default();
        let yaml = "proxies:\n - {name: A, type: http, server: localhost, port: 9000}\n - {name: B, type: http, server: localhost, port: 9001}\nproxy-groups:\n - {name: Main, type: select, include-all: true}\n - {name: Work, type: select, proxies: [Main, DIRECT]}\nrules:\n - DOMAIN,site.example,Work\n - MATCH,Main";
        for source in ["a", "b"] {
            let nodes = crate::parser::parse_import(yaml, Some(source.into())).unwrap();
            state.subscriptions.push(Subscription {
                id: source.into(),
                url: String::new(),
                name: source.into(),
                download_route: Default::default(),
                node_ids: nodes.iter().map(|n| n.id.clone()).collect(),
                updated_at: None,
                quota: Quota::default(),
                profile: Profile::parse(yaml, &nodes),
            });
            state.nodes.extend(nodes);
        }
        let chosen = state.nodes[1].id.clone();
        state
            .selection
            .choices
            .entry("a".into())
            .or_default()
            .insert("group:Main".into(), chosen.clone());
        state.nodes.rotate_left(2);
        let menu = Catalog::new(&state);
        assert_eq!(menu.source, "a");
        assert_eq!(menu.groups[1].selected, chosen);
        assert_eq!(menu.rules, 2);
        assert_eq!(menu.catchall.as_deref(), Some("group:Main"));
        state.selection.source = "b".into();
        assert_eq!(Catalog::new(&state).groups[1].selected, state.nodes[0].id);
        assert!(state.nodes.iter().all(|n| n.local_port == 0));
        // 在使用 b 期间刷新 a，仍需阻止 a 中失效的覆写被静默跳过。
        state.subscriptions[0]
            .profile
            .overrides
            .push("DOMAIN,docs.example,Work".into());
        assert!(Catalog::check_overrides(&state, "a").is_ok());
        state.subscriptions[0].profile.groups.pop();
        assert!(Catalog::check_overrides(&state, "a").is_err());
    }
    #[test]
    fn quota_distinguishes_unknown_zero_and_milliseconds() {
        let mut headers = reqwest::header::HeaderMap::new();
        assert_eq!(Quota::parse(&headers), Quota::default());
        headers.insert(
            "subscription-userinfo",
            "Upload=0; download=bad; total=0; expire=1800000000000"
                .parse()
                .unwrap(),
        );
        let quota = Quota::parse(&headers);
        assert_eq!(
            quota,
            Quota {
                upload: Some(0),
                download: None,
                total: None,
                expire: Some(1800000000)
            }
        );
    }
}
