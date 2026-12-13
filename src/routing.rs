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

/// 内核按列表顺序匹配。点选“原节点”时，按入口名称找回原出口，因此两个浏览器即使访问
/// 同一个域名，也仍然可以保留不同的默认线路。未匹配流量一律回到各自的入口。
pub fn compile(rules: &[Rule], ports: &[u16]) -> Result<Vec<String>, String> {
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
            Action::Proxy => {
                for port in ports {
                    // AND 的 IP 规则将 no-resolve 放在子表达式内，避免域名请求引发本地 DNS 解析。
                    out.push(format!(
                        "AND,((IN-NAME,listener-{port}),({kind},{target}{flag})),yl-{port}"
                    ));
                }
            }
        }
    }
    for port in ports {
        out.push(format!("IN-NAME,listener-{port},yl-{port}"));
    }
    out.push("MATCH,REJECT".to_owned());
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
        let routes = compile(&[rule.clone(), block], &[20001, 20002]).unwrap();
        assert!(routes[1].ends_with(",yl-20002"));
        assert_eq!(routes[2], "DOMAIN-SUFFIX,example.org,REJECT");
        assert_eq!(routes[3], "IN-NAME,listener-20001,yl-20001");
        for invalid in ["", "test,DIRECT", "https://example.org", "a..com", "a\nb"] {
            rule.value = invalid.into();
            assert!(compile(&[rule.clone()], &[]).is_err());
        }
        rule.kind = Kind::Cidr;
        for invalid in ["1.2.3.4/33", "::1/129", "localhost/24"] {
            rule.value = invalid.into();
            assert!(compile(&[rule.clone()], &[]).is_err());
        }
    }
}
