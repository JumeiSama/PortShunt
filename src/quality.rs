//! 只记录探测结果，绝不写入网址、端口、IP、订阅名、凭据或用户访问记录。
//! 端口可能被重新分配，按节点的持久 ID 隔离样本，避免另一条线路继承原出口的成绩。
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{BufReader, BufWriter, Write},
    path::PathBuf,
    time::Instant,
};

const DAY_MS: i64 = 86_400_000;
const MAX_NODES: usize = 8192;
// 每分钟探测一次的节点能保留全天样本。总量再限一次，避免数千个节点全部开启高频测速时无限扩张。
const PER_NODE: usize = 1440;
const MAX_SAMPLES: usize = 262_144;
const MAX_FILE: u64 = 16 * 1024 * 1024;

type Samples = VecDeque<(i64, Option<u32>)>;
type Records = HashMap<String, Samples>;

// 只保存用户主动选择的间隔，IP、变化提醒、端口信息从不进入该文件或配置备份。
// 和节点质量记录一起原子替换；从其他设备恢复订阅也不会意外开启后台访问。
#[derive(Deserialize)]
struct Stored {
    records: Records,
    #[serde(default)]
    watch_minutes: u16,
}
#[derive(Serialize)]
struct StoredRef<'a> {
    records: &'a Records,
    watch_minutes: u16,
}
pub fn valid_watch(minutes: u16) -> bool {
    matches!(minutes, 0 | 15 | 30 | 60 | 180)
}

#[derive(Default, Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub samples: u32,
    // 0 是确实全失败，None 是尚无观测，不能用 0 响应时间或 100% 成功率填空。
    pub success_rate: Option<f64>,
    pub mean_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub last_ms: Option<u64>,
    pub last_at: Option<i64>,
    pub streak: u32,
}

pub struct QualityBook {
    file: PathBuf,
    data: Records,
    watch_minutes: u16,
    count: usize,
    dirty: bool,
    last: Instant,
    pub error: Option<String>,
}

