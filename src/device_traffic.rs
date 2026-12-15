//! macOS 路由表接口提供 64 位字节数。按接口取差值，不把开机以来的流量记入本次运行。
use super::{Meter, Traffic};
use std::{collections::HashMap, ffi::CStr, mem::size_of, ptr, time::Instant};

type Snapshot = HashMap<u16, (u64, u64)>;
#[derive(Default)]
pub(super) struct Monitor {
    previous: Snapshot,
    total: Traffic,
    meter: Meter,
}
impl Monitor {
    fn record(&mut self, next: Snapshot, now: Instant) -> Traffic {
        for (index, &(sent, received)) in &next {
            if let Some(&(up, down)) = self.previous.get(index) {
                self.total.upload_total = self
                    .total
                    .upload_total
                    .saturating_add(sent.saturating_sub(up));
                self.total.download_total = self
                    .total
                    .download_total
                    .saturating_add(received.saturating_sub(down));
            }
        }
        self.previous = next;
        self.meter.record(self.total, now);
        self.meter.snapshot()
    }
    pub(super) fn read(&mut self) -> Option<Traffic> {
        let next = interfaces()?;
        (!next.is_empty()).then(|| self.record(next, Instant::now()))
    }
}

fn interfaces() -> Option<Snapshot> {
    let mut mib = [libc::CTL_NET, libc::PF_ROUTE, 0, 0, libc::NET_RT_IFLIST2, 0];
    let mut len = 0usize;
    // sysctl 返回变长结构；先询问大小。第二次读取若遇接口热插拔则丢弃本轮，保留旧基线。
    unsafe {
        if libc::sysctl(
            mib.as_mut_ptr(),
            6,
            ptr::null_mut(),
            &mut len,
            ptr::null_mut(),
            0,
        ) != 0
            || len > 4 * 1024 * 1024
        {
            return None;
        }
    }
    let mut buf = vec![0u8; len];
    unsafe {
        if libc::sysctl(
            mib.as_mut_ptr(),
            6,
            buf.as_mut_ptr().cast(),
            &mut len,
            ptr::null_mut(),
            0,
        ) != 0
        {
            return None;
        }
    }
    let mut bytes = buf.get(..len)?;
    let mut out = Snapshot::new();
    while bytes.len() >= 4 {
        let n = u16::from_ne_bytes([bytes[0], bytes[1]]) as usize;
        if n < 4 || n > bytes.len() {
            return None;
        }
        if bytes[3] as i32 == libc::RTM_IFINFO2 && n >= size_of::<libc::if_msghdr2>() {
            // 路由消息按字节排列，大小已检查，但起点未必按结构体对齐。
            let msg = unsafe { ptr::read_unaligned(bytes.as_ptr().cast::<libc::if_msghdr2>()) };
            let mut name = [0; libc::IF_NAMESIZE];
            let ok = unsafe { libc::if_indextoname(msg.ifm_index.into(), name.as_mut_ptr()) };
            if !ok.is_null() {
                let name = unsafe { CStr::from_ptr(name.as_ptr()) }.to_bytes();
                if name.starts_with(b"en")
                    && name.len() > 2
                    && name[2..].iter().all(u8::is_ascii_digit)
                {
                    out.insert(
                        msg.ifm_index,
                        (msg.ifm_data.ifi_obytes, msg.ifm_data.ifi_ibytes),
                    );
                }
            }
        }
        bytes = &bytes[n..];
    }
    Some(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_observation_switch_and_counter_reset_do_not_inflate_bytes() {
        let mut m = Monitor::default();
        let now = Instant::now();
        for (idx, bytes) in [
            (4, 8_000_000_000),
            (4, 8_300_000_000),
            (4, 2),
            (5, 9_000_000_000),
            (5, 9_020_000_000),
        ] {
            m.record(Snapshot::from([(idx, (0, bytes))]), now);
        }
        assert_eq!(m.total.download_total, 320_000_000);
    }
    #[test]
    #[ignore = "需要有物理网络接口的 Mac"]
    fn read_macos_network_counters() {
        assert!(!interfaces().unwrap().is_empty());
    }
}
