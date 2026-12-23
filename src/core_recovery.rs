//! 系统代理与 TUN 共用普通权限的规则内核。这里的自检只访问回环地址，
//! 不请求第三方网址，也不会因为某个上游节点超时就替用户切换线路。
use super::*;
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, io::Write, net::TcpStream, time::SystemTime};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RestartScope {
    System,
    Ports,
}

#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecoveryStatus {
    warning: Option<String>,
    last_recovery: Option<String>,
    upstream: Option<String>,
}

// 仅对当前运行实例统计最近一分钟的上游拨号失败。测速实例、退出前的旧内核、
// 系统直连和应用访问本地关闭的端口均不应把工作中的系统代理标记为异常。
#[derive(Default)]
pub(crate) struct Upstream {
    attempts: VecDeque<(Instant, String, u16)>,
    interrupted: VecDeque<Instant>,
    // 仅保存本地端口、时间和结果，避免连接日志滚动后丢失最近诊断，也不保存目标。
    results: HashMap<u16, (Instant, bool, String, Option<String>)>,
}
impl Upstream {
    pub(crate) fn ports(&self) -> HashMap<u16, Value> {
        self.results
            .iter()
            .filter(|(_, v)| v.0.elapsed() < Duration::from_secs(600))
            .map(|(p, v)| {
                (
                    *p,
                    json!({"ok":v.1,"time":v.2,"failure":v.3,"age":v.0.elapsed().as_secs()}),
                )
            })
            .collect()
    }
    pub(crate) fn forget(&mut self, ports: &std::collections::HashSet<u16>) {
        self.results.retain(|p, _| !ports.contains(p));
    }
    pub(crate) fn observe(&mut self, line: &str, now: Instant) {
        // mihomo 成功行使用 using，拨号失败使用 dial。只读内核产生的出口标签。
        let ok = !line.contains("[TCP] dial ");
        let prefix = if ok { " using ps-" } else { "[TCP] dial ps-" };
        if let Some((_, tail)) = line.rsplit_once(prefix)
            && let Ok(port) = tail
                .trim_end_matches('"')
                .split_whitespace()
                .next()
                .unwrap_or("")
                .parse::<u16>()
        {
            let time = chrono::Local::now().format("%H:%M:%S").to_string();
            let failure = if ok {
                self.results.get(&port).and_then(|v| v.3.clone())
            } else {
                Some(time.clone())
            };
            self.results.insert(port, (now, ok, time, failure));
            return;
        }
        let Some((_, rest)) = line.split_once("[TCP] dial sys-") else {
            return;
        };
        let Some((_, error)) = rest.split_once(" error: ") else {
            return;
        };
        if [
            "connection reset",
            "connection refused",
            "unexpected EOF",
            "broken pipe",
        ]
        .iter()
        .any(|msg| error.contains(msg))
            || error.trim_end_matches('"').ends_with("EOF")
        {
            if self.interrupted.len() >= 64 {
                self.interrupted.pop_front();
            }
            self.interrupted.push_back(now);
        }
        let Some((address, detail)) = error.split_once(" connect error: ") else {
            return;
        };
        if !detail.contains("dial tcp ") || !detail.contains("timeout") {
            return;
        }
        let Some((host, port)) = address.rsplit_once(':') else {
            return;
        };
        let Ok(port) = port.parse::<u16>() else {
            return;
        };
        if host.len() > 253 || host.is_empty() {
            return;
        }
        if self.attempts.len() >= 64 {
            self.attempts.pop_front();
        }
        self.attempts
            .push_back((now, host.to_ascii_lowercase(), port));
    }
    fn summary(&self, now: Instant) -> Option<String> {
        let resets = self
            .interrupted
            .iter()
            .filter(|t| now.duration_since(**t) < Duration::from_secs(60))
            .count();
        if resets >= 2 {
            return Some(format!(
                "近 1 分钟上游连接中断或被拒绝 {resets} 次，请检查对应线路。"
            ));
        }
        let (_, host, port) = self.attempts.back()?;
        let mut count = 0;
        let mut shared = false;
        for (at, h, p) in self.attempts.iter().rev() {
            if now.duration_since(*at) >= Duration::from_secs(60) {
                break;
            }
            if h == host {
                count += 1;
                shared |= p != port;
            }
        }
        if count < 2 {
            return None;
        }
        let what = if shared {
            "同一上游的多个端口"
        } else {
            "上游节点"
        };
        Some(format!(
            "近 1 分钟{what}连接超时 {count} 次。可测试其他服务器或检查当前网络。"
        ))
    }
}

