//! 分流只允许结构化条件。订阅名称由第三方提供，不能直接插入以逗号分隔的规则。
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug, Hash)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub kind: Kind,
    pub value: String,
    pub action: Action,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug, Hash)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Domain,
    Suffix,
    Cidr,
    Geoip,
    Geosite,
    Asn,
    Keyword,
    Process,
    Port,
    Network,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug, Hash)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Direct,
    Reject,
    Drop,
    // 同名代理组在不同订阅中可能完全不同，必须同时保存来源和内部组 ID。
    Group { source: String, id: String },
    Proxy,
}

/// 固定端口内核收到的是本机转发器的连接，无法可靠地按源应用匹配。
/// 它也没有系统订阅的代理组。拒绝这些歧义输入，不静默改成直连或其它出口。
pub fn compile_ports(rules: &[Rule], bound: &str) -> Result<Vec<String>, String> {
    if rules
        .iter()
        .any(|r| matches!(r.action, Action::Group { .. }) || r.kind == Kind::Process)
    {
        return Err("端口规则不支持进程名或系统代理组".into());
    }
    compile(rules, bound)
}

/// 同步仅在保存时追加，保留原端口规则的优先级。按内核使用的规范化条件比较，
/// 因此大小写、末尾句点、IPv6 写法不同的相同域名或网段不会重复写入。
pub(crate) fn append_selected(
    previous: &[Rule],
    system: &[Rule],
    indices: &[usize],
) -> Result<Vec<Rule>, String> {
    if indices.len() > 128
        || indices.windows(2).any(|p| p[0] >= p[1])
        || indices.last().is_some_and(|i| *i >= system.len())
    {
        return Err("请选择有效且不重复的规则".into());
    }
    let mut merged = previous.to_vec();
    let mut compiled = compile_ports(previous, "bound")?;
    for &index in indices {
        let mut item = system[index].clone();
        if matches!(item.action, Action::Group { .. }) {
            item.action = Action::Proxy;
        }
        let line = compile_ports(std::slice::from_ref(&item), "bound")?.remove(0);
        // 前两个字段由 compile 校验，不含逗号。CIDR 的尾部还会带 no-resolve，
        // 因此不能简单地删除最后一个字段来比较匹配条件。
        fn key(s: &str) -> (Option<&str>, Option<&str>) {
            let mut fields = s.split(',');
            (fields.next(), fields.next())
        }
        let condition = key(&line);
        if let Some(other) = compiled.iter().find(|old| key(old) == condition) {
            if *other != line {
                return Err("相同匹配条件的端口规则动作不同，请先核对端口规则".into());
            }
            continue;
        }
        if merged.len() >= 128 {
            return Err("端口规则最多 128 条".into());
        }
        merged.push(item);
        compiled.push(line);
    }
    Ok(merged)
}

