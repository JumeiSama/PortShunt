//! 只列出本机私网 IPv4。系统出口按选定地址共享，固定端口仍由单独策略决定。
use serde::Serialize;
use std::net::{IpAddr, Ipv4Addr};

#[derive(Debug, Serialize)]
pub struct Address {
    interface: String,
    pub(crate) ip: Ipv4Addr,
    #[serde(rename = "manualOnly")]
    manual_only: bool,
}

pub fn addresses() -> Result<Vec<Address>, String> {
    let interfaces = local_ip_address::list_afinet_netifas()
        .map_err(|_| "无法读取本机网卡，请检查网络连接".to_string())?;
    Ok(candidates(interfaces, interface_route))
}

// 无默认路由的虚拟网卡可以是用户有意共享的 VM 网络，只取消自动推荐，保留手选。
// 非 Windows 平台沿用原有排序，不在定时轮询中启动系统命令。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Route {
    #[cfg(any(windows, test))]
    // 派生的排序先比较总代价，再把系统首选接口（alternate=false）放在同分网卡前。
    Default {
        cost: u64,
        alternate: bool,
    },
    Local,
    Manual,
}

#[cfg(not(windows))]
fn interface_route(_: &str) -> Option<(Route, Option<Ipv4Addr>)> {
    Some((Route::Local, None))
}

#[cfg(windows)]
fn interface_route(name: &str) -> Option<(Route, Option<Ipv4Addr>)> {
    unsafe extern "C" {
        fn portshunt_lan_v4(alias: *const u16, source: *mut u32, cost: *mut u64) -> u32;
    }
    let alias: Vec<_> = name.encode_utf16().chain([0]).collect();
    let (mut source, mut cost) = (0, 0);
    // SAFETY: UTF-16 名称有终止符，两个输出变量仅由本次同步调用写入。
    match unsafe { portshunt_lan_v4(alias.as_ptr(), &mut source, &mut cost) } {
        0 => None,
        status @ (3 | 4) => Some((
            Route::Default {
                cost,
                alternate: status != 4,
            },
            Some(Ipv4Addr::from(source.to_ne_bytes())),
        )),
        2 => Some((Route::Local, None)),
        _ => Some((Route::Manual, None)),
    }
}

fn candidates(
    interfaces: Vec<(String, IpAddr)>,
    route: impl Fn(&str) -> Option<(Route, Option<Ipv4Addr>)>,
) -> Vec<Address> {
    let mut result = Vec::new();
    let mut routes = std::collections::HashMap::new();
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
        // 每轮每块网卡只读一次路由，下一次刷新重新取值，允许 Wi-Fi 和网线同时在线时切换。
        let Some((rank, source)) = *routes
            .entry(interface.clone())
            .or_insert_with(|| route(&interface))
        else {
            continue;
        };
        result.push((rank, source != Some(ip), interface, ip));
    }
    // 优先用路由代价及首选源地址，最后才按名称排序。排序后去重，保留实际出口的名称。
    result.sort_unstable();
    let mut seen = std::collections::HashSet::new();
    result
        .into_iter()
        .filter(|row| seen.insert(row.3))
        .map(|(rank, _, interface, ip)| Address {
            interface,
            ip,
            manual_only: rank == Route::Manual,
        })
        .collect()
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
            |_| Some((Route::Local, None)),
        );
        assert_eq!(
            result.iter().map(|a| a.ip.to_string()).collect::<Vec<_>>(),
            ["10.2.3.4", "192.168.8.2", "172.16.3.1"]
        );
        assert!(candidates(vec![], interface_route).is_empty());
    }

    #[test]
    fn windows_prefers_the_connected_route_and_its_source_address() {
        let interfaces = [
            ("VMware Network Adapter VMnet1", "192.168.45.1"),
            ("vEthernet (Default Switch)", "172.23.0.1"),
            ("Ethernet", "10.0.0.4"),
            ("WLAN 2", "192.168.1.10"),
            ("WLAN 2", "192.168.1.94"),
            ("Unplugged", "192.168.0.8"),
        ];
        let lookup = |cost| {
            candidates(
                interfaces
                    .into_iter()
                    .map(|(n, ip)| (n.into(), ip.parse().unwrap()))
                    .collect(),
                |name| match name {
                    "Unplugged" => None,
                    "WLAN 2" => Some((
                        Route::Default {
                            cost: 25,
                            alternate: false,
                        },
                        Some(Ipv4Addr::new(192, 168, 1, 94)),
                    )),
                    "Ethernet" => Some((
                        Route::Default {
                            cost,
                            alternate: true,
                        },
                        Some(Ipv4Addr::new(10, 0, 0, 4)),
                    )),
                    _ => Some((Route::Manual, None)),
                },
            )
        };
        let wifi = lookup(60);
        assert_eq!(wifi.len(), 5);
        assert_eq!(wifi[0].ip, Ipv4Addr::new(192, 168, 1, 94));
        assert!(!wifi[0].manual_only && wifi[3].manual_only && wifi[4].manual_only);
        assert_eq!(lookup(10)[0].interface, "Ethernet");
        assert_eq!(lookup(25)[0].interface, "WLAN 2");
    }
}
