//! 系统代理使用独立内核。切换前先就绪新线路，再原子替换本机转发目标，
//! 因此不需要反复授权系统网络设置，也不会重启固定端口使用的进程。
use super::*;
use crate::{
    api::SystemRequest,
    profile::{Catalog, Mode},
};
#[cfg(test)]
use std::net::TcpListener;
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::atomic::AtomicU16,
};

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
// 系统代理、TUN 和局域网共用同一个转发目标。内核换线时只更新一次目标，
// 两个客户端入口的地址保持不变，控制通道和内核本身始终只监听回环。
type Clients = Arc<Mutex<HashMap<u16, SocketAddr>>>;
struct Relay {
    port: u16,
    destination: Arc<AtomicU16>,
    clients: Clients,
    // 保留回环句柄，自动恢复只重建接收任务，不会把系统端口让给其它进程。
    listener: Arc<tokio::net::TcpListener>,
    runtime: &'static tokio::runtime::Runtime,
    task: Option<Incoming>,
    lan: Option<Incoming>,
}

// 两个地址分别持有自己的接收任务。关闭共享时只撤销局域网连接，不影响回环流量。
// 等待工作线程释放套接字再返回，连续开关不会和上一轮的异步释放争抢同一个地址。
struct Incoming {
    ip: Ipv4Addr,
    task: tokio::task::JoinHandle<()>,
    closed: std::sync::mpsc::Receiver<()>,
}
impl Drop for Incoming {
    fn drop(&mut self) {
        self.task.abort();
        let _ = self.closed.recv_timeout(Duration::from_millis(500));
    }
}

struct ClientLease(Clients, u16);
impl Drop for ClientLease {
    fn drop(&mut self) {
        // 包括被关闭共享取消的连接，避免下次复用源端口时显示旧客户端身份。
        self.0.lock().unwrap().remove(&self.1);
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.destination.store(0, Ordering::Release);
    }
}

impl Relay {
    // 测试按需分配临时端口，生产路径必须先通过固定端口检查，不能静默退回随机端口。
    #[cfg(test)]
    fn open(target: u16) -> Result<Self, String> {
        Self::open_at(target, 0)
    }
    fn for_state(state: &AppState, target: u16) -> Result<Self, String> {
        let port = state.settings.system_port;
        state.check_system_port(port)?;
        Self::open_at(target, port)
    }

    fn socket(ip: Ipv4Addr, port: u16) -> Result<tokio::net::TcpSocket, String> {
        let socket = tokio::net::TcpSocket::new_v4().map_err(|e| e.to_string())?;
        // Unix 允许在旧连接处于 TIME_WAIT 时重新监听。Windows 的同名选项可能
        // 允许第二个进程同时接收流量，因此在该平台保留系统的独占绑定语义。
        #[cfg(unix)]
        socket.set_reuseaddr(true).map_err(|e| e.to_string())?;
        socket.bind((ip, port).into()).map_err(|e| match e.kind() {
            std::io::ErrorKind::AddrInUse => {
                format!("端口 {port} 已占用，请释放端口或在应用设置中更改系统代理端口")
            }
            _ => format!("无法监听 {ip}:{port}，{e}"),
        })?;
        Ok(socket)
    }
    fn open_at(target: u16, port: u16) -> Result<Self, String> {
        // 启动和恢复会同步等候握手。独立工作线程避免与正在等待生命周期锁的
        // Tauri 请求相互阻塞。两个监听器在同一运行时上注册，兼容 Windows IOCP。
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
        let listener = {
            let _entered = runtime.enter();
            Self::socket(Ipv4Addr::LOCALHOST, port)?
                .listen(1024)
                .map_err(|e| format!("无法监听 127.0.0.1:{port}，{e}"))?
        };
        let local = listener.local_addr().map_err(|e| e.to_string())?.port();
        let mut relay = Self {
            port: local,
            destination: Arc::new(AtomicU16::new(target)),
            clients: Arc::new(Mutex::new(HashMap::new())),
            listener: Arc::new(listener),
            runtime,
            task: None,
            lan: None,
        };
        relay.listen();
        if !recovery::handshake(local) && !recovery::handshake(local) {
            return Err("本机代理入口握手失败，未更改系统代理".into());
        }
        Ok(relay)
    }

