//! 历史按本地日历日期切分。只允许写入聚合标签和字节数，避免从监控快照序列化目标地址、进程路径或连接 ID。
use chrono::{Datelike, Duration, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::PathBuf,
    time::Instant,
};

#[derive(Default, Serialize, Deserialize)]
pub struct Totals {
    pub upload: u64,
    pub download: u64,
    pub apps: HashMap<String, u64>,
    pub nodes: HashMap<String, u64>,
    pub subscriptions: HashMap<String, u64>,
    pub ports: HashMap<String, u64>,
}
pub fn add(map: &mut HashMap<String, u64>, name: &str, n: u64) {
    if n == 0 {
        return;
    }
    // 极端情况下仍保证文件有界，多余的标签并入“其他”，总量不变。
    let label = if map.len() >= 2048 && !map.contains_key(name) {
        "其他"
    } else {
        name
    };
    let v = map.entry(label.to_owned()).or_default();
    *v = v.saturating_add(n);
}
impl Totals {
    pub fn merge(&mut self, other: &Self) {
        self.upload = self.upload.saturating_add(other.upload);
        self.download = self.download.saturating_add(other.download);
        for (target, source) in [
            (&mut self.apps, &other.apps),
            (&mut self.nodes, &other.nodes),
            (&mut self.subscriptions, &other.subscriptions),
            (&mut self.ports, &other.ports),
        ] {
            for (name, n) in source {
                add(target, name, *n);
            }
        }
    }
}
#[derive(Default, Serialize, Deserialize)]
struct Ledger {
    paused: bool,
    days: BTreeMap<NaiveDate, [Totals; 2]>,
}
pub struct History {
    file: PathBuf,
    data: Ledger,
    dirty: bool,
    last: Instant,
    error: Option<String>,
}
impl History {
    pub fn open(file: PathBuf) -> Self {
        let mut result = Self {
            file,
            data: Ledger::default(),
            dirty: false,
            last: Instant::now(),
            error: None,
        };
        match fs::read(&result.file) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(data) => result.data = data,
                Err(_) => {
                    result.error =
                        Some("历史文件无法解析，已暂停记录。清空历史后可重新开始。".into())
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => result.error = Some("无法读取历史文件，已暂停记录。请检查目录权限。".into()),
        }
        if result.error.is_some() {
            result.data.paused = true;
        }
        result.prune(Local::now().date_naive());
        result
    }
    fn prune(&mut self, today: NaiveDate) {
        let before = self.data.days.len();
        // 保留 31 个自然日，足以覆盖整个本月与跨月的本周。
        self.data
            .days
            .retain(|d, _| *d >= today - Duration::days(30) && *d <= today);
        self.dirty |= self.data.days.len() != before;
    }
    pub fn record(&mut self, system: bool, delta: Totals) {
        if self.data.paused || (delta.upload == 0 && delta.download == 0) {
            return;
        }
        let date = Local::now().date_naive();
        if !self.data.days.contains_key(&date) {
            self.prune(date);
        }
        self.data.days.entry(date).or_default()[system as usize].merge(&delta);
        self.dirty = true;
    }
    pub fn due(&self) -> bool {
        self.dirty && self.last.elapsed().as_secs() >= 30
    }
    pub fn flush(&mut self) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        self.last = Instant::now();
        let tmp = self.file.with_extension("json.tmp");
        // 与设置文件分开写。同一把锁串行清空和后台保存，先写临时文件再原子替换。
        let save = || -> std::io::Result<()> {
            fs::create_dir_all(self.file.parent().unwrap())?;
            let mut opts = fs::OpenOptions::new();
            opts.create(true).truncate(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = opts.open(&tmp)?;
            serde_json::to_writer(&mut f, &self.data)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, &self.file)
        };
        if save().is_err() {
            let _ = fs::remove_file(tmp);
            let err = "历史流量保存失败，请检查磁盘空间和目录权限".to_string();
            self.error = Some(err.clone());
            return Err(err);
        }
        self.error = None;
        self.dirty = false;
        Ok(())
    }
    pub fn query(
        &mut self,
        action: &str,
        period: &str,
        scope: &str,
        today: NaiveDate,
    ) -> Result<Value, String> {
        let first = match period {
            "today" => today,
            "week" => today - Duration::days(today.weekday().num_days_from_monday() as i64),
            "month" => today.with_day(1).unwrap(),
            _ => return Err("未知时间范围".into()),
        };
        let indices: &[usize] = match scope {
            "all" => &[0, 1],
            "ports" => &[0],
            "system" => &[1],
            _ => return Err("未知入口".into()),
        };
        self.prune(today);
        match action {
            "list" => (),
            "clear" | "pause" | "resume" => {
                if action == "resume" && self.error.is_some() && !self.dirty {
                    return Err("请先清空无法读取的历史文件".into());
                }
                let old = self.data.paused;
                let saved = if action == "clear" {
                    Some(std::mem::take(&mut self.data.days))
                } else {
                    self.data.paused = action == "pause";
                    None
                };
                let was_dirty = self.dirty;
                self.dirty = true;
                if let Err(e) = self.flush() {
                    self.data.paused = old;
                    if let Some(days) = saved {
                        self.data.days = days;
                    }
                    self.dirty = was_dirty;
                    return Err(e);
                }
            }
            _ => return Err("未知历史操作".into()),
        }
        let mut sum = Totals::default();
        let mut days = Vec::new();
        for date in first.iter_days().take_while(|d| *d <= today) {
            let (mut up, mut down) = (0u64, 0u64);
            if let Some(row) = self.data.days.get(&date) {
                for &index in indices {
                    let item = &row[index];
                    sum.merge(item);
                    up = up.saturating_add(item.upload);
                    down = down.saturating_add(item.download);
                }
            }
            days.push(json!({"date":date.to_string(),"upload":up,"download":down}));
        }
        Ok(json!({"totals":sum,"days":days,"paused":self.data.paused,"error":self.error}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn persists_without_recount_and_respects_pause_and_clear() {
        let file = std::env::temp_dir().join(crate::state::new_id() + ".json");
        let today = Local::now().date_naive();
        let delta = || Totals {
            upload: 12,
            download: 28,
            apps: HashMap::from([("Mail".into(), 40)]),
            ..Default::default()
        };
        let mut h = History::open(file.clone());
        h.record(false, delta());
        h.record(true, delta());
        h.query("pause", "today", "all", today).unwrap();
        let mut h = History::open(file.clone());
        h.record(false, delta());
        assert_eq!(
            h.query("list", "today", "all", today).unwrap()["totals"]["apps"]["Mail"],
            80
        );
        assert_eq!(
            h.query("list", "week", "system", today).unwrap()["totals"]["download"],
            28
        );
        h.query("clear", "month", "ports", today).unwrap();
        assert!(History::open(file.clone()).data.days.is_empty());
        h.query("resume", "today", "all", today).unwrap();
        h.record(false, delta());
        assert_eq!(
            h.query("list", "today", "ports", today).unwrap()["totals"]["upload"],
            12
        );
        let _ = fs::remove_file(file);
    }
    #[test]
    fn monday_week_can_cross_month_and_year() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        let mut h = History::open(std::env::temp_dir().join(crate::state::new_id()));
        for n in [0, 1, 4, 5, 31] {
            h.data.days.entry(today - Duration::days(n)).or_default()[1].upload = 10;
        }
        assert_eq!(
            h.query("list", "week", "all", today).unwrap()["totals"]["upload"],
            30
        );
        assert_eq!(
            h.query("list", "month", "all", today).unwrap()["totals"]["upload"],
            10
        );
        assert_eq!(h.data.days.len(), 4);
    }
}