/// 系统与端口复用格式校验器。调用方分别提供当前入口的默认出口。
pub fn compile(rules: &[Rule], default: &str) -> Result<Vec<String>, String> {
    compile_for(rules, default, None)
}
pub fn compile_for(
    rules: &[Rule],
    default: &str,
    catalog: Option<&crate::profile::Catalog>,
) -> Result<Vec<String>, String> {
    if rules.len() > 128 {
        return Err("分流规则最多 128 条".into());
    }
    let mut out = Vec::new();
    for (i, rule) in rules.iter().enumerate() {
        let v = rule.value.trim();
        let invalid = || format!("第 {} 条规则格式有误，请检查匹配类型和内容", i + 1);
        let (kind, target, flag) = match rule.kind {
            Kind::Geoip
            | Kind::Geosite
            | Kind::Asn
            | Kind::Keyword
            | Kind::Process
            | Kind::Port
            | Kind::Network => {
                if v.is_empty()
                    || v.len() > 254
                    || v.contains(',')
                    || v.chars().any(char::is_control)
                {
                    return Err(invalid());
                }
                let key = match rule.kind {
                    Kind::Geoip => "GEOIP",
                    Kind::Geosite => "GEOSITE",
                    Kind::Asn if v.parse::<u32>().is_ok() => "IP-ASN",
                    Kind::Keyword => "DOMAIN-KEYWORD",
                    Kind::Process => "PROCESS-NAME",
                    Kind::Port if v.parse::<u16>().is_ok_and(|n| n > 0) => "DST-PORT",
                    Kind::Network if matches!(v, "tcp" | "udp") => "NETWORK",
                    _ => return Err(invalid()),
                };
                (key, v.to_owned(), "")
            }
            Kind::Cidr => {
                let (ip, bits) = v.split_once('/').ok_or_else(invalid)?;
                let ip = ip.parse::<IpAddr>().map_err(|_| invalid())?;
                let bits = bits.parse::<u8>().map_err(|_| invalid())?;
                if bits > if ip.is_ipv4() { 32 } else { 128 } {
                    return Err(invalid());
                }
                (
                    if ip.is_ipv4() { "IP-CIDR" } else { "IP-CIDR6" },
                    format!("{ip}/{bits}"),
                    ",no-resolve",
                )
            }
            _ => {
                let domain = v.strip_suffix('.').unwrap_or(v);
                if domain.len() > 253
                    || domain.split('.').any(|label| {
                        label.is_empty()
                            || label.len() > 63
                            || label.starts_with('-')
                            || label.ends_with('-')
                            || !label
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                    })
                {
                    return Err(invalid());
                }
                (
                    if rule.kind == Kind::Domain {
                        "DOMAIN"
                    } else {
                        "DOMAIN-SUFFIX"
                    },
                    domain.to_ascii_lowercase(),
                    "",
                )
            }
        };
        match &rule.action {
            Action::Drop => out.push(format!("{kind},{target},REJECT-DROP{flag}")),
            Action::Group { source, id } => {
                if source.is_empty() || !id.starts_with("group:") {
                    return Err(invalid());
                }
                if let Some(menu) = catalog {
                    if source != &menu.source {
                        continue;
                    }
                    if !menu.groups.iter().any(|g| &g.id == id) {
                        return Err(format!("第 {} 条规则引用的代理组已失效，请重新选择", i + 1));
                    }
                }
                // 只使用内核别名，避免组名中的标点改变规则字段。
                out.push(format!(
                    "{kind},{target},{}{flag}",
                    crate::profile::alias(id)
                ));
            }
            Action::Direct => out.push(format!("{kind},{target},DIRECT{flag}")),
            Action::Reject => out.push(format!("{kind},{target},REJECT{flag}")),
            Action::Proxy => out.push(format!("{kind},{target},{default}{flag}")),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_rules_reject_system_groups_and_invalid_fields() {
        let rule = Rule {
            kind: Kind::Domain,
            value: "test.example".into(),
            action: Action::Group {
                source: "primary".into(),
                id: "group:1".into(),
            },
        };
        assert!(compile_ports(&[rule], "ps-20001").is_err());
        let malformed = Rule {
            kind: Kind::Port,
            value: "443,DIRECT".into(),
            action: Action::Proxy,
        };
        assert!(compile_ports(&[malformed], "ps-20001").is_err());
    }

    #[test]
    fn selected_rules_append_without_clobbering_ports() {
        let old = Rule {
            kind: Kind::Domain,
            value: "news.example".into(),
            action: Action::Reject,
        };
        let mut same = old.clone();
        same.value = "NEWS.EXAMPLE.".into();
        let group = Rule {
            kind: Kind::Suffix,
            value: "team.example".into(),
            action: Action::Group {
                source: "x".into(),
                id: "group:test".into(),
            },
        };
        let process = Rule {
            kind: Kind::Process,
            value: "browser".into(),
            action: Action::Drop,
        };
        let system = vec![same.clone(), process, group];
        let base = std::slice::from_ref(&old);
        let merged = append_selected(base, &system, &[0, 2]).unwrap();
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0], old);
        assert_eq!(merged[1].action, Action::Proxy);
        assert_eq!(append_selected(&merged, &system, &[0, 2]).unwrap(), merged);
        for indices in [&[0, 0][..], &[1], &[2, 0], &[3]] {
            assert!(append_selected(base, &system, indices).is_err());
        }
        same.action = Action::Direct;
        assert!(append_selected(base, &[same], &[0]).is_err());
        assert!(append_selected(&vec![old.clone(); 128], &system, &[2]).is_err());
    }

    #[test]
    fn validates_input_and_preserves_route_precedence() {
        let mut rule = Rule {
            kind: Kind::Suffix,
            value: "News.Example.org".into(),
            action: Action::Proxy,
        };
        let mut block = rule.clone();
        block.value = "example.org".into();
        block.action = Action::Reject;
        let routes = compile(&[rule.clone(), block], "default").unwrap();
        assert!(routes[0].ends_with(",default"));
        assert_eq!(routes[1], "DOMAIN-SUFFIX,example.org,REJECT");

        for invalid in ["", "test,DIRECT", "https://example.org", "a..com", "a\nb"] {
            rule.value = invalid.into();
            assert!(compile(&[rule.clone()], "default").is_err());
        }
        rule.kind = Kind::Cidr;
        for invalid in ["1.2.3.4/33", "::1/129", "localhost/24"] {
            rule.value = invalid.into();
            assert!(compile(&[rule.clone()], "default").is_err());
        }
    }
}