// 只协商 SOCKS5 的认证方式，不发送 CONNECT 目的地址。单纯 TCP connect 成功只说明
// 内核队列还有空间，接收任务停摆时也会成功。读写均有上限，避免自检本身阻塞恢复。
pub(crate) fn handshake(port: u16) -> bool {
    check_method(port, 0)
}
// 普通入口仍须接受无认证的本机握手，临时测速入口必须选择用户名/口令认证。
pub(super) fn check_method(port: u16, method: u8) -> bool {
    let wait = Duration::from_millis(850);
    let Ok(mut stream) = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), wait) else {
        return false;
    };
    let mut answer = [0; 2];
    stream
        .set_write_timeout(Some(wait))
        .and_then(|_| stream.set_read_timeout(Some(wait)))
        .and_then(|_| stream.write_all(&[5, 1, method]))
        .and_then(|_| stream.read_exact(&mut answer))
        .is_ok()
        && answer == [5, method]
}

#[derive(Default)]
struct Watch {
    relay: Option<u16>,
    engine: Option<u16>,
    checked: Option<Instant>,
    probed: Option<Instant>,
    attempted: VecDeque<Instant>,
    failures: u8,
    tun_failures: u8,
    wake: Option<Instant>,
    candidate: Option<String>,
}

impl Watch {
    // 仅测量两次定时器回调间的等待，排除授权弹窗、路由表查询和重启本身耗费的时间。
    // 部分平台的 Instant 在休眠时暂停，墙上时钟回拨则忽略本次间隔。
    fn timer(&mut self, elapsed: Duration, now: Instant) {
        if elapsed >= Duration::from_secs(30) {
            self.wake = Some(now);
            self.checked = None;
        }
    }

    fn allow_restart(&mut self, now: Instant) -> bool {
        while self
            .attempted
            .front()
            .is_some_and(|at| now.duration_since(*at) >= Duration::from_secs(60))
        {
            self.attempted.pop_front();
        }
        if self.attempted.len() >= 3
            || self
                .attempted
                .back()
                .is_some_and(|at| now.duration_since(*at) < Duration::from_secs(6))
        {
            return false;
        }
        self.attempted.push_back(now);
        true
    }

    // 唤醒时物理默认路由可能先指向临时网卡。必须连续两次得到同一结果才改绑定。
    fn stable_uplink(&mut self, current: &str, observed: Option<&str>) -> Option<String> {
        let next = observed.filter(|s| *s != current).map(str::to_owned);
        let stable = self.candidate == next;
        self.candidate = next.clone();
        if stable { next } else { None }
    }
}

impl CoreManager {
    pub(crate) fn recovery_status(&self) -> RecoveryStatus {
        let mut status = self.recovery.lock().unwrap().clone();
        if let Some(run) = self.system_run.lock().unwrap().as_ref() {
            status.upstream = run
                .engine
                .children
                .iter()
                .find_map(|c| c.upstream.lock().unwrap().summary(Instant::now()));
        } else {
            status = RecoveryStatus::default();
        }
        status
    }

    fn recovery_warning(&self, message: String) {
        let mut status = self.recovery.lock().unwrap();
        if status.warning.as_ref() != Some(&message) {
            self.store.log(format!("[内核] {message}"));
            status.warning = Some(message);
        }
    }

    fn recovered(&self, reason: &str) {
        let mut status = self.recovery.lock().unwrap();
        status.warning = None;
        status.last_recovery = Some(format!(
            "{} · {reason}",
            chrono::Local::now().format("%H:%M:%S")
        ));
        self.store.log(format!("[内核] {reason}，系统入口握手通过"));
    }