    fn listen(&mut self) {
        self.task.take();
        self.task = Some(self.accept(self.listener.clone(), Ipv4Addr::LOCALHOST));
    }

    fn share(&mut self, ip: Ipv4Addr) -> Result<(), String> {
        if self.lan.as_ref().is_some_and(|lan| lan.ip == ip) {
            return Ok(());
        }
        // 绑定明确选中的私网 IPv4。禁止通配监听，不能因另一块网卡上线就扩大共享范围。
        let _entered = self.runtime.enter();
        let listener = Self::socket(ip, self.port)?
            .listen(256)
            .map_err(|e| format!("无法监听 {ip}:{}，{e}", self.port))?;
        self.lan = Some(self.accept(Arc::new(listener), ip));
        Ok(())
    }

    fn accept(&self, listener: Arc<tokio::net::TcpListener>, ip: Ipv4Addr) -> Incoming {
        let target = self.destination.clone();
        let pending = self.clients.clone();
        let (done, closed) = std::sync::mpsc::channel();
        let task = self.runtime.spawn(async move {
            let _done = done;
            let listener = listener;
            // 各入口跟踪自己的在途请求。JoinSet 析构时会终止所有子任务，
            // 关闭开关后已建立的长连接也不再有权继续使用系统出口。
            let mut connections = tokio::task::JoinSet::new();
            loop {
                let result = tokio::select! {
                    _ = connections.join_next(), if !connections.is_empty() => continue,
                    result = listener.accept() => result,
                };
                let (mut user, peer) = match result {
                    Ok(pair) => pair,
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        continue;
                    }
                };
                if !ip.is_loopback() && !matches!(peer, SocketAddr::V4(a) if a.ip().is_private()) {
                    continue;
                }
                let clients = pending.clone();
                let port = target.load(Ordering::Acquire);
                if port == 0 {
                    // 内核尚未恢复，不能向可能被其它进程复用的旧地址发送流量。
                    continue;
                }
                connections.spawn(async move {
                    if let Ok(mut core) =
                        tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await
                    {
                        let _lease = core.local_addr().ok().map(|addr| {
                            clients.lock().unwrap().insert(addr.port(), peer);
                            ClientLease(clients, addr.port())
                        });
                        let _ = tokio::io::copy_bidirectional(&mut user, &mut core).await;
                    }
                });
            }
        });
        Incoming { ip, task, closed }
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
        .chain([state.settings.system_port])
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
    pub(crate) fn system_entry_active(&self) -> bool {
        self.system_run.lock().unwrap().is_some()
    }
    pub(crate) fn system_entry(&self) -> Value {
        // 系统网络设置的开关状态与监听器状态不同。仅共享或仅 TUN 时，
        // 返回真实端口供前端复制，同时保持系统代理开关关闭。
        self.system_run.lock().unwrap().as_ref().map_or(
            Value::Null,
            |run| json!({"port":run.relay.port,"lanIp":run.relay.lan.as_ref().map(|l|l.ip)}),
        )
    }
    fn lan_active(&self) -> bool {
        self.system_run
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|run| run.relay.lan.is_some())
    }
    pub(crate) fn check_port_change(&self, state: &AppState, port: u16) -> Result<(), String> {
        state.check_system_port(port)?;
        if self.system_entry_active() || self.has_system_proxy() || self.tun_active() {
            return Err("修改端口前，请先关闭系统代理、TUN 和局域网代理".into());
        }
        // 设置阶段先报占用，真正启动时仍须再次独占绑定，不能假设探测结果一直有效。
        Relay::socket(Ipv4Addr::LOCALHOST, port).map(|_| ())
    }

    pub(crate) fn set_lan(&self, address: Option<(Ipv4Addr, u16)>) -> Result<(), String> {
        let _guard = self.lifecycle.lock().unwrap();
        let Some((ip, port)) = address else {
            self.close_lan_locked();
            return Ok(());
        };
        // 只接受当前物理网卡的私网地址。即使确认期间断网，也绝不改成其它网卡或 0.0.0.0。
        if !ip.is_private() || !crate::lan::addresses()?.iter().any(|a| a.ip == ip) {
            return Err("局域网地址已变化，请重新选择网卡".into());
        }
        let state = self.store.snapshot();
        if state.settings.system_port != port {
            return Err("系统代理端口已变化，请重新确认".into());
        }
        state.check_system_port(port)?;
        let mut active = self.system_run.lock().unwrap();
        if let Some(run) = active.as_mut() {
            if run.relay.port != port {
                return Err("系统代理端口已变化，请重新确认".into());
            }
            // 共用原有目标，切换共享不重启内核、也不写系统网络设置。
            run.relay.share(ip)?;
        } else {
            drop(active);
            // 仅开共享时也可用当前线路。两次监听都成功后才发布状态，任一步失败
            // 都会自动回收候选进程和套接字，不触碰正在运行的固定端口或系统代理。
            let engine = self.prepare_system(&state)?;
            let mut relay = Relay::for_state(&state, engine.port)?;
            relay.share(ip)?;
            *self.system_run.lock().unwrap() = Some(SystemRun { relay, engine });
        }
        self.store.log(format!("[局域网代理] 已开启 {ip}:{port}"));
        Ok(())
    }
    fn close_lan_locked(&self) {
        let keep = self.has_system_proxy() || self.tun_active();
        let mut active = self.system_run.lock().unwrap();
        if let Some(lan) = active.as_mut().and_then(|run| run.relay.lan.take()) {
            drop(lan);
            if !keep {
                active.take();
            }
            self.store.log("[局域网代理] 已关闭共享");
        }
    }
    fn check_lan_locked(&self) {
        let ip = self
            .system_run
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|run| run.relay.lan.as_ref().map(|lan| lan.ip));
        // 地址消失后撤销授权。恢复网络时需重新确认，不能自动把入口搬到新网络。
        if let Some(ip) = ip
            && let Ok(entries) = crate::lan::addresses()
            && !entries.iter().any(|a| a.ip == ip)
        {
            self.close_lan_locked();
        }
    }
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
                Some(Relay::for_state(&state, engine.port)?)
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
        if !self.has_system_proxy() && !self.lan_active() {
            self.system_run.lock().unwrap().take();
        }
        if resume {
            let state = self.store.snapshot();
            // 移除物理接口绑定。否则下一次从 Wi-Fi 切换到有线时仍会使用过期的接口名。
            let system = if self.has_system_proxy() || self.lan_active() {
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
        // 订阅更新或模式变化可能重建内核，只有发起采样的原实例可以接收本次计数。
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
        state.selection.mode = Mode::Global;
        state.selection.source = source.to_owned();
        let catalog = Catalog::new(&state);
        if catalog.source != source {
            return Err("测速来源已失效，请重新选择".into());
        }
        self.probe_catalog(state, &catalog)
    }

    // 批量和单节点入口已用同一快照生成过目录。复用该目录，省去重复展开上千条
    // 订阅规则的时间，且校验目标与启动内核使用同一组出口。
    pub(crate) fn probe_catalog(
        &self,
        mut state: AppState,
        catalog: &Catalog,
    ) -> Result<ProbeAccess, String> {
        if catalog.issue.is_some() {
            return Err("测速来源已失效，请重新选择".into());
        }
        state.selection.mode = Mode::Global;
        // 下方会清除订阅，先取出用户实际配置的 DNS、分域解析及 IP 协议族。
        // 仅修改测速快照。新装和升级都走同一条拨号路径，多个解析地址可并行建连，
        // 旧配置中的嗅探和自动组计时开关不参与手动 HEAD，也不改写日常流量的设置。
        let mut network = crate::profile_patch::effective_network(&state, &catalog.source)?;
        network.tcp_concurrent = true;
        network.sniff = false;
        network.unified_delay = false;
        network.dns_log = false;
        state.settings.network = network;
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
        let _guard = self.lifecycle.lock().unwrap();
        let mut probes = self.probes.lock().unwrap();
        let uplink = self.uplink.lock().unwrap().clone();
        // 固定端口的上次测速、收藏和本地端口号都不参与本次拨号。只以节点身份、
        // 实际代理配置和中转关系判定是否需要重新启动，避免丢失热 DNS 缓存。
        let dialers: Vec<_> = state.nodes.iter().map(|n| (&n.id, &n.proxy)).collect();
        let revision = Sha256::digest(
            serde_json::to_vec(&(
                &dialers,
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
        if probe_secret.is_some() {
            // 控制通道通常为应用排行开启进程查询。测速只走 IN-USER，Windows
            // 无需为每条探测连接枚举系统 TCP 表；普通系统代理仍保留进程归属。
            config["find-process-mode"] = json!("off");
            config.as_object_mut().unwrap().remove("sniffer");
        }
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
            // 冷启动常在几十毫秒内就绪。首轮缩短检查间隔，慢机器仍按原频率等待，
            // 不缩短 Windows 安全软件扫描时所需的启动预算。
            let early = probe_secret.is_some() && start.elapsed() < Duration::from_millis(100);
            thread::sleep(Duration::from_millis(if early { 10 } else { 50 }));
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
            let relay = Relay::for_state(state, next.port)?;
            self.activate_proxy(state, relay.port)?;
            *self.system_run.lock().unwrap() = Some(SystemRun {
                relay,
                engine: next,
            });
        }
        Ok(())
    }
    // 手动组与智能组共用内核的选择接口。只改下一条连接的出口，保留监听端口、
    // 已建立的连接、自动组状态和 DNS 缓存，也不需要重新设置系统代理或切换 TUN。
    fn select_member(&self, source: String, group: String, member: String) -> Result<(), String> {
        let _guard = self.lifecycle.lock().unwrap();
        let _writes = self.store.lock_writes();
        let mut state = self.store.data.write().unwrap();
        let catalog = Catalog::new(&state);
        let selected = catalog
            .groups
            .iter()
            .find(|g| {
                catalog.source == source
                    && g.id == group
                    && g.kind == "select"
                    && g.members.contains(&member)
            })
            .ok_or("该组或节点已变化，请重新选择")?;
        let mut next = state.clone();
        next.selection.source.clone_from(&source);
        next.selection
            .choices
            .entry(source)
            .or_default()
            .insert(group.clone(), member.clone());
        let staged = self.store.prepare_snapshot(&next)?;
        let live = self
            .system_run
            .lock()
            .unwrap()
            .as_ref()
            .filter(|_| catalog.mode != Mode::Direct && selected.selected != member)
            .map(|run| (run.relay.runtime, run.engine.channel.0.clone()));
        if let Some((runtime, ep)) = live {
            let switch = |target: &str| runtime.block_on(smart::select(&ep, &group, target));
            let result = switch(&member)
                .map_err(String::from)
                .and_then(|()| staged.commit());
            if let Err(error) = result {
                // PUT 超时也可能已经生效。先切回旧成员，控制连接损坏时用旧快照恢复。
                if switch(&selected.selected).is_err() {
                    self.replace_system(&state)
                        .map_err(|undo| format!("{error}。恢复原线路失败：{undo}"))?;
                }
                return Err(error);
            }
        } else {
            staged.commit()?;
        }
        *state = next;
        Ok(())
    }

    pub(crate) fn set_proxy_restore(&self, enabled: bool) -> Result<(), String> {
        let _guard = self.lifecycle.lock().unwrap();
        let active = self.has_system_proxy();
        self.store.update_preferences(|state| {
            state.settings.restore_system_proxy = enabled;
            state.remember_system_proxy(active);
        })
    }

    // 启动时先处理异常退出留下的系统设置。恢复原设置失败时，不能再次接管网络。
    pub(crate) fn prepare_proxy_startup(&self) -> Result<bool, String> {
        self.restore_proxy()?;
        Ok(self.store.data.read().unwrap().should_resume_system_proxy())
    }

    pub(crate) fn resume_proxy_on_startup(&self) -> Result<(), String> {
        let _guard = self.lifecycle.lock().unwrap();
        let state = self.store.snapshot();
        if !state.should_resume_system_proxy() || self.has_system_proxy() {
            return Ok(());
        }
        let catalog = Catalog::new(&state);
        // 订阅已失效时，不能把另一份订阅的首个节点当成用户上次选择的线路。
        let result = if catalog.mode != Mode::Direct
            && (catalog.source.is_empty() || catalog.source != state.selection.source)
        {
            Err("上次的代理来源已不可用，请重新选择".to_owned())
        } else {
            self.enable_system_locked(state)
        };
        if result.is_err() && !self.has_system_proxy() {
            self.forget_active_proxy()?;
        }
        result
    }

    fn enable_system_locked(&self, mut state: AppState) -> Result<(), String> {
        state.selection.source = Catalog::new(&state).source;
        // 已独立开启局域网共享或 TUN 时，系统代理直接接入同一端口。
        if self.system_entry_active() {
            let active = self.system_run.lock().unwrap();
            let port = active.as_ref().ok_or("系统入口不可用")?.relay.port;
            drop(active);
            self.activate_proxy(&state, port)?;
        } else {
            self.replace_system(&state)?;
        }
        // 在系统确认成功时就写入，以覆盖系统重启未派发退出事件的情况。退出时恢复
        // 操作系统原设置不等于用户主动关闭，所以重复 shutdown 也不能覆盖这次记录。
        {
            let mut current = self.store.data.write().unwrap();
            current.selection = state.selection;
            current.remember_system_proxy(true);
        }
        self.store.save()?;
        self.store.log("[系统代理] 已开启独立系统入口");
        Ok(())
    }

    fn forget_active_proxy(&self) -> Result<(), String> {
        if self.store.data.read().unwrap().resume_system_proxy {
            self.store
                .update_preferences(|s| s.remember_system_proxy(false))?;
        }
        Ok(())
    }

    pub fn apply_system(self: &Arc<Self>, request: SystemRequest) -> Result<(), String> {
        match request {
            SystemRequest::Select {
                source,
                group,
                member,
            } => return self.select_member(source, group, member),
            SystemRequest::Disable => return self.disable_system(),
            SystemRequest::Enable => {
                let _guard = self.lifecycle.lock().unwrap();
                return self.enable_system_locked(self.store.snapshot());
            }
            _ => (),
        }
        self.edit_nodes_saved(|state| {
            match request {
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
        })
    }
    pub fn disable_system(&self) -> Result<(), String> {
        let _guard = self.lifecycle.lock().unwrap();
        self.restore_proxy()?;
        if !self.tun_active() && !self.lan_active() {
            self.system_run.lock().unwrap().take();
        }
        self.forget_active_proxy()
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
        if !self.system_entry_active() && !self.has_system_proxy() && !self.tun_active() {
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
                "系统代理、局域网代理或 TUN 正在使用该订阅，请先切换来源或关闭相关入口".into(),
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

// 只构造状态和不可用的来源，不触发操作系统授权或写入本机网络配置。
#[cfg(test)]
#[test]
fn startup_restores_only_opted_in_system_proxy() {
    let root = std::env::temp_dir().join(crate::state::new_id());
    let file = root.join("state.json");
    let store = StateStore::from_file(file.clone());
    let manager = CoreManager::new(store.clone());
    let mut old = serde_json::to_value(store.snapshot()).unwrap();
    old.as_object_mut().unwrap().remove("resumeSystemProxy");
    old["settings"]
        .as_object_mut()
        .unwrap()
        .remove("restoreSystemProxy");
    let mut legacy: AppState = serde_json::from_value(old).unwrap();
    legacy.remember_system_proxy(true);
    assert!(!legacy.should_resume_system_proxy());
    assert!(!manager.prepare_proxy_startup().unwrap());
    manager.set_proxy_restore(true).unwrap();
    assert!(!manager.prepare_proxy_startup().unwrap());
    store
        .update_preferences(|s| {
            s.running = true;
            s.settings.allow_lan = true;
        })
        .unwrap();
    assert!(!manager.prepare_proxy_startup().unwrap());
    store
        .update_preferences(|s| {
            s.running = false;
            s.selection.source = "missing".into();
            s.remember_system_proxy(true);
        })
        .unwrap();
    manager.shutdown().unwrap();
    manager.shutdown().unwrap();
    let reloaded = StateStore::from_file(file.clone());
    let restarted = CoreManager::new(reloaded.clone());
    assert!(restarted.prepare_proxy_startup().unwrap());
    assert!(restarted.resume_proxy_on_startup().is_err());
    assert!(!restarted.system_entry_active() && !restarted.tun_active());
    assert!(!reloaded.snapshot().running && !reloaded.snapshot().should_resume_system_proxy());
    assert!(reloaded.snapshot().settings.restore_system_proxy);
    for disable_preference in [false, true] {
        reloaded
            .update_preferences(|s| s.remember_system_proxy(true))
            .unwrap();
        assert!(restarted.prepare_proxy_startup().unwrap());
        if disable_preference {
            restarted.set_proxy_restore(false).unwrap();
        } else {
            restarted.disable_system().unwrap();
        }
        let saved = StateStore::from_file(file.clone()).snapshot();
        assert_eq!(saved.settings.restore_system_proxy, !disable_preference);
        assert!(!saved.resume_system_proxy);
    }
    fs::remove_dir_all(root).unwrap();
}

// 两条上游都只回显各自的标记。验证换线后的新连接、仍在传输的旧连接和落盘失败回滚。
#[cfg(all(test, not(feature = "signed-helpers")))]
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn manual_choice_keeps_listener_and_open_tunnels() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};
    async fn upstream(label: u8) -> u16 {
        let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = socket.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = socket.accept().await {
                tokio::spawn(async move {
                    let mut stream = BufReader::new(stream);
                    let mut line = String::new();
                    while stream.read_line(&mut line).await.unwrap_or_default() > 0 {
                        if line == "\r\n" {
                            break;
                        }
                        line.clear();
                    }
                    stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
                    while stream.read_u8().await.is_ok() {
                        stream.write_u8(label).await.unwrap();
                    }
                });
            }
        });
        port
    }
    async fn open(port: u16) -> BufReader<TcpStream> {
        let mut client = BufReader::new(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
        client
            .write_all(b"CONNECT example.invalid:443 HTTP/1.1\r\nHost: example.invalid:443\r\n\r\n")
            .await
            .unwrap();
        let mut header = String::new();
        while !header.ends_with("\r\n\r\n") {
            assert!(client.read_line(&mut header).await.unwrap() > 0);
        }
        assert!(header.starts_with("HTTP/1.1 200"));
        client
    }
    async fn check(client: &mut BufReader<TcpStream>, label: u8) {
        client.write_u8(b'!').await.unwrap();
        assert_eq!(client.read_u8().await.unwrap(), label);
    }
    let root = std::env::temp_dir().join(crate::state::new_id());
    let file = root.join("state.json");
    let store = StateStore::from_file(file.clone());
    let manager = CoreManager::new(store.clone());
    let raw = format!(
        "proxies: [{{name: A, type: http, server: 127.0.0.1, port: {}}},{{name: B, type: http, server: 127.0.0.1, port: {}}}]",
        upstream(b'A').await,
        upstream(b'B').await
    );
    let nodes = crate::parser::parse_import(&raw, None).unwrap();
    let (a, b) = (nodes[0].id.clone(), nodes[1].id.clone());
    store.data.write().unwrap().nodes = nodes;
    let engine = manager.prepare_system(&store.snapshot()).unwrap();
    let relay = Relay::open(engine.port).unwrap();
    let port = relay.port;
    *manager.system_run.lock().unwrap() = Some(SystemRun { relay, engine });
    let binding = manager.system_binding();
    let choose = |member: String| {
        let manager = manager.clone();
        tokio::task::spawn_blocking(move || {
            manager.apply_system(SystemRequest::Select {
                source: "manual".into(),
                group: "default".into(),
                member,
            })
        })
    };
    tokio::time::timeout(Duration::from_secs(15), async {
        let mut old = open(port).await;
        check(&mut old, b'A').await;
        choose(b.clone()).await.unwrap().unwrap();
        assert!(manager.system_binding() == binding);
        check(&mut open(port).await, b'B').await;
        check(&mut old, b'A').await;
        assert_eq!(
            Catalog::new(&StateStore::from_file(file.clone()).snapshot()).groups[0].selected,
            b
        );
        assert!(choose("missing".into()).await.unwrap().is_err());
        fs::rename(&file, root.join("saved.json")).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(choose(a).await.unwrap().is_err());
        assert_eq!(Catalog::new(&store.snapshot()).groups[0].selected, b);
        check(&mut open(port).await, b'B').await;
        check(&mut old, b'A').await;
    })
    .await
    .unwrap();
    assert!(!manager.has_system_proxy());
    drop(manager);
    fs::remove_dir_all(root).unwrap();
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
        assert_eq!(actual["find-process-mode"], "always");
        // 用真实隔离内核分别模拟全新默认值和升级保留的网络开关。DNS 以所选
        // 来源为准，改变收藏、端口测速值、自动组参数不应触发重新启动。
        let probe = manager.probe_endpoint(s.clone(), source).unwrap();
        let cfg: Value =
            serde_yaml::from_slice(&fs::read(probe.engine.dir.join("system.yaml")).unwrap())
                .unwrap();
        assert_eq!(cfg["find-process-mode"], "off");
        assert_eq!(cfg["tcp-concurrent"], true);
        assert_eq!(cfg["dns"], actual["dns"]);
        assert!(cfg.get("sniffer").is_none());
        let mut upgraded = s.clone();
        upgraded.settings.network.sniff = true;
        upgraded.settings.network.tcp_concurrent = true;
        upgraded.settings.network.unified_delay = true;
        upgraded.nodes[0].favorite = true;
        upgraded.nodes[0].delay_ms = Some(87);
        let warm = manager.probe_endpoint(upgraded, source).unwrap();
        assert!(Arc::ptr_eq(&probe.engine, &warm.engine));
        assert!(!s.settings.network.tcp_concurrent);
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
    drop(manager);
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

// 使用用户态内核和隔离的状态目录。与真实启用入口走同一条绑定路径，
// 但不修改任何系统代理、网络服务或 TUN 设置。
#[cfg(all(test, not(feature = "signed-helpers")))]
#[test]
fn configured_relay_reuses_its_number_and_rejects_collisions() {
    let root = std::env::temp_dir().join(crate::state::new_id());
    let store = StateStore::from_file(root.join("state.json"));
    let manager = CoreManager::new(store.clone());
    let mut state = store.snapshot();
    let (port, held) = reserve_test_port();
    state.settings.system_port = port;
    state.selection.mode = Mode::Direct;
    assert!(manager.check_port_change(&state, port).is_err());
    assert!(
        manager
            .set_lan(Some((Ipv4Addr::UNSPECIFIED, port)))
            .is_err()
    );
    assert!(manager.set_lan(Some((Ipv4Addr::LOCALHOST, port))).is_err());
    assert!(!manager.system_entry_active());
    let engine = manager.prepare_system(&state).unwrap();
    assert_ne!(engine.port, port);
    assert!(Relay::for_state(&state, engine.port).is_err());
    drop(held);
    manager.check_port_change(&state, port).unwrap();
    store
        .update_preferences(|s| s.settings.system_port = port)
        .unwrap();
    assert_eq!(
        StateStore::from_file(root.join("state.json"))
            .snapshot()
            .settings
            .system_port,
        port
    );
    for _ in 0..3 {
        let relay = Relay::for_state(&state, engine.port).unwrap();
        assert_eq!(relay.port, port);
        assert!(relay.lan.is_none());
        assert!(handshake(port));
        assert!(Relay::for_state(&state, engine.port).is_err());
    }
    drop(engine);
    let _ = fs::remove_dir_all(root);
}

// 手工指定才在真实网卡上监听。唯一出口是本机测试节点，不导入订阅，也不让
// 其它设备借用本机公网出口。保留一个已连接的客户端验证关闭共享会立即撤销访问。
#[cfg(all(test, not(feature = "signed-helpers")))]
#[test]
#[ignore = "需要具有私网 IPv4 的网卡，使用隔离的本机测试节点"]
fn lan_only_uses_system_port_and_leaves_fixed_ports_stopped() {
    use std::{io::Write, net::TcpStream};
    let ip = crate::lan::addresses().unwrap()[0].ip;
    let root = std::env::temp_dir().join(crate::state::new_id());
    let store = StateStore::from_file(root.join("state.json"));
    let manager = CoreManager::new(store.clone());
    let (port, reservation) = reserve_test_port();
    let (fixed, unrelated) = reserve_test_port();
    let mut nodes = crate::parser::parse_import(
        "proxies:\n - {name: Local, type: http, server: 127.0.0.1, port: 9}",
        None,
    )
    .unwrap();
    nodes[0].enabled = true;
    nodes[0].local_port = fixed;
    {
        let mut state = store.data.write().unwrap();
        state.nodes = nodes;
        state.selection.mode = Mode::Global;
        state.settings.system_port = port;
    }
    let address = Some((ip, port));
    assert!(manager.set_lan(Some((ip, fixed))).is_err());
    drop(reservation);
    let occupied = TcpListener::bind((ip, port)).unwrap();
    assert!(manager.set_lan(address).is_err());
    assert!(!manager.system_entry_active());
    assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok());
    drop(occupied);
    for _ in 0..2 {
        manager.set_lan(address).unwrap();
        assert_eq!(manager.system_entry(), json!({"port":port,"lanIp":ip}));
        assert!(!manager.has_system_proxy());
        assert!(!store.snapshot().running && !store.snapshot().settings.allow_lan);
        assert!(manager.check_port_change(&store.snapshot(), 7891).is_err());
        assert!(
            manager
                .listening_port(&store.snapshot().nodes[0].id)
                .is_none()
        );
        manager.restart_cores(RestartScope::System).unwrap();
        assert!(handshake(port));
        let mut peer = TcpStream::connect((ip, port)).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        peer.write_all(&[5, 1, 0]).unwrap();
        let mut answer = [0; 2];
        peer.read_exact(&mut answer).unwrap();
        assert_eq!(answer, [5, 0]);
        manager.set_lan(None).unwrap();
        assert!(!manager.system_entry_active());
        match peer.read(&mut answer) {
            Ok(0) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) => {}
            other => panic!("关闭后客户端连接未撤销 {other:?}"),
        }
        assert!(
            TcpStream::connect_timeout(&(ip, port).into(), Duration::from_millis(500)).is_err()
        );
    }
    drop(unrelated);
    let _ = fs::remove_dir_all(root);
}
