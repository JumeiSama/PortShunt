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
    Geoip,
    Geosite,
    Asn,
    Keyword,
    Process,
    Port,
    Network,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Direct,
    Reject,
    Drop,
    // 同名代理组在不同订阅中可能完全不同，必须同时保存来源和内部组 ID。
    Group { source: String, id: String },
    Proxy,
}

/// 自定义规则只编入系统入口。固定端口走独立内核，永远不经过这份规则表。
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
