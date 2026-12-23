//! 固定入口共享一个 mihomo。按绑定版本分配入站标签，变更时先撤掉旧规则，
//! 旧的半开握手即使稍后才发送目标，也只能命中 MATCH,REJECT。
use super::*;
use crate::traffic::Endpoint;
use crate::{advanced, state::ProxyNode};
use std::{
    collections::{HashSet, VecDeque},
    net::{TcpListener, UdpSocket},
    path::Path,
};

pub(super) type Reserved = (TcpListener, UdpSocket);
#[derive(Default)]
pub(super) struct Runtime {
    pub(super) config: Value,
    tags: HashMap<u16, String>,
    backend: HashMap<u16, u16>,
    backend_held: Vec<Reserved>,
}
fn routes(s: &AppState) -> HashMap<u16, &ProxyNode> {
    s.nodes
        .iter()
        .filter(|n| n.enabled)
        .map(|n| (n.local_port, n))
        .collect()
}
// 前置节点通常没有分配本地端口。只比较端口所属节点会遗漏中转凭据变化、
// 候选切换和依赖丢失，导致老连接继续使用更新前的凭据。
fn same_path(a: Result<Vec<&ProxyNode>, &str>, b: Result<Vec<&ProxyNode>, &str>) -> bool {
    match (a, b) {
        (Ok(a), Ok(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(x, y)| x.id == y.id && x.proxy == y.proxy)
        }
        (Err(_), Err(_)) => true,
        _ => false,
    }
}

fn same(a: &AppState, x: &ProxyNode, b: &AppState, y: &ProxyNode) -> bool {
    a.port_rules == b.port_rules
        && x.id == y.id
        && x.proxy == y.proxy
        && same_path(advanced::port_path(a, x), advanced::port_path(b, y))
}
fn changes(a: &AppState, b: &AppState) -> HashSet<u16> {
    let before = routes(a);
    let after = routes(b);
    before
        .keys()
        .chain(after.keys())
        .copied()
        .filter(|p| !matches!((before.get(p),after.get(p)),(Some(x),Some(y)) if same(a,x,b,y)))
        .chain(
            a.blocked()
                .into_iter()
                .filter(|p| !b.ports.get(p).is_some_and(|m| m.missing.is_some())),
        )
        .chain(
            b.blocked()
                .into_iter()
                .filter(|p| !a.ports.get(p).is_some_and(|m| m.missing.is_some())),
        )
        .collect()
}
pub(super) fn changed(a: &AppState, b: &AppState) -> bool {
    if !changes(a, b).is_empty() {
        return true;
    }
    // 不在使用的候选也必须同步给测速接口。只替换内核中的备用副本，
    // 仍在工作的前台转发器和入口标签继续复用。
    if a.advanced.ports != b.advanced.ports {
        return true;
    }
    if !a.advanced.ports.values().any(|r| !r.candidates.is_empty()) {
        return false;
    }
    let before = a
        .nodes
        .iter()
        .map(|n| (&n.id, n))
        .collect::<HashMap<_, _>>();
    let after = b
        .nodes
        .iter()
        .map(|n| (&n.id, n))
        .collect::<HashMap<_, _>>();
    a.advanced
        .ports
        .iter()
        .filter(|(_, r)| !r.candidates.is_empty())
        .any(|(id, r)| {
            std::iter::once(id).chain(&r.candidates).any(|key| {
                let via = if key == id { r.via.as_deref() } else { None };
                match (before.get(key), after.get(key)) {
                    (Some(x), Some(y)) => {
                        !same_path(advanced::path(a, x, via), advanced::path(b, y, via))
                    }
                    (None, None) => false,
                    _ => true,
                }
            })
        })
}
pub(super) fn reserve(bind: &str, p: u16) -> Result<Reserved, String> {
    let err = |_| format!("本地端口 {p} 已占用，请先释放端口");
    let tcp = TcpListener::bind((bind, p)).map_err(err)?;
    let udp = UdpSocket::bind((bind, tcp.local_addr().map_err(err)?.port())).map_err(err)?;
    Ok((tcp, udp))
}
pub(super) fn internal_listener(occupied: &HashSet<u16>) -> Result<(u16, Reserved), String> {
    // Windows 连续请求临时 TCP 端口时，可能整段号码已被 UDP 占用。优先在
    // 常用动态范围以下分散选取，避免把同一段连续的冲突反复交给内核。
    // 其他系统仍优先让系统分配。两条路径都只探测回环地址，不更改用户端口。
    let automatic = std::iter::repeat_n(0, if cfg!(windows) { 0 } else { 4 });
    let offset = uuid::Uuid::new_v4().as_u128() as u32;
    // 257 与 16384 互质，256 次尝试不会重复。随机起点让并行启动的实例分散，
    // 同时避开管理接口和默认固定端口。自定义动态范围仍以实际绑定结果为准。
    let spread = (0..256).map(|i| 32_768 + (offset.wrapping_add(i * 257) % 16_384) as u16);
    reserve_first(
        occupied,
        automatic.chain(spread).chain(std::iter::repeat_n(0, 64)),
    )
}