impl QualityBook {
    pub fn open(file: PathBuf) -> Self {
        let mut book = Self {
            file,
            data: HashMap::new(),
            watch_minutes: 0,
            count: 0,
            dirty: false,
            last: Instant::now(),
            error: None,
        };
        match fs::File::open(&book.file) {
            Ok(f) if f.metadata().is_ok_and(|m| m.len() <= MAX_FILE) => {
                if let Ok(data) = serde_json::from_reader::<_, Stored>(BufReader::new(f)) {
                    book.data = data.records;
                    if valid_watch(data.watch_minutes) {
                        book.watch_minutes = data.watch_minutes;
                    }
                    // 没有新测速时也应同步首次加载时被裁掉的样本。否则所有样本都过期的文件
                    // 会一直保留在磁盘，定时器看到内存里已空就永远不会触发清理。
                    let previous = book.data.values().map(VecDeque::len).sum::<usize>();
                    let nodes = book.data.len();
                    book.prune(chrono::Utc::now().timestamp_millis());
                    book.dirty = previous != book.count
                        || nodes != book.data.len()
                        || data.watch_minutes != book.watch_minutes;
                } else {
                    book.error = Some("无法读取节点质量历史，将从新样本开始记录".into());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => book.error = Some("节点质量历史无法读取或超出限制".into()),
        }
        book
    }

    fn prune(&mut self, now: i64) {
        let mut count = 0;
        let mut nodes = 0;
        self.data.retain(|id, series| {
            if id.is_empty() || id.len() > 128 || nodes >= MAX_NODES {
                return false;
            }
            // 用户调过系统时钟时，丢弃来自“未来”的样本。加载的文件也必须遵守同样的上限。
            let mut prior = now - DAY_MS;
            series.retain(|(at, _)| {
                if *at < prior || *at > now {
                    return false;
                }
                prior = *at;
                true
            });
            while series.len() > PER_NODE {
                series.pop_front();
            }
            if series.is_empty() {
                return false;
            }
            nodes += 1;
            count += series.len();
            true
        });
        self.count = count;
        if self.count >= MAX_SAMPLES || self.data.len() >= MAX_NODES {
            // 按时间淘汰；不能让导入顺序靠后的活跃节点在达到总上限后永远没有样本。
            if self.count >= MAX_SAMPLES {
                let mut times = self
                    .data
                    .values()
                    .flatten()
                    .map(|p| p.0)
                    .collect::<Vec<_>>();
                let trim = self.count - MAX_SAMPLES * 7 / 8;
                let cutoff = *times.select_nth_unstable(trim - 1).1;
                let mut equal = trim - times.iter().filter(|&&t| t < cutoff).count();
                self.data.retain(|_, series| {
                    while let Some(&(at, _)) = series.front() {
                        if at > cutoff || (at == cutoff && equal == 0) {
                            break;
                        }
                        if at == cutoff {
                            equal -= 1;
                        }
                        series.pop_front();
                        self.count -= 1;
                    }
                    !series.is_empty()
                });
            }
            if self.data.len() >= MAX_NODES {
                let mut keys = self
                    .data
                    .iter()
                    .map(|(k, v)| (v.back().unwrap().0, k.clone()))
                    .collect::<Vec<_>>();
                keys.sort_unstable();
                for (_, id) in keys.into_iter().take(MAX_NODES / 8) {
                    self.count -= self.data.remove(&id).unwrap().len();
                }
            }
        }
    }

    pub fn record(&mut self, id: &str, delay_ms: Option<u64>) {
        self.record_at(id, delay_ms, chrono::Utc::now().timestamp_millis());
    }
    fn record_at(&mut self, id: &str, delay_ms: Option<u64>, now: i64) {
        if id.is_empty() || id.len() > 128 || delay_ms.is_some_and(|v| v > u32::MAX as u64) {
            return;
        }
        if self.count >= MAX_SAMPLES
            || (self.data.len() >= MAX_NODES && !self.data.contains_key(id))
        {
            self.prune(now);
        }
        let series = self.data.entry(id.to_owned()).or_default();
        while series.back().is_some_and(|p| p.0 > now) {
            series.pop_back();
            self.count -= 1;
        }
        while series.len() >= PER_NODE || series.front().is_some_and(|p| p.0 < now - DAY_MS) {
            series.pop_front();
            self.count -= 1;
        }
        series.push_back((now, delay_ms.map(|v| v as u32)));
        self.count += 1;
        self.dirty = true;
    }

    pub fn summary(&self, id: &str) -> Summary {
        self.summary_at(id, chrono::Utc::now().timestamp_millis())
    }
    fn summary_at(&self, id: &str, now: i64) -> Summary {
        let mut result = Summary::default();
        let (mut ok, mut sum, mut pairs, mut variation) = (0u32, 0u64, 0u32, 0u64);
        let mut previous = None;
        for &(at, delay) in self.data.get(id).into_iter().flatten() {
            if !(now - DAY_MS..=now).contains(&at) {
                continue;
            }
            result.samples += 1;
            result.last_at = Some(at);
            result.last_ms = delay.map(u64::from);
            if let Some(ms) = delay {
                ok += 1;
                sum += u64::from(ms);
                result.streak = 0;
                if let Some(prior) = previous {
                    variation += u64::from(ms.abs_diff(prior));
                    pairs += 1;
                }
            } else {
                result.streak += 1;
            }
            // 一次超时没有延迟，不能拿 0 或超时阈值计算抖动，也不跨过这次断点。
            previous = delay;
        }
        result.success_rate =
            (result.samples > 0).then(|| f64::from(ok) / f64::from(result.samples));
        result.mean_ms = (ok > 0).then(|| sum as f64 / f64::from(ok));
        result.jitter_ms = (pairs > 0).then(|| variation as f64 / f64::from(pairs));
        result
    }

    pub fn watch_minutes(&self) -> u16 {
        self.watch_minutes
    }
    pub fn set_watch(&mut self, minutes: u16) -> Result<(), String> {
        if !valid_watch(minutes) {
            return Err("监控间隔无效".into());
        }
        let previous = self.watch_minutes;
        self.watch_minutes = minutes;
        self.dirty = true;
        if let Err(e) = self.flush() {
            // 写入失败时不能悄悄启动用户以为未开启的后台访问。关闭操作本次运行仍立即生效。
            if minutes != 0 {
                self.watch_minutes = previous;
            }
            return Err(e);
        }
        Ok(())
    }
    pub fn clear(&mut self) {
        self.data.clear();
        self.count = 0;
        self.dirty = true;
    }

    pub fn forget(&mut self, id: &str) {
        if let Some(removed) = self.data.remove(id) {
            self.count -= removed.len();
            self.dirty = true;
        }
    }

    pub fn due(&self) -> bool {
        (self.dirty && self.last.elapsed().as_secs() >= 30)
            || (self.count > 0 && self.last.elapsed().as_secs() >= 600)
    }

    pub fn flush(&mut self) -> Result<(), String> {
        // 即使停用测速也定期移除 24 小时前的记录，不能只在下一次测速时才清掉过期样本。
        self.last = Instant::now();
        let before = self.count;
        self.prune(chrono::Utc::now().timestamp_millis());
        self.dirty |= self.count != before;
        if !self.dirty {
            return Ok(());
        }
        let temp = self.file.with_extension(crate::state::new_id() + ".tmp");
        let save = || -> std::io::Result<()> {
            if let Some(parent) = self.file.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut opts = fs::OpenOptions::new();
            opts.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut out = BufWriter::new(opts.open(&temp)?);
            serde_json::to_writer(
                &mut out,
                &StoredRef {
                    records: &self.data,
                    watch_minutes: self.watch_minutes,
                },
            )?;
            out.flush()?;
            out.get_ref().sync_all()?;
            drop(out);
            fs::rename(&temp, &self.file)
        };
        if save().is_err() {
            let _ = fs::remove_file(temp);
            let message = "节点质量历史无法保存，请检查磁盘空间和目录权限".to_string();
            self.error = Some(message.clone());
            return Err(message);
        }
        self.dirty = false;
        self.error = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp() -> PathBuf {
        std::env::temp_dir().join(crate::state::new_id() + ".quality.json")
    }
    #[test]
    fn window_and_jitter_exclude_gaps_unknown_and_future() {
        let mut b = QualityBook::open(temp());
        let now = 2 * DAY_MS;
        assert_eq!(b.summary_at("a", now), Summary::default());
        for (i, delay) in [Some(20), Some(30), None, Some(200), None, None]
            .into_iter()
            .enumerate()
        {
            b.record_at("a", delay, now - 6 + i as i64);
        }
        let s = b.summary_at("a", now);
        assert_eq!(s.samples, 6);
        assert_eq!(s.jitter_ms, Some(10.0));
        assert_eq!(s.success_rate, Some(0.5));
        assert_eq!(s.mean_ms, Some(250.0 / 3.0));
        assert_eq!(s.streak, 2);
        assert_eq!(s.last_ms, None);
        assert_eq!(b.summary_at("a", now + DAY_MS - 2).success_rate, Some(0.0));
        assert_eq!(b.summary_at("a", now + DAY_MS), Summary::default());
        assert_eq!(b.summary_at("a", now - 7), Summary::default());
        b.record_at("a", Some(25), now - 10);
        assert_eq!(b.summary_at("a", now).samples, 1);
        assert_eq!(b.count, 1);
    }
    #[test]
    fn bounded_ledger_persists_clears_and_forgets() {
        let file = temp();
        let mut b = QualityBook::open(file.clone());
        assert_eq!(b.watch_minutes(), 0);
        assert!(b.set_watch(1).is_err());
        b.set_watch(30).unwrap();
        assert_eq!(QualityBook::open(file.clone()).watch_minutes(), 30);
        for _ in 0..PER_NODE + 20 {
            b.record("a", Some(33));
        }
        b.record("b", None);
        assert_eq!(b.count, PER_NODE + 1);
        b.flush().unwrap();
        let mut b = QualityBook::open(file.clone());
        assert_eq!(b.summary("a").samples, PER_NODE as u32);
        assert_eq!(b.summary("b").streak, 1);
        b.forget("a");
        assert_eq!(b.count, 1);
        b.clear();
        b.flush().unwrap();
        assert_eq!(QualityBook::open(file.clone()).count, 0);
        fs::remove_file(&file).unwrap();
    }
    #[test]
    fn opening_an_expired_file_schedules_cleanup_without_new_probes() {
        let file = temp();
        fs::write(
            &file,
            r#"{"records":{"old-id":[[1,12]]},"watch_minutes":60}"#,
        )
        .unwrap();
        let mut book = QualityBook::open(file.clone());
        assert_eq!(book.count, 0);
        assert!(book.dirty);
        book.flush().unwrap();
        assert!(!fs::read_to_string(&file).unwrap().contains("old-id"));
        let reopened = QualityBook::open(file.clone());
        assert!(!reopened.dirty);
        assert_eq!(reopened.watch_minutes(), 60);
        fs::remove_file(file).unwrap();
    }
    #[test]
    fn global_budget_evicts_oldest_even_on_equal_ticks() {
        let mut b = QualityBook::open(temp());
        let now = DAY_MS * 2;
        for i in 0..MAX_SAMPLES + 1 {
            b.record_at(&(i / PER_NODE).to_string(), Some(33), now);
        }
        assert!(b.count < MAX_SAMPLES);
        assert_eq!(b.count, b.data.values().map(|v| v.len()).sum::<usize>());
        assert_eq!(
            b.data[&(MAX_SAMPLES / PER_NODE).to_string()]
                .back()
                .unwrap()
                .1,
            Some(33)
        );
    }
}
