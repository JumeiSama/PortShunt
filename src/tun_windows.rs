//! Windows 路由和临时提权。所有输入验证与编码都可离线测试，无需修改系统路由或打开 UAC。
use std::{
    net::{Ipv4Addr, TcpListener},
    sync::{Arc, Mutex},
};

fn ipv4_bytes(target: &str) -> Result<u32, String> {
    let address = target
        .parse::<Ipv4Addr>()
        .map_err(|_| "不能读取系统路由表")?;
    // GetBestInterface 按网络字节序读取 DWORD 的内存。直接转整数会在小端 CPU 上颠倒地址，
    // 两个本应分属不同 /1 路由的探测目标可能都落在同一半区，从而漏报 VPN 冲突。
    Ok(u32::from_ne_bytes(address.octets()))
}

fn interface_name(buf: &[u16]) -> Result<String, String> {
    const ERROR: &str = "找不到默认网络，请连接 Wi-Fi 或有线网络后重试";
    let end = buf.iter().position(|c| *c == 0).ok_or(ERROR)?;
    let name = String::from_utf16(&buf[..end]).map_err(|_| ERROR)?;
    // 必须原样传给内核，不能用有损转换或修剪得到一个名称相近的其他网卡。
    if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
        return Err(ERROR.into());
    }
    Ok(name)
}

fn arguments(port: u16, nonce: &str) -> Result<Vec<u16>, String> {
    // 只允许与 helper() 完全相同的两项参数。没有路径、命令片段或订阅数据跨越权限边界。
    if port < 1024 || nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("授权标识错误".into());
    }
    Ok(format!("--tun-session {port} {nonce}")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect())
}

// UAC 可能在主会话已超时后才返回。给授权线程保留同一个监听套接字，避免端口先被
// 其他进程复用，而迟到的高权限助手把会话交给新绑定者。验证成功时立即释放多余的句柄。
#[derive(Clone)]
struct Reservation(Arc<Mutex<Option<TcpListener>>>);

impl Reservation {
    fn new(listener: &TcpListener) -> Result<Self, String> {
        let copy = listener.try_clone().map_err(|_| "无法分配授权通道")?;
        Ok(Self(Arc::new(Mutex::new(Some(copy)))))
    }
    fn release(&self) {
        self.0.lock().unwrap().take();
    }
}

#[cfg(windows)]
pub(super) use native::{Launcher, default_route, launcher, route};