fn reserve_first(
    occupied: &HashSet<u16>,
    candidates: impl Iterator<Item = u16>,
) -> Result<(u16, Reserved), String> {
    for candidate in candidates {
        // 0 表示由系统挑选，必须在绑定后再检查实际分到的号码。
        if candidate != 0 && occupied.contains(&candidate) {
            continue;
        }
        if let Ok(pair) = reserve("127.0.0.1", candidate) {
            let p = pair.0.local_addr().map_err(|e| e.to_string())?.port();
            if !occupied.contains(&p) {
                return Ok((p, pair));
            }
        }
    }
    Err("没有可用的回环端口".into())
}

pub(super) fn plan(
    state: &AppState,
    socket: &Endpoint,
    uplink: Option<&str>,
    previous: Option<(&AppState, &Runtime)>,
) -> Result<Runtime, String> {
    let enabled_nodes: Vec<_> = state.nodes.iter().filter(|node| node.enabled).collect();
    if enabled_nodes.is_empty() && state.blocked().is_empty() {
        return Err("请先启用至少一个代理节点".into());
    }

    let mut occupied_ports = state
        .blocked()
        .into_iter()
        .collect::<std::collections::HashSet<_>>();
    for node in &enabled_nodes {
        if node.local_port == 0 {
            return Err(format!("节点「{}」尚未分配本地端口", node.name));
        }
        if !occupied_ports.insert(node.local_port) {
            return Err(format!("多个已启用节点使用了本地端口 {}", node.local_port));
        }
    }

    let mut proxies = advanced::Proxies::default();
    let mut listeners = Vec::<Value>::new();
    let bind = "127.0.0.1";
    let modified = previous
        .map(|(old, _)| changes(old, state))
        .unwrap_or_default();
    let mut next = Runtime::default();
    // 内核内部端口也要避让系统入口，但不能把系统入口加进固定端口的监听列表。
    let mut unavailable = occupied_ports.clone();
    unavailable.insert(state.settings.system_port);
    for p in &occupied_ports {
        let tag = previous
            .and_then(|(_, r)| r.tags.get(p))
            .filter(|_| !modified.contains(p))
            .cloned()
            .unwrap_or_else(|| format!("listener-{p}-{}", crate::state::new_id()));
        next.tags.insert(*p, tag);
        let backend = if let Some(internal) = previous
            .and_then(|(_, r)| r.backend.get(p))
            .filter(|_| !modified.contains(p))
        {
            *internal
        } else {
            let (internal, pair) = internal_listener(&unavailable)?;
            next.backend_held.push(pair);
            internal
        };
        next.backend.insert(*p, backend);
    }

    for node in enabled_nodes {
        // 内部规则只看端口号。主节点、候选和跨来源中转使用独立别名，
        // 因此相同名称的订阅不会冲突，备用出口也没有额外的本机监听端口。
        proxies.add(
            format!("ps-{}", node.local_port),
            advanced::port_path(state, node),
        );
        if let Some(route) = state
            .advanced
            .ports
            .get(&node.id)
            .filter(|r| !r.candidates.is_empty())
        {
            proxies.add(
                advanced::scout(node),
                advanced::path(state, node, route.via.as_deref()),
            );
            for id in &route.candidates {
                if let Some(n) = state.nodes.iter().find(|n| &n.id == id) {
                    proxies.add(crate::profile::alias(id), advanced::path(state, n, None));
                }
            }
        }
        listeners.push(json!({"name":next.tags[&node.local_port],"type":"mixed","listen":bind,"port":next.backend[&node.local_port]}));
    }

    // 先核对入站标签，再进入该端口的规则。不能把 DIRECT 放在顶层，
    // 否则失效端口、旧连接或丢失中转的链路可能绕过原有的拒绝保护。
    let mut routes = Vec::new();
    let mut tables = serde_json::Map::new();
    for node in state.nodes.iter().filter(|n| n.enabled) {
        let p = node.local_port;
        let tag = &next.tags[&p];
        let bound = format!("ps-{p}");
        if state.port_rules.is_empty() || advanced::port_blocked(state, node) {
            routes.push(format!("IN-NAME,{tag},{bound}"));
            continue;
        }
        let name = format!("fixed-{p}");
        let mut scoped = crate::routing::compile_ports(&state.port_rules, &bound)?;
        // 代理动作和未命中的请求都保留原端口出口，绝不借用系统选择器。
        scoped.push(format!("MATCH,{bound}"));
        routes.push(format!("SUB-RULE,(IN-NAME,{tag}),{name}"));
        tables.insert(name, json!(scoped));
    }
    // 缺失节点继续占住原入口，显式拒绝请求。其他代理、系统规则和自动分配均不能接管它。
    for port in state.blocked() {
        listeners.push(json!({"name":next.tags[&port],"type":"mixed","listen":bind,"port":next.backend[&port]}));
        routes.push(format!("IN-NAME,{},REJECT", next.tags[&port]));
    }
    routes.push("MATCH,REJECT".into());
    let mut mihomo = json!({"mode":"rule","log-level":"info","ipv6":true,"proxies":proxies.values,"listeners":listeners,"rules":routes});
    if !tables.is_empty() {
        mihomo["sub-rules"] = Value::Object(tables);
        mihomo["geodata-mode"] = json!(true);
        mihomo["geo-auto-update"] = json!(false);
    }
    crate::tun::bind_outbound(&mut mihomo, uplink);
    socket.configure(&mut mihomo);
    next.config = mihomo;
    Ok(next)
}

