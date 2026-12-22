//! 系统代理使用独立内核。切换前先就绪新线路，再原子替换本机转发目标，
//! 因此不需要反复授权系统网络设置，也不会重启固定端口使用的进程。
use super::*;
use crate::{
    api::SystemRequest,
    profile::{Catalog, Mode},
};
use std::{net::TcpListener, sync::atomic::AtomicU16};

#[path = "core_recovery.rs"]
mod recovery;
pub(super) use recovery::handshake;
pub(crate) use recovery::{RecoveryStatus, RestartScope, Upstream};

pub(super) struct SystemRun {
    relay: Relay,
    engine: SystemEngine,
}
// 仅用于真实内核的智能组选路测试。直接挂接本机回环服务，绝不进入系统代理或网卡授权路径。
#[cfg(all(
    test,
    any(windows, all(target_os = "macos", target_arch = "aarch64")),
    not(feature = "signed-helpers")
))]
impl SystemRun {
    pub(super) fn loopback_for_tests(engine: SystemEngine) -> Self {
        Self {
            relay: Relay::open(engine.port).unwrap(),
            engine,
        }
    }
}

// 每轮并发测速共用一个只监听回环的临时端口。SOCKS5 用户名对应节点，随机口令只在
// 这一代内核有效，避免批量测速为几百个节点占用几百个 TCP/UDP 端口或改动用户选路。
#[derive(Clone)]
pub(crate) struct ProbeAccess {
    // 每轮在途请求持有自己的引用。另一组测速开始或者缓存到期时，旧请求
    // 仍可完成，其端口不会被下一代内核抢占。最后一个引用释放时同步清理。
    engine: Arc<SystemEngine>,
    secret: String,
}
impl ProbeAccess {
    pub(crate) fn live(&self) -> bool {
        self.engine
            .children
            .iter()
            .all(|c| matches!(c.process.lock().unwrap().try_wait(), Ok(None)))
    }

    #[cfg(test)]
    pub(super) fn control(&self) -> crate::traffic::Endpoint {
        self.engine.channel.0.clone()
    }

    fn user(id: &str) -> String {
        // IN-USER 按字符串匹配。固定长度的十六进制名称可安全放入规则和 SOCKS5 凭据。
        crate::resources::hash(id.as_bytes())
    }
    pub(crate) fn proxy(&self, id: &str) -> Result<reqwest::Proxy, String> {
        // h 表示把域名交给内核解析。HTTP 和 HTTPS 均经过完整的端到端隧道，
        // 避免普通 HTTP 正向代理复用了本地连接而上游重新拨号的情况。
        reqwest::Proxy::all(format!(
            "socks5h://{}:{}@127.0.0.1:{}",
            Self::user(id),
            self.secret,
            self.engine.port
        ))
        .map_err(|_| "无法创建测速连接".into())
    }
}

