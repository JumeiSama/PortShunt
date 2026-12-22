//! 订阅覆写只由本机编辑器写入。外部 YAML 中的 DNS、TUN、端口和控制接口不可信，
//! 所以这里先在应用自己的字段白名单上合并，再走运行时与全局设置相同的验证。
//! 规则与组按内容而不是行号定位。上游在第一行插入新规则时，用户修改仍落在原条件上。
use crate::{profile::Profile, resources::Network, state::AppState};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// None 表示跟随应用，显式 false 和空字符串都是真实覆写，不能在持久化时混淆。
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct NetworkPatch {
    pub dns: Option<String>,
    pub dns_policy: Option<String>,
    pub fake_ip: Option<bool>,
    pub fake_filter: Option<String>,
    pub stack: Option<String>,
    pub mtu: Option<u16>,
    pub strict_route: Option<bool>,
    pub exclude_address: Option<String>,
    pub interface: Option<String>,
    pub dns_hijack: Option<bool>,
}

impl NetworkPatch {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// 只把订阅可覆写的全局字段返回给表单，避免顺手暴露 PAC 脚本等无关设置。
    pub fn defaults(n: &Network) -> Value {
        json!({
            "dns":n.dns, "dnsPolicy":n.dns_policy, "fakeIp": n.fake_ip, "fakeFilter": n.fake_filter,
            "stack":n.tun.stack, "mtu":n.tun.mtu, "strictRoute":n.tun.strict_route,
            "excludeAddress":n.tun.exclude_address, "interface":n.tun.interface, "dnsHijack":n.tun.dns_hijack
        })
    }

    fn apply(&self, base: &Network) -> Result<Network, String> {
        let mut network = base.clone();
        // 不通过 JSON 的任意键合并。即使收到手工构造的 POST 也不能覆写自启动、
        // 代理守卫、日志开关、监听端口或其他高权限参数。
        macro_rules! override_fields {
            ($target:expr, $($field:ident),+) => {
                $(if let Some(value) = &self.$field {
                    $target.$field = value.clone();
                })+
            };
        }
        override_fields!(network, dns, dns_policy, fake_ip, fake_filter);
        override_fields!(
            network.tun,
            stack,
            mtu,
            strict_route,
            exclude_address,
            interface,
            dns_hijack
        );
        if [
            &self.dns,
            &self.dns_policy,
            &self.fake_filter,
            &self.exclude_address,
            &self.interface,
            &self.stack,
        ]
        .into_iter()
        .flatten()
        .any(|text| text.len() > 64 * 1024)
        {
            return Err("网络覆写单项最大 64 KiB".into());
        }
        network.tun.validate()?;
        Ok(network)
    }
}

pub fn effective_network(state: &AppState, source: &str) -> Result<Network, String> {
    match state.subscriptions.iter().find(|sub| sub.id == source) {
        Some(sub) => sub.profile.network_patch.apply(&state.settings.network),
        None => Ok(state.settings.network.clone()),
    }
}

/// 节点显示名偶尔会是直接粘贴的链接、代理账户或一整段服务商提示。
/// 差异预览只需易识别的短名称，不要把嵌入的地址和口令带回界面。
pub(crate) fn display_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.contains(['@', '?', '='])
        || trimmed.contains("://")
        || trimmed.chars().any(char::is_control)
    {
        return "••••••".into();
    }
    trimmed.chars().take(100).collect()
}

/// 无备注的分享链接常把主机名用作节点名。即使 YAML 的 server 已隐藏，
/// 若对照表或更新差异把这个默认名原样显示，仍然会间接暴露主机或账号。
pub(crate) fn node_label(node: &crate::state::ProxyNode) -> String {
    let name = node.name.trim();
    let matches = |secret: &str| {
        !secret.is_empty()
            && (name.eq_ignore_ascii_case(secret)
                || (secret.len() >= 4
                    && name
                        .to_ascii_lowercase()
                        .contains(&secret.to_ascii_lowercase())))
    };
    if matches(&node.server)
        || ["username", "password", "uuid", "token", "private-key"]
            .iter()
            .filter_map(|k| node.proxy[*k].as_str())
            .any(matches)
    {
        return "••••••".into();
    }
    display_name(name)
}

