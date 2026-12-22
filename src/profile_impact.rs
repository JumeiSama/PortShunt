//! 计算刷新和回滚的间接影响。仅用稳定 ID 和内核实际展开的分组作比较，
//! 不向 WebView 返回旧凭据、新凭据、代理字典或可复用的身份摘要。
use super::*;
use crate::profile_patch::display_name;
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Impact {
    pub ports: Vec<Value>,
    pub chains: Vec<String>,
    pub custom_groups: Vec<String>,
    pub needs_selection: Vec<String>,
    pub interrupted: usize,
}

/// 一次从变更节点往外找所有依赖者，避免每个固定端口、候选及自定义组重复遍历
/// 全部节点。已访问集合也使包含损坏环路的旧备份不会造成无限展开。
fn affected<'a>(state: &'a AppState, touched: &HashSet<&'a str>) -> HashSet<&'a str> {
    let mut reverse = HashMap::<&str, Vec<&str>>::new();
    for (exit, via) in &state.advanced.links {
        reverse.entry(via).or_default().push(exit);
    }
    let mut affected = touched.clone();
    let mut pending = touched.iter().copied().collect::<Vec<_>>();
    while let Some(id) = pending.pop() {
        for &child in reverse.get(id).into_iter().flatten() {
            if affected.insert(child) {
                pending.push(child);
            }
        }
    }
    affected
}

pub(super) fn compare<'a>(
    prior: &'a AppState,
    next: &AppState,
    source: &str,
    touched: HashSet<&'a str>,
) -> Result<Impact, String> {
    let mut result = Impact::default();
    let affected = affected(prior, &touched);
    let by_id = next
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n))
        .collect::<HashMap<_, _>>();
    for owner in &prior.nodes {
        let id = owner.id.as_str();
        if prior.advanced.links.contains_key(id) && affected.contains(id) {
            result.chains.push(node_label(owner));
        }
        if !owner.enabled || owner.local_port == 0 {
            continue;
        }
        let route = prior.advanced.ports.get(id);
        // 固定端口可单独指定前置，这时共享链中同一主节点的前置变化不会改变此端口。
        let primary = touched.contains(id)
            || route
                .and_then(|r| r.via.as_deref())
                .map_or_else(|| affected.contains(id), |via| affected.contains(via));
        let active = route
            .and_then(|r| r.selected.as_deref())
            .map_or(primary, |selected| affected.contains(selected));
        let standby = primary
            || route.is_some_and(|r| r.candidates.iter().any(|v| affected.contains(v.as_str())));
        let status = match by_id.get(id) {
            None => "blocked",
            Some(new) if active && crate::advanced::port_blocked(next, new) => {
                result.interrupted += 1;
                "interrupted"
            }
            Some(_) if active && touched.contains(id) => "updated",
            Some(_) if active => "route",
            Some(_) if standby => "standby",
            _ => continue,
        };
        result
            .ports
            .push(json!({"port":owner.local_port,"name":node_label(owner),"status":status}));
    }
    result.ports.sort_by_key(|p| p["port"].as_u64());

    // 主订阅也有手选出口。有效选择消失时将命中 REJECT，必须在确认前明确提示。
    if prior
        .selection
        .choices
        .get(source)
        .is_some_and(|choices| !choices.is_empty())
    {
        let catalog = |state: &AppState| {
            let mut local = state.clone();
            local.selection.source = source.to_string();
            Catalog::new(&local)
        };
        let old = catalog(prior);
        let new = catalog(next);
        for group in &old.groups {
            if group.kind == "select"
                && group.selected != "REJECT"
                && new
                    .groups
                    .iter()
                    .any(|g| g.id == group.id && g.selected == "REJECT")
            {
                result.needs_selection.push(display_name(&group.name));
            }
        }
    }
    for profile in &prior.advanced.profiles {
        // 正则筛选会让新增节点在其它来源的自定义组中自动出现。复用运行时的
        // 非严格模式计算真实成员顺序、空组拒绝策略和已失效的手选，不猜测筛选条件。
        // 已损坏的无关自定义配置本来就不可用，不能再连带阻止其它订阅预览和修复。
        // 若本次更新才导致原本可用的配置失效，仍应把新的校验错误交给用户。
        let Ok(old) = profile.catalog(prior, false) else {
            continue;
        };
        let new = profile.catalog(next, false)?;
        let mut changed = HashSet::new();
        let mut parents = HashMap::<&str, Vec<&str>>::new();
        for (a, b) in old.groups.iter().zip(&new.groups) {
            // 内部默认出口列出全部节点，来源间排序变化不影响它的实际出站。
            // 仅在当前选择变化时单独列出，避免把所有自定义组都报成有变化。
            if a.selected != b.selected {
                changed.insert(a.id.as_str());
            }
            if a.id == "default" {
                continue;
            }
            if a.members != b.members || a.members.iter().any(|v| affected.contains(v.as_str())) {
                changed.insert(a.id.as_str());
            }
            for child in a.members.iter().filter(|v| v.starts_with("group:")) {
                parents.entry(child).or_default().push(&a.id);
            }
        }
        // 子组的选项变化也会影响外层组。沿反向依赖向上展开一次，最后再按用户
        // 配置顺序输出，不让弹窗顺序随哈希迭代次序变化。
        let mut pending = changed.iter().copied().collect::<Vec<_>>();
        while let Some(child) = pending.pop() {
            for &parent in parents.get(child).into_iter().flatten() {
                if changed.insert(parent) {
                    pending.push(parent);
                }
            }
        }
        for (a, b) in old.groups.iter().zip(&new.groups) {
            if !changed.contains(a.id.as_str()) {
                continue;
            }
            let label = format!(
                "{} · {}",
                display_name(&profile.name),
                display_name(&a.name)
            );
            if a.selected != b.selected && a.kind == "select" && b.selected == "REJECT" {
                result.needs_selection.push(label.clone());
            }
            result.custom_groups.push(label);
        }
    }
    Ok(result)
}
