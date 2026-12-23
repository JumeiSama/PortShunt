//! 只列出本机私网 IPv4。系统出口按选定地址共享，固定端口仍由单独策略决定。
use serde::Serialize;
use std::net::{IpAddr, Ipv4Addr};

#[derive(Debug, Serialize)]
pub struct Address {
    interface: String,
    pub(crate) ip: Ipv4Addr,
}

pub fn addresses() -> Result<Vec<Address>, String> {
    local_ip_address::list_afinet_netifas()
        .map(candidates)
        .map_err(|_| "无法读取本机网卡，请检查网络连接".into())
}

fn candidates(interfaces: Vec<(String, IpAddr)>) -> Vec<Address> {
    let mut result = Vec::new();
    for (interface, address) in interfaces {
        // 系统出口和固定端口都使用 IPv4。回环、自动分配的链路地址和 TUN 地址
        // 不能当作普通 Wi-Fi / 有线网络地址推荐给另一台设备。
        let IpAddr::V4(ip) = address else { continue };
        let name = interface.to_ascii_lowercase();
        if !ip.is_private()
            || name.starts_with("utun")
            || name.starts_with("tun")
            || name == "portshunt"
            || name.contains("wintun")
        {
            continue;
        }
        result.push(Address { interface, ip });
    }
    // 同时连接多个网络时列出各自的网卡名称，避免按系统枚举顺序猜测唯一出口。
    result.sort_by(|a, b| (&a.interface, a.ip).cmp(&(&b.interface, b.ip)));
    let mut seen = std::collections::HashSet::new();
    result.retain(|item| seen.insert(item.ip));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_distinct_lan_ipv4_addresses_are_offered() {
        let entries = [
            ("lo0", "127.0.0.1"),
            ("Wi-Fi", "192.168.8.2"),
            ("en0", "169.254.1.1"),
            ("en0", "::1"),
            ("en1", "192.168.8.2"),
            ("Ethernet", "10.2.3.4"),
            ("utun2", "10.0.0.1"),
            ("PortShunt", "172.19.0.1"),
            ("en2", "172.16.3.1"),
            ("en3", "203.0.113.1"),
            ("en4", "0.0.0.0"),
        ];
        let result = candidates(
            entries
                .into_iter()
                .map(|(name, ip)| (name.into(), ip.parse().unwrap()))
                .collect(),
        );
        assert_eq!(
            result.iter().map(|a| a.ip.to_string()).collect::<Vec<_>>(),
            ["10.2.3.4", "192.168.8.2", "172.16.3.1"]
        );
        assert!(candidates(vec![]).is_empty());
    }
}