fn alive(child: &ManagedChild) -> bool {
    matches!(child.process.lock().unwrap().try_wait(), Ok(None))
}

fn ready(child: &ManagedChild, mut check: impl FnMut() -> bool) -> Result<(), String> {
    let start = Instant::now();
    loop {
        if !alive(child) {
            return Err(format!("{} 启动退出，请检查节点配置", child.name));
        }
        if check() && alive(child) {
            return Ok(());
        }
        if start.elapsed() >= START_TIMEOUT {
            return Err(format!("{} 本地握手未通过", child.name));
        }
        thread::sleep(Duration::from_millis(60));
    }
}

impl Runtime {
    fn reserve_new(&self, old: Option<&Runtime>, lan: bool) -> Result<Vec<Reserved>, String> {
        let bind = if lan { "0.0.0.0" } else { "127.0.0.1" };
        self.tags
            .keys()
            .filter(|p| old.is_none_or(|o| !o.tags.contains_key(p)))
            .map(|p| reserve(bind, *p))
            .collect()
    }
    fn check(&self) -> bool {
        self.backend.values().all(|p| system_runtime::handshake(*p))
    }
}

// 只访问本次实例的私有控制通道。控制器从自己的运行目录读配置，HTTP 请求不携带订阅内容。
// 在独立线程进入短生命周期运行时，兼容来自异步 API、托盘与同步恢复线程的调用。
fn control(ep: &Endpoint, dir: &Path, config: &Value) -> Result<(), String> {
    let file = dir.join(format!("{}.json", crate::state::new_id()));
    write_private(&file, &config.to_string())?;
    let result = thread::scope(|scope| {
        scope
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| "无法创建重载任务")?
                    .block_on(async {
                        let builder = reqwest::Client::builder()
                            .no_proxy()
                            .redirect(reqwest::redirect::Policy::none())
                            .timeout(Duration::from_secs(4));
                        #[cfg(unix)]
                        let builder = builder.unix_socket(ep.path.clone());
                        let client = builder.build().map_err(|_| "控制通道不可用")?;
                        let host = if ep.secret.is_empty() {
                            "localhost".to_string()
                        } else {
                            ep.path.display().to_string()
                        };
                        let request = |method, path: &str| {
                            let r = client.request(method, format!("http://{host}/{path}"));
                            if ep.secret.is_empty() {
                                r
                            } else {
                                r.bearer_auth(&ep.secret)
                            }
                        };
                        use reqwest::Method;
                        request(Method::PUT, "configs?force=true")
                            .json(&json!({"path":file}))
                            .send()
                            .await
                            .and_then(|r| r.error_for_status())
                            .map_err(|_| "内核拒绝更新或控制通道未响应")?;
                        Ok::<_, String>(())
                    })
            })
            .join()
    })
    .unwrap_or_else(|_| Err("控制通道中断".into()));
    let _ = fs::remove_file(file);
    result
}

