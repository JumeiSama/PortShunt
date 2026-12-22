//! 按需查询本机连接的拥有者。每个采样周期、每种协议至多读一次系统表，
//! 只在内存中匹配本机源地址和端口，同一端口有多个进程时宁可留空也不猜测。
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
};

#[derive(Default)]
pub(super) struct Owners {
    tables: HashMap<bool, HashMap<SocketAddr, Vec<(u16, u32)>>>,
    names: HashMap<u32, Option<String>>,
}
impl Owners {
    pub fn lookup(&mut self, local: SocketAddr, remote_port: u16, udp: bool) -> Option<String> {
        let table = self.tables.entry(udp).or_insert_with(|| {
            let mut rows = HashMap::<_, Vec<_>>::new();
            platform::read(udp, |addr, port, pid| {
                if pid > 0 && addr.port() != 0 {
                    rows.entry(addr).or_default().push((port, pid));
                }
            });
            rows
        });
        let rows = table.get(&local).or_else(|| {
            // 无连接 UDP 套接字常绑定通配地址。仅在找不到精确地址且进程唯一时使用。
            if !udp {
                return None;
            }
            let any: IpAddr = if local.is_ipv4() {
                std::net::Ipv4Addr::UNSPECIFIED.into()
            } else {
                std::net::Ipv6Addr::UNSPECIFIED.into()
            };
            table.get(&SocketAddr::new(any, local.port()))
        })?;
        let mut matches = rows
            .iter()
            .filter(|(p, _)| remote_port == 0 || *p == remote_port || (udp && *p == 0))
            .map(|r| r.1);
        let pid = matches.next()?;
        if matches.any(|other| other != pid) {
            return None;
        }
        self.names
            .entry(pid)
            .or_insert_with(|| platform::path(pid))
            .clone()
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::{
        ffi::c_void,
        net::{IpAddr, Ipv6Addr, SocketAddr},
    };
    type Visit = extern "C" fn(*mut c_void, *const [u8; 16], u16, u16, u32);
    unsafe extern "C" {
        fn portshunt_socket_owners(udp: bool, context: *mut c_void, visit: Visit);
    }
    pub(super) fn read<F: FnMut(SocketAddr, u16, u32)>(udp: bool, mut add: F) {
        extern "C" fn visit<F: FnMut(SocketAddr, u16, u32)>(
            ctx: *mut c_void,
            ip: *const [u8; 16],
            local: u16,
            remote: u16,
            pid: u32,
        ) {
            // 桥接函数同步调用，地址指向完整的 16 字节缓冲区，闭包在整个枚举期间保持有效。
            let add = unsafe { &mut *ctx.cast::<F>() };
            let addr = IpAddr::V6(Ipv6Addr::from(unsafe { *ip })).to_canonical();
            add(SocketAddr::new(addr, local), remote, pid);
        }
        unsafe {
            portshunt_socket_owners(udp, std::ptr::from_mut(&mut add).cast(), visit::<F>);
        }
    }
    pub(super) fn path(pid: u32) -> Option<String> {
        let mut buf = [0u8; 4096];
        // proc_pidpath 只读可执行文件名，不读取命令行参数或进程内存。
        let n =
            unsafe { libc::proc_pidpath(pid as i32, buf.as_mut_ptr().cast(), buf.len() as u32) };
        (n > 0).then(|| {
            String::from_utf8_lossy(&buf[..n as usize])
                .trim_end_matches('\0')
                .to_owned()
        })
    }
}

#[cfg(windows)]
mod platform {
    use std::net::{Ipv4Addr, SocketAddr};
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        NetworkManagement::IpHelper::{
            GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL,
        },
        Networking::WinSock::AF_INET,
        System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
    };
    pub(super) fn read(udp: bool, mut add: impl FnMut(SocketAddr, u16, u32)) {
        // Windows 系统代理入口固定监听 IPv4 回环 TCP。其他协议优先使用入口内核给出的进程。
        if udp {
            return;
        }
        let mut size = 0u32;
        let query = |buf: *mut std::ffi::c_void, len: &mut u32| unsafe {
            GetExtendedTcpTable(buf, len, 0, AF_INET as u32, TCP_TABLE_OWNER_PID_ALL, 0)
        };
        query(std::ptr::null_mut(), &mut size);
        if size < 4 || size > 64 * 1024 * 1024 {
            return;
        }
        size += 16384;
        let mut buf = vec![0u32; size.div_ceil(4) as usize];
        if query(buf.as_mut_ptr().cast(), &mut size) != 0 {
            return;
        }
        let n = buf[0] as usize;
        if n > (buf.len() - 1) * 4 / size_of::<MIB_TCPROW_OWNER_PID>() {
            return;
        }
        // MIB_TCPTABLE_OWNER_PID 以 DWORD 计数开头，行连续存放。地址和端口为网络字节序。
        let rows = unsafe {
            std::slice::from_raw_parts(buf[1..].as_ptr().cast::<MIB_TCPROW_OWNER_PID>(), n)
        };
        for row in rows {
            let ip = Ipv4Addr::from(row.dwLocalAddr.to_ne_bytes());
            add(
                SocketAddr::new(ip.into(), u16::from_be(row.dwLocalPort as u16)),
                u16::from_be(row.dwRemotePort as u16),
                row.dwOwningPid,
            );
        }
    }
    pub(super) fn path(pid: u32) -> Option<String> {
        let mut buf = [0u16; 4096];
        let mut len = buf.len() as u32;
        // 最小查询权限即可取得镜像路径。进程已退出或拒绝访问时不提升权限。
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(h);
            (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
        }
    }
}
#[cfg(target_os = "linux")]
mod platform {
    use std::{
        collections::HashMap,
        fs,
        net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    };

