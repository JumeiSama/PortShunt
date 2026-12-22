//! 固定入口共享一个 mihomo。按绑定版本分配入站标签，变更时先撤掉旧规则，
//! 旧的半开握手即使稍后才发送目标，也只能命中 MATCH,REJECT。
use super::*;
use crate::state::ProxyNode;
use crate::traffic::Endpoint;
use std::{
    collections::{HashSet, VecDeque},
    net::{TcpListener, UdpSocket},
    path::Path,
};

type Reserved = (TcpListener, UdpSocket);
#[derive(Default)]
pub(super) struct Runtime {
    pub(super) config: Value,
    pub(super) xray: Option<String>,
    bridges: HashMap<u16, u16>,
    tags: HashMap<u16, String>,
    held: Vec<Reserved>,
    token: String,
}
fn routes(s: &AppState) -> HashMap<u16, &ProxyNode> {
    s.nodes
        .iter()
        .filter(|n| n.enabled)
        .map(|n| (n.local_port, n))
        .collect()
}
fn same(a: &ProxyNode, b: &ProxyNode) -> bool {
    a.id == b.id && a.proxy == b.proxy && a.xray_outbound == b.xray_outbound
}
fn changes(a: &AppState, b: &AppState) -> HashSet<u16> {
    let before = routes(a);
    let after = routes(b);
    before
        .keys()
        .chain(after.keys())
        .copied()
        .filter(|p| !matches!((before.get(p),after.get(p)),(Some(x),Some(y)) if same(x,y)))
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
    !changes(a, b).is_empty()
}
fn reserve(bind: &str, p: u16) -> Result<Reserved, String> {
    let err = |_| format!("本地端口 {p} 已占用，请先释放端口");
    let tcp = TcpListener::bind((bind, p)).map_err(err)?;
    let udp = UdpSocket::bind((bind, tcp.local_addr().map_err(err)?.port())).map_err(err)?;
    Ok((tcp, udp))
}
fn bridge(occupied: &HashSet<u16>) -> Result<(u16, Reserved), String> {
    // 系统分配临时端口并同时预留 TCP、UDP，避免多个候选或外部程序抢到同一号码。
    for _ in 0..64 {
        if let Ok(pair) = reserve("127.0.0.1", 0) {
            let p = pair.0.local_addr().map_err(|e| e.to_string())?.port();
            if !occupied.contains(&p) {
                return Ok((p, pair));
            }
        }
    }
    Err("没有可用的 Xray 回环端口".into())
}

