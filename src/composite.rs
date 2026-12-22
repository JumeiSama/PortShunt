//! 跨订阅配置以独立规则和代理组组合节点，不复制服务商的代理名、监听器或规则。
//! 编译时重新展开来源和正则条件，刷新一条订阅即可同步新增/移除的动态成员。
use super::*;
use crate::{advanced::Composite, routing::Action};

fn valid_id(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix).is_some_and(|s| {
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 80 && !name.chars().any(char::is_control)
}

// 同时限制表达式字节数和编译后自动机大小。使用 Rust 的线性时间引擎，
// 避免在每次轮询或订阅刷新时被病态回溯拖住整个界面。
fn matcher(value: &str) -> Result<Option<regex::Regex>, &'static str> {
    if value.is_empty() {
        return Ok(None);
    }
    if value.len() > 512 {
        return Err("筛选表达式过长");
    }
    regex::RegexBuilder::new(value)
        .size_limit(256 * 1024)
        .dfa_size_limit(512 * 1024)
        .build()
        .map(Some)
        .map_err(|_| "正则表达式无效或过于复杂")
}

impl Composite {
    pub(crate) fn catalog(&self, state: &AppState, strict: bool) -> Result<Catalog, String> {
        if !valid_id(&self.id, "custom:") || !valid_name(&self.name) {
            return Err("请填写 1 至 80 个字符的配置名称".into());
        }
        if self.groups.is_empty() || self.groups.len() > 64 {
            return Err("自定义配置需要 1 至 64 个代理组".into());
        }
        let mut labels = HashSet::new();
        let mut groups = HashSet::new();
        for pool in &self.groups {
            if !valid_id(&pool.id, "group:") || !groups.insert(pool.id.as_str()) {
                return Err("代理组标识重复或无效".into());
            }
            if !valid_name(&pool.name) || !labels.insert(pool.name.trim()) {
                return Err("代理组名称不能为空或重复，最多 80 个字符".into());
            }
            if !matches!(
                pool.kind.as_str(),
                "select" | "smart" | "url-test" | "fallback" | "load-balance"
            ) {
                return Err("不支持的代理组类型".into());
            }
        }
        let nodes = state
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), n))
            .collect::<HashMap<_, _>>();
        let mut sources: HashMap<&str, Vec<&ProxyNode>> = HashMap::new();
        for node in &state.nodes {
            sources.entry(source(node)).or_default().push(node);
        }
        let choices = state.selection.choices.get(&self.id);
        let mut catalog = Catalog {
            source: self.id.clone(),
            mode: state.selection.mode.clone(),
            ..Default::default()
        };
        let mut count = 0usize;
        for pool in &self.groups {
            let error = |s: &str| format!("「{}」{s}", pool.name);
            let mut seen = HashSet::new();
            let mut members = Vec::new();
            for item in &pool.members {
                if !seen.insert(item.as_str()) {
                    continue;
                }
                if groups.contains(item.as_str()) {
                    // 智能组根据节点级探测判优，外层可引用智能组，反向引用会丢失样本归属。
                    if pool.kind == "smart" {
                        return Err(error("智能选择只能使用具体节点"));
                    }
                } else if nodes.contains_key(item.as_str()) {
                    catalog.exits.insert(item.clone());
                } else if strict || item.starts_with("group:") {
                    return Err(error("包含已失效的成员，请移除或重新选择"));
                } else {
                    catalog.skipped += 1;
                    continue;
                }
                members.push(item.clone());
            }
            let include = matcher(&pool.include).map_err(error)?;
            let exclude = matcher(&pool.exclude).map_err(error)?;
            let mut used = HashSet::new();
            for source_id in &pool.sources {
                if !used.insert(source_id) {
                    continue;
                }
                let Some(list) = sources.get(source_id.as_str()) else {
                    if strict
                        && source_id != "manual"
                        && !state.subscriptions.iter().any(|s| &s.id == source_id)
                    {
                        return Err(error("引用的订阅已删除"));
                    }
                    catalog.skipped += 1;
                    continue;
                };
                // 来源列表决定优先级，节点重排不改变订阅顺序。手选项不受动态筛选限制。
                for node in list {
                    if include.as_ref().is_some_and(|r| !r.is_match(&node.name))
                        || exclude.as_ref().is_some_and(|r| r.is_match(&node.name))
                        || !seen.insert(&node.id)
                    {
                        continue;
                    }
                    catalog.exits.insert(node.id.clone());
                    members.push(node.id.clone());
                }
            }
            count += members.len();
            if count > 150_000 {
                return Err("代理组展开后的成员过多，请缩小筛选范围".into());
            }
            if members.is_empty() {
                if strict {
                    return Err(error("没有可用成员，请检查来源或筛选条件"));
                }
                // 动态筛选暂时为空，保留同名组供规则引用，明确拒绝匹配流量。
                // 删除该组会让匹配规则落到后面的直连或其他策略。
                members.push("REJECT".into());
                catalog.skipped += 1;
            }
            let saved = choices.and_then(|m| m.get(&pool.id));
            let selected = saved
                .filter(|id| members.contains(id))
                .cloned()
                .unwrap_or_else(|| {
                    if saved.is_some() && pool.kind == "select" && !strict && members[0] != "REJECT"
                    {
                        // 订阅刷新绝不替用户猜测手选节点。失效选择等待用户点选其他成员。
                        members.insert(0, "REJECT".into());
                        catalog.skipped += 1;
                    }
                    members[0].clone()
                });
            catalog.groups.push(Menu {
                id: pool.id.clone(),
                name: pool.name.clone(),
                kind: pool.kind.clone(),
                members,
                selected,
            });
        }
        // 自引用和任意长度的组环都不能进入内核。最多 64 组，逐层消解依赖无需递归。
        let mut pending = groups;
        while !pending.is_empty() {
            let before = pending.len();
            for group in &catalog.groups {
                if !group.members.iter().any(|m| pending.contains(m.as_str())) {
                    pending.remove(group.id.as_str());
                }
            }
            if pending.len() == before {
                return Err("自定义代理组不能循环引用".into());
            }
        }
        let mut root: Vec<_> = self.groups.iter().map(|g| g.id.clone()).collect();
        root.extend(
            state
                .nodes
                .iter()
                .filter(|n| catalog.contains(&n.id))
                .map(|n| n.id.clone()),
        );
        let previous = choices.and_then(|m| m.get("default"));
        let selected = match previous {
            Some(v) if root.contains(v) => v.clone(),
            Some(_) if !strict => {
                root.insert(0, "REJECT".into());
                catalog.skipped += 1;
                "REJECT".into()
            }
            _ => root[0].clone(),
        };
        catalog.groups.insert(
            0,
            Menu {
                id: "default".into(),
                name: "默认出口".into(),
                kind: "select".into(),
                members: root,
                selected,
            },
        );
        // 规则目标亦由稳定 ID 引用。只有本配置的组能作为独立规则的目标，
        // 不允许把另一配置的组放进来后再被通用编译器忽略。
        for rule in &self.rules {
            if matches!(&rule.action, Action::Group {source,..} if source != &self.id) {
                return Err("请在当前配置中选择规则出口".into());
            }
        }
        catalog.compiled =
            crate::routing::compile_for(&self.rules, &alias("default"), Some(&catalog))?;
        catalog.rules = catalog.compiled.len();
        Ok(catalog)
    }
}