    /// 手动重启与定时恢复共用生命周期锁。锁内再次检查目标，避免托盘里过期的菜单
    /// 将刚被用户关闭的系统代理、TUN 或固定端口重新打开。
    pub(crate) fn restart_cores(self: &Arc<Self>, scope: RestartScope) -> Result<(), String> {
        let _guard = self.lifecycle.lock().unwrap();
        if matches!(scope, RestartScope::Ports) {
            if !self.store.data.read().unwrap().running {
                return Err("多端口代理尚未运行".into());
            }
            return self
                .start_locked()
                .inspect_err(|e| self.store.log(format!("[多端口] 重启失败：{e}")));
        }
        if self.system_run.lock().unwrap().is_none() {
            return Err("请先开启系统代理或 TUN".into());
        }
        let adapter = self
            .tun
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| (s.device.clone(), s.options.clone()));
        let uplink = adapter
            .map(|(device, opts)| {
                crate::tun::active_uplink(&device).and_then(|v| opts.choose_uplink(v))
            })
            .transpose()?;
        self.refresh_system_locked(uplink, "手动重启完成")
            .inspect_err(|e| self.store.log(format!("[内核] 手动重启失败：{e}")))?;
        // 手动操作也只恢复原网络的本机代理，不抢占已被另一程序更新的地址。
        if self.has_system_proxy() {
            let mut controller = self.system.lock().unwrap();
            controller
                .guard()
                .map_err(|e| format!("内核已重启，系统代理恢复失败：{e}"))?;
            if let Some(message) = controller.status().message {
                return Err(format!("内核已重启，{message}"));
            }
        }
        Ok(())
    }

    fn refresh_system_locked(
        self: &Arc<Self>,
        new_uplink: Option<String>,
        reason: &str,
    ) -> Result<(), String> {
        let state = self.store.snapshot();
        let old = self.uplink.lock().unwrap().clone();
        let next = self.prepare_bound_system(&state, new_uplink.as_deref())?;
        // 准备阶段不改系统偏好，不碰原进程。TUN 切换失败时 install_system 会切回旧目标。
        self.install_system(&state, next)?;
        if old != new_uplink {
            *self.uplink.lock().unwrap() = new_uplink.clone();
            if let Some(session) = self.tun.lock().unwrap().as_mut()
                && let Some(name) = new_uplink
            {
                session.uplink = name;
                session.warning = None;
            }
            // 只有真正更换了物理网卡，原本绑定同一网卡的固定入口才需要重连。
            if state.running
                && let Err(e) = self.start_locked()
            {
                return Err(format!("系统出口已切换，固定端口重连失败：{e}"));
            }
        }
        let port = self
            .system_run
            .lock()
            .unwrap()
            .as_ref()
            .ok_or("系统入口已关闭")?
            .relay
            .port;
        if !handshake(port) {
            // 保持监听套接字不变，修复已退出或不再处理请求的转接任务。
            self.system_run
                .lock()
                .unwrap()
                .as_mut()
                .ok_or("系统入口已关闭")?
                .relay
                .listen();
            if !handshake(port) {
                return Err("本机代理入口未响应，请检查系统资源后重试".into());
            }
        }
        self.recovered(reason);
        Ok(())
    }

    pub async fn watch_system(self: Arc<Self>) {
        let mut watch = Watch::default();
        loop {
            let before = SystemTime::now();
            tokio::time::sleep(Duration::from_secs(2)).await;
            watch.timer(before.elapsed().unwrap_or_default(), Instant::now());
            let manager = self.clone();
            // 同步访问 WinINet、网卡助手和子进程只能放在工作线程。否则自检可能反过来
            // 卡住负责中继的 Tokio 线程。每轮完成后才调度下一轮，窗口隐藏时仍然工作。
            watch = tokio::task::spawn_blocking(move || {
                manager.watch_once(&mut watch);
                watch
            })
            .await
            .unwrap_or_default();
        }
    }

    fn watch_once(self: &Arc<Self>, watch: &mut Watch) {
        if let Ok(mut probes) = self.probes.try_lock()
            && probes
                .as_ref()
                .is_some_and(|run| run.last_used.elapsed() > Duration::from_secs(20))
        {
            probes.take();
        }
        let now = Instant::now();
        let due = watch
            .checked
            .is_none_or(|at| now.duration_since(at) >= Duration::from_secs(20))
            || watch.candidate.is_some()
            || watch.wake.is_some();
        // 读取路由表可能会启动系统工具。锁外完成并在提交前重新核对网卡身份。
        let route = if due {
            self.tun.try_lock().ok().and_then(|t| {
                t.as_ref()
                    .map(|s| (s.device.clone(), s.uplink.clone(), s.options.clone()))
            })
        } else {
            None
        }
        .map(|(device, previous, options)| {
            let observed =
                crate::tun::active_uplink(&device).and_then(|v| options.choose_uplink(v));
            (device, previous, observed)
        });
        let Ok(_guard) = self.lifecycle.try_lock() else {
            return;
        };
        if due {
            self.check_lan_locked();
        }
        let (port, engine, exited, stale) = {
            let running = self.system_run.lock().unwrap();
            let Some(run) = running.as_ref() else {
                *watch = Watch::default();
                *self.recovery.lock().unwrap() = RecoveryStatus::default();
                return;
            };
            let exited = run
                .engine
                .children
                .iter()
                .any(|child| !matches!(child.process.lock().unwrap().try_wait(), Ok(None)));
            if exited {
                run.relay.destination.store(0, Ordering::Release);
            }
            (
                run.relay.port,
                run.engine.port,
                exited,
                !run.engine.meter.snapshot().available,
            )
        };
        if watch.relay != Some(port) {
            watch.attempted.clear();
            watch.tun_failures = 0;
            watch.candidate = None;
            // 用户刚开启了新会话，无需为此前已经结束的睡眠重启新进程。
            watch.wake = None;
            watch.relay = Some(port);
        }
        if watch.engine != Some(engine) {
            watch.failures = 0;
            watch.engine = Some(engine);
            watch.checked = None;
        }
        let mut rebind = None;
        if !self.tun_active() {
            watch.candidate = None;
        }
        if let Some((device, previous, observed)) = route
            && let Some(session) = self.tun.lock().unwrap().as_mut()
            && session.device == device
            && session.uplink == previous
        {
            rebind = watch.stable_uplink(&previous, observed.as_deref().ok());
            let warning = observed.err().or_else(|| {
                watch
                    .candidate
                    .as_ref()
                    .map(|_| "物理网络已切换，正在确认新出口".to_string())
            });
            if session.warning != warning {
                self.store.log(format!(
                    "[TUN] {}",
                    warning.as_deref().unwrap_or("路由已恢复")
                ));
                session.warning = warning;
            }
        }
        let health = self.tun.lock().unwrap().as_mut().map(|s| s.switch(1));
        if let Some(Err(e)) = health {
            watch.tun_failures = watch.tun_failures.saturating_add(1);
            if watch.tun_failures < 2 {
                self.store.log(format!("[TUN] {e}，等待复检"));
                return;
            }
            self.store.log(format!("[TUN] {e}，正在恢复网络"));
            if let Err(reason) = self.stop_tun_locked(true) {
                self.store.log(format!("[TUN] {reason}"));
            }
            watch.tun_failures = 0;
            return;
        }
        watch.tun_failures = 0;
        // 高频本地探测和较慢的网卡、偏好检查独立计时，读数过期时提前复检。
        if !due
            && !exited
            && !stale
            && watch.failures == 0
            && watch.checked.is_some()
            && watch
                .probed
                .is_some_and(|at| at.elapsed() < Duration::from_secs(4))
        {
            return;
        }
        watch.probed = Some(now);
        if due {
            watch.checked = Some(now);
        }
        let (guard, wake_restart) = {
            let data = self.store.data.read().unwrap();
            let network = &data.settings.network;
            (network.guard, network.wake_restart.unwrap_or(true))
        };
        if guard && due && self.has_system_proxy() {
            match self.system.lock().unwrap().guard() {
                Ok(true) => self.store.log("[系统代理] 当前网络重置，已恢复代理"),
                Err(e) => self.store.log(format!("[系统代理] 守卫检查失败 {e}")),
                _ => (),
            }
        }
        // 电脑唤醒后，系统中残留的连接与解析缓存仍可能指向已经断开的物理网络。
        // 给网卡四秒稳定期。只重建已运行的规则内核，保留系统入口和用户选中的线路。
        let wake = watch
            .wake
            .is_some_and(|at| now.duration_since(at) >= Duration::from_secs(4));
        if wake {
            watch.wake = None;
        }
        let responded = !exited && handshake(port);
        watch.failures = if responded {
            0
        } else {
            watch.failures.saturating_add(1)
        };
        let reason = if exited {
            "内核退出后已重启"
        } else if watch.failures >= 2 {
            "入口连续未响应，已重启"
        } else if rebind.is_some() {
            "已重新绑定物理网卡"
        } else if wake && wake_restart && watch.candidate.is_none() {
            "唤醒后已重连"
        } else {
            if responded {
                self.recovery.lock().unwrap().warning = None;
            }
            return;
        };
        if !watch.allow_restart(now) {
            if !responded {
                self.recovery_warning("系统内核多次失去响应，已降低重试频率，可手动重启".into());
            }
            return;
        }
        let target = rebind.or_else(|| self.uplink.lock().unwrap().clone());
        match self.refresh_system_locked(target, reason) {
            Ok(()) => {
                watch.failures = 0;
                watch.wake = None;
                watch.candidate = None;
            }
            Err(e) => self.recovery_warning(format!("自动恢复失败：{e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_upstream_timeouts_are_separate_from_local_health() {
        let now = Instant::now();
        let mut samples = Upstream::default();
        let event = "[TCP] dial sys-123 (match Match/) 127.0.0.1:54321 --> sample.example:443 error: edge.example:1234 connect error: dial tcp 192.0.2.1:1234: i/o timeout";
        samples.observe(&event.replace("sys-123", "DIRECT"), now);
        samples.observe(&event.replace("i/o timeout", "connection refused"), now);
        samples.observe(event, now);
        assert!(samples.summary(now).is_none());
        samples.observe(&event.replace("1234", "2345"), now);
        let summary = samples.summary(now).unwrap();
        assert!(summary.contains("多个端口") && !summary.contains("example"));
        assert!(samples.summary(now + Duration::from_secs(61)).is_none());
    }

    #[test]
    fn sleep_threshold_route_stability_and_recovery_budget() {
        let mut watch = Watch::default();
        let now = Instant::now();
        watch.timer(Duration::from_secs(2), now);
        assert!(watch.wake.is_none());
        watch.timer(Duration::from_secs(31), now);
        assert_eq!(watch.wake, Some(now));
        assert!(watch.stable_uplink("en0", Some("en1")).is_none());
        assert!(watch.stable_uplink("en0", None).is_none());
        assert!(watch.stable_uplink("en0", Some("en2")).is_none());
        assert_eq!(
            watch.stable_uplink("en0", Some("en2")).as_deref(),
            Some("en2")
        );
        assert!(watch.stable_uplink("en0", Some("en0")).is_none());
        for (seconds, ok) in [
            (0, true),
            (2, false),
            (6, true),
            (12, true),
            (25, false),
            (61, true),
        ] {
            assert_eq!(watch.allow_restart(now + Duration::from_secs(seconds)), ok);
        }
    }

    // 在临时目录内只启动用户态规则引擎，测试时不写真实系统代理、不授权 TUN。
    // 依次模拟挂起的 accept、Mihomo 异常退出、休眠唤醒、配置校验失败及主动关闭。
    #[cfg(all(any(windows, target_os = "macos"), not(feature = "signed-helpers")))]
    #[test]
    fn real_relay_recovers_without_changing_the_public_port() {
        let dir = std::env::temp_dir().join(crate::state::new_id());
        let store = StateStore::from_file(dir.join("state.json"));
        store.data.write().unwrap().selection.mode = Mode::Direct;
        let manager = CoreManager::new(store.clone());
        let engine = manager.prepare_system(&store.snapshot()).unwrap();
        let relay = Relay::open(engine.port).unwrap();
        let port = relay.port;
        *manager.system_run.lock().unwrap() = Some(SystemRun { relay, engine });
        let mut watch = Watch::default();
        let current = || manager.system_endpoint().unwrap();
        let initial = current();
        manager.watch_once(&mut watch);
        assert!(handshake(port));
        {
            let mut active = manager.system_run.lock().unwrap();
            active.as_mut().unwrap().relay.task.take();
        }
        thread::sleep(Duration::from_millis(80));
        watch.checked = None;
        manager.watch_once(&mut watch);
        assert!(initial == current());
        manager.watch_once(&mut watch);
        assert!(initial != current() && handshake(port));
        let second = current();
        {
            let active = manager.system_run.lock().unwrap();
            terminate(&active.as_ref().unwrap().engine.children[0]);
        }
        watch.attempted.clear();
        manager.watch_once(&mut watch);
        assert!(second != current() && handshake(port));
        let third = current();
        watch.attempted.clear();
        let resume = |watch: &mut Watch| {
            watch.timer(
                Duration::from_secs(60),
                Instant::now() - Duration::from_secs(6),
            )
        };
        store.data.write().unwrap().settings.network.wake_restart = Some(false);
        resume(&mut watch);
        manager.watch_once(&mut watch);
        assert!(third == current());
        store.data.write().unwrap().settings.network.wake_restart = Some(true);
        resume(&mut watch);
        manager.watch_once(&mut watch);
        assert!(
            third != current(),
            "唤醒时内核未更换，临时测试实例日志：{:?}",
            store.logs()
        );
        assert!(handshake(port), "唤醒后入口未响应");
        let fourth = current();
        store.data.write().unwrap().selection.mode = Mode::Global;
        assert!(manager.restart_cores(RestartScope::System).is_err());
        assert!(fourth == current() && handshake(port));
        store.data.write().unwrap().selection.mode = Mode::Direct;
        manager.restart_cores(RestartScope::System).unwrap();
        assert!(fourth != current() && handshake(port));
        manager.system_run.lock().unwrap().take();
        resume(&mut watch);
        manager.watch_once(&mut watch);
        assert!(manager.system_binding().is_none());
        assert!(manager.restart_cores(RestartScope::System).is_err());
        assert!(manager.restart_cores(RestartScope::Ports).is_err());
        let _ = fs::remove_dir_all(dir);
    }
}