pub(super) fn plan(
    state: &AppState,
    socket: &Endpoint,
    uplink: Option<&str>,
    previous: Option<(&AppState, &Runtime)>,
    replace_xray: bool,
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

    let mut proxies = Vec::<Value>::new();
    let mut listeners = Vec::<Value>::new();
    let mut inbounds = Vec::<Value>::new();
    let mut outbounds = Vec::<Value>::new();
    let mut rules = Vec::<Value>::new();
    let ports = enabled_nodes
        .iter()
        .map(|n| n.local_port)
        .collect::<Vec<_>>();
    let mut has_xray = false;
    let bind = if state.settings.allow_lan {
        "0.0.0.0"
    } else {
        "127.0.0.1"
    };
    let modified = previous
        .map(|(old, _)| changes(old, state))
        .unwrap_or_default();
    let reuse =
        previous.filter(|(old, _)| {
            !replace_xray
                && !old.nodes.iter().chain(state.nodes.iter()).any(|n| {
                    n.enabled && n.xray_outbound.is_some() && modified.contains(&n.local_port)
                })
        });
    let mut next = Runtime {
        token: reuse
            .map(|(_, r)| r.token.clone())
            .unwrap_or_else(crate::state::new_id),
        ..Default::default()
    };
    for p in &occupied_ports {
        let tag = previous
            .and_then(|(_, r)| r.tags.get(p))
            .filter(|_| !modified.contains(p))
            .cloned()
            .unwrap_or_else(|| format!("listener-{p}-{}", crate::state::new_id()));
        next.tags.insert(*p, tag);
    }

    for node in enabled_nodes {
        let mut proxy = node.proxy.clone();
        if !proxy.is_object() {
            return Err(format!("节点「{}」的代理配置无效", node.name));
        }
        // 使用已验证唯一的本地端口作内部标识，订阅中的重名、逗号及保留字不会影响规则。
        let name = format!("ps-{}", node.local_port);
        // 固定入口只能交给具体远端代理。拒绝伪装成节点的直连适配器和跨节点拨号。
        let kind = proxy["type"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if matches!(kind.as_str(), "direct" | "pass" | "compatible" | "dns")
            || proxy.get("dialer-proxy").is_some()
        {
            return Err(format!("端口 {} 需要独立的远端代理节点", node.local_port));
        }
        proxy["name"] = json!(name);

        if let Some(outbound) = node.xray_outbound.as_ref() {
            has_xray = true;
            let internal_port =
                if let Some(p) = reuse.and_then(|(_, r)| r.bridges.get(&node.local_port)) {
                    *p
                } else {
                    let (p, sockets) = bridge(&occupied_ports)?;
                    next.held.push(sockets);
                    p
                };
            occupied_ports.insert(internal_port);
            next.bridges.insert(node.local_port, internal_port);
            let inbound_tag = format!("in-{internal_port}");
            let outbound_tag = format!("out-{internal_port}");
            // 桥接只使用本次实例的认证。不能继承远端 TLS、凭据或跨节点拨号设置。
            proxy = json!({"type":"socks5","name":name,"server":"127.0.0.1","port":internal_port,"udp":true,"username":"ps","password":next.token});
            inbounds.push(json!({"tag":inbound_tag,"listen":"127.0.0.1","port":internal_port,"protocol":"socks","settings":{"auth":"password","accounts":[{"user":"ps","pass":next.token}],"udp":true}}));
            let mut outbound = outbound.clone();
            outbound["tag"] = json!(outbound_tag);
            crate::tun::bind_xray(&mut outbound, uplink);
            outbounds.push(outbound);
            rules.push(
                json!({"type":"field","inboundTag":[inbound_tag],"outboundTag":outbound_tag}),
            );
        }

        proxies.push(proxy);
        listeners.push(json!({"name":next.tags[&node.local_port],"type":"mixed","listen":bind,"port":node.local_port}));
    }

    // 固定入口只按自身编号路由。即使系统模式为直连或订阅中有 MATCH，也没有共享的规则表。
    let mut routes = ports
        .iter()
        .map(|p| format!("IN-NAME,{},ps-{p}", next.tags[p]))
        .collect::<Vec<_>>();
    // 缺失节点继续占住原入口，显式拒绝请求。其他代理、系统规则和自动分配均不能接管它。
    for port in state.blocked() {
        listeners.push(json!({"name":next.tags[&port],"type":"mixed","listen":bind,"port":port}));
        routes.push(format!("IN-NAME,{},REJECT", next.tags[&port]));
    }
    routes.push("MATCH,REJECT".into());
    let mut mihomo = json!({"mode":"rule","log-level":"info","ipv6":true,"proxies":proxies,"listeners":listeners,"rules":routes});
    crate::tun::bind_outbound(&mut mihomo, uplink);
    socket.configure(&mut mihomo);
    next.config = mihomo;
    let xray = if has_xray {
        Some(
            serde_json::to_string_pretty(&json!({"log":{"loglevel":"warning"},"inbounds":inbounds,"outbounds":outbounds,"routing":{"rules":rules}}))
                .map_err(|e| format!("生成 Xray 配置失败：{e}"))?,
        )
    } else {
        None
    };
    next.xray = xray;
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

// 在真实 Xray 入站完成用户名密码协商，不发送 CONNECT，不访问用户节点。
fn bridge_ready(p: u16, token: &str) -> bool {
    use std::io::Write;
    let probe = || -> std::io::Result<bool> {
        let wait = Duration::from_millis(650);
        let mut s = std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], p).into(), wait)?;
        s.set_read_timeout(Some(wait))?;
        s.set_write_timeout(Some(wait))?;
        let mut answer = [0; 2];
        s.write_all(&[5, 1, 2])?;
        s.read_exact(&mut answer)?;
        if answer != [5, 2] {
            return Ok(false);
        }
        let mut auth = vec![1, 2, b'p', b's', token.len() as u8];
        auth.extend_from_slice(token.as_bytes());
        s.write_all(&auth)?;
        s.read_exact(&mut answer)?;
        Ok(answer == [1, 0])
    };
    probe().unwrap_or(false)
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
        self.tags.keys().all(|p| system_runtime::handshake(*p))
    }
    fn intermediate(&self, changed: &HashSet<u16>) -> Value {
        // 先停用被换绑的监听，防止内核先创建同端口新监听导致 EADDRINUSE。
        // 剩余入口及其规则保持原样。没有匹配规则的请求一律拒绝。
        let mut cfg = self.config.clone();
        cfg["listeners"]
            .as_array_mut()
            .unwrap()
            .retain(|v| !changed.contains(&(v["port"].as_u64().unwrap() as u16)));
        let removed = changed
            .iter()
            .filter_map(|p| self.tags.get(p).map(String::as_str))
            .collect::<HashSet<_>>();
        cfg["rules"].as_array_mut().unwrap().retain(|v| {
            v.as_str()
                .unwrap()
                .split(',')
                .nth(1)
                .is_none_or(|tag| !removed.contains(tag))
        });
        cfg
    }
}