fn write_private(path: &Path, contents: &str) -> Result<(), String> {
    use std::io::Write;
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .and_then(|mut file| file.write_all(contents.as_bytes()))
        .map_err(|_| "写入内核临时配置失败".into())
}

impl CoreManager {
    // 每次启动使用独立文件，完成握手后立即删除，失败时也回收当前进程。
    fn boot(
        &self,
        name: &str,
        config: &str,
        held: Vec<Reserved>,
        check: impl FnMut() -> bool,
    ) -> Result<ManagedChild, String> {
        let dir = self.store.directory().join("runtime");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = dir.join(format!("{}.json", crate::state::new_id()));
        let path = extract_core("mihomo")?;
        write_private(&file, config)?;
        let outcome = (|| {
            let f = file.to_str().ok_or("配置路径无效")?;
            drop(held);
            let child = self.spawn(
                name,
                &path,
                ["-d", dir.to_str().ok_or("运行目录无效")?, "-f", f],
            )?;
            if let Err(e) = ready(&child, check) {
                terminate(&child);
                return Err(e);
            }
            Ok(child)
        })();
        let _ = fs::remove_file(file);
        outcome
    }

    // 相同端口、相同节点，也可能经历了 A → B → A 两次切换。复用每次实际换绑才更新的
    // 入站标签区分不同会话；无关端口发生变化时，原标签不变，正在进行的检测可以继续。
    // 结合本机端口策略的版本，变更认证或配额引起的中断不计入远端节点的失败次数。
    pub(crate) fn fixed_binding(&self, id: &str) -> Option<(u16, String)> {
        let current = self.fixed.lock().unwrap();
        let port = self.listening_port(id)?;
        let mut tag = current.tags.get(&port)?.clone();
        if let Some(gate) = self.access.gate(port) {
            tag.push('/');
            tag.push_str(gate.probe_revision()?);
        }
        Some((port, tag))
    }

    // 热重载保留同一控制通道。回包可能带着旧连接的 ps-端口别名；此时只有内核
    // 实际命中的 InName 规则标签能区分旧绑定和新绑定。一次加锁校验整批，避免每
    // 500 毫秒复制全部监听配置，或把旧连接错误记在新账号下。
    pub(crate) fn retain_current_bindings<T>(
        &self,
        rows: &mut Vec<T>,
        payload: impl Fn(&T) -> Option<&str>,
    ) {
        if rows.is_empty() {
            return;
        }
        let fixed = self.fixed.lock().unwrap();
        rows.retain(|row| {
            let Some(tag) = payload(row).filter(|s| s.starts_with("listener-")) else {
                return true;
            };
            let port = tag
                .strip_prefix("listener-")
                .and_then(|s| s.split_once('-'))
                .and_then(|(p, _)| p.parse::<u16>().ok());
            port.and_then(|p| fixed.tags.get(&p))
                .is_some_and(|current| current == tag)
        });
    }

    fn install_fixed(&self, state: &AppState, plan: Runtime) {
        *self.listeners.lock().unwrap() = state
            .nodes
            .iter()
            .filter(|n| n.enabled)
            .map(|n| (n.id.clone(), n.local_port))
            .collect();
        *self.fixed.lock().unwrap() = plan;
        *self.applied.lock().unwrap() = Some(state.clone());
    }

