//! TUN 的可选参数在普通进程与提权助手各检查一次。传输独立、有限的字段，
//! 防止普通配置中的监听地址、脚本、路径或订阅资源进入管理员进程。
use super::PROBE;
use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::IpAddr,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct TunOptions {
    pub stack: String,
    pub mtu: u16,
    pub strict_route: bool,
    pub exclude_address: String,
    pub interface: String,
    pub dns_hijack: bool,
}

impl Default for TunOptions {
    fn default() -> Self {
        // 老配置继承之前的栈和 DNS 行为。仅在用户选择严格路由时改变本机访问范围。
        Self {
            stack: "mixed".into(),
            mtu: 1500,
            strict_route: false,
            exclude_address: String::new(),
            interface: String::new(),
            dns_hijack: true,
        }
    }
}

impl TunOptions {
    pub fn validate(&self) -> Result<(), String> {
        if !matches!(self.stack.as_str(), "system" | "mixed" | "gvisor")
            || !(1280..=9000).contains(&self.mtu)
        {
            return Err("TUN 协议栈无效或 MTU 超出 1280 到 9000 的范围".into());
        }
        if self.interface.len() > 160
            || self.interface.trim() != self.interface
            || self.interface.chars().any(char::is_control)
            || tunnel(&self.interface)
        {
            return Err("请选择物理出口网卡，或留空自动检测".into());
        }
        if self.exclude_address.len() > 8192 {
            return Err("TUN 排除地址过长".into());
        }
        for (i, line) in self.exclusions().enumerate() {
            if i >= 128 {
                return Err("TUN 排除网段最多 128 条".into());
            }
            let net = line
                .parse::<IpNet>()
                .map_err(|_| format!("第 {} 条 TUN 排除地址不是 CIDR 网段", i + 1))?;
            // 以保留地址的路由判断隧道是否就绪，排除该目标会让每次启动都误判为失败。
            if net.prefix_len() == 0 || net.contains(&PROBE.parse::<IpAddr>().unwrap()) {
                return Err(format!(
                    "第 {} 条排除网段覆盖默认路由或 TUN 自检地址 {PROBE}",
                    i + 1
                ));
            }
        }
        Ok(())
    }
    fn exclusions(&self) -> impl Iterator<Item = &str> {
        self.exclude_address
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
    }
    pub(super) fn configure(&self, tun: &mut Value) {
        let mut routes = vec!["127.0.0.0/8", "::1/128", "169.254.0.0/16", "fe80::/10"];
        for cidr in self.exclusions() {
            if !routes.contains(&cidr) {
                routes.push(cidr)
            }
        }
        tun["mtu"] = json!(self.mtu);
        tun["stack"] = json!(self.stack);
        tun["strict-route"] = json!(self.strict_route);
        tun["route-exclude-address"] = json!(routes);
        tun["dns-hijack"] = if self.dns_hijack {
            json!(["any:53", "tcp://any:53"])
        } else {
            json!([])
        };
    }
    pub fn interfaces() -> Result<Vec<String>, String> {
        let mut items = local_ip_address::list_afinet_netifas()
            .map_err(|_| "无法读取物理网卡")?
            .into_iter()
            .filter(|(name, ip)| !tunnel(name) && !ip.is_loopback() && !ip.is_unspecified())
            .map(|(name, _)| name)
            .collect::<Vec<_>>();
        items.sort();
        items.dedup();
        Ok(items)
    }
    pub fn choose_uplink(&self, default: String) -> Result<String, String> {
        if self.interface.is_empty() {
            return Ok(default);
        }
        // 固定网卡消失时报告错误，由用户明确改选。自动回退到另一网卡会违背用户的出口选择。
        let visible = local_ip_address::list_afinet_netifas().map_err(|_| "无法读取物理网卡")?;
        if !visible
            .iter()
            .any(|(name, ip)| name == &self.interface && !ip.is_loopback() && !ip.is_unspecified())
        {
            return Err("指定出口网卡不可用，请重新连接或切换为自动检测".into());
        }
        Ok(self.interface.clone())
    }
    pub(super) fn send(&self, stream: &mut impl Write, ipv6: bool) -> Result<(), String> {
        self.validate()?;
        // 网卡名只用于普通规则进程的出站绑定。助手只需要虚拟网卡的参数。
        let data = serde_json::to_vec(&Self {
            interface: String::new(),
            ..self.clone()
        })
        .map_err(|_| "无法编码 TUN 设置")?;
        let n = u16::try_from(data.len()).map_err(|_| "TUN 设置过长")?;
        stream
            .write_all(&[2 | u8::from(ipv6)])
            .and_then(|_| stream.write_all(&n.to_be_bytes()))
            .and_then(|_| stream.write_all(&data))
            .map_err(|_| "TUN 授权通道已中断".into())
    }
    pub(crate) fn receive(stream: &mut impl Read, flags: u8) -> Result<Self, String> {
        // 保留 0/1 握手供旧的验证工具使用。新帧上限独立于后续的应用用量帧。
        if flags <= 1 {
            return Ok(Self::default());
        }
        if flags > 3 {
            return Err("TUN 会话版本不兼容".into());
        }
        let mut size = [0; 2];
        stream
            .read_exact(&mut size)
            .map_err(|_| "TUN 参数长度不完整")?;
        let n = u16::from_be_bytes(size) as usize;
        if !(2..=24576).contains(&n) {
            return Err("TUN 参数长度无效".into());
        }
        let mut data = vec![0; n];
        stream.read_exact(&mut data).map_err(|_| "TUN 参数不完整")?;
        let options: Self = serde_json::from_slice(&data).map_err(|_| "TUN 参数无效")?;
        options.validate()?;
        if !options.interface.is_empty() {
            return Err("助手不接受物理网卡名称".into());
        }
        Ok(options)
    }
}
fn tunnel(name: &str) -> bool {
    let s = name.to_ascii_lowercase();
    matches!(s.as_str(), "lo" | "lo0" | "portshunt")
        || s.starts_with("utun")
        || s.starts_with("tun")
        || s.contains("wintun")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_tun_options_are_validated_at_both_ends() {
        let options = TunOptions {
            interface: "en0".into(),
            stack: "system".into(),
            mtu: 1440,
            dns_hijack: false,
            strict_route: true,
            exclude_address: "192.168.0.0/16\nfc00::/7".into(),
        };
        let mut frame = vec![];
        options.send(&mut frame, true).unwrap();
        assert_eq!(frame[0], 3);
        let decoded = TunOptions::receive(&mut &frame[1..], frame[0]).unwrap();
        assert!(decoded.interface.is_empty());
        let config = super::super::config(42000, true, 42001, "local", &decoded);
        assert_eq!(config["tun"]["mtu"], 1440);
        assert_eq!(config["tun"]["stack"], "system");
        assert_eq!(config["tun"]["strict-route"], true);
        assert_eq!(config["tun"]["dns-hijack"], json!([]));
        assert_eq!(
            config["tun"]["route-exclude-address"]
                .as_array()
                .unwrap()
                .len(),
            6
        );
        assert_eq!(
            TunOptions::receive(&mut &[][..], 0).unwrap(),
            TunOptions::default()
        );
        for msg in [
            r#"{"mtu":1}"#,
            r#"{"stack":"other"}"#,
            r#"{"port":1080}"#,
            r#"{"interface":"en0"}"#,
            r#"{"excludeAddress":"192.0.2.0/24"}"#,
            r#"{"excludeAddress":"1.1.1.1"}"#,
        ] {
            let data = [&(msg.len() as u16).to_be_bytes()[..], msg.as_bytes()].concat();
            assert!(TunOptions::receive(&mut &data[..], 2).is_err());
        }
        assert!(TunOptions::receive(&mut &[255, 255][..], 2).is_err());
    }
}
