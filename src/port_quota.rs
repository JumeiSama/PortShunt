//! 同一号码的 TCP 上下行、所有 UDP 会话共享同一个额度。只有在磁盘预留成功后
//! 才交付相应字节。异常退出可能少用最多一个预留块，不能通过杀进程反复超额。
use super::Cycle;
use chrono::{Datelike, Local};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Entry {
    period: u32,
    used: u64,
}

struct Book {
    current: Entry,
    reserved: u64,
    checked: Instant,
    unavailable: bool,
    closed: bool,
}

#[derive(Serialize)]
pub(super) struct Status {
    used: u64,
    limit: u64,
    pub(super) alert: Option<&'static str>,
}

pub(super) struct Meter {
    path: PathBuf,
    cycle: Cycle,
    limit: u64,
    book: Mutex<Book>,
}

impl Cycle {
    fn period(self) -> u32 {
        if self == Self::Manual {
            return 0;
        }
        let now = Local::now();
        let month = now.year() as u32 * 100 + now.month();
        match self {
            Self::Day => month * 100 + now.day(),
            Self::Month => month,
            Self::Manual => 0,
        }
    }
}

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

impl Meter {
    pub(super) fn open(path: PathBuf, limit: u64, cycle: Cycle) -> Arc<Self> {
        let period = cycle.period();
        let empty = Entry { period, used: 0 };
        // 文件存在但损坏时禁止转发，由用户显式重置。读取失败绝不能解释为新账单。
        let loaded = match fs::read(&path) {
            Ok(raw) => serde_json::from_slice::<Entry>(&raw).ok(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Some(empty),
            Err(_) => None,
        };
        let current = loaded.filter(|v| v.period == period).unwrap_or(empty);
        Arc::new(Self {
            path,
            limit,
            cycle,
            book: Mutex::new(Book {
                current,
                reserved: current.used,
                checked: Instant::now(),
                unavailable: loaded.is_none(),
                closed: false,
            }),
        })
    }

    fn refresh(&self, b: &mut Book) {
        // 本地日期每秒检查一次。控制长连接跨午夜的误差，同时避免为每个数据包查询时区。
        if self.cycle != Cycle::Manual && b.checked.elapsed() >= Duration::from_secs(1) {
            let period = self.cycle.period();
            if period != b.current.period {
                b.current = Entry { period, used: 0 };
                b.reserved = 0;
            }
            b.checked = Instant::now();
        }
    }

    pub(super) fn status(&self, warning: u8) -> Status {
        let mut b = self.book.lock().unwrap();
        self.refresh(&mut b);
        let used = b.current.used;
        let limit = self.limit;
        let alert = if b.unavailable {
            Some("storage")
        } else if used >= limit {
            Some("limit")
        } else if used.saturating_mul(100) >= limit.saturating_mul(warning as u64) {
            Some("warning")
        } else {
            None
        };
        Status { used, limit, alert }
    }

    fn persist(&self, entry: Entry) -> io::Result<()> {
        let dir = self.path.parent().ok_or_else(denied)?;
        fs::create_dir_all(dir)?;
        let tmp = dir.join(format!("{}.tmp", crate::state::new_id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let result = (|| {
            let mut f = options.open(&tmp)?;
            f.write_all(&serde_json::to_vec(&entry)?)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, &self.path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    // 只在越过预留块边界时写盘。整包 UDP 不足时丢弃，不截断一份合法数据报。
    fn charge(
        &self,
        b: &mut Book,
        bytes: usize,
        packet: bool,
        can_write: bool,
    ) -> Option<io::Result<usize>> {
        self.refresh(b);
        if b.closed || b.unavailable {
            return Some(Err(denied()));
        }
        let available = self.limit.saturating_sub(b.current.used);
        let count = available.min(bytes as u64);
        if count == 0 || (packet && count < bytes as u64) {
            return Some(Err(denied()));
        }
        let after = b.current.used + count;
        if after > b.reserved {
            if !can_write {
                return None;
            }
            // 每次最多提前预留 1 MiB。小配额按约 1% 分块，降低意外关机时的保守扣减。
            let block = (self.limit / 100).clamp(16 * 1024, 1024 * 1024);
            let ceiling = self.limit.min(b.current.used + block.max(count));
            if let Err(e) = self.persist(Entry {
                used: ceiling,
                ..b.current
            }) {
                b.unavailable = true;
                return Some(Err(e));
            }
            b.reserved = ceiling;
        }
        b.current.used = after;
        Some(Ok(count as usize))
    }

    pub(super) async fn claim(self: &Arc<Self>, bytes: usize, packet: bool) -> io::Result<usize> {
        if let Ok(mut b) = self.book.try_lock()
            && let Some(result) = self.charge(&mut b, bytes, packet, false)
        {
            return result;
        }
        // 慢磁盘或并发写入时移到阻塞线程，其他端口的 I/O 继续处理。
        let meter = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut b = meter.book.lock().unwrap();
            meter.charge(&mut b, bytes, packet, true).unwrap()
        })
        .await
        .map_err(io::Error::other)?
    }

    pub(super) fn reset(&self) -> Result<(), String> {
        let mut b = self.book.lock().unwrap();
        let empty = Entry {
            period: self.cycle.period(),
            used: 0,
        };
        self.persist(empty)
            .map_err(|_| "无法写入端口用量，请检查磁盘空间与权限")?;
        b.current = empty;
        b.reserved = 0;
        b.unavailable = false;
        Ok(())
    }

    fn settle(&self, b: &mut Book) -> Result<(), String> {
        if b.reserved != b.current.used && !b.unavailable {
            self.persist(b.current)
                .map_err(|_| "结算端口用量失败，下次启动将沿用预留值")?;
            b.reserved = b.current.used;
        }
        Ok(())
    }
    pub(super) fn flush(&self) -> Result<(), String> {
        let mut b = self.book.lock().unwrap();
        self.settle(&mut b)
    }
    pub(super) fn retire(&self) {
        let mut b = self.book.lock().unwrap();
        // 更换策略前禁止旧的异步任务再申请额度，防止覆盖新账单。
        b.closed = true;
        let _ = self.settle(&mut b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn concurrent_tcp_udp_checkpoint_restart_and_corruption_are_bounded() {
        let root = std::env::temp_dir().join(crate::state::new_id());
        let file = root.join("test.json");
        let meter = Meter::open(file.clone(), 100_000, Cycle::Day);
        assert_eq!(meter.claim(7_000, false).await.unwrap(), 7_000);
        assert_eq!(meter.status(7).alert, Some("warning"));
        assert!(
            Meter::open(file.clone(), 100_000, Cycle::Day)
                .status(90)
                .used
                >= 7000
        );
        meter.flush().unwrap();
        assert_eq!(
            Meter::open(file.clone(), 100_000, Cycle::Day)
                .status(7)
                .used,
            7000
        );
        let mut all = tokio::task::JoinSet::new();
        for i in 0..128 {
            let meter = meter.clone();
            all.spawn(async move {
                let n = meter.claim(1_777, i % 2 == 0).await.unwrap_or(0);
                assert!(i % 2 != 0 || n == 0 || n == 1777);
                n
            });
        }
        let mut total = 7000;
        while let Some(result) = all.join_next().await {
            total += result.unwrap();
        }
        assert_eq!(total, 100_000);
        assert_eq!(meter.status(90).alert, Some("limit"));
        assert!(meter.claim(1, false).await.is_err());
        assert!(
            Meter::open(file.clone(), 100_000, Cycle::Day)
                .claim(1, true)
                .await
                .is_err()
        );
        meter.reset().unwrap();
        assert_eq!(meter.status(1).used, 0);
        meter.retire();
        assert!(meter.claim(1, true).await.is_err());
        fs::write(&file, b"broken").unwrap();
        let bad = Meter::open(file.clone(), 100_000, Cycle::Day);
        assert_eq!(bad.status(90).alert, Some("storage"));
        assert!(bad.claim(1, false).await.is_err());
        bad.reset().unwrap();
        assert_eq!(bad.claim(100, true).await.unwrap(), 100);
        fs::write(&file, br#"{"period":20000101,"used":99999}"#).unwrap();
        assert_eq!(Meter::open(file, 100_000, Cycle::Day).status(90).used, 0);
        fs::remove_dir_all(root).unwrap();
    }
}