pub(super) struct ProbeRun {
    access: ProbeAccess,
    revision: Vec<u8>,
    last_used: Instant,
}
struct Relay {
    port: u16,
    destination: Arc<AtomicU16>,
    // 转接到内核后，源端口已变成 PortShunt 自己的临时端口。只为活跃连接保留逆向映射。
    clients: Arc<Mutex<HashMap<u16, std::net::SocketAddr>>>,
    // 保留原监听句柄，即使接收任务退出也不会把操作系统正在使用的端口让给其它程序。
    listener: Arc<tokio::net::TcpListener>,
    runtime: &'static tokio::runtime::Runtime,
    task: Option<tokio::task::JoinHandle<()>>,
}
impl Drop for Relay {
    fn drop(&mut self) {
        // abort 的取消在下次调度生效。先撤销目标，避免尚未退出的 accept 转向复用旧端口的进程。
        self.destination.store(0, Ordering::Release);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}
impl Relay {
    fn open(port: u16) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let local = listener.local_addr().map_err(|e| e.to_string())?.port();
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        // 启动、恢复时要同步等到 SOCKS5 握手通过。桌面 API、采样器可能同时在等待
        // 状态锁，不能再让这次握手依赖 Tauri 的工作线程。所有系统入口共用一个独立
        // I/O 线程，只有首次启动才创建。回环转发只访问原子目标和短时的客户端映射。
        static WORKER: std::sync::OnceLock<std::io::Result<tokio::runtime::Runtime>> =
            std::sync::OnceLock::new();
        let runtime = WORKER
            .get_or_init(|| {
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .thread_name("portshunt-system")
                    .enable_all()
                    .build()
            })
            .as_ref()
            .map_err(|e| format!("无法注册本机代理入口：{e}"))?;
        // Windows 上不可复制套接字后跨运行时注册。首次接收与恢复始终复用同一个注册。
        let listener = {
            let _entered = runtime.enter();
            Arc::new(
                tokio::net::TcpListener::from_std(listener)
                    .map_err(|e| format!("无法注册本机代理入口：{e}"))?,
            )
        };
        let mut relay = Self {
            port: local,
            destination: Arc::new(AtomicU16::new(port)),
            clients: Arc::new(Mutex::new(HashMap::new())),
            listener,
            runtime,
            task: None,
        };
        relay.listen();
        // 在修改系统代理之前验证整个回环转发链路。冷启动时给调度器一次复检机会。
        if !recovery::handshake(local) && !recovery::handshake(local) {
            return Err("本机代理入口握手失败，未更改系统代理".into());
        }
        Ok(relay)
    }
    fn listen(&mut self) {
        let listener = self.listener.clone();
        let target = self.destination.clone();
        let pending = self.clients.clone();
        if let Some(task) = self.task.take() {
            task.abort();
        }
        self.task = Some(self.runtime.spawn(async move {
            loop {
                // 唤醒、连接撤销或资源暂时耗尽时 accept 可能失败一次。退出循环会使整个系统
                // 仍指向无人接收的端口，短暂退避后继续接受连接也避免持续错误导致忙等。
                let (mut user, peer) = match listener.accept().await {
                    Ok(connection) => connection,
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        continue;
                    }
                };
                let clients = pending.clone();
                let port = target.load(Ordering::Acquire);
                if port == 0 {
                    // 内核退出后，旧端口有可能被复用。恢复前拒绝新连接，不发给未知进程。
                    continue;
                }
                tokio::spawn(async move {
                    if let Ok(mut core) =
                        tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await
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
        }));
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
fn spare(state: &AppState) -> Result<(u16, fixed::Reserved), String> {
    // 系统代理、TUN 换线及独立测速内核都使用 mihomo 的 mixed-port，需要
    // 同号 TCP 和 UDP。复用固定入口的分配器，若只有 UDP 被占用就另选号码，
    // 避免等到启动握手超时。未启动的固定入口和待重绑端口也为用户保留。
    let occupied = state
        .nodes
        .iter()
        .filter(|node| node.enabled)
        .map(|node| node.local_port)
        .chain(state.blocked())
        .collect();
    fixed::internal_listener(&occupied)
}

#[cfg(test)]
#[test]
fn system_engine_reserves_tcp_and_udp_until_handoff() {
    let (port, (tcp, udp)) = spare(&AppState::default()).unwrap();
    let addr = (std::net::Ipv4Addr::LOCALHOST, port);
    assert_eq!(tcp.local_addr().unwrap(), addr.into());
    assert_eq!(udp.local_addr().unwrap(), addr.into());
    assert!(TcpListener::bind(addr).is_err());
    assert!(std::net::UdpSocket::bind(addr).is_err());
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
    fn tun_network(state: &AppState) -> Result<crate::resources::Network, String> {
        // 初次启动还没有显式选中来源，沿用规则引擎实际解析出的默认订阅。
        // 手工节点和跨订阅配置不会借用某个成员订阅的 TUN 覆写。
        let net = crate::profile_patch::effective_network(state, &Catalog::new(state).source)?;
        net.tun.validate()?;
        Ok(net)
    }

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
        let net = Self::tun_network(&state)?;
        let uplink = net.tun.choose_uplink(crate::tun::uplink()?)?;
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
            let session = if let Some(mut old) =
                cached.filter(|s| s.ipv6 == net.ipv6 && s.options == net.tun)
            {
                old.uplink = uplink.clone();
                old.warning = None;
                // 已授权的网卡仍可能因网络冲突启动失败，重走授权并不能解决此类错误。
                old.switch(engine.port)?;
                old
            } else {
                crate::tun::Session::open(engine.port, uplink, net.ipv6, net.tun)?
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
    pub(super) fn stop_tun_locked(self: &Arc<Self>, resume: bool) -> Result<(), String> {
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
    // 端口号可能很快被复用。把私有控制通道作为本次运行标记，在同一把锁内读取两者。
    pub(crate) fn system_binding(&self) -> Option<(u16, crate::traffic::Endpoint)> {
        let running = self.system_run.lock().unwrap();
        let engine = &running.as_ref()?.engine;
        Some((engine.port, engine.channel.0.clone()))
    }
    // 没有运行中的入口也能测速。配置只包含当前来源的候选节点，不导入定时探测组，
    // 不通过系统网络设置，不写入端口表。串行创建避免同一批请求各启动一份内核。
    pub fn probe_endpoint(&self, mut state: AppState, source: &str) -> Result<ProbeAccess, String> {
        let _guard = self.lifecycle.lock().unwrap();
        let mut probes = self.probes.lock().unwrap();
        state.selection.mode = Mode::Global;
        state.selection.source = source.to_owned();
        let catalog = Catalog::new(&state);
        if catalog.source != source || catalog.issue.is_some() {
            return Err("测速来源已失效，请重新选择".into());
        }
        // 保留所有实际出口及它们的拨号依赖。临时统一归入手动来源，既支持跨订阅链，
        // 也不会意外启动服务商的健康检查组或把其他订阅的节点加入本次探测。
        let mut ids = std::collections::HashSet::<String>::new();
        for n in state.nodes.iter().filter(|n| catalog.contains(&n.id)) {
            ids.insert(n.id.clone());
            if let Ok(hops) = crate::advanced::path(&state, n, None) {
                ids.extend(hops.into_iter().map(|hop| hop.id.clone()));
            }
        }
        state.nodes.retain_mut(|n| {
            n.subscription_id = None;
            ids.contains(&n.id)
        });
        state.advanced.links.retain(|id, _| ids.contains(id));
        state.advanced.profiles.clear();
        state.selection.source = "manual".into();
        state.selection.choices.clear();
        state.subscriptions.clear();
        let uplink = self.uplink.lock().unwrap().clone();
        let revision = Sha256::digest(
            serde_json::to_vec(&(
                &state.nodes,
                &state.advanced.links,
                &state.settings.network,
                &uplink,
            ))
            .map_err(|_| "无法读取测速配置")?,
        )
        .to_vec();
        if let Some(run) = probes.as_mut()
            && run.revision == revision
            && run.access.live()
        {
            run.last_used = Instant::now();
            return Ok(run.access.clone());
        }
        // 测速复用 DNS 上游与分流配置，但不生成当前入口的 DNS 记录或失败记录。
        // 旧测速内核可能比用户关闭记录的时间更晚退出，不能仅依赖清空界面来保证隔离。
        let endpoint = self.prepare_probe(&state, uplink.as_deref())?;
        *probes = Some(ProbeRun {
            access: endpoint.clone(),
            revision,
            last_used: Instant::now(),
        });
        Ok(endpoint)
    }

    pub(super) fn prepare_probe(
        &self,
        state: &AppState,
        uplink: Option<&str>,
    ) -> Result<ProbeAccess, String> {
        let secret = crate::state::new_id();
        let engine = self.prepare_engine(state, uplink, Some(&secret))?;
        Ok(ProbeAccess {
            engine: Arc::new(engine),
            secret,
        })
    }

    // 在临时工作目录中使用与运行时一致的规则配置进行内核自检。-t 不开启监听或系统代理。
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
        let mut cfg = catalog.config(&state, 0)?;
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
        let uplink = self.uplink.lock().unwrap().clone();
        self.prepare_bound_system(state, uplink.as_deref())
    }
    // 网卡改变时先在候选接口上准备新实例。成功切换后才更新共享的物理出口记录。
    fn prepare_bound_system(
        &self,
        state: &AppState,
        uplink: Option<&str>,
    ) -> Result<SystemEngine, String> {
        self.prepare_engine(state, uplink, None)
    }
    fn prepare_engine(
        &self,
        state: &AppState,
        uplink: Option<&str>,
        probe_secret: Option<&str>,
    ) -> Result<SystemEngine, String> {
        let label = if probe_secret.is_some() {
            "测速 mihomo"
        } else {
            "系统 mihomo"
        };
        let catalog = Catalog::new(state);
        let (port, reserved) = spare(state)?;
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
        let mut config = catalog.config(state, port)?;
        if let Some(secret) = probe_secret {
            // 未认证或映射不存在时拒绝请求，不能悄悄走 MATCH、默认节点或本机直连。
            let mut users = Vec::new();
            let mut rules = Vec::new();
            for node in &state.nodes {
                let user = ProbeAccess::user(&node.id);
                users.push(format!("{user}:{secret}"));
                rules.push(format!(
                    "IN-USER,{user},{}",
                    crate::profile::alias(&node.id)
                ));
            }
            rules.push("MATCH,REJECT".into());
            config["authentication"] = json!(users);
            config["rules"] = json!(rules);
            config["log-level"] = json!("warning");
        }
        if catalog.mode == Mode::Rule {
            config.as_object_mut().unwrap().remove("asset-revisions");
            crate::resources::configure(
                state,
                &catalog.source,
                &mut config,
                Some((self.store.directory(), &engine.dir)),
            )?;
        }
        crate::tun::bind_outbound(&mut config, uplink);
        engine.channel.0.configure(&mut config);
        let cfg = engine.dir.join("system.yaml");
        fs::write(
            &cfg,
            serde_yaml::to_string(&config).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let path = extract_core("mihomo")?;
        // 保持两种套接字到配置写完、内核就绪待启动，尽量缩短释放到子进程
        // 接手的间隔。仍须通过下方握手才允许新实例接管流量。
        drop(reserved);
        engine.children.push(self.spawn(
            label,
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
            if recovery::check_method(port, if probe_secret.is_some() { 2 } else { 0 }) {
                return Ok(engine);
            }
            if start.elapsed() > START_TIMEOUT {
                return Err("系统代理启动超时，已保留原线路".into());
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
    fn activate_proxy(&self, state: &AppState, port: u16) -> Result<(), String> {
        if self.has_system_proxy() {
            return Ok(());
        }
        let extra = state.settings.network.bypass_list()?;
        // 在系统指向新地址之前完成监听。申请权限失败时按作用域释放候选服务。
        let server = state
            .pac
            .enabled
            .then(|| crate::pac::Server::start(&state.pac, port, &extra))
            .transpose()?;
        self.system.lock().unwrap().enable_mode(
            "system".into(),
            port,
            None,
            extra,
            server.as_ref().map(|p| p.endpoint.clone()),
        )?;
        *self.pac_server.lock().unwrap() = server;
        Ok(())
    }
    fn replace_system(&self, state: &AppState) -> Result<(), String> {
        let next = self.prepare_system(state)?;
        self.install_system(state, next)
    }
    fn install_system(&self, state: &AppState, next: SystemEngine) -> Result<(), String> {
        let mut running = self.system_run.lock().unwrap();
        if let Some(run) = running.as_mut() {
            if let Some(session) = self.tun.lock().unwrap().as_mut() {
                let net = Self::tun_network(state)?;
                if session.ipv6 != net.ipv6 || session.options != net.tun {
                    return Err("修改 IPv6 或虚拟网卡设置前请先关闭 TUN".into());
                }
                if let Err(error) = session.switch(next.port) {
                    let _ = session.switch(run.engine.port);
                    return Err(error);
                }
            }
            run.relay.destination.store(next.port, Ordering::Release);
            run.engine = next;
        } else {
            // 生命周期锁已串行化所有启停。首次握手和系统授权都可能等待，读取状态的
            // 请求在提交前应继续看到“尚未开启”，不能占着运行状态锁等待转发线程。
            drop(running);
            let relay = Relay::open(next.port)?;
            self.activate_proxy(state, relay.port)?;
            *self.system_run.lock().unwrap() = Some(SystemRun {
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
                    self.activate_proxy(&state, run.relay.port)?;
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
                        && !state.advanced.profiles.iter().any(|p| p.id == source)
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
    pub(super) fn sync_system(&self, old: &AppState, next: &AppState) -> Result<(), String> {
        if !self.has_system_proxy() && !self.tun_active() {
            return Ok(());
        }
        // 仅修改网卡参数不会改变规则内核的指纹，仍须明确禁止在线套用，避免界面与实际网卡不一致。
        if let Some(session) = self.tun.lock().unwrap().as_ref() {
            let effective = Self::tun_network(next)?;
            if effective.tun != session.options || effective.ipv6 != session.ipv6 {
                return Err("此配置会更改虚拟网卡，请先关闭 TUN 再操作".into());
            }
        }
        if old.pac != next.pac && self.has_system_proxy() {
            return Err("请先关闭系统代理再修改 PAC".into());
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
            Ok(json!([
                menu.config(state, 0)?,
                menu.groups.first().map(|g| &g.selected)
            ]))
        };
        if fingerprint(old, &before)? != fingerprint(next, &after)? {
            self.replace_system(next)?;
        }
        Ok(())
    }
}

// 仅启动独立的普通权限回环内核。读取它已成功加载的配置，与编辑器预览逐项比较。
// 不调用 activate_proxy / set_tun，不向物理网络、代理服务器或 DNS 发任何测试请求。
#[cfg(all(test, not(feature = "signed-helpers")))]
#[tokio::test]
async fn effective_preview_matches_local_engine_and_resolves_tun_per_source() {
    use crate::{parser::parse_import, profile::Profile, profile_patch::preview, state::new_id};
    let root = std::env::temp_dir().join(new_id());
    let store = StateStore::from_file(root.join("state.json"));
    let manager = CoreManager::new(store);
    let raw = "proxies:\n - {name: '127.0.0.1', type: http, server: 127.0.0.1, port: 8888, username: secret-account, password: secret-password}\nproxy-groups:\n - {name: Work, type: select, proxies: ['127.0.0.1']}\nrules: ['DOMAIN,pages.example,Work','MATCH,REJECT']";
    let nodes = parse_import(raw, Some("feed".into())).unwrap();
    let mut profile = Profile::parse(raw, &nodes);
    profile.network_patch = serde_json::from_value(json!({
        "dns":"127.0.0.2","dnsPolicy":"dev.example=127.0.0.3","fakeIp":false,
        "stack":"system","mtu":1390,"dnsHijack":false,"excludeAddress":""
    }))
    .unwrap();
    let mut s = AppState {
        nodes,
        ..Default::default()
    };
    s.settings.network.dns = "127.0.0.4".into();
    s.settings.network.fake_ip = true;
    s.settings.network.tun.strict_route = true;
    s.settings.network.tun.exclude_address = "10.0.0.0/8".into();
    s.subscriptions.push(
        serde_json::from_value(json!({
            "id":"feed","name":"Test","url":"","nodeIds":[s.nodes[0].id],"profile":profile
        }))
        .unwrap(),
    );
    let local = parse_import(
        "proxies: [{name: Relay,type: http,server: 127.0.0.1,port: 8887}]",
        None,
    )
    .unwrap()
    .remove(0);
    s.advanced
        .links
        .insert(s.nodes[0].id.clone(), local.id.clone());
    s.nodes.push(local);
    s.advanced.profiles.push(serde_json::from_value(json!({
        "id":"custom:test","name":"Test","groups":[{"id":"group:a","name":"A","kind":"select","sources":["feed"]}]
    })).unwrap());
    // 用户初次开启时没有显式来源，应按系统规则实际使用的订阅应用分项覆写。
    let effective = CoreManager::tun_network(&s).unwrap();
    assert_eq!(effective.tun.stack, "system");
    assert!(effective.tun.strict_route && !effective.tun.dns_hijack);
    assert!(effective.tun.exclude_address.is_empty());
    assert_eq!(effective.tun.mtu, 1390);
    for source in ["feed", "custom:test"] {
        s.selection.source = source.into();
        let preview = preview(s.clone(), source, None).unwrap();
        assert!(!preview.to_string().contains("secret-"));
        assert!(!preview.to_string().contains("127.0.0.1"));
        let shown: Value = serde_yaml::from_str(preview["text"].as_str().unwrap()).unwrap();
        let engine = manager.prepare_system(&s).unwrap();
        let actual: Value =
            serde_yaml::from_slice(&fs::read(engine.dir.join("system.yaml")).unwrap()).unwrap();
        assert!(actual["mixed-port"].as_u64().unwrap() > 0);
        assert_eq!(shown["mixed-port"], 0);
        assert!(shown.get("asset-revisions").is_none());
        assert!(shown.get("secret").is_none());
        for key in [
            "dns",
            "mode",
            "rules",
            "proxy-groups",
            "ipv6",
            "allow-lan",
            "log-level",
            "geodata-mode",
        ] {
            assert_eq!(shown[key], actual[key], "{key}");
        }
        for (shown, raw) in shown["proxies"]
            .as_array()
            .unwrap()
            .iter()
            .zip(actual["proxies"].as_array().unwrap())
        {
            for key in ["name", "dialer-proxy", "type", "port"] {
                assert_eq!(shown[key], raw[key], "{key}");
            }
            assert_eq!(shown["server"], "••••••");
        }
        assert_eq!(shown["proxies"].as_array().unwrap().len(), 2);
        assert_eq!(
            preview["tun"],
            json!(CoreManager::tun_network(&s).unwrap().tun)
        );
        if source == "feed" {
            assert_eq!(shown["dns"]["nameserver"], json!(["127.0.0.2"]));
            assert_eq!(
                shown["dns"]["nameserver-policy"]["dev.example"],
                "127.0.0.3"
            );
            assert_eq!(shown["dns"]["enhanced-mode"], "redir-host");
        } else {
            // 同样的出口换成跨订阅组合时，来源本身没有订阅级覆写。
            assert_eq!(shown["dns"]["nameserver"], json!(["127.0.0.4"]));
            assert_eq!(shown["dns"]["enhanced-mode"], "fake-ip");
            assert_eq!(preview["tun"], json!(s.settings.network.tun));
        }
        drop(engine);
    }
    assert!(!manager.tun_active() && manager.system_endpoint().is_none());
    fs::remove_dir_all(root).unwrap();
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
    let (mixed, held) = crate::core::reserve_test_port();
    let channel = crate::traffic::Channel::new().unwrap();
    let mut cfg = json!({"mixed-port":mixed,"mode":"rule","rules":["MATCH,DIRECT"]});
    channel.0.configure(&mut cfg);
    let file = path.join("config.json");
    fs::write(&file, cfg.to_string()).unwrap();
    drop(held);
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
    let relay = Relay::open(mixed).unwrap();
    let proxy = format!("http://127.0.0.1:{}", relay.port);
    *manager.system_run.lock().unwrap() = Some(SystemRun { relay, engine });
    let sampler = tokio::spawn(crate::traffic::sample(manager.clone()));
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

// 桌面 API 与实时采样可能同时在同步锁上等待。子进程独占 Tauri 的全局运行时，
// 让它保持未调度状态以稳定复现所有工作线程都在等待的情形，避免干扰并行测试。
// 这里只给临时目录内的真实 mihomo 做回环握手，不写系统代理，也不使用物理网卡。
#[cfg(all(
    test,
    any(windows, target_os = "macos"),
    not(feature = "signed-helpers")
))]
#[test]
fn relay_can_reopen_while_desktop_workers_are_blocked() {
    const CHILD: &str = "PORTSHUNT_TEST_BLOCKED_DESKTOP";
    if std::env::var_os(CHILD).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "core::system_runtime::relay_can_reopen_while_desktop_workers_are_blocked",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && log.contains("1 passed"),
            "{log}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let desktop = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    tauri::async_runtime::set(desktop.handle().clone());
    let root = std::env::temp_dir().join(crate::state::new_id());
    let store = StateStore::from_file(root.join("state.json"));
    store.data.write().unwrap().selection.mode = Mode::Direct;
    let manager = CoreManager::new(store);
    let state = manager.store.snapshot();
    for _ in 0..3 {
        let engine = manager.prepare_system(&state).unwrap();
        assert!(handshake(engine.port));
        let mut relay = Relay::open(engine.port).unwrap();
        assert!(handshake(relay.port));
        // 与恢复流程一样，复用同一监听和同一公开端口重新接收。
        relay.listen();
        assert!(handshake(relay.port));
        drop(relay);
        drop(engine);
    }
    let _ = fs::remove_dir_all(root);
}