    // 只安装端口规则实际引用的地理库。构造一份临时规则清单给资源检查，
    // 复用同一套缓存完整性校验，不把订阅的远程规则集装入固定入口。
    fn prepare_port_geo(&self, state: &AppState) -> Result<(), String> {
        if state.port_rules.is_empty() {
            return Ok(());
        }
        let rules = crate::routing::compile_ports(&state.port_rules, "bound")?;
        let root = self.store.directory();
        let dir = root.join("runtime");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        crate::resources::configure(state, "", &mut json!({"rules":rules}), Some((root, &dir)))
    }

    pub(super) fn start_locked(self: &Arc<Self>) -> Result<(), String> {
        let state = self.store.snapshot();
        let channel = crate::traffic::Channel::new()?;
        let mut next = plan(
            &state,
            &channel.0,
            self.uplink.lock().unwrap().as_deref(),
            None,
        )?;
        self.prepare_port_geo(&state)?;
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.stop_processes();
        let opened = self.front.prepare(
            next.reserve_new(None, state.settings.allow_lan)?,
            &self.access,
        )?;
        let held = std::mem::take(&mut next.backend_held);
        let child = self.boot("mihomo", &next.config.to_string(), held, || next.check())?;
        *self.children.lock().unwrap() = vec![child];
        self.traffic.lock().unwrap().channel = Some(channel);
        self.front.install(opened, &next.backend);
        if !next.tags.keys().all(|p| system_runtime::handshake(*p)) {
            self.stop_processes();
            return Err("固定端口回环中继未响应".into());
        }
        self.install_fixed(&state, next);
        self.store.data.write().unwrap().running = true;
        self.fixed_health.lock().unwrap().checked = Some(Instant::now());
        self.store.log("[应用] 固定端口握手通过");
        Self::monitor(Arc::clone(self), generation);
        Ok(())
    }

    pub(super) fn reload_fixed(&self, state: &AppState) -> Result<(), String> {
        let ep = self
            .traffic
            .lock()
            .unwrap()
            .channel
            .as_ref()
            .ok_or("固定端口控制通道已关闭")?
            .0
            .clone();
        let dir = self.store.directory().join("runtime");
        let mut saved = self.applied.lock().unwrap();
        let old = saved.as_ref().ok_or("没有正在运行的端口配置")?;
        let current = self.fixed.lock().unwrap();
        let mut applied = state.clone();
        // LAN 权限只在用户明确重启后改变，订阅刷新不能顺便扩大监听范围。
        applied.settings.allow_lan = old.settings.allow_lan;
        let mut next = plan(
            &applied,
            &ep,
            self.uplink.lock().unwrap().as_deref(),
            Some((old, &current)),
        )?;
        if old.port_rules != applied.port_rules {
            self.prepare_port_geo(&applied)?;
        }
        let modified = changes(old, &applied);
        let opened = self.front.prepare(
            next.reserve_new(Some(&current), applied.settings.allow_lan)?,
            &self.access,
        )?;
        // 入口由应用持有，内核只监听回环临时端口。每个变更的绑定都使用全新的
        // 后端端口和标签，因此一次更新即可，不存在同端口先绑后关的冲突窗口。
        let _gate = self.front.pause()?;
        next.backend_held.clear();
        let result = control(&ep, &dir, &next.config).and_then(|_| {
            if next.check() {
                Ok(())
            } else {
                Err("新入口本机握手失败".to_owned())
            }
        });
        if let Err(e) = result {
            if control(&ep, &dir, &current.config).is_err() || !current.check() {
                self.front.isolate(|_| true);
                self.stop_child("mihomo");
                self.listeners.lock().unwrap().clear();
                return Err(format!("{e}，已隔离异常内核，等待自动恢复"));
            }
            return Err(e);
        }
        self.publish_fixed(opened, &next);
        *self.listeners.lock().unwrap() = applied
            .nodes
            .iter()
            .filter(|n| n.enabled)
            .map(|n| (n.id.clone(), n.local_port))
            .collect();
        // 不让上一位端口使用者的健康记录转移到新账号。
        for c in self
            .children
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.name == "mihomo")
        {
            c.upstream.lock().unwrap().forget(&modified);
        }
        *saved = Some(applied);
        drop(current);
        *self.fixed.lock().unwrap() = next;
        self.fixed_health.lock().unwrap().checked = Some(Instant::now());
        Ok(())
    }

    fn stop_child(&self, name: &str) {
        let mut children = self.children.lock().unwrap();
        if let Some(i) = children.iter().position(|c| c.name == name) {
            terminate(&children.remove(i));
        }
    }
}
#[derive(Default)]
pub(super) struct Health {
    checked: Option<Instant>,
    warning: Option<String>,
    recent: Option<String>,
}