// 只访问本次实例的私有控制通道。控制器从自己的运行目录读配置，HTTP 请求不携带订阅内容。
// 在独立线程进入短生命周期运行时，兼容来自异步 API、托盘与同步恢复线程的调用。
fn control(
    ep: &Endpoint,
    dir: &Path,
    config: &Value,
    disconnect: &HashSet<u16>,
) -> Result<(), String> {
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
                        if !disconnect.is_empty() {
                            let list: Value = request(Method::GET, "connections")
                                .send()
                                .await
                                .and_then(|r| r.error_for_status())
                                .map_err(|_| "获取连接列表失败")?
                                .json()
                                .await
                                .map_err(|_| "连接列表格式错误")?;
                            let ids = list["connections"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|c| {
                                    let p = &c["metadata"]["inboundPort"];
                                    let port = p
                                        .as_str()
                                        .and_then(|v| v.parse::<u16>().ok())
                                        .or_else(|| u16::try_from(p.as_u64()?).ok())
                                        .or_else(|| {
                                            c["chains"].as_array()?.iter().find_map(|s| {
                                                s.as_str()?.strip_prefix("ps-")?.parse().ok()
                                            })
                                        })?;
                                    if disconnect.contains(&port) {
                                        c["id"].as_str()
                                    } else {
                                        None
                                    }
                                });
                            // 只关闭已换绑或撤销的连接。限制并发，避免大量长连接拖住管理界面。
                            use futures_util::{StreamExt, TryStreamExt, stream};
                            stream::iter(
                                ids.map(|id| request(Method::DELETE, &format!("connections/{id}"))),
                            )
                            .map(|r| async move {
                                r.send()
                                    .await
                                    .and_then(|r| r.error_for_status())
                                    .map(|_| ())
                                    .map_err(|_| "旧连接断开失败")
                            })
                            .buffer_unordered(16)
                            .try_collect::<Vec<_>>()
                            .await?;
                        }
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
        let path = extract_core(if name == "Xray" { "xray" } else { "mihomo" })?;
        write_private(&file, config)?;
        let outcome = (|| {
            let f = file.to_str().ok_or("配置路径无效")?;
            drop(held);
            let child = if name == "Xray" {
                self.spawn(name, &path, ["run", "-c", f])?
            } else {
                self.spawn(
                    name,
                    &path,
                    ["-d", dir.to_str().ok_or("运行目录无效")?, "-f", f],
                )?
            };
            if let Err(e) = ready(&child, check) {
                terminate(&child);
                return Err(e);
            }
            Ok(child)
        })();
        let _ = fs::remove_file(file);
        outcome
    }

    fn boot_xray(&self, plan: &mut Runtime) -> Result<Option<ManagedChild>, String> {
        let Some(cfg) = &plan.xray else {
            return Ok(None);
        };
        self.boot("Xray", cfg, std::mem::take(&mut plan.held), || {
            plan.bridges.values().all(|p| bridge_ready(*p, &plan.token))
        })
        .map(Some)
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

    pub(super) fn start_locked(self: &Arc<Self>) -> Result<(), String> {
        let state = self.store.snapshot();
        let channel = crate::traffic::Channel::new()?;
        let mut next = plan(
            &state,
            &channel.0,
            self.uplink.lock().unwrap().as_deref(),
            None,
            false,
        )?;
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.stop_processes();
        let held = next.reserve_new(None, state.settings.allow_lan)?;
        let mut children = Vec::new();
        if let Some(x) = self.boot_xray(&mut next)? {
            children.push(x);
        }
        match self.boot("mihomo", &next.config.to_string(), held, || next.check()) {
            Ok(child) => children.push(child),
            Err(error) => {
                for child in &children {
                    terminate(child);
                }
                return Err(error);
            }
        }
        *self.children.lock().unwrap() = children;
        self.traffic.lock().unwrap().channel = Some(channel);
        self.install_fixed(&state, next);
        self.store.data.write().unwrap().running = true;
        self.fixed_health.lock().unwrap().checked = Some(Instant::now());
        self.store.log("[应用] 固定端口握手通过");
        Self::monitor(Arc::clone(self), generation);
        Ok(())
    }

    pub(super) fn reload_fixed(&self, state: &AppState, replace_xray: bool) -> Result<(), String> {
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
            replace_xray,
        )?;
        let modified = changes(old, &applied);
        let held = next.reserve_new(Some(&current), applied.settings.allow_lan)?;
        let swap = next.token != current.token;
        let candidate = if swap {
            self.boot_xray(&mut next)?
        } else {
            None
        };
        let middle = current.intermediate(&modified);
        let result = (|| {
            if modified.iter().any(|p| current.tags.contains_key(p)) {
                control(&ep, &dir, &middle, &modified)?;
            }
            drop(held);
            control(&ep, &dir, &next.config, &HashSet::new())?;
            if !next.check() {
                return Err("新入口本机握手失败".to_owned());
            }
            Ok(())
        })();
        if let Err(e) = result {
            if let Some(child) = candidate {
                terminate(&child);
            }
            // 控制器可能只成功绑定了一部分端口。撤掉候选后再恢复旧标签，恢复不全则
            // 主动隔离整个旧实例，交给带限次的监控从最后一次成功快照恢复。
            let rollback = control(&ep, &dir, &middle, &modified)
                .and_then(|_| control(&ep, &dir, &current.config, &HashSet::new()));
            if rollback.is_err() || !current.check() {
                self.stop_child("mihomo");
                self.listeners.lock().unwrap().clear();
                return Err(format!("{e}，已隔离异常内核，等待自动恢复"));
            }
            return Err(e);
        }
        if swap {
            self.stop_child("Xray");
            if let Some(child) = candidate {
                self.children.lock().unwrap().insert(0, child);
            }
        }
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
    warning: [Option<String>; 2],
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
        json!({"warning":h.warning.iter().flatten().next(),"bridge":h.warning[1],"local":h.warning[0],
            "lastRecovery":h.recent,"checkedSeconds":h.checked.map(|t|t.elapsed().as_secs()),"fresh":fresh,"events":events})
    }

    fn mark_fixed(&self, i: usize, msg: Option<String>) {
        let mut h = self.fixed_health.lock().unwrap();
        if h.warning[i] != msg {
            if let Some(s) = &msg {
                self.store.log(format!("[固定端口] {s}"));
            }
            h.warning[i] = msg;
        }
    }

    fn restore_mihomo(&self) -> Result<(), String> {
        self.stop_child("mihomo");
        let applied = self.applied.lock().unwrap();
        let state = applied.as_ref().ok_or("固定端口已关闭")?;
        let mut current = self.fixed.lock().unwrap();
        let held = current.reserve_new(None, state.settings.allow_lan)?;
        let channel = crate::traffic::Channel::new()?;
        channel.0.configure(&mut current.config);
        let child = self.boot("mihomo", &current.config.to_string(), held, || {
            current.check()
        })?;
        self.children.lock().unwrap().push(child);
        let mut meter = self.traffic.lock().unwrap();
        *meter = Default::default();
        meter.channel = Some(channel);
        Ok(())
    }

    fn monitor(manager: Arc<Self>, generation: u64) {
        thread::spawn(move || {
            let mut budgets = [Budget::default(), Budget::default()];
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
                for (index, name) in ["mihomo", "Xray"].into_iter().enumerate() {
                    let budget = &mut budgets[index];
                    let runtime = manager.fixed.lock().unwrap();
                    if index == 1 && runtime.bridges.is_empty() {
                        manager.mark_fixed(index, None);
                        *budget = Budget::default();
                        continue;
                    }
                    let exited = !manager
                        .children
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|c| c.name == name && alive(c));
                    // 每秒轮换一组入口，连续失败复查原组，远端超时不参与本机健康判断。
                    let mut ports = if index == 0 {
                        runtime.tags.keys().copied().collect::<Vec<_>>()
                    } else {
                        runtime.bridges.values().copied().collect()
                    };
                    ports.sort_unstable();
                    let ok = !exited
                        && ports
                            .iter()
                            .cycle()
                            .skip(cursor % ports.len().max(1))
                            .take(ports.len().min(8))
                            .all(|p| {
                                if index == 0 {
                                    system_runtime::handshake(*p)
                                } else {
                                    bridge_ready(*p, &runtime.token)
                                }
                            });
                    drop(runtime);
                    if ok {
                        manager.mark_fixed(index, None);
                        budget.failures = 0;
                        budget.reason = None;
                        if index == 0 {
                            manager.fixed_health.lock().unwrap().checked = Some(Instant::now());
                        }
                        continue;
                    }
                    budget.failures = budget.failures.saturating_add(1);
                    if !exited && budget.failures < 2 {
                        manager.mark_fixed(index, Some(format!("{name} 本地握手超时，正在复检")));
                        continue;
                    }
                    let reason = *budget.reason.get_or_insert(if exited {
                        "进程退出"
                    } else {
                        "握手连续失败"
                    });
                    manager.stop_child(name);
                    manager.listeners.lock().unwrap().retain(|_, p| {
                        index == 1 && !manager.fixed.lock().unwrap().bridges.contains_key(p)
                    });
                    if !budget.permit(Instant::now()) {
                        manager.mark_fixed(
                            index,
                            Some(format!("{name} 正在退避，稍后自动重试或手动重启")),
                        );
                        continue;
                    }
                    manager.mark_fixed(index, Some(format!("{name} {reason}，正在恢复")));
                    let state = manager.applied.lock().unwrap().clone();
                    let result = if index == 0 {
                        manager.restore_mihomo()
                    } else if let Some(s) = &state {
                        manager.reload_fixed(s, true)
                    } else {
                        return;
                    };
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
                            manager.mark_fixed(index, None);
                            manager.store.log(format!("[固定端口] {msg}"));
                            let mut h = manager.fixed_health.lock().unwrap();
                            h.recent = Some(msg);
                            h.checked = Some(Instant::now());
                        }
                        Err(e) => manager
                            .mark_fixed(index, Some(format!("{name} 恢复失败，等待重试 · {e}"))),
                    }
                }
                if budgets.iter().all(|b| b.failures == 0) {
                    cursor = cursor.wrapping_add(8);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_is_rate_limited_per_engine() {
        let mut fixed = Budget::default();
        let mut xray = Budget::default();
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
        assert!(xray.permit(t));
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
        let before = plan(&s, &channel.0, None, None, false).unwrap();
        let mut after = s.clone();
        after.nodes[0].proxy["username"] = json!("B");
        let next = plan(&after, &channel.0, None, Some((&s, &before)), false).unwrap();
        assert_ne!(before.tags[&20001], next.tags[&20001]);
        assert_eq!(before.tags[&20002], next.tags[&20002]);
        assert!(!next.config.to_string().contains(&before.tags[&20001]));
        assert_eq!(next.config["rules"][2], "MATCH,REJECT");
        let mid = before.intermediate(&changes(&s, &after));
        assert_eq!(mid["listeners"].as_array().unwrap().len(), 1);
        assert_eq!(mid["listeners"][0]["port"], 20002);
    }

    #[cfg(all(
        any(windows, all(target_os = "macos", target_arch = "aarch64")),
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
        let p = reserve("127.0.0.1", 0)
            .unwrap()
            .0
            .local_addr()
            .unwrap()
            .port();
        nodes[0].enabled = true;
        nodes[0].local_port = p;
        store.data.write().unwrap().nodes = nodes;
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
