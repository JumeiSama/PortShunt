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
    if let Some(obj) = proxy.as_object_mut() {
        obj.remove("name");
        // 订阅可轮换同一 SS 入口域名的 hosts 别名。只在匹配固定端口归属时使用
        // 原始 server，保留账号、端口、插件等完整比较。实际拨号仍使用更新后的地址。
        if n.subscription_id.is_some()
            && n.protocol == "ss"
            && obj.get("type").is_some_and(|v| v == "ss")
            && let Some(server) = obj.get_mut("server").filter(|v| v.is_string())
        {
            *server = json!(n.server);
        }
        // 0.8.x 重启时可能移除了 flow: null。只在比较时归一化可选空值，
        // 不改写原生 YAML，也不能忽略任何实际指定的流控或账号。
        if matches!(n.protocol.as_str(), "vless" | "vless-xhttp")
            && obj.get("flow").is_some_and(serde_json::Value::is_null)
        {
            obj.remove("flow");
        }
    }
    let identity = json!([n.subscription_id, n.protocol, n.server, n.remote_port]);
    // 凭据变更的候选数必须按完整原组计算，先匹配一个账号不能使其余账号变成唯一。
    let value = match pass {
        Match::Named => json!([identity, n.name, proxy]),
        Match::Route => json!([identity, original(&n.name), proxy]),
        Match::Rotation => json!([identity, original(&n.name)]),
    };
    serde_json::to_vec(&value).expect("JSON node")
}

fn password_only(a: &ProxyNode, b: &ProxyNode) -> bool {
    // 只有可单独确认账号的代理才允许换密码。密码本身就是身份的协议须由用户确认。
    if !matches!(a.protocol.as_str(), "http" | "socks5")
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
                // 入口变化后原端口可以继续用，之前测得的延迟已经不能代表新链路。
                if matches!(pass, Match::Rotation) || old.proxy["server"] != new.proxy["server"] {
                    new.clear_delay();
                } else {
                    new.delay_ms = old.delay_ms;
                    new.first_delay_ms = old.first_delay_ms;
                }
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
        n.first_delay_ms = n.enabled.then_some(140);
        n
    }
    // 0.8.4 从原生 YAML 保存的 XHTTP 仍标作 vless。旧版启动还可能移除空 flow。
    // 直接从旧格式磁盘状态启动，再以原订阅刷新，确保迁移没有误判成另一个账号。
    #[test]
    fn native_xhttp_keeps_the_same_owner_on_first_refresh_after_upgrade() {
        use crate::state::{AppState, StateStore, new_id};
        let yaml = r#"proxies:
  - {name: Old, type: vless, server: test.invalid, port: 443, uuid: 00000000-0000-4000-8000-000000000000, network: xhttp, xhttp-opts: {path: /one}, flow: null}"#;
        let import = || crate::parser::parse_import(yaml, Some("sub".into())).unwrap();
        for flow_removed in [false, true] {
            let mut old = import().remove(0);
            old.id = "kept".into();
            old.enabled = true;
            old.protocol = "vless".into();
            old.favorite = true;
            old.local_port = 21199;
            if flow_removed {
                old.proxy.as_object_mut().unwrap().remove("flow");
            }
            let file = std::env::temp_dir().join(new_id());
            let saved = AppState {
                nodes: vec![old.clone()],
                ..Default::default()
            };
            std::fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
            let loaded = StateStore::from_file(file.clone()).snapshot();
            std::fs::remove_file(file).unwrap();
            assert_eq!(loaded.nodes[0].proxy, old.proxy);
            assert_eq!(loaded.nodes[0].protocol, "vless-xhttp");
            let mut fresh = import();
            assert!(reconcile(loaded.nodes.clone(), &mut fresh).is_empty());
            assert_eq!(fresh[0].id, "kept");
            assert_eq!(fresh[0].local_port, 21199);
            assert!(fresh[0].enabled && fresh[0].favorite);
            // 账号、非空 flow 或路径变化仍须重新核对，不能借协议迁移放松身份检查。
            for (key, value) in [
                ("uuid", json!("00000000-0000-4000-8000-000000000001")),
                ("flow", json!("xtls-rprx-vision")),
                ("xhttp-opts", json!({"path":"/two"})),
            ] {
                let mut changed = import();
                changed[0].proxy[key] = value;
                assert_eq!(reconcile(loaded.nodes.clone(), &mut changed).len(), 1);
                assert!(!changed[0].enabled);
            }
        }
    }

    #[test]
    fn refreshed_ss_alias_preserves_the_binding_but_not_the_old_latency() {
        let import = |alias: &str| {
            let mut nodes = crate::parser::parse_import(
                "proxies: [{name: A, type: ss, server: edge.example, port: 443, cipher: aes-128-gcm, password: fixture}]",
                Some("sub".into()),
            ).unwrap();
            crate::dns::apply_node_aliases(&json!({"hosts":{"edge.example":alias}}), &mut nodes);
            nodes
        };
        let mut old = import("first.example");
        old[0].enabled = true;
        old[0].favorite = true;
        old[0].local_port = 21001;
        old[0].delay_ms = Some(45);
        old[0].first_delay_ms = Some(175);
        let mut new = import("second.example");
        assert!(reconcile(old.clone(), &mut new).is_empty());
        assert_eq!(old[0].id, new[0].id);
        assert!(new[0].enabled && new[0].favorite);
        assert_eq!(new[0].local_port, 21001);
        assert_eq!(new[0].proxy["server"], "second.example");
        assert_eq!((new[0].delay_ms, new[0].first_delay_ms), (None, None));
        for field in ["password", "server"] {
            let mut changed = import("second.example");
            if field == "server" {
                changed[0].server = "other.example".into();
            } else {
                changed[0].proxy["password"] = json!("other-account");
            }
            assert_eq!(reconcile(old.clone(), &mut changed).len(), 1);
            assert!(!changed[0].enabled);
        }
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
        assert_eq!(one[0].first_delay_ms, Some(140));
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
        assert_eq!(new[0].first_delay_ms, None);
        let mut second = [account("A", 0), account("B", 0)];
        second[1].proxy["password"] = json!("changed");
        assert_eq!(
            reconcile(vec![account("A", 21001), account("B", 21002)], &mut second).len(),
            1
        );
        assert!(!second[1].enabled);
    }
}