#[derive(Default)]
struct Budget {
    failures: u8,
    attempts: VecDeque<Instant>,
    reason: Option<&'static str>,
}
impl Budget {
    fn permit(&mut self, now: Instant) -> bool {
        self.attempts
            .retain(|t| now.duration_since(*t) < Duration::from_secs(60));
        if self.attempts.len() >= 3
            || self
                .attempts
                .back()
                .is_some_and(|t| now.duration_since(*t) < Duration::from_secs(6))
        {
            return false;
        }
        self.attempts.push_back(now);
        true
    }
}

impl CoreManager {
    pub(crate) fn port_health(&self) -> Value {
        let fresh = self.traffic.lock().unwrap().snapshot().available;
        let events = self
            .children
            .lock()
            .unwrap()
            .iter()
            .find(|c| c.name == "mihomo")
            .map(|c| c.upstream.lock().unwrap().ports())
            .unwrap_or_default();
        let h = self.fixed_health.lock().unwrap();
        json!({"warning":h.warning,"local":h.warning,
            "lastRecovery":h.recent,"checkedSeconds":h.checked.map(|t|t.elapsed().as_secs()),"fresh":fresh,"events":events})
    }

    fn mark_fixed(&self, msg: Option<String>) {
        let mut h = self.fixed_health.lock().unwrap();
        if h.warning != msg {
            if let Some(s) = &msg {
                self.store.log(format!("[固定端口] {s}"));
            }
            h.warning = msg;
        }
    }

    fn publish_fixed(&self, opened: HashMap<u16, super::fixed_relay::Entry>, runtime: &Runtime) {
        self.front.install(opened, &runtime.backend);
    }

    fn restore_mihomo(&self) -> Result<(), String> {
        self.stop_child("mihomo");
        let applied = self.applied.lock().unwrap();
        applied.as_ref().ok_or("固定端口已关闭")?;
        let mut current = self.fixed.lock().unwrap();
        let held = current
            .backend
            .values()
            .map(|p| reserve("127.0.0.1", *p))
            .collect::<Result<Vec<_>, _>>()?;
        let channel = crate::traffic::Channel::new()?;
        channel.0.configure(&mut current.config);
        let child = self.boot("mihomo", &current.config.to_string(), held, || {
            current.check()
        })?;
        self.children.lock().unwrap().push(child);
        self.publish_fixed(HashMap::new(), &current);
        let mut meter = self.traffic.lock().unwrap();
        *meter = Default::default();
        meter.channel = Some(channel);
        Ok(())
    }

