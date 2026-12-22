//! 保留固定端口的依据是订阅内的出口身份。名称可能重复，集合还会按顺序加后缀。
//! 所有索引只在本次刷新期间使用，不把配置、认证字段或其摘要写入日志和状态接口。
use crate::state::ProxyNode;
use serde_json::json;
use std::collections::HashMap;

#[derive(Clone, Copy)]
enum Match {
    Named,
    Route,
    Rotation,
}

// 仅去除 resources.rs 为集合重名追加的编号。普通改名仍视作新节点，延续手工重绑约定。
fn original(name: &str) -> &str {
    name.rsplit_once(" · ")
        .filter(|(_, suffix)| {
            suffix.rsplit_once(' ').is_some_and(|(provider, num)| {
                !provider.is_empty() && num.parse::<usize>().is_ok_and(|n| n > 0)
            })
        })
        .map_or(name, |(base, _)| base)
}

fn key(n: &ProxyNode, pass: Match) -> Vec<u8> {
    let mut proxy = n.proxy.clone();
    let mut xray = n.xray_outbound.clone();
    if let Some(obj) = proxy.as_object_mut() {
        obj.remove("name");
    }
    if let Some(obj) = xray.as_mut().and_then(|v| v.as_object_mut()) {
        obj.remove("tag");
    }
    let identity = json!([n.subscription_id, n.protocol, n.server, n.remote_port]);
    // 凭据变更的候选数必须按完整原组计算，先匹配一个账号不能使其余账号变成唯一。
    let value = match pass {
        Match::Named => json!([identity, n.name, proxy, xray]),
        Match::Route => json!([identity, original(&n.name), proxy, xray]),
        Match::Rotation => json!([identity, original(&n.name)]),
    };
    serde_json::to_vec(&value).expect("JSON node")
}

fn password_only(a: &ProxyNode, b: &ProxyNode) -> bool {
    // 只有可单独确认账号的代理才允许换密码。密码本身就是身份的协议须由用户确认。
    if !matches!(a.protocol.as_str(), "http" | "socks5")
        || a.xray_outbound.is_some()
        || b.xray_outbound.is_some()
        || a.proxy["username"].as_str().is_none_or(str::is_empty)
        || b.proxy["password"].as_str().is_none_or(str::is_empty)
    {
        return false;
    }
    let mut updated = a.proxy.clone();
    updated["password"] = b.proxy["password"].clone();
    updated == b.proxy
}

pub(super) fn reconcile(previous: Vec<ProxyNode>, fresh: &mut [ProxyNode]) -> Vec<ProxyNode> {
    let mut used = vec![false; previous.len()];
    let mut matched = vec![false; fresh.len()];
    for pass in [Match::Named, Match::Route, Match::Rotation] {
        let mut groups: HashMap<_, (Vec<usize>, Vec<usize>)> = HashMap::new();
        for (i, n) in previous.iter().enumerate() {
            groups.entry(key(n, pass)).or_default().0.push(i);
        }
        for (i, n) in fresh.iter().enumerate() {
            if let Some(group) = groups.get_mut(&key(n, pass)) {
                group.1.push(i);
            }
        }
        for (_, (before, after)) in groups {
            // 完全相同的重复记录只有数量也相同时才能一一复用，减少时不猜哪条被删除。
            if before.len() != after.len() || (before.len() != 1 && !matches!(pass, Match::Named)) {
                continue;
            }
            for (i, j) in before.into_iter().zip(after) {
                let old = &previous[i];
                let new = &mut fresh[j];
                if used[i]
                    || matched[j]
                    || (matches!(pass, Match::Rotation) && !password_only(old, new))
                {
                    continue;
                }
                used[i] = true;
                matched[j] = true;
                new.favorite = old.favorite;
                new.id = old.id.clone();
                new.enabled = old.enabled;
                new.local_port = old.local_port;
                new.delay_ms = if matches!(pass, Match::Rotation) {
                    None
                } else {
                    old.delay_ms
                };
            }
        }
    }
    previous
        .into_iter()
        .zip(used)
        .filter_map(|(n, ok)| (!ok).then_some(n))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn account(user: &str, port: u16) -> ProxyNode {
        let mut n=crate::parser::parse_import(&format!("proxies:\n  - {{name: Same, type: http, server: localhost, port: 8080, username: '{user}', password: old}}"),Some("sub".into())).unwrap().remove(0);
        n.enabled = port != 0;
        n.local_port = port;
        n.favorite = n.enabled;
        n.delay_ms = n.enabled.then_some(40);
        n
    }
    #[test]
    fn reorder_rename_and_remove_keep_only_the_right_owner() {
        let a = account("A", 21001);
        let b = account("B", 21002);
        let mut next = [account("B", 0), account("A", 0)];
        next[1].name = "Same · provider 1".into();
        next[1].proxy["name"] = json!(next[1].name);
        assert!(reconcile(vec![a.clone(), b.clone()], &mut next).is_empty());
        assert_eq!((&next[0].id, next[0].local_port), (&b.id, 21002));
        assert_eq!((&next[1].id, next[1].local_port), (&a.id, 21001));
        let mut one = [account("B", 0)];
        let lost = reconcile(next.to_vec(), &mut one);
        assert_eq!(lost[0].id, a.id);
        assert_eq!(one[0].id, b.id);
        assert!(one[0].favorite);
    }
    #[test]
    fn ambiguity_or_different_source_never_claims_a_port() {
        for users in [["C", "D"], ["A", "D"]] {
            let mut new = users.map(|u| account(u, 0));
            let lost = reconcile(vec![account("A", 21001), account("B", 21002)], &mut new);
            assert_eq!(lost.len(), if users[0] == "A" { 1 } else { 2 });
            assert!(!new[1].enabled);
        }
        let mut other = account("A", 0);
        other.subscription_id = Some("other".into());
        assert_eq!(reconcile(vec![account("A", 21001)], &mut [other]).len(), 1);
        assert_eq!(
            reconcile(
                vec![account("A", 21001), account("A", 21002)],
                &mut [account("A", 0)]
            )
            .len(),
            2
        );
        let mut new = [account("A", 0)];
        new[0].proxy["password"] = json!("changed");
        assert!(reconcile(vec![account("A", 21001)], &mut new).is_empty());
        assert_eq!((new[0].local_port, new[0].delay_ms), (21001, None));
        let mut second = [account("A", 0), account("B", 0)];
        second[1].proxy["password"] = json!("changed");
        assert_eq!(
            reconcile(vec![account("A", 21001), account("B", 21002)], &mut second).len(),
            1
        );
        assert!(!second[1].enabled);
    }
}
