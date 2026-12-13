//! 分流只允许结构化条件。订阅名称由第三方提供，不能直接插入以逗号分隔的规则。
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub kind: Kind,
    pub value: String,
    pub action: Action,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Domain,
    Suffix,
    Cidr,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Direct,
    Reject,
    Proxy,
}

/// 自定义规则只编入系统入口。固定端口走独立内核，永远不经过这份规则表。
pub fn compile(rules: &[Rule], default: &str) -> Result<Vec<String>, String> {
    if rules.len() > 128 {
        return Err("分流规则最多 128 条".into());
    }
    let mut out = Vec::new();
    for (i, rule) in rules.iter().enumerate() {
        let v = rule.value.trim();
        let invalid = || {
            format!(
                "第 {} 条规则格式有误，请填写纯域名或带掩码的 IP 网段",
                i + 1
            )
        };
        let (kind, target, flag) = match rule.kind {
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
        match rule.action {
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