    fn monitor(manager: Arc<Self>, generation: u64) {
        thread::spawn(move || {
            let mut budget = Budget::default();
            let name = "mihomo";
            let mut cursor = 0usize;
            loop {
                thread::sleep(Duration::from_secs(1));
                if manager.generation.load(Ordering::SeqCst) != generation {
                    return;
                }
                let Ok(_guard) = manager.lifecycle.try_lock() else {
                    continue;
                };
                // 用户停止、重启或退出后，旧监控即使刚等到锁也不能复活服务。
                if manager.generation.load(Ordering::SeqCst) != generation {
                    return;
                }
                let runtime = manager.fixed.lock().unwrap();
                let exited = !manager
                    .children
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|c| c.name == name && alive(c));
                // 每秒轮换一组入口，连续失败复查原组，远端超时不参与本机健康判断。
                let mut ports = runtime.tags.keys().copied().collect::<Vec<_>>();
                ports.sort_unstable();
                let ok = !exited
                    && ports
                        .iter()
                        .cycle()
                        .skip(cursor % ports.len().max(1))
                        .take(ports.len().min(8))
                        .all(|p| system_runtime::handshake(*p));
                drop(runtime);
                if ok {
                    manager.mark_fixed(None);
                    budget.failures = 0;
                    budget.reason = None;
                    manager.fixed_health.lock().unwrap().checked = Some(Instant::now());
                    cursor = cursor.wrapping_add(8);
                    continue;
                }
                budget.failures = budget.failures.saturating_add(1);
                if !exited && budget.failures < 2 {
                    manager.mark_fixed(Some(format!("{name} 本地握手超时，正在复检")));
                    continue;
                }
                let reason = *budget.reason.get_or_insert(if exited {
                    "进程退出"
                } else {
                    "握手连续失败"
                });
                // 旧内核死亡时必须先阻断所有入口，防止复用回环端口的进程收到残留请求。
                manager.front.isolate(|_| true);
                manager.listeners.lock().unwrap().clear();
                manager.stop_child(name);
                if !budget.permit(Instant::now()) {
                    manager.mark_fixed(Some(format!("{name} 正在退避，稍后自动重试或手动重启")));
                    continue;
                }
                manager.mark_fixed(Some(format!("{name} {reason}，正在恢复")));
                let state = manager.applied.lock().unwrap().clone();
                let result = manager.restore_mihomo();
                match result {
                    Ok(()) => {
                        if let Some(s) = state {
                            *manager.listeners.lock().unwrap() = s
                                .nodes
                                .iter()
                                .filter(|n| n.enabled)
                                .map(|n| (n.id.clone(), n.local_port))
                                .collect();
                        }
                        budget.failures = 0;
                        budget.reason = None;
                        let msg = format!(
                            "{} · {name} {reason}后已恢复",
                            chrono::Local::now().format("%H:%M:%S")
                        );
                        manager.mark_fixed(None);
                        manager.store.log(format!("[固定端口] {msg}"));
                        let mut h = manager.fixed_health.lock().unwrap();
                        h.recent = Some(msg);
                        h.checked = Some(Instant::now());
                    }
                    Err(e) => manager.mark_fixed(Some(format!("{name} 恢复失败，等待重试 · {e}"))),
                }
            }
        });
    }
}