/// 默认隐藏目标地址、认证参数、URL 路径及任意扩展字段。采用允许列表，
/// 避免将来 mihomo 新增某种密钥名称后，因为旧黑名单没有覆盖而意外外泄。
fn sanitize(config: &mut Value) {
    const HIDDEN: &str = "••••••";
    if let Some(fields) = config.as_object_mut() {
        fields.retain(|key, _| {
            matches!(
                key.as_str(),
                "mixed-port"
                    | "allow-lan"
                    | "mode"
                    | "profile"
                    | "log-level"
                    | "proxies"
                    | "proxy-groups"
                    | "rules"
                    | "dns"
                    | "ipv6"
                    | "tcp-concurrent"
                    | "unified-delay"
                    | "sniffer"
                    | "geodata-mode"
                    | "geo-auto-update"
                    | "rule-providers"
            )
        });
    }
    for value in config
        .get_mut("proxies")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        let Some(fields) = value.as_object_mut() else {
            *value = json!(HIDDEN);
            continue;
        };
        for (key, field) in fields {
            let public = match key.as_str() {
                "name" | "dialer-proxy" => field.as_str().is_some_and(|v| v.starts_with("sys-")),
                "type" | "network" => field.as_str().is_some_and(|v| {
                    v.len() <= 24 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                }),
                "port" => field.as_u64().is_some_and(|n| n <= 65535),
                "udp" | "tls" | "mptcp" | "tfo" | "skip-cert-verify" | "udp-over-tcp" => {
                    field.is_boolean()
                }
                _ => false,
            };
            if !public {
                *field = json!(HIDDEN);
            }
        }
    }
    let redact_url = |value: &mut Value| {
        let Some(raw) = value.as_str() else {
            *value = json!(HIDDEN);
            return;
        };
        if raw == "system" || raw.parse::<std::net::IpAddr>().is_ok() {
            return;
        }
        *value = json!(
            url::Url::parse(raw)
                .ok()
                .and_then(|url| {
                    let host = url.host_str()?;
                    Some(format!("{}://{host}/…", url.scheme()))
                })
                .unwrap_or_else(|| HIDDEN.into())
        );
    };
    for group in config
        .get_mut("proxy-groups")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if let Some(fields) = group.as_object_mut() {
            fields.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "name"
                        | "type"
                        | "proxies"
                        | "url"
                        | "interval"
                        | "tolerance"
                        | "strategy"
                        | "lazy"
                        | "timeout"
                        | "expected-status"
                        | "disable-udp"
                        | "hidden"
                )
            });
        }
        if let Some(url) = group.get_mut("url") {
            redact_url(url);
        }
    }
    if let Some(dns) = config.get_mut("dns") {
        for server in dns
            .get_mut("nameserver")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            redact_url(server);
        }
        if let Some(policy) = dns
            .get_mut("nameserver-policy")
            .and_then(Value::as_object_mut)
        {
            for resolver in policy.values_mut() {
                redact_url(resolver);
            }
        }
    }
    if let Some(providers) = config
        .get_mut("rule-providers")
        .and_then(Value::as_object_mut)
    {
        for (i, provider) in providers.values_mut().enumerate() {
            provider["path"] = json!(format!("./rule-{}.…", i + 1));
        }
    }
}

