//! 系统代理使用独立内核。切换前先就绪新线路，再原子替换本机转发目标，
//! 因此不需要反复授权系统网络设置，也不会重启固定端口使用的进程。
use super::*;
use crate::{
    api::SystemRequest,
    profile::{Catalog, Mode},
};
use std::{net::TcpListener, sync::atomic::AtomicU16};

pub(super) struct SystemRun {
    relay: Relay,
    engine: SystemEngine,
}
pub(super) struct ProbeRun {
    revision: Vec<u8>,
    last_used: Instant,
    engine: SystemEngine,
}
struct Relay {
    port: u16,
    destination: Arc<AtomicU16>,
    // 转接到内核后，源端口已变成 PortShunt 自己的临时端口。只为活跃连接保留逆向映射。
    clients: Arc<Mutex<HashMap<u16, std::net::SocketAddr>>>,
    task: tauri::async_runtime::JoinHandle<()>,
}
impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Relay {
    fn open(port: u16) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let local = listener.local_addr().map_err(|e| e.to_string())?.port();
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let destination = Arc::new(AtomicU16::new(port));
        let target = destination.clone();
        let clients = Arc::new(Mutex::new(HashMap::new()));
        let pending = clients.clone();
        let task = tauri::async_runtime::spawn(async move {
            let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                return;
            };
            while let Ok((mut user, peer)) = listener.accept().await {
                let clients = pending.clone();
                let port = target.load(Ordering::Acquire);
                tokio::spawn(async move {
                    if let Ok(mut core) = tokio::net::TcpStream::connect(("127.0.0.1", port)).await
                    {
                        let source = core.local_addr().ok().map(|a| a.port());
                        if let Some(key) = source {
                            clients.lock().unwrap().insert(key, peer);
                        }
                        let _ = tokio::io::copy_bidirectional(&mut user, &mut core).await;
                        if let Some(key) = source {
                            clients.lock().unwrap().remove(&key);
                        }
                    }
                });
            }
        });
        Ok(Self {
            port: local,
            clients,
            destination,
            task,
        })
    }
}
pub(crate) struct SystemEngine {
    pub(crate) port: u16,
    channel: crate::traffic::Channel,
    meter: crate::traffic::Meter,
    dir: std::path::PathBuf,
    children: Vec<ManagedChild>,
}
impl Drop for SystemEngine {
    fn drop(&mut self) {
        for child in &self.children {
            terminate(child)
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}
fn spare() -> Result<TcpListener, String> {
    TcpListener::bind("127.0.0.1:0").map_err(|e| format!("无法为系统代理分配回环地址：{e}"))
}
impl CoreManager {
    #[cfg(target_os = "macos")]
    pub fn manage_service(
        &self,
        action: crate::network_service::Action,
    ) -> Result<serde_json::Value, String> {
        use crate::network_service::{Action, manage};
        if action == Action::Status {
            return manage(action);
        }
        // 与托盘开关共用生命周期锁，防止在启动网卡或修改系统偏好时卸载服务。
        let _guard = self.lifecycle.lock().unwrap();
        if self.has_system_proxy() || self.tun_active() {
            return Err("请先关闭系统代理和 TUN，再操作网络服务".into());
        }
        if let Some(mut idle) = self.idle_tun.lock().unwrap().take() {
            idle.close()?;
        }
        if action == Action::Remove && self.system.lock().unwrap().status().pending {
            return Err("请先恢复上次的系统代理设置".into());
        }
        manage(action)
    }

    pub fn tun_active(&self) -> bool {
        self.tun.lock().unwrap().is_some()
    }
    pub(crate) fn read_tun_apps(&self) -> crate::traffic::TunReport {
        self.tun
            .try_lock()
            .ok()
            .and_then(|mut tun| tun.as_mut()?.apps())
            .unwrap_or_default()
    }
    pub fn tun_status(&self) -> Value {
        let active = self.tun.lock().unwrap();
        match &*active {
            Some(run) => {
                json!({"enabled":true,"device":run.device,"warning":run.warning,"uplink":run.uplink,"ipv6":run.ipv6})
            }
            None => json!({"enabled":false}),
        }
    }
    // 网卡进程始终把 TCP 和 UDP 送到同一套普通权限规则引擎。切换线路先准备新内核，
    // 等网卡确认目标更新再替换旧内核，因此订阅数据不需要交给管理员进程。
    pub fn set_tun(self: &Arc<Self>, enable: Option<bool>) -> Result<bool, String> {
        let _guard = self.lifecycle.lock().unwrap();
        let was_on = self.tun_active();
        match enable {
            None => return Ok(was_on),
            Some(next) if next == was_on => return Ok(was_on),
            Some(false) => {
                self.stop_tun_locked(true)?;
                return Ok(false);
            }
            _ => (),
        }
        let state = self.store.snapshot();
        let uplink = crate::tun::uplink()?;
        *self.uplink.lock().unwrap() = Some(uplink.clone());
        let mut rebound = false;
        let result = (|| {
            let engine = self.prepare_system(&state)?;
            if state.running {
                rebound = true;
                self.start_locked()?;
            }
            // 如果系统代理已打开，保留原有入口端口。只有授权成功且路由检查通过才提交切换。
            let relay = if self.system_run.lock().unwrap().is_none() {
                Some(Relay::open(engine.port)?)
            } else {
                None
            };
            #[cfg(target_os = "macos")]
            let cached = self
                .idle_tun
                .lock()
                .unwrap()
                .take()
                .and_then(|mut s| s.still_running().then_some(s));
            #[cfg(not(target_os = "macos"))]
            let cached: Option<crate::tun::Session> = None;
            let session =
                if let Some(mut old) = cached.filter(|s| s.ipv6 == state.settings.network.ipv6) {
                    old.uplink = uplink.clone();
                    old.warning = None;
                    // 已授权的网卡仍可能因网络冲突启动失败，重走授权并不能解决此类错误。
                    old.switch(engine.port)?;
                    old
                } else {
                    crate::tun::Session::open(engine.port, uplink, state.settings.network.ipv6)?
                };
            let mut active = self.system_run.lock().unwrap();
            if let Some(run) = active.as_mut() {
                run.relay.destination.store(engine.port, Ordering::Release);
                run.engine = engine;
            } else {
                *active = Some(SystemRun {
                    relay: relay.ok_or("系统入口状态已变化")?,
                    engine,
                });
            }
            self.store.log(format!(
                "[TUN] 路由已接管 · {} → {}",
                session.device, session.uplink
            ));
            *self.tun.lock().unwrap() = Some(session);
            Ok(true)
        })();
        if result.is_err() {
            self.uplink.lock().unwrap().take();
            if rebound && let Err(err) = self.start_locked() {
                return Err(format!("TUN 开启失败，恢复原有端口失败：{err}"));
            }
        }
        result
    }
    fn stop_tun_locked(self: &Arc<Self>, resume: bool) -> Result<(), String> {
        let Some(mut session) = self.tun.lock().unwrap().take() else {
            return Ok(());
        };
        #[cfg(target_os = "macos")]
        let closed = if resume {
            let result = session.pause();
            if result.is_ok() && session.still_running() {
                *self.idle_tun.lock().unwrap() = Some(session);
            }
            result
        } else {
            session.close()
        };
        #[cfg(not(target_os = "macos"))]
        let closed = session.close();
        self.uplink.lock().unwrap().take();
        if !self.has_system_proxy() {
            self.system_run.lock().unwrap().take();
        }
        if resume {
            let state = self.store.snapshot();
            // 移除物理接口绑定。否则下一次从 Wi-Fi 切换到有线时仍会使用过期的接口名。
            let system = if self.has_system_proxy() {
                self.replace_system(&state)
            } else {
                Ok(())
            };
            if state.running {
                self.start_locked()?;
            }
            system?;
        }
        self.store.log(if closed.is_ok() {
            "[TUN] 虚拟网卡已关闭"
        } else {
            "[TUN] 未能确认路由恢复，请检查网络状态"
        });
        closed
    }
    pub fn system_endpoint(&self) -> Option<crate::traffic::Endpoint> {
        self.system_run
            .lock()
            .unwrap()
            .as_ref()
            .map(|r| r.engine.channel.0.clone())
    }
    pub(crate) fn relay_clients(&self) -> Option<(u16, HashMap<u16, std::net::SocketAddr>)> {
        let running = self.system_run.lock().unwrap();
        let relay = &running.as_ref()?.relay;
        Some((relay.port, relay.clients.lock().unwrap().clone()))
    }
    pub fn system_traffic(&self) -> crate::traffic::Traffic {
        self.system_run
            .lock()
            .unwrap()
            .as_ref()
            .map(|r| r.engine.meter.snapshot())
            .unwrap_or_default()
    }
    pub fn record_system(&self, ep: &crate::traffic::Endpoint, data: crate::traffic::Traffic) {
        // 每次切换都建立新内核，只有发起采样的原实例可以接收本次计数。
        if let Some(run) = self.system_run.lock().unwrap().as_mut()
            && run.engine.channel.0 == *ep
        {
            run.engine.meter.record(data, Instant::now());
        }
    }
    pub fn system_port(&self) -> Option<u16> {
        self.system_run
            .lock()
            .unwrap()
            .as_ref()
            .map(|r| r.engine.port)
    }
    // 没有运行中的入口也能测速。配置只包含当前来源的候选节点，不导入定时探测组，
    // 不通过系统网络设置，不写入端口表。串行创建避免同一批请求各启动一份内核。
    pub fn probe_endpoint(
        &self,
        mut state: AppState,
        source: &str,
    ) -> Result<crate::traffic::Endpoint, String> {
        let _guard = self.lifecycle.lock().unwrap();
        let mut probes = self.probes.lock().unwrap();
        state.selection.mode = Mode::Global;
        state.selection.source = source.to_owned();
        state
            .nodes
            .retain(|n| n.subscription_id.as_deref().unwrap_or("manual") == source);
        state.subscriptions.clear();
        let uplink = self.uplink.lock().unwrap().clone();
        let revision = Sha256::digest(
            serde_json::to_vec(&(&state.nodes, &state.settings.network, uplink))
                .map_err(|_| "无法读取测速配置")?,
        )
        .to_vec();
        if let Some(run) = probes.as_mut()
            && run.revision == revision
            && run
                .engine
                .children
                .iter()
                .all(|c| matches!(c.process.lock().unwrap().try_wait(), Ok(None)))
        {
            run.last_used = Instant::now();
            return Ok(run.engine.channel.0.clone());
        }
        let engine = self.prepare_system(&state)?;
        let endpoint = engine.channel.0.clone();
        *probes = Some(ProbeRun {
            revision,
            last_used: Instant::now(),
            engine,
        });
        Ok(endpoint)
    }
    // 在临时工作目录中使用与运行时一致的规则配置进行内核自检。-t 不开启监听或系统代理。
    // XHTTP 节点用本机占位地址表示，校验范围限于 mihomo 不包括远端可访问性。
    pub fn validate_profile(&self, source: String) -> Result<usize, String> {
        self.validate_snapshot(self.store.snapshot(), source)
    }
    pub(crate) fn validate_snapshot(
        &self,
        mut state: AppState,
        source: String,
    ) -> Result<usize, String> {
        state.selection.source = source.clone();
        state.selection.mode = Mode::Rule;
        let catalog = Catalog::new(&state);
        if catalog.source != source || source.is_empty() {
            return Err("请先选择有效的订阅".into());
        }
        Catalog::check_overrides(&state, &source)?;
        let bridges = state
            .nodes
            .iter()
            .filter(|n| n.xray_outbound.is_some())
            .map(|n| (n.id.clone(), 1))
            .collect();
        let mut cfg = catalog.config(&state, 0, &bridges)?;
        cfg.as_object_mut().unwrap().remove("asset-revisions");
        let root = self.store.directory();
        let dir = root.join("runtime").join(crate::state::new_id());
        fs::create_dir_all(&dir).map_err(|_| "无法创建临时检查目录")?;
        let result = (|| {
            crate::resources::configure(&state, &source, &mut cfg, Some((root, &dir)))?;
            let file = dir.join("check.yaml");
            fs::write(
                &file,
                serde_yaml::to_string(&cfg).map_err(|_| "配置编码失败")?,
            )
            .map_err(|_| "临时文件写入失败")?;
            let mut cmd = Command::new(extract_core("mihomo")?);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000);
            }
            let mut child = cmd
                .arg("-t")
                .arg("-d")
                .arg(&dir)
                .arg("-f")
                .arg(&file)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| "无法启动内核检查")?;
            let started = Instant::now();
            loop {
                match child.try_wait() {
                    Ok(Some(status)) if status.success() => return Ok(catalog.skipped),
                    Ok(Some(_)) => {
                        return Err(
                            "内核未通过校验，请检查节点、代理组循环引用、规则内容和地理分类名"
                                .into(),
                        );
                    }
                    Ok(None) if started.elapsed() < Duration::from_secs(25) => {
                        thread::sleep(Duration::from_millis(40))
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("内核检查超时或中断".into());
                    }
                }
            }
        })();
        let _ = fs::remove_dir_all(dir);
        result
    }
    pub(crate) fn prepare_system(&self, state: &AppState) -> Result<SystemEngine, String> {
        let catalog = Catalog::new(state);
        let uplink = self.uplink.lock().unwrap().clone();
        let reserved = spare()?;
        let port = reserved.local_addr().map_err(|e| e.to_string())?.port();
        let dir = self
            .store
            .directory()
            .join("runtime")
            .join(crate::state::new_id());
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut engine = SystemEngine {
            port,
            dir,
            children: vec![],
            channel: crate::traffic::Channel::new()?,
            meter: Default::default(),
        };
        let mut bridges = HashMap::new();
        // 同一个 Xray 进程负责当前来源中的 XHTTP 成员。按入站标签映射出站，
        // 这样嵌套组、自动切换和测速都能访问它们，桥接端口仅在回环地址临时存在。
        let mut held = vec![];
        let mut inputs = vec![];
        let mut outputs = vec![];
        let mut rules = vec![];
        for node in state.nodes.iter().filter(|n| {
            catalog.mode != Mode::Direct
                && n.subscription_id.as_deref().unwrap_or("manual") == catalog.source
        }) {
            let Some(mut out) = node.xray_outbound.clone() else {
                continue;
            };
            let bridge = spare()?;
            let internal = bridge.local_addr().map_err(|e| e.to_string())?.port();
            held.push(bridge);
            let tag = format!("system-{internal}");
            inputs.push(json!({"tag":tag,"listen":"127.0.0.1","port":internal,"protocol":"socks","settings":{"auth":"noauth","udp":true}}));
            out["tag"] = json!(tag);
            crate::tun::bind_xray(&mut out, uplink.as_deref());
            outputs.push(out);
            rules.push(json!({"type":"field","inboundTag":[tag],"outboundTag":tag}));
            bridges.insert(node.id.clone(), internal);
        }
        if !bridges.is_empty() {
            let cfg = engine.dir.join("xray.json");
            fs::write(
                &cfg,
                json!({"inbounds":inputs,"outbounds":outputs,"routing":{"rules":rules}})
                    .to_string(),
            )
            .map_err(|e| e.to_string())?;
            drop(held);
            engine.children.push(self.spawn(
                "系统 Xray",
                &extract_core("xray")?,
                ["run", "-c", cfg.to_str().ok_or("路径无效")?],
            )?);
        }
        let mut config = catalog.config(state, port, &bridges)?;
        if catalog.mode == Mode::Rule {
            config.as_object_mut().unwrap().remove("asset-revisions");
            crate::resources::configure(
                state,
                &catalog.source,
                &mut config,
                Some((self.store.directory(), &engine.dir)),
            )?;
        }
        crate::tun::bind_outbound(&mut config, uplink.as_deref());
        engine.channel.0.configure(&mut config);
        let cfg = engine.dir.join("system.yaml");
        fs::write(
            &cfg,
            serde_yaml::to_string(&config).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let path = extract_core("mihomo")?;
        drop(reserved);
        engine.children.push(self.spawn(
            "系统 mihomo",
            &path,
            [
                "-d",
                engine.dir.to_str().ok_or("路径无效")?,
                "-f",
                cfg.to_str().ok_or("路径无效")?,
            ],
        )?);
        let start = Instant::now();
        loop {
            if engine
                .children
                .iter()
                .any(|c| !matches!(c.process.lock().unwrap().try_wait(), Ok(None)))
            {
                return Err("系统代理启动失败，请检查代理组和运行日志".into());
            }
            if std::iter::once(&port).chain(bridges.values()).all(|port| {
                std::net::TcpStream::connect_timeout(
                    &([127, 0, 0, 1], *port).into(),
                    Duration::from_millis(100),
                )
                .is_ok()
            }) {
                return Ok(engine);
            }
            if start.elapsed() > START_TIMEOUT {
                return Err("系统代理启动超时，已保留原线路".into());
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
    fn replace_system(&self, state: &AppState) -> Result<(), String> {
        let next = self.prepare_system(state)?;
        let mut running = self.system_run.lock().unwrap();
        if let Some(run) = running.as_mut() {
            if let Some(session) = self.tun.lock().unwrap().as_mut() {
                if session.ipv6 != state.settings.network.ipv6 {
                    return Err("修改 IPv6 设置前请先关闭 TUN".into());
                }
                if let Err(error) = session.switch(next.port) {
                    let _ = session.switch(run.engine.port);
                    return Err(error);
                }
            }
            run.relay.destination.store(next.port, Ordering::Release);
            run.engine = next;
        } else {
            let relay = Relay::open(next.port)?;
            self.system.lock().unwrap().enable_for_network(
                "system".into(),
                relay.port,
                None,
                state.settings.network.bypass_list()?,
            )?;
            *running = Some(SystemRun {
                relay,
                engine: next,
            });
        }
        Ok(())
    }
    pub fn apply_system(self: &Arc<Self>, request: SystemRequest) -> Result<(), String> {
        match request {
            SystemRequest::Disable => return self.disable_system(),
            SystemRequest::Enable => {
                let _guard = self.lifecycle.lock().unwrap();
                let mut state = self.store.snapshot();
                state.selection.source = Catalog::new(&state).source;
                if self.tun_active() {
                    let active = self.system_run.lock().unwrap();
                    let run = active.as_ref().ok_or("虚拟网卡入口不可用")?;
                    self.system.lock().unwrap().enable_for_network(
                        "system".into(),
                        run.relay.port,
                        None,
                        state.settings.network.bypass_list()?,
                    )?;
                } else {
                    self.replace_system(&state)?;
                }
                self.store.data.write().unwrap().selection = state.selection;
                self.store.save()?;
                self.store.log("[系统代理] 已开启独立系统入口");
                return Ok(());
            }
            _ => (),
        }
        self.edit_nodes(|state| {
            let catalog = Catalog::new(state);
            match request {
                SystemRequest::Select {
                    source,
                    group,
                    member,
                } => {
                    if catalog.source != source
                        || !catalog.groups.iter().any(|g| {
                            g.id == group && g.kind == "select" && g.members.contains(&member)
                        })
                    {
                        return Err("该组或节点已变化，请重新选择".into());
                    }
                    state.selection.source = source.clone();
                    state
                        .selection
                        .choices
                        .entry(source)
                        .or_default()
                        .insert(group, member);
                }
                SystemRequest::Source { source } => {
                    if !state
                        .nodes
                        .iter()
                        .any(|n| n.subscription_id.as_deref().unwrap_or("manual") == source)
                    {
                        return Err("该订阅没有可用节点".into());
                    }
                    state.selection.source = source;
                }
                SystemRequest::Mode { mode } => state.selection.mode = mode,
                _ => unreachable!(),
            }
            Ok(())
        })?;
        self.store.save()
    }
    pub fn disable_system(&self) -> Result<(), String> {
        let _guard = self.lifecycle.lock().unwrap();
        self.restore_proxy()?;
        if !self.tun_active() {
            self.system_run.lock().unwrap().take();
        }
        Ok(())
    }
    pub fn shutdown(self: &Arc<Self>) -> Result<(), String> {
        let _guard = self.lifecycle.lock().unwrap();
        #[cfg(target_os = "macos")]
        if let Some(mut idle) = self.idle_tun.lock().unwrap().take() {
            let _ = idle.close();
        }
        if let Err(err) = self.stop_tun_locked(false) {
            self.store.log(format!("[TUN] {err}"));
        }
        self.restore_proxy()?;
        self.system_run.lock().unwrap().take();
        self.probes.lock().unwrap().take();
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.stop_processes();
        Ok(())
    }
    pub async fn watch_system(self: Arc<Self>) {
        let mut last_guard = Instant::now();
        let mut last_route = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            // 留出超过单次请求超时的空闲时间，既能复用同一轮测试，也不会常驻。
            if let Ok(mut probes) = self.probes.try_lock()
                && probes
                    .as_ref()
                    .is_some_and(|run| run.last_used.elapsed() > Duration::from_secs(20))
            {
                probes.take();
            }
            // 路由检查可能启动系统工具。执行时不持有会话锁，也不阻塞前端状态查询和退出。
            if last_route.elapsed() >= Duration::from_secs(20) {
                last_route = Instant::now();
                let previous = self
                    .tun
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|run| (run.device.clone(), run.uplink.clone()));
                if let Some((device, uplink)) = previous {
                    let check = tokio::task::spawn_blocking(move || {
                        let warning = crate::tun::route_warning(&device, &uplink).err();
                        (device, uplink, warning)
                    })
                    .await;
                    if let Ok((device, uplink, warning)) = check
                        && let Some(run) = self.tun.lock().unwrap().as_mut()
                        && run.device == device
                        && run.uplink == uplink
                        && run.warning != warning
                    {
                        self.store.log(format!(
                            "[TUN] {}",
                            warning.as_deref().unwrap_or("路由已恢复")
                        ));
                        run.warning = warning;
                    }
                }
            }
            let Ok(_guard) = self.lifecycle.try_lock() else {
                continue;
            };
            if last_guard.elapsed() >= Duration::from_secs(20)
                && self.store.data.read().unwrap().settings.network.guard
                && self.has_system_proxy()
            {
                last_guard = Instant::now();
                match self.system.lock().unwrap().guard() {
                    Ok(true) => self.store.log("[系统代理] 当前网络重置，已恢复代理"),
                    Err(e) => self.store.log(format!("[系统代理] 守卫检查失败 {e}")),
                    _ => (),
                }
            }
            let failed = self.system_run.lock().unwrap().as_ref().is_some_and(|run| {
                run.engine
                    .children
                    .iter()
                    .any(|c| !matches!(c.process.lock().unwrap().try_wait(), Ok(None)))
            });
            if failed {
                self.store.log("[系统代理] 内核意外退出，正在恢复网络设置");
                let _ = self.restore_proxy();
                if let Err(err) = self.stop_tun_locked(true) {
                    self.store.log(format!("[TUN] {err}"));
                }
                if !self.has_system_proxy() {
                    self.system_run.lock().unwrap().take();
                }
                continue;
            }
            // 不依赖前端轮询，即使窗口隐藏也检查网卡进程；失联时释放接口绑定并保留普通代理。
            let health = self.tun.lock().unwrap().as_mut().map(|run| run.switch(1));
            if let Some(Err(reason)) = health {
                self.store.log(format!("[TUN] {reason}，正在恢复网络"));
                let _ = self.stop_tun_locked(true);
            }
        }
    }
    pub(super) fn sync_system(&self, old: &AppState, next: &AppState) -> Result<(), String> {
        if !self.has_system_proxy() && !self.tun_active() {
            return Ok(());
        }
        let before = Catalog::new(old);
        let after = Catalog::new(next);
        // 删除活动来源时拒绝切到另一个订阅。用户可先关闭系统代理或明确切换来源。
        if before.source != after.source
            && old.selection.source == next.selection.source
            && before.mode != Mode::Direct
        {
            return Err(
                "系统代理或 TUN 正在使用该订阅，请先切换来源，或关闭系统代理和 TUN 后重试".into(),
            );
        }
        let fingerprint = |state: &AppState, menu: &Catalog| -> Result<Value, String> {
            let xray = state
                .nodes
                .iter()
                .filter(|n| n.subscription_id.as_deref().unwrap_or("manual") == menu.source)
                .map(|n| &n.xray_outbound)
                .collect::<Vec<_>>();
            Ok(json!([
                menu.config(state, 0, &HashMap::new())?,
                menu.groups.first().map(|g| &g.selected),
                xray
            ]))
        };
        if fingerprint(old, &before)? != fingerprint(next, &after)? {
            self.replace_system(next)?;
        }
        Ok(())
    }
}

// 连接表可能只包含当前进程的记录。仅用测试进程自连会漏掉真实浏览器无法归属的问题。
#[cfg(all(test, target_os = "macos", not(feature = "signed-helpers")))]
#[tokio::test(flavor = "multi_thread")]
async fn relay_owner_on_real_macos_mixed_port() {
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let path = std::env::temp_dir().join(crate::state::new_id());
    std::fs::create_dir_all(&path).unwrap();
    let store = StateStore::from_file(path.join("test.json"));
    let manager = CoreManager::new(store);
    let mixed = spare().unwrap().local_addr().unwrap().port();
    let channel = crate::traffic::Channel::new().unwrap();
    let mut cfg = json!({"mixed-port":mixed,"mode":"rule","rules":["MATCH,DIRECT"]});
    channel.0.configure(&mut cfg);
    let file = path.join("config.json");
    fs::write(&file, cfg.to_string()).unwrap();
    let child = manager
        .spawn(
            "Test",
            &extract_core("mihomo").unwrap(),
            ["-d", path.to_str().unwrap(), "-f", file.to_str().unwrap()],
        )
        .unwrap();
    let engine = SystemEngine {
        port: mixed,
        dir: path,
        children: vec![child],
        channel,
        meter: Default::default(),
    };
    let relay = Relay::open(mixed).unwrap();
    let proxy = format!("http://127.0.0.1:{}", relay.port);
    *manager.system_run.lock().unwrap() = Some(SystemRun { relay, engine });
    let sampler = tokio::spawn(crate::traffic::sample(manager.clone()));
    // 等待监听就绪，不修改系统代理设置。单独启动 curl 确保覆盖跨进程的真实文件描述符。
    tokio::time::timeout(Duration::from_secs(12), async {
        while tokio::net::TcpStream::connect(("127.0.0.1", mixed))
            .await
            .is_err()
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    listener.set_nonblocking(true).unwrap();
    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
    let mut curl = Command::new("/usr/bin/curl")
        .args([
            "--noproxy",
            "",
            "-s",
            "-m",
            "9",
            "-x",
            &proxy,
            &format!("http://{addr}/"),
        ])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut sock, _) = tokio::time::timeout(Duration::from_secs(6), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut buf = [0; 8192];
    assert!(sock.read(&mut buf).await.unwrap() > 0, "未收到本机代理请求");
    sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 80001\r\n\r\n")
        .await
        .unwrap();
    sock.write_all(&vec![65u8; 80000]).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let usage = serde_json::to_value(&*manager.usage.lock().unwrap()).unwrap();

    // 历史与活动列表都应能识别真正的请求进程，不允许直接把中继程序当作发起者。
    let history = manager
        .history
        .lock()
        .unwrap()
        .query("list", "today", "system", chrono::Local::now().date_naive())
        .unwrap();
    assert!(
        history["totals"]["apps"]["curl"]
            .as_u64()
            .unwrap_or_default()
            >= 65536
    );
    assert!(
        history["totals"]["nodes"]["直连"]
            .as_u64()
            .unwrap_or_default()
            >= 65536
    );
    assert!(
        manager.usage.lock().unwrap().owners[1]
            .values()
            .any(|o| o.process == "curl")
    );
    sock.write_all(b"!").await.unwrap();
    curl.wait().unwrap();
    sampler.abort();
    assert!(usage["system"]["apps"]["curl"].as_u64().unwrap_or_default() >= 65536);
}