// 真实内核测试需要在同一号码上同时监听 TCP 与 UDP。系统分配的临时 TCP 端口
// 可能被 DNS 等 UDP 请求占用，也可能在释放后马上被另一个测试的出站连接选中。
// 在常用动态端口范围以下取号，避开 23456–23465 管理接口和默认节点起始区间。
// 进程号分散不同测试进程的起点，原子计数让同进程并行任务即使已放开预留的
// 套接字，也不会立即复用彼此的号码。仍然要实际绑定两个协议，不能只靠数字判空。
#[cfg(test)]
pub(crate) fn reserve_test_port() -> (u16, Reserved) {
    use std::sync::atomic::AtomicUsize;
    const FIRST: usize = 24_000;
    const WIDTH: usize = 8_000;
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let offset = (std::process::id() as usize).wrapping_mul(251);
    for _ in 0..1024 {
        let index = NEXT.fetch_add(1, Ordering::Relaxed);
        let port = (FIRST + offset.wrapping_add(index) % WIDTH) as u16;
        if let Ok(held) = reserve("127.0.0.1", port) {
            return (port, held);
        }
    }
    panic!("未能在 24000–31999 范围内预留测试用回环 TCP 和 UDP 端口，已尝试 1024 次");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_port_reservations_hold_both_protocols_and_do_not_recycle_on_release() {
        let mut seen = HashSet::new();
        for _ in 0..12 {
            let (port, (tcp, udp)) = reserve_test_port();
            let addr = (std::net::Ipv4Addr::LOCALHOST, port);
            assert!((24_000..32_000).contains(&port) && seen.insert(port));
            assert_eq!(tcp.local_addr().unwrap(), addr.into());
            assert_eq!(udp.local_addr().unwrap(), addr.into());
            assert!(TcpListener::bind(addr).is_err());
            assert!(UdpSocket::bind(addr).is_err());
        }
    }

    #[test]
    fn mixed_listener_skips_udp_conflicts_and_offline_reservations() {
        let (busy, (tcp, udp)) = reserve_test_port();
        let (saved, saved_pair) = reserve_test_port();
        let (free, free_pair) = reserve_test_port();
        drop((tcp, saved_pair, free_pair));
        // 强制前 64 次只有 UDP 被占用，随后是暂未运行的固定端口。即使系统
        // 一直返回相同号码，也必须跳过冲突与保留项，并在候选用尽时停止。
        let occupied = HashSet::from([saved]);
        assert!(reserve_first(&occupied, [busy, saved].into_iter()).is_err());
        let candidates = std::iter::repeat_n(busy, 64).chain([saved, free]);
        let (port, held) = reserve_first(&occupied, candidates).unwrap();
        assert_eq!(port, free);
        assert_eq!(held.0.local_addr().unwrap().port(), port);
        assert_eq!(held.1.local_addr().unwrap().port(), port);
        assert_eq!(udp.local_addr().unwrap().port(), busy);
    }

    #[test]
    fn recovery_is_rate_limited_per_engine() {
        let mut fixed = Budget::default();
        let t = Instant::now();
        for (s, ok) in [
            (0, true),
            (5, false),
            (6, true),
            (12, true),
            (59, false),
            (60, true),
        ] {
            assert_eq!(fixed.permit(t + Duration::from_secs(s)), ok);
        }
    }

    #[test]
    fn different_accounts_never_reuse_the_previous_listener_tag() {
        let mut nodes=crate::parser::parse_import("proxies:\n  - {name: old, type: http, server: localhost, port: 8443, username: A}\n  - {name: second, type: http, server: localhost, port: 8444}",None).unwrap();
        for (i, n) in nodes.iter_mut().enumerate() {
            n.enabled = true;
            n.local_port = 20001 + i as u16;
        }
        let s = AppState {
            nodes,
            ..Default::default()
        };
        let channel = crate::traffic::Channel::new().unwrap();
        let before = plan(&s, &channel.0, None, None).unwrap();
        let mut after = s.clone();
        after.nodes[0].proxy["username"] = json!("B");
        let next = plan(&after, &channel.0, None, Some((&s, &before))).unwrap();
        assert_ne!(before.tags[&20001], next.tags[&20001]);
        assert_eq!(before.tags[&20002], next.tags[&20002]);
        assert!(!next.config.to_string().contains(&before.tags[&20001]));
        assert_eq!(next.config["rules"][2], "MATCH,REJECT");
        assert_ne!(before.backend[&20001], next.backend[&20001]);
        assert_eq!(before.backend[&20002], next.backend[&20002]);
    }

    #[cfg(all(
        any(windows, target_os = "macos", target_os = "linux"),
        not(feature = "signed-helpers")
    ))]
    #[test]
    fn real_child_loss_recovers_and_stop_cancels_watch() {
        let root = std::env::temp_dir().join(crate::state::new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let manager = CoreManager::new(store.clone());
        struct Guard(Arc<CoreManager>, std::path::PathBuf);
        impl Drop for Guard {
            fn drop(&mut self) {
                let _ = self.0.stop();
                let _ = fs::remove_dir_all(&self.1);
            }
        }
        let _guard = Guard(manager.clone(), root);
        let mut nodes = crate::parser::parse_import(
            "proxies:\n  - {name: health, type: http, server: 127.0.0.1, port: 9}",
            None,
        )
        .unwrap();
        let (p, held) = reserve_test_port();
        nodes[0].enabled = true;
        nodes[0].local_port = p;
        store.data.write().unwrap().nodes = nodes;
        drop(held);
        manager.start().unwrap();
        // 只终止本测试持有的子进程，验证真实握手、重试，以及用户关闭后的最终状态。
        terminate(&manager.children.lock().unwrap()[0]);
        let start = Instant::now();
        while !manager.port_health()["lastRecovery"].is_string() {
            assert!(
                start.elapsed() < Duration::from_secs(25),
                "{:?}",
                store.logs()
            );
            thread::sleep(Duration::from_millis(100));
        }
        assert!(system_runtime::handshake(p));
        terminate(&manager.children.lock().unwrap()[0]);
        manager.stop().unwrap();
        thread::sleep(Duration::from_millis(1200));
        assert!(manager.children.lock().unwrap().is_empty());
        assert!(!store.snapshot().running);
    }
}