/// 使用启动流程的同一个配置生成器。不要复制一个“近似”的模板给用户，
/// 否则内联展开、系统规则、默认出口顺序和被跳过的条目都可能与实际不符。
pub fn preview(
    mut state: AppState,
    id: &str,
    mode: Option<crate::profile::Mode>,
) -> Result<Value, String> {
    use crate::profile::{Catalog, alias};
    state.selection.source = id.to_owned();
    if let Some(m) = mode {
        state.selection.mode = m;
    }
    let menu = Catalog::new(&state);
    if id.is_empty() || menu.source != id || menu.issue.is_some() {
        return Err("请选择仍有可用节点的订阅".into());
    }
    Catalog::check_overrides(&state, id)?;
    let mut config = menu.config(&state, 0)?;
    sanitize(&mut config);
    let text = serde_yaml::to_string(&config).map_err(|_| "无法生成生效配置")?;
    // 代理链可能从另一条订阅借用中转。只列出本次内核实际生成的别名，
    // 既不会漏掉前置节点，也不会把其它未使用的订阅名称暴露在对照表中。
    let aliases = ["proxies", "proxy-groups"]
        .into_iter()
        .flat_map(|k| config[k].as_array().into_iter().flatten())
        .filter_map(|v| v["name"].as_str())
        .collect::<HashSet<_>>();
    let labels = state
        .nodes
        .iter()
        .filter_map(|n| {
            let key = alias(&n.id);
            aliases.contains(key.as_str()).then(|| (key, node_label(n)))
        })
        .chain(menu.groups.iter().filter_map(|g| {
            let key = alias(&g.id);
            aliases
                .contains(key.as_str())
                .then(|| (key, display_name(&g.name)))
        }))
        .collect::<BTreeMap<_, _>>();
    // TUN 选项传给独立的系统助手，不把这组值混入普通权限的 mihomo 配置。
    let network = effective_network(&state, id)?;
    Ok(json!({
        "text":text, "labels":labels, "mode":menu.mode, "skipped":menu.skipped, "tun":network.tun,
        "redacted":true
    }))
}

// 组可以同时含 use 和 proxies。用户增删某个成员时，上游新加的成员仍需要保留；
// 只有用户主动改变排序时才固定已编辑成员的相对次序。上游移除的旧成员不会被复活。
#[derive(Clone, Default, Serialize, Deserialize)]
struct Members {
    removed: BTreeSet<String>,
    added: Vec<String>,
    order: Vec<String>,
}
impl Members {
    fn between(before: &[Value], after: &[Value]) -> Result<Self, String> {
        let labels = |rows: &[Value]| -> Result<Vec<String>, String> {
            rows.iter()
                .map(|v| {
                    v.as_str()
                        .map(String::from)
                        .ok_or_else(|| "组成员需为名称列表".to_string())
                })
                .collect()
        };
        let old = labels(before)?;
        let next = labels(after)?;
        let left = old.iter().collect::<HashSet<_>>();
        let right = next.iter().collect::<HashSet<_>>();
        if right.len() != next.len() {
            return Err("增量覆写不支持重复的组成员".into());
        }
        let removed = old
            .iter()
            .filter(|v| !right.contains(*v))
            .cloned()
            .collect();
        let added = next
            .iter()
            .filter(|v| !left.contains(*v))
            .cloned()
            .collect::<Vec<_>>();
        let default_order = old.iter().filter(|v| right.contains(*v)).chain(&added);
        let order = if default_order.eq(&next) {
            vec![]
        } else {
            next
        };
        Ok(Self {
            removed,
            added,
            order,
        })
    }

