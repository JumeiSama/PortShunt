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
            .or_insert_with(|| super::app_label("", &platform::path(pid)?))
            .clone()
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
    pub(super) fn read(udp: bool, mut add: impl FnMut(SocketAddr, u16, u32)) {
        let key = if udp {
            c"net.inet.udp.pcblist_n"
        } else {
            c"net.inet.tcp.pcblist_n"
        };
        let mut size = 0usize;
        // 两次 sysctl 间连接数量可能变化，预留空间并限制分配上限。失败仅跳过本轮归属。
        let query = |buf: *mut libc::c_void, len: &mut usize| unsafe {
            libc::sysctlbyname(key.as_ptr(), buf, len, std::ptr::null_mut(), 0)
        };
        if query(std::ptr::null_mut(), &mut size) != 0 || size > 64 * 1024 * 1024 {
            return;
        }
        size += 16384;
        let mut data = vec![0u8; size];
        if query(data.as_mut_ptr().cast(), &mut size) != 0 || size > data.len() {
            return;
        }
        // Darwin 的 *_n 记录自带长度和类型，按 8 字节边界推进，避免假设不同系统版本
        // 的统计块大小相同。只配对 XSO_INPCB 与紧随其后的 XSO_SOCKET。
        let mut rest = &data[24.min(size)..size];
        let mut pending = None;
        while rest.len() >= 8 {
            let len = u32::from_ne_bytes(rest[..4].try_into().unwrap()) as usize;
            let kind = u32::from_ne_bytes(rest[4..8].try_into().unwrap());
            if len < 8 || len.next_multiple_of(8) > rest.len() {
                break;
            }
            let row = &rest[..len];
            rest = &rest[len.next_multiple_of(8)..];
            let prev = pending.take();
            if kind == 16 && len >= 80 {
                let ip = if row[44] & 1 != 0 {
                    IpAddr::V4(Ipv4Addr::new(row[76], row[77], row[78], row[79]))
                } else if row[44] & 2 != 0 {
                    IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(&row[64..80]).unwrap()))
                        .to_canonical()
                } else {
                    continue;
                };
                pending = Some((
                    SocketAddr::new(ip, u16::from_be_bytes([row[18], row[19]])),
                    u16::from_be_bytes([row[16], row[17]]),
                ));
            } else if kind == 1
                && len >= 72
                && let Some((local, remote)) = prev
            {
                let pid = i32::from_ne_bytes(row[68..72].try_into().unwrap());
                if pid > 0 {
                    add(local, remote, pid as u32);
                }
            }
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
#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    pub(super) fn read(_: bool, _: impl FnMut(std::net::SocketAddr, u16, u32)) {}
    pub(super) fn path(_: u32) -> Option<String> {
        None
    }
}