    // procfs 每个 32 位地址字在主机字节序下输出。IPv6 逐字还原，最后将
    // IPv4 映射地址规范为同一表示，才能和本地回环监听器看到的来源对应。
    fn endpoint(value: &str) -> Option<SocketAddr> {
        let (host, port) = value.split_once(':')?;
        let port = u16::from_str_radix(port, 16).ok()?;
        let word = |s: &str| u32::from_str_radix(s, 16).ok().map(u32::to_ne_bytes);
        let ip = match host.len() {
            8 => IpAddr::V4(Ipv4Addr::from(word(host)?)),
            32 if host.is_ascii() => {
                let mut addr = [0u8; 16];
                for i in 0..4 {
                    addr[4 * i..4 * i + 4].copy_from_slice(&word(&host[8 * i..8 * i + 8])?);
                }
                IpAddr::V6(Ipv6Addr::from(addr)).to_canonical()
            }
            _ => return None,
        };
        Some(SocketAddr::new(ip, port))
    }
    pub(super) fn read(udp: bool, mut add: impl FnMut(SocketAddr, u16, u32)) {
        let mut map = HashMap::new();
        for protocol in if udp {
            ["udp", "udp6"]
        } else {
            ["tcp", "tcp6"]
        } {
            let Ok(text) = fs::read_to_string(format!("/proc/net/{protocol}")) else {
                continue;
            };
            for line in text.lines().skip(1) {
                let mut parts = line.split_ascii_whitespace();
                let Some(local) = parts.nth(1).and_then(endpoint) else {
                    continue;
                };
                let Some(remote) = parts.next().and_then(endpoint) else {
                    continue;
                };
                if !udp && remote.port() == 0 {
                    continue;
                }
                let Some(inode) = parts
                    .nth(6)
                    .and_then(|v| v.parse::<u64>().ok())
                    .filter(|n| *n > 0)
                else {
                    continue;
                };
                map.insert(inode, (local, remote.port()));
            }
        }
        if map.is_empty() {
            return;
        }
        // 只读取内核提供的 socket inode 与可执行文件链接，不访问命令行或进程内存。
        // 同一套接字由多个进程共享时保留所有候选，交由上层拒绝歧义归属。
        let Ok(processes) = fs::read_dir("/proc") else {
            return;
        };
        for entry in processes.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };
            let Ok(files) = fs::read_dir(entry.path().join("fd")) else {
                continue;
            };
            for file in files.flatten() {
                let Ok(dest) = fs::read_link(file.path()) else {
                    continue;
                };
                let Some(inode) = dest
                    .to_str()
                    .and_then(|s| s.strip_prefix("socket:["))
                    .and_then(|s| s.strip_suffix(']'))
                    .and_then(|s| s.parse::<u64>().ok())
                else {
                    continue;
                };
                if let Some(&(addr, remote)) = map.get(&inode) {
                    add(addr, remote, pid);
                }
            }
        }
    }
    pub(super) fn path(pid: u32) -> Option<String> {
        fs::read_link(format!("/proc/{pid}/exe"))
            .ok()?
            .to_str()
            .map(String::from)
    }
}