    fn merge(&self, original: &Value) -> Result<Value, String> {
        let mut names = Vec::new();
        let mut seen = HashSet::new();
        for value in original.as_array().into_iter().flatten() {
            let name = value.as_str().ok_or("订阅代理组成员格式已变化")?;
            if !self.removed.contains(name) && seen.insert(name) {
                names.push(name);
            }
        }
        for name in &self.added {
            if seen.insert(name.as_str()) {
                names.push(name);
            }
        }
        if !self.order.is_empty() {
            let rank = self
                .order
                .iter()
                .enumerate()
                .map(|(i, name)| (name.as_str(), i))
                .collect::<HashMap<_, _>>();
            names.sort_by_key(|name| rank.get(name).copied().unwrap_or(usize::MAX));
        }
        Ok(json!(names))
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Fields {
    set: Map<String, Value>,
    clear: Vec<String>,
    members: BTreeMap<String, Members>,
}

impl Fields {
    fn between(old: &Value, new: &Value) -> Result<Self, String> {
        let mut delta = Self::default();
        let before = old.as_object().ok_or("原代理组不是对象")?;
        let after = new.as_object().ok_or("代理组不是对象")?;
        for (key, value) in after {
            if before.get(key) == Some(value) {
                continue;
            }
            if matches!(key.as_str(), "proxies" | "use") {
                let list = value.as_array().ok_or("代理组成员需为名称列表")?;
                let original = old[key].as_array().map_or(&[][..], Vec::as_slice);
                delta
                    .members
                    .insert(key.clone(), Members::between(original, list)?);
            } else {
                delta.set.insert(key.clone(), value.clone());
            }
        }
        for key in before.keys().filter(|key| !after.contains_key(*key)) {
            delta.clear.push(key.clone());
        }
        Ok(delta)
    }
    fn apply(&self, row: &mut Value) -> Result<(), String> {
        let target = row.as_object_mut().ok_or("订阅代理组格式已变化")?;
        for key in &self.clear {
            target.remove(key);
        }
        target.extend(self.set.clone());
        for (key, change) in &self.members {
            let list = change.merge(target.get(key).unwrap_or(&Value::Null))?;
            target.insert(key.clone(), list);
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
enum Edit {
    Rule(String),
    Group(Fields),
}

#[derive(Clone, Serialize, Deserialize)]
enum Item {
    // 保留移动行的身份而非保存整行，避免“拖动排序”冻结该代理组今后的上游变化。
    Existing(String),
    Added(Value),
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Delta {
    removed: BTreeSet<String>,
    changed: BTreeMap<String, Edit>,
    head: Vec<Item>,
    before: BTreeMap<String, Vec<Item>>,
    tail: Vec<Item>,
    last: Option<Item>,
    /// 对编辑涉及的重名条件记录原始排列。如果服务商后来交换了同条件、不同目标
    /// 的两条规则，不按行号猜测用户究竟改的哪条，提示先解决冲突。
    guards: BTreeMap<String, Option<String>>,
}

/// 末尾可选的 no-resolve、src 属于条件。只从右侧移除目标，
/// 因而 AND / OR 内嵌条件中的逗号不影响标识，不需要在这里重复实现规则编译器。
fn identity(key: &str, row: &Value) -> Result<String, String> {
    if key == "proxy-groups" {
        return row["name"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(String::from)
            .ok_or_else(|| "代理组名称无效".into());
    }
    let rule = row.as_str().ok_or("订阅规则不是字符串")?;
    let mut parts: Vec<_> = rule.split(',').map(str::trim).collect();
    if matches!(parts.first(), Some(&"MATCH" | &"FINAL")) {
        return Ok("MATCH".into());
    }
    let mut index = parts.len();
    while index > 3 && matches!(parts[index - 1], "no-resolve" | "src") {
        index -= 1;
    }
    if index >= 3 {
        parts.remove(index - 1);
    }
    Ok(parts.join(","))
}

/// 内部标识带出现序号，分隔符允许出现在组名中，读取时一律从最后一段拆分。
fn indexed(key: &str, rows: &[Value]) -> Result<Vec<String>, String> {
    let mut counts = HashMap::new();
    let mut result = Vec::with_capacity(rows.len());
    for row in rows {
        let label = identity(key, row)?;
        let n = counts.entry(label.clone()).or_insert(0usize);
        *n += 1;
        if *n > 1 && (key == "proxy-groups" || label == "MATCH") {
            return Err("增量覆写要求组名唯一，且最多一条 MATCH 规则".into());
        }
        result.push(format!("{label}#{n}"));
    }
    Ok(result)
}
fn base(key: &str) -> &str {
    key.rsplit_once('#').map_or(key, |(label, _)| label)
}

// 只有同一条件出现多次时才计算顺序指纹。唯一的条件允许服务商更新目标，
// 用户未修改的项继续跟随，用户已改的目标则继续优先。
fn duplicates(labels: &[String], rows: &[Value]) -> HashMap<String, String> {
    let mut lists = HashMap::<_, Vec<_>>::new();
    for (label, row) in labels.iter().zip(rows) {
        lists.entry(base(label)).or_default().push(row);
    }
    lists
        .into_iter()
        .filter(|(_, values)| values.len() > 1)
        .map(|(label, values)| {
            (
                label.to_owned(),
                crate::resources::hash(&serde_json::to_vec(&values).unwrap_or_default()),
            )
        })
        .collect()
}

// 用最长递增子序列判断哪些原始行实际上没动，时间 O(n log n)、空间 O(n)。
// 这让“5 万条规则中间加一条”只产生一条增量，不复制后面几万条原文。
fn stationary(indices: &[Option<usize>]) -> HashSet<usize> {
    let mut ends: Vec<usize> = Vec::new();
    let mut prev = vec![None; indices.len()];
    for (i, pos) in indices.iter().enumerate() {
        if pos.is_none() {
            continue;
        }
        let slot = ends.partition_point(|&j| indices[j] < *pos);
        if slot > 0 {
            prev[i] = Some(ends[slot - 1]);
        }
        if slot == ends.len() {
            ends.push(i);
        } else {
            ends[slot] = i;
        }
    }
    let mut kept = HashSet::new();
    let mut cursor = ends.last().copied();
    while let Some(i) = cursor {
        kept.insert(i);
        cursor = prev[i];
    }
    kept
}

impl Delta {
    /// 原始订阅可以带有当前内核无法识别的扩展条件。增量编辑其它行时仍按原逻辑
    /// 跳过这些条件。只对用户新增或改写的内容严格检查，排序本身不改变语法。
    pub(crate) fn edited_rules(&self) -> HashSet<&str> {
        let changes = self.changed.values().filter_map(|e| match e {
            Edit::Rule(text) => Some(text.as_str()),
            Edit::Group(_) => None,
        });
        let added = self
            .head
            .iter()
            .chain(self.before.values().flatten())
            .chain(&self.tail)
            .chain(&self.last)
            .filter_map(|row| match row {
                Item::Added(value) => value.as_str(),
                Item::Existing(_) => None,
            });
        changes.chain(added).collect()
    }

    fn between(key: &str, old: &[Value], new: &[Value], edges: [usize; 2]) -> Result<Self, String> {
        let mut patch = Self::default();
        let before = indexed(key, old)?;
        let after = indexed(key, new)?;
        let old_positions = before
            .iter()
            .enumerate()
            .map(|(i, row)| (row, i))
            .collect::<HashMap<_, _>>();
        let kept = after.iter().collect::<HashSet<_>>();
        patch
            .removed
            .extend(before.iter().filter(|id| !kept.contains(*id)).cloned());
        let end = new.len()
            - usize::from(key == "rules" && after.last().is_some_and(|r| base(r) == "MATCH"));
        let [head, tail] = edges;
        if head.saturating_add(tail) > end {
            return Err("前后置条数与区块不一致，请检查 MATCH 的位置".into());
        }
        let body = head..end - tail;
        let positions: Vec<_> = after
            .iter()
            .enumerate()
            .map(|(i, id)| {
                body.contains(&i)
                    .then(|| old_positions.get(id).copied())
                    .flatten()
            })
            .collect();
        let stationary = stationary(&positions);
        let mut pending = vec![];
        let duplicated = duplicates(&before, old);
        let mut affected = patch.removed.clone();
        for (i, (id, next)) in after.iter().zip(new).enumerate() {
            if key == "rules" && base(id) == "MATCH" && i != end {
                return Err("请把唯一的 MATCH 规则放在最后".into());
            }
            let item = if let Some(&j) = old_positions.get(id) {
                if &old[j] != next {
                    let edit = if key == "rules" {
                        Edit::Rule(next.as_str().ok_or("规则格式无效")?.to_owned())
                    } else {
                        Edit::Group(Fields::between(&old[j], next)?)
                    };
                    patch.changed.insert(id.clone(), edit);
                    affected.insert(id.clone());
                }
                // 原有 MATCH 只需修改目标。它仍由服务商放在末尾，无需额外的排序项。
                if i == end {
                    continue;
                }
                if stationary.contains(&i) {
                    if !pending.is_empty() {
                        affected.insert(id.clone());
                        patch
                            .before
                            .insert(id.clone(), std::mem::take(&mut pending));
                    }
                    continue;
                }
                affected.insert(id.clone());
                Item::Existing(id.clone())
            } else {
                Item::Added(next.clone())
            };
            if i < head {
                patch.head.push(item);
            } else if i == end {
                patch.last = Some(item);
            } else if i >= end - tail {
                patch.tail.push(item);
            } else {
                pending.push(item);
            }
        }
        pending.append(&mut patch.tail);
        patch.tail = pending;
        for id in affected {
            let scope = base(&id);
            patch
                .guards
                .insert(scope.to_owned(), duplicated.get(scope).cloned());
        }
        Ok(patch)
    }

    fn merge(&self, key: &str, rows: &[Value]) -> Result<Vec<Value>, String> {
        const CONFLICT: &str =
            "增量覆写冲突，原有条件、组名或排序位置已变化。请检查原文或恢复订阅原值后重试";
        let ids = indexed(key, rows)?;
        let duplicate = duplicates(&ids, rows);
        for (scope, expected) in &self.guards {
            if duplicate.get(scope) != expected.as_ref() {
                return Err(CONFLICT.into());
            }
        }
        let mut source = ids
            .iter()
            .cloned()
            .zip(rows.iter().cloned())
            .collect::<HashMap<_, _>>();
        for (id, change) in &self.changed {
            let row = source.get_mut(id).ok_or(CONFLICT)?;
            match change {
                Edit::Group(fields) if key == "proxy-groups" => fields.apply(row)?,
                Edit::Rule(text) if key == "rules" => *row = json!(text),
                _ => return Err("增量覆写类型不符".into()),
            }
        }
        // 将移动项从原位置移出，再按锚点一次性输出。末尾追加项永远位于 MATCH 前面。
        let mut moved = HashSet::new();
        let mut resolve = |items: &[Item]| -> Result<Vec<Value>, String> {
            items
                .iter()
                .map(|item| match item {
                    Item::Existing(id) => {
                        if !moved.insert(id.clone()) {
                            return Err(CONFLICT.into());
                        }
                        source.get(id).cloned().ok_or_else(|| CONFLICT.into())
                    }
                    Item::Added(row) => Ok(row.clone()),
                })
                .collect()
        };
        let mut output = resolve(&self.head)?;
        let mut inserts = BTreeMap::new();
        for (key, list) in &self.before {
            inserts.insert(key, resolve(list)?);
        }
        let tail = resolve(&self.tail)?;
        let mut fallback = self
            .last
            .as_ref()
            .map(|item| resolve(std::slice::from_ref(item)))
            .transpose()?
            .and_then(|mut v| v.pop());
        for id in &ids {
            if self.removed.contains(id) || moved.contains(id) {
                continue;
            }
            if let Some(inserted) = inserts.remove(id) {
                output.extend(inserted);
            }
            let row = source.remove(id).ok_or(CONFLICT)?;
            if key == "rules" && base(id) == "MATCH" {
                if fallback.replace(row).is_some() {
                    return Err(CONFLICT.into());
                }
            } else {
                output.push(row);
            }
        }
        if !inserts.is_empty() {
            return Err(CONFLICT.into());
        }
        output.extend(tail);
        output.extend(fallback);
        // 防止上游后来也新增同名代理组。交给内核静默跳过其中一个会改变选路。
        if key == "proxy-groups" {
            indexed(key, &output)?;
        }
        Ok(output)
    }
}

/// 这里读取的是服务商原文，而非已展开的 use 或 include-all；否则编辑一次代理组
/// 会把当时的节点列表永久固定下来，之后新增节点无法自动进入该组。
pub fn source_document(raw: &str) -> Result<Value, String> {
    let mut doc = serde_yaml::from_str::<serde_yaml::Value>(raw).unwrap_or_default();
    doc.apply_merge().map_err(|_| "无法解析 YAML 合并字段")?;
    Ok(serde_json::to_value(doc).unwrap_or_default())
}
pub fn section(profile: &Profile, key: &str, original: &Value) -> Result<Value, String> {
    if let Some(delta) = profile.incremental.get(key) {
        let base = original.as_array().map_or(&[][..], Vec::as_slice);
        return delta.merge(key, base).map(Value::Array);
    }
    Ok(profile.sections.get(key).cloned().unwrap_or_else(|| {
        if original.is_null() {
            json!([])
        } else {
            original.clone()
        }
    }))
}
pub fn set_section(
    profile: &mut Profile,
    key: &str,
    rows: Option<Value>,
    edges: Option<[usize; 2]>,
    incremental: bool,
    raw: &str,
) -> Result<(), String> {
    profile.sections.remove(key);
    profile.incremental.remove(key);
    profile.section_edges.remove(key);
    let Some(rows) = rows else {
        return Ok(());
    };
    let values = rows.as_array().ok_or("区块必须是列表")?;
    if let Some([head, tail]) = edges {
        if head.saturating_add(tail) > values.len() {
            return Err("编辑分区与条目数量不一致".into());
        }
        profile.section_edges.insert(key.into(), [head, tail]);
    }
    if incremental {
        let doc = source_document(raw)?;
        let original = doc[key].as_array().map_or(&[][..], Vec::as_slice);
        let delta = Delta::between(key, original, values, edges.unwrap_or([0, 0]))?;
        // 任何不能精确回放的编辑都不能上线。典型情况为重复成员或前后置边界不清晰。
        if delta.merge(key, original)? != *values {
            return Err("无法无损保存这项增量修改，请检查重复条目或改用整段覆写".into());
        }
        profile.incremental.insert(key.to_owned(), delta);
    } else {
        profile.sections.insert(key.into(), rows);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_changes_follow_conditions_and_keep_explicit_edges() {
        let old = json!(["DOMAIN,old,DIRECT", "DOMAIN,remove,DIRECT", "MATCH,REJECT"]);
        let new = json!([
            "DOMAIN,head,DIRECT",
            "DOMAIN,old,REJECT",
            "DOMAIN,tail,DIRECT",
            "MATCH,DIRECT"
        ]);
        let patch = Delta::between(
            "rules",
            old.as_array().unwrap(),
            new.as_array().unwrap(),
            [1, 1],
        )
        .unwrap();
        let upstream = json!([
            "DOMAIN,new,REJECT",
            "DOMAIN,old,DIRECT",
            "DOMAIN,remove,REJECT",
            "DOMAIN,more,REJECT",
            "MATCH,REJECT"
        ]);
        assert_eq!(
            Value::Array(patch.merge("rules", upstream.as_array().unwrap()).unwrap()),
            json!([
                "DOMAIN,head,DIRECT",
                "DOMAIN,new,REJECT",
                "DOMAIN,old,REJECT",
                "DOMAIN,more,REJECT",
                "DOMAIN,tail,DIRECT",
                "MATCH,DIRECT"
            ])
        );
        let duplicate = json!(["DOMAIN,old,DIRECT", "DOMAIN,old,REJECT", "MATCH,DIRECT"]);
        assert!(patch.merge("rules", duplicate.as_array().unwrap()).is_err());
        assert!(patch.merge("rules", &[]).is_err());
        let old = json!(["DOMAIN,x,DIRECT", "DOMAIN,x,REJECT"]);
        let swapped = json!(["DOMAIN,x,REJECT", "DOMAIN,x,DIRECT"]);
        let patch = Delta::between("rules", old.as_array().unwrap(), &[], [0, 0]).unwrap();
        assert!(patch.merge("rules", swapped.as_array().unwrap()).is_err());
    }

    #[test]
    fn moves_follow_upstream_values_while_group_edits_touch_only_changed_fields() {
        let one = json!({"name":"A","type":"select","proxies":["n","old"],"use":["host"]});
        let two = json!({"name":"B","proxies":["DIRECT"]});
        let updated =
            json!({"name":"A","type":"select","proxies":["n","add"],"use":["other","host"]});
        let new = [
            two.clone(),
            updated.clone(),
            json!({"name":"C","proxies":["A","B"]}),
        ];
        let patch = Delta::between("proxy-groups", &[one, two], &new, [0, 0]).unwrap();
        let upstream = [
            json!({"name":"A","type":"fallback","proxies":["n","old","upstream"],"use":["host","fresh"]}),
            json!({"name":"B","proxies":["REJECT"]}),
            json!({"name":"D","proxies":["n"]}),
        ];
        let merged = patch.merge("proxy-groups", &upstream).unwrap();
        assert_eq!(merged[0], upstream[1]);
        assert_eq!(
            merged[1],
            json!({"name":"A","type":"fallback","proxies":["n","upstream","add"],"use":["other","host","fresh"]})
        );
        assert_eq!(merged[2], upstream[2]);
        assert_eq!(merged[3], new[2]);
        let mut conflict = upstream.to_vec();
        conflict.push(new[2].clone());
        assert!(patch.merge("proxy-groups", &conflict).is_err());
    }

    #[test]
    fn old_whole_sections_and_share_links_can_switch_modes_without_losing_the_original() {
        let mut p = Profile::default();
        let rules = json!(["DOMAIN,x.test,DIRECT", "MATCH,REJECT"]);
        let raw = "https://example.test/share";
        for incremental in [false, true, false] {
            set_section(
                &mut p,
                "rules",
                Some(rules.clone()),
                Some([1, 0]),
                incremental,
                raw,
            )
            .unwrap();
            assert_eq!(p.sections.contains_key("rules"), !incremental);
            assert_eq!(p.incremental.contains_key("rules"), incremental);
            assert_eq!(section(&p, "rules", &Value::Null).unwrap(), rules);
        }
        set_section(&mut p, "rules", None, None, false, raw).unwrap();
        assert!(!p.customized("rules"));
        assert!(p.section_edges.is_empty());
        assert_eq!(
            section(&p, "rules", &json!(["MATCH,DIRECT"])).unwrap(),
            json!(["MATCH,DIRECT"])
        );
    }

    #[test]
    fn large_rule_list_adds_one_small_patch() {
        let mut rules = (0..49_999)
            .map(|i| json!(format!("DOMAIN,{i}.example.com,DIRECT")))
            .collect::<Vec<_>>();
        let original = rules.clone();
        rules.insert(25_000, json!("DOMAIN,new.example.com,REJECT"));
        let patch = Delta::between("rules", &original, &rules, [0, 0]).unwrap();
        assert!(serde_json::to_vec(&patch).unwrap().len() < 500);
        assert_eq!(patch.merge("rules", &original).unwrap(), rules);
    }

    #[test]
    fn optional_network_fields_and_redaction_are_scoped_to_this_subscription() {
        let mut state = AppState::default();
        let raw = "proxies:\n  - {name: A, type: http, server: secret.example, port: 1080, username: demo-private, password: code-private}\nproxy-groups:\n  - {name: Main, type: url-test, proxies: [A], url: 'https://authuser:code@check.example/private-path?ticket=token'}\nrules: ['MATCH,Main']";
        state.nodes = crate::parser::parse_import(raw, Some("sub".into())).unwrap();
        state.nodes[0].proxy["extension"] = json!({"headers":{"authorization":"secret-auth"}});
        let mut profile = Profile::parse(raw, &state.nodes);
        profile.network_patch = serde_json::from_value(json!({"fakeIp":false,"stack":"system","dnsHijack":false,"excludeAddress":"","mtu":1420})).unwrap();
        assert!(serde_json::from_value::<NetworkPatch>(json!({"guard":true})).is_err());
        state.settings.network.dns = "https://dns.example/private-resolver".into();
        state.settings.network.fake_ip = true;
        state.settings.network.tun.exclude_address = "10.0.0.0/8".into();
        state.subscriptions.push(crate::state::Subscription {
            id: "sub".into(),
            name: "Source".into(),
            url: "https://feed.example/hidden".into(),
            download_route: Default::default(),
            node_ids: vec![state.nodes[0].id.clone()],
            updated_at: None,
            quota: Default::default(),
            profile,
        });
        let network = effective_network(&state, "sub").unwrap();
        assert!(!network.fake_ip && !network.tun.dns_hijack);
        assert!(network.tun.exclude_address.is_empty());
        assert_eq!(network.tun.mtu, 1420);
        assert!(effective_network(&state, "other").unwrap().fake_ip);
        let result = preview(state.clone(), "sub", None).unwrap();
        assert_eq!(result["tun"]["mtu"], 1420);
        let text = result.to_string();
        for key in [
            "secret.example",
            "code-private",
            "demo-private",
            "secret-auth",
            "hidden",
            "private-path",
            "private-resolver",
            "authuser",
            "ticket=token",
        ] {
            assert!(!text.contains(key), "{key}");
        }
        assert!(
            text.contains("MATCH,sys-") && text.contains("dns.example") && text.contains("••••••")
        );
        state.subscriptions[0].profile.network_patch.mtu = Some(0);
        assert!(effective_network(&state, "sub").is_err());
    }
}