#[cfg(windows)]
mod native {
    use super::*;
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
        thread::{Builder, JoinHandle},
    };
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::Threading::{INFINITE, WaitForSingleObject},
    };

    // 系统结构的布局仅由使用 Windows SDK 编译的 C++14 桥接层处理，避免在 Rust 中复制联合体。
    unsafe extern "C" {
        fn portshunt_route_v4(target: u32, alias: *mut u16, length: u32) -> u32;
        fn portshunt_default_v4(alias: *mut u16, length: u32) -> u32;
        fn portshunt_authorize_tun(arguments: *const u16) -> RawHandle;
    }

    pub(in crate::tun) fn route(target: &str) -> Result<String, String> {
        let target = ipv4_bytes(target)?;
        let mut alias = [0u16; 257]; // IF_MAX_STRING_SIZE 加 UTF-16 终止符，容量单位为字符。
        // SAFETY: 写入仅限本次调用，缓冲区长度与传入的元素数一致，不跨 FFI 保存指针。
        if unsafe { portshunt_route_v4(target, alias.as_mut_ptr(), alias.len() as u32) } != 0 {
            return Err("找不到默认网络，请连接 Wi-Fi 或有线网络后重试".into());
        }
        interface_name(&alias)
    }

    pub(in crate::tun) fn default_route() -> Result<String, String> {
        let mut alias = [0u16; 257];
        // SAFETY: 与 route 相同，译码前先确认 IP Helper 查到了有效的活动缺省路由。
        if unsafe { portshunt_default_v4(alias.as_mut_ptr(), alias.len() as u32) } != 0 {
            return Err("无法检查默认网络".into());
        }
        interface_name(&alias)
    }

    pub(in crate::tun) struct Launcher {
        worker: JoinHandle<()>,
        reservation: Reservation,
    }

    impl Launcher {
        pub(in crate::tun) fn connected(&self) {
            self.reservation.release();
        }
        pub(in crate::tun) fn try_wait(&mut self) -> std::io::Result<Option<()>> {
            // 与其他平台的 Child::try_wait 共用轮询和超时；不在这里等待 UAC 或进程退出。
            Ok(self.worker.is_finished().then_some(()))
        }
    }

    pub(in crate::tun) fn launcher(
        listener: &TcpListener,
        nonce: &str,
    ) -> Result<Launcher, String> {
        let port = listener
            .local_addr()
            .map_err(|_| "无法读取授权通道")?
            .port();
        let args = arguments(port, nonce)?;
        let reservation = Reservation::new(listener)?;
        let guard = reservation.clone();
        let worker = Builder::new()
            .name("tun-uac".into())
            .spawn(move || {
                // SAFETY: 参数是以 NUL 结尾的 UTF-16，ShellExecuteExW 在本次调用中同步读取。
                let raw = unsafe { portshunt_authorize_tun(args.as_ptr()) };
                if raw.is_null() || raw == INVALID_HANDLE_VALUE {
                    return;
                }
                // SAFETY: SEE_MASK_NOCLOSEPROCESS 返回调用者拥有的句柄，只在这里接管一次。
                // 用独立线程阻塞等待系统事件，无需运行 PowerShell 或按固定间隔唤醒应用。
                let process = unsafe { OwnedHandle::from_raw_handle(raw) };
                unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) };
                drop(guard);
            })
            .map_err(|_| "无法打开管理员授权窗口")?;
        Ok(Launcher {
            worker,
            reservation,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_preserve_both_network_halves() {
        assert_eq!(
            ipv4_bytes("192.0.2.12").unwrap().to_ne_bytes(),
            [192, 0, 2, 12]
        );
        assert_eq!(
            ipv4_bytes("100.64.0.12").unwrap().to_ne_bytes(),
            [100, 64, 0, 12]
        );
        assert!(ipv4_bytes("default").is_err());
        assert!(ipv4_bytes("::1").is_err());
    }

    #[test]
    fn adapter_names_are_exact_utf16() {
        let name = "以太网 2 🖥";
        let alias = name.encode_utf16().chain([0, 99]).collect::<Vec<_>>();
        assert_eq!(interface_name(&alias).unwrap(), name);
        for invalid in [
            &[0u16][..],
            &[65],
            &[0xd800, 0],
            &[32, 65, 0],
            &[65, 10, 66, 0],
        ] {
            assert!(interface_name(invalid).is_err());
        }
    }

    #[test]
    fn authorization_accepts_only_local_session_arguments() {
        let nonce = "00112233445566778899aabbccddeeff";
        let args = arguments(44000, nonce).unwrap();
        assert_eq!(
            String::from_utf16(&args).unwrap(),
            format!("--tun-session 44000 {nonce}\0")
        );
        assert!(arguments(1023, nonce).is_err());
        assert!(arguments(44000, &nonce[1..]).is_err());
        assert!(arguments(44000, &nonce.replace('a', " ")).is_err());
        assert!(arguments(44000, &nonce.replace('f', "\0")).is_err());
    }

    #[test]
    fn authorization_reserves_the_port_until_attached_or_worker_exit() {
        for connected in [false, true] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let address = listener.local_addr().unwrap();
            let parent = Reservation::new(&listener).unwrap();
            let worker = parent.clone();
            drop(listener);
            assert!(TcpListener::bind(address).is_err());
            if connected {
                parent.release();
                assert!(TcpListener::bind(address).is_ok());
            }
            drop(parent);
            if !connected {
                assert!(TcpListener::bind(address).is_err());
            }
            drop(worker);
            assert!(TcpListener::bind(address).is_ok());
        }
    }

    #[cfg(windows)]
    #[test]
    fn loopback_route_is_read_without_changing_it() {
        assert!(!native::route("127.0.0.1").unwrap().is_empty());
    }
}
