#[path = "core_system.rs"]
mod system_runtime;
use crate::{
    state::{AppState, StateStore},
    system_proxy::{Controller, Platform, Status},
};
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
#[cfg(not(all(target_os = "macos", feature = "signed-helpers")))]
use std::path::PathBuf;
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, Read},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
pub(crate) use system_runtime::RestartScope;

#[cfg(not(windows))]
pub const MANIFEST: &str = include_str!("../resources/cores/manifest.json");
#[cfg(not(windows))]
const MIHOMO_GZIP: &[u8] = include_bytes!("../resources/cores/mihomo.gz");
#[cfg(any(test, not(all(target_os = "macos", feature = "signed-helpers"))))]
#[cfg(not(windows))]
const XRAY_GZIP: &[u8] = include_bytes!("../resources/cores/xray.gz");
#[cfg(windows)]
pub const MANIFEST: &str = include_str!("../resources/cores/windows-amd64/manifest.json");
#[cfg(windows)]
const MIHOMO_GZIP: &[u8] = include_bytes!("../resources/cores/windows-amd64/mihomo.gz");
#[cfg(windows)]
const XRAY_GZIP: &[u8] = include_bytes!("../resources/cores/windows-amd64/xray.gz");
const START_TIMEOUT: Duration = Duration::from_secs(5);

/// 同时保留内核名称与子进程句柄，供启动错误和运行监控给出具体诊断。
struct ManagedChild {
    name: String,
    process: Arc<Mutex<Child>>,
    upstream: Arc<Mutex<system_runtime::Upstream>>,
}

pub struct CoreManager {
    children: Mutex<Vec<ManagedChild>>,
    /// 序列化启动/停止，避免快速点击时旧服务与新服务交叠。
    lifecycle: Mutex<()>,
    /// 让旧的健康监控线程在服务重启后自动退出。
    pub(crate) generation: AtomicU64,
    pub traffic: Mutex<crate::traffic::Meter>,
    // 运行期间更换节点会重建内核，累计用量不能随内核的瞬时速率一起重置。
    pub usage: Mutex<crate::traffic::Usage>,
    pub history: Mutex<crate::history::History>,
    // 测速临时实例与实际系统入口分离。并行测试共享一次启动，退出时同步回收子进程。
    probes: Mutex<Option<system_runtime::ProbeRun>>,
    // 只缓存本次运行的手动测速，避免覆盖多端口的独立定时检测结果。
    pub tray_delays: Mutex<HashMap<String, u64>>,
    pub testing: tokio::sync::Mutex<()>,
    pub refreshing: tokio::sync::Mutex<()>,
    applied: Mutex<Option<AppState>>,
    pub(crate) store: Arc<StateStore>,
    system: Mutex<Controller>,
    system_run: Mutex<Option<system_runtime::SystemRun>>,
    // 健康信息只属于当前运行实例。用独立锁，避免前端读取状态时触发网络探测。
    recovery: Mutex<system_runtime::RecoveryStatus>,
    // 授权会话与系统代理设置分开保存。只有持有生命周期锁的代码才能改变出口绑定。
    tun: Mutex<Option<crate::tun::Session>>,
    // 用户关闭网卡时立即释放路由，只在本次应用运行中暂存仍相连的授权进程。
    #[cfg(target_os = "macos")]
    idle_tun: Mutex<Option<crate::tun::Session>>,
    uplink: Mutex<Option<String>>,
    /// 只允许选择本次成功启动时实际监听的节点，防止配置改动后指向无关端口。
    listeners: Mutex<HashMap<String, u16>>,
}

impl CoreManager {
    pub fn new(store: Arc<StateStore>) -> Arc<Self> {
        Arc::new(Self {
            children: Mutex::new(Vec::new()),
            lifecycle: Mutex::new(()),
            generation: AtomicU64::new(0),
            traffic: Mutex::default(),
            usage: Mutex::default(),
            history: Mutex::new(crate::history::History::open(store.history_path())),
            probes: Mutex::default(),
            tray_delays: Mutex::default(),
            testing: Default::default(),
            refreshing: Default::default(),
            applied: Mutex::default(),
            store: store.clone(),
            system_run: Mutex::default(),
            recovery: Mutex::default(),
            tun: Mutex::default(),
            #[cfg(target_os = "macos")]
            idle_tun: Mutex::default(),
            uplink: Mutex::default(),
            system: Mutex::new(Controller::new(
                Platform,
                store.directory().join("system-proxy.plist"),
            )),
            listeners: Mutex::new(HashMap::new()),
        })
    }

    pub fn start(self: &Arc<Self>) -> Result<(), String> {
        let _lifecycle = self.lifecycle.lock().expect("lifecycle lock poisoned");
        self.start_locked()
    }
    fn start_locked(self: &Arc<Self>) -> Result<(), String> {
        self.stop_processes();
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let state = self.store.snapshot();
        let channel = crate::traffic::Channel::new()?;
        let (mihomo_config, xray_config, has_xray) =
            generate_configs(&state, &channel.0, self.uplink.lock().unwrap().as_deref())?;

        // 在启动之前先排除已有监听者，避免连到其他进程的端口并误判为启动成功。
        for port in state
            .nodes
            .iter()
            .filter(|node| node.enabled)
            .map(|n| n.local_port)
            .chain(state.blocked())
        {
            let bind = if state.settings.allow_lan {
                "0.0.0.0"
            } else {
                "127.0.0.1"
            };
            std::net::TcpListener::bind((bind, port))
                .map_err(|_| format!("本地端口 {port} 已占用，请先释放端口"))?;
        }
        let runtime = self.store.directory().join("runtime");
        fs::create_dir_all(&runtime).map_err(|e| format!("创建运行目录失败：{e}"))?;
        let mihomo_config_path = runtime.join("mihomo.yaml");
        fs::write(&mihomo_config_path, mihomo_config)
            .map_err(|e| format!("写入 mihomo 配置失败：{e}"))?;
        let mihomo_path = extract_core("mihomo")?;
        let mut spawned = Vec::new();

        if has_xray {
            let xray_config_path = runtime.join("xray.json");
            fs::write(&xray_config_path, xray_config.ok_or("Xray 配置缺失")?)
                .map_err(|e| format!("写入 Xray 配置失败：{e}"))?;
            let xray_path = extract_core("xray")?;
            {
                let child = self.spawn(
                    "Xray",
                    &xray_path,
                    [
                        "run",
                        "-c",
                        xray_config_path.to_str().ok_or("Xray 配置路径无效")?,
                    ],
                )?;
                spawned.push(child)
            }
        }

        match self.spawn(
            "mihomo",
            &mihomo_path,
            [
                "-d",
                runtime.to_str().ok_or("运行目录路径无效")?,
                "-f",
                mihomo_config_path.to_str().ok_or("mihomo 配置路径无效")?,
            ],
        ) {
            Ok(child) => spawned.push(child),
            Err(error) => {
                for child in &spawned {
                    terminate(child);
                }
                return Err(error);
            }
        }
        *self.children.lock().expect("child lock poisoned") = spawned;

        let listeners: Vec<u16> = state
            .nodes
            .iter()
            .filter(|node| node.enabled)
            .map(|node| node.local_port)
            .chain(state.blocked())
            .collect();
        let started = Instant::now();
        loop {
            if let Some((name, status)) = self.exited_child() {
                self.stop_processes();
                return Err(format!("{name} 内核启动后退出，退出状态：{status}"));
            }

            let unavailable: Vec<u16> = listeners
                .iter()
                .copied()
                .filter(|port| std::net::TcpStream::connect(("127.0.0.1", *port)).is_err())
                .collect();
            if unavailable.is_empty() {
                break;
            }
            if started.elapsed() >= START_TIMEOUT {
                self.stop_processes();
                return Err(format!(
                    "代理内核未能监听本地端口 {}，请检查端口是否被占用或查看运行日志",
                    unavailable
                        .iter()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            thread::sleep(Duration::from_millis(100));
        }

        *self.listeners.lock().expect("listener lock poisoned") = state
            .nodes
            .iter()
            .filter(|n| n.enabled)
            .map(|n| (n.id.clone(), n.local_port))
            .collect();
        self.store
            .data
            .write()
            .expect("state lock poisoned")
            .running = true;
        self.traffic.lock().unwrap().channel = Some(channel);
        *self.applied.lock().unwrap() = Some(state);
        self.store.log("[应用] 代理服务已启动");
        Self::monitor(Arc::clone(self), generation);
        Ok(())
    }

    pub fn stop(&self) -> Result<(), String> {
        let _lifecycle = self.lifecycle.lock().expect("lifecycle lock poisoned");
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.stop_processes();
        Ok(())
    }

    // 下载备份期间用户可能重新启动服务。持有与启停相同的锁，再次检查运行状态。
    pub fn restore_offline(
        &self,
        next: AppState,
        backup: impl FnOnce(&AppState) -> Result<(), String>,
    ) -> Result<(), String> {
        let _guard = self.lifecycle.lock().unwrap();
        if self.has_system_proxy() || self.tun_active() || self.store.data.read().unwrap().running {
            return Err("请先停止多端口代理并关闭系统代理和 TUN".into());
        }
        self.store.replace_snapshot(next, backup)
    }

    /// 在副本上生成新配置。新线路启动失败时，保留原有进程和用户选择。
    pub fn edit_nodes<T>(
        self: &Arc<Self>,
        edit: impl FnOnce(&mut AppState) -> Result<T, String>,
    ) -> Result<T, String> {
        let _lifecycle = self.lifecycle.lock().expect("lifecycle lock poisoned");
        let mut state = self.store.data.write().expect("state lock poisoned");
        let mut next = state.clone();
        let result = edit(&mut next)?;
        // 主动移出/删除时清理备注，后续分配同一个号码不能继承上一个账号的标记。
        let assigned: std::collections::HashSet<_> = next
            .nodes
            .iter()
            .filter(|n| n.enabled)
            .map(|n| n.local_port)
            .collect();
        next.ports
            .retain(|p, meta| meta.missing.is_some() || assigned.contains(p));
        self.sync_system(&state, &next)?;
        // 删除或取消选择必须释放真实监听。只在固定入口集合变化时重载，系统切换不触碰它。
        let ports = |s: &AppState| {
            s.nodes
                .iter()
                .filter(|n| n.enabled)
                .map(|n| (n.id.clone(), n.local_port))
                .collect::<HashMap<_, _>>()
        };
        // 编辑文件时同名同地址节点仍保留原端口，但凭据或传输参数可能已经变化。
        // 仅比较正在监听的节点，普通规则、组名与收藏修改不需要重连固定入口。
        let rebind = state.running
            && (state.blocked() != next.blocked() || ports(&state) != ports(&next) || {
                let old = state
                    .nodes
                    .iter()
                    .filter(|n| n.enabled)
                    .map(|n| (&n.id, n))
                    .collect::<HashMap<_, _>>();
                next.nodes.iter().filter(|n| n.enabled).any(|n| {
                    old.get(&n.id).is_some_and(|prev| {
                        prev.proxy != n.proxy || prev.xray_outbound != n.xray_outbound
                    })
                })
            });
        let any = !next.blocked().is_empty() || next.nodes.iter().any(|n| n.enabled);
        let previous = std::mem::replace(&mut *state, next);
        drop(state);
        if rebind {
            if !any {
                self.generation.fetch_add(1, Ordering::SeqCst);
                self.stop_processes();
            } else if let Err(e) = self.start_locked() {
                // 新端口在分配和绑定之间可能被抢占。恢复旧配置和旧监听，避免半批节点生效。
                let failed = self.store.snapshot();
                let _ = self.sync_system(&failed, &previous);
                *self.store.data.write().unwrap() = previous;
                if let Err(restore) = self.start_locked() {
                    return Err(format!("{e}。恢复旧服务失败：{restore}"));
                }
                return Err(e);
            }
        }
        Ok(result)
    }

    fn restore_proxy(&self) -> Result<(), String> {
        let result = self
            .system
            .lock()
            .expect("proxy lock poisoned")
            .restore()
            .inspect_err(|error| self.store.log(format!("[系统代理] 恢复失败：{error}")));
        // 若另一款工具已经接管，恢复操作可能没有写入，仍要结束原先的代理会话。
        #[cfg(target_os = "macos")]
        if result.is_ok() {
            crate::network_service::disconnect_proxy();
        }
        result
    }

    pub fn has_system_proxy(&self) -> bool {
        self.system.lock().unwrap().active_id().is_some()
    }

    pub fn listening_port(&self, id: &str) -> Option<u16> {
        self.listeners.lock().unwrap().get(id).copied()
    }

    pub fn system_status(&self) -> (Status, HashMap<String, u16>) {
        let status = self.system.lock().expect("proxy lock poisoned").status();
        (
            status,
            self.listeners
                .lock()
                .expect("listener lock poisoned")
                .clone(),
        )
    }

    // 自动刷新可修改节点参数，但不能静默断开正在工作的端口。对照启动时的配置提示用户重启。
    pub fn pending_restart(&self, state: &AppState) -> bool {
        let active = self.applied.lock().unwrap();
        let Some(previous) = active.as_ref() else {
            return false;
        };
        let old: HashMap<_, _> = previous
            .nodes
            .iter()
            .filter(|n| n.enabled)
            .map(|n| (&n.id, n))
            .collect();
        previous.settings.allow_lan != state.settings.allow_lan
            || old.len() != state.nodes.iter().filter(|n| n.enabled).count()
            || state.nodes.iter().filter(|n| n.enabled).any(|n| {
                old.get(&n.id).is_none_or(|o| {
                    o.local_port != n.local_port
                        || o.proxy != n.proxy
                        || o.xray_outbound != n.xray_outbound
                })
            })
    }

    fn stop_processes(&self) {
        *self.applied.lock().unwrap() = None;
        *self.traffic.lock().unwrap() = Default::default();
        self.listeners
            .lock()
            .expect("listener lock poisoned")
            .clear();
        let children = std::mem::take(&mut *self.children.lock().expect("child lock poisoned"));
        for child in &children {
            terminate(child);
        }
        let was_running = {
            let mut state = self.store.data.write().expect("state lock poisoned");
            let was_running = state.running;
            state.running = false;
            was_running
        };
        if was_running {
            self.store.log("[应用] 代理服务已停止");
        }
    }

    fn spawn<const N: usize>(
        &self,
        name: &str,
        path: &str,
        args: [&str; N],
    ) -> Result<ManagedChild, String> {
        let mut command = Command::new(path);
        #[cfg(windows)]
        {
            // 内核只通过管道输出日志，避免启动时在桌面闪出两个命令行窗口。
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|e| format!("启动 {name} 失败：{e}"))?;

        // stdout 与 stderr 是不同的标准库类型，分别转发可避免合并时丢失类型安全。
        let upstream = Arc::default();
        if let Some(stdout) = child.stdout.take() {
            forward_output(name, stdout, self.store.clone(), Arc::clone(&upstream));
        }
        if let Some(stderr) = child.stderr.take() {
            forward_output(name, stderr, self.store.clone(), Arc::clone(&upstream));
        }

        self.store.log(format!("[应用] {name} 内核已启动"));
        Ok(ManagedChild {
            name: name.to_string(),
            process: Arc::new(Mutex::new(child)),
            upstream,
        })
    }

    fn exited_child(&self) -> Option<(String, String)> {
        let children = self.children.lock().expect("child lock poisoned");
        for child in children.iter() {
            match child
                .process
                .lock()
                .expect("child lock poisoned")
                .try_wait()
            {
                Ok(Some(status)) => return Some((child.name.clone(), status.to_string())),
                Ok(None) => {}
                Err(error) => return Some((child.name.clone(), error.to_string())),
            }
        }
        None
    }

    fn monitor(manager: Arc<Self>, generation: u64) {
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_secs(1));
                if manager.generation.load(Ordering::SeqCst) != generation {
                    return;
                }
                if let Some((name, status)) = manager.exited_child() {
                    let _lifecycle = manager.lifecycle.lock().expect("lifecycle lock poisoned");
                    // 等待锁后再次校验，避免旧监控误停刚启动的新一代服务。
                    if manager.generation.load(Ordering::SeqCst) == generation {
                        manager
                            .store
                            .log(format!("[错误] {name} 内核意外退出，退出状态：{status}"));
                        manager.generation.fetch_add(1, Ordering::SeqCst);
                        manager.stop_processes();
                    }
                    return;
                }
            }
        });
    }
}

fn forward_output<R>(
    name: &str,
    stream: R,
    store: Arc<StateStore>,
    upstream: Arc<Mutex<system_runtime::Upstream>>,
) where
    R: Read + Send + 'static,
{
    let label = name.to_string();
    thread::spawn(move || {
        let mut reader = std::io::BufReader::new(stream);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&line);
                    let text = line.trim();
                    if text.is_empty() {
                        continue;
                    }
                    // 调试输出可能包含域名。只解析 DNS 事件，丢弃其余调试行，避免进入普通日志。
                    if label == "系统 mihomo" && text.contains("level=debug ") {
                        if let Some((_, event)) = text.split_once("msg=\"[DNS] ") {
                            store
                                .dns
                                .lock()
                                .unwrap()
                                .observe(event.trim_end_matches('"'));
                        }
                        continue;
                    }
                    // 只处理已知内核的结构化前缀，保留警告级别和真正的错误说明。
                    let text = text
                        .strip_prefix("time=\"")
                        .and_then(|s| s.split_once("\" "))
                        .map_or(text, |(_, s)| s);
                    let text = text
                        .strip_prefix("level=")
                        .unwrap_or(text)
                        .replace(" msg=", " ");
                    if label == "系统 mihomo" && text.contains("[TCP] dial ") {
                        upstream.lock().unwrap().observe(&text, Instant::now());
                    }
                    store.log(format!("[{label}] {text}"));
                }
            }
        }
    });
}

fn terminate(child: &ManagedChild) {
    let mut process = child.process.lock().expect("child lock poisoned");
    let _ = process.kill();
    let _ = process.wait();
}

fn generate_configs(
    state: &AppState,
    socket: &crate::traffic::Endpoint,
    uplink: Option<&str>,
) -> Result<(String, Option<String>, bool), String> {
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
    let mut next_xray_port = 50_001_u16;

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
            while occupied_ports.contains(&next_xray_port) {
                next_xray_port = next_xray_port
                    .checked_add(1)
                    .ok_or("没有可用的 Xray 内部端口")?;
            }
            let internal_port = next_xray_port;
            next_xray_port = next_xray_port
                .checked_add(1)
                .ok_or("没有可用的 Xray 内部端口")?;
            occupied_ports.insert(internal_port);

            let inbound_tag = format!("in-{internal_port}");
            let outbound_tag = format!("out-{internal_port}");
            proxy["type"] = json!("socks5");
            proxy["server"] = json!("127.0.0.1");
            proxy["port"] = json!(internal_port);
            inbounds.push(json!({"tag":inbound_tag,"listen":"127.0.0.1","port":internal_port,"protocol":"socks","settings":{"auth":"noauth","udp":true}}));
            let mut outbound = outbound.clone();
            outbound["tag"] = json!(outbound_tag);
            crate::tun::bind_xray(&mut outbound, uplink);
            outbounds.push(outbound);
            rules.push(
                json!({"type":"field","inboundTag":[inbound_tag],"outboundTag":outbound_tag}),
            );
        }

        proxies.push(proxy);
        listeners.push(json!({"name":format!("listener-{}",node.local_port),"type":"mixed","listen":bind,"port":node.local_port}));
    }

    // 固定入口只按自身编号路由。即使系统模式为直连或订阅中有 MATCH，也没有共享的规则表。
    let mut routes = ports
        .iter()
        .map(|p| format!("IN-NAME,listener-{p},ps-{p}"))
        .collect::<Vec<_>>();
    // 缺失节点继续占住原入口，显式拒绝请求。其他代理、系统规则和自动分配均不能接管它。
    for port in state.blocked() {
        listeners.push(
            json!({"name":format!("blocked-{port}"),"type":"mixed","listen":bind,"port":port}),
        );
        routes.push(format!("IN-NAME,blocked-{port},REJECT"));
    }
    routes.push("MATCH,REJECT".into());
    let mut mihomo = json!({"mode":"rule","log-level":"warning","ipv6":true,"proxies":proxies,"listeners":listeners,"rules":routes});
    crate::tun::bind_outbound(&mut mihomo, uplink);
    socket.configure(&mut mihomo);
    let yaml = serde_yaml::to_string(&mihomo).map_err(|e| format!("生成 mihomo 配置失败：{e}"))?;
    let xray = if has_xray {
        Some(
            serde_json::to_string_pretty(&json!({"log":{"loglevel":"warning"},"inbounds":inbounds,"outbounds":outbounds,"routing":{"rules":rules}}))
                .map_err(|e| format!("生成 Xray 配置失败：{e}"))?,
        )
    } else {
        None
    };
    Ok((yaml, xray, has_xray))
}

fn extract_core(name: &str) -> Result<String, String> {
    let manifest: Value =
        serde_json::from_str(MANIFEST).map_err(|e| format!("内核清单无效：{e}"))?;
    let target = current_target();
    let declared = manifest.get("target").and_then(Value::as_str).unwrap_or("");
    if declared != target {
        return Err(format!("此安装包包含 {declared} 内核，当前设备为 {target}"));
    }
    let entry = manifest
        .get("cores")
        .and_then(Value::as_array)
        .and_then(|list| {
            list.iter()
                .find(|entry| entry.get("name").and_then(Value::as_str) == Some(name))
        })
        .ok_or_else(|| format!("内置内核清单中没有 {name}"))?;
    // 正式安装包使用由打包脚本校验并签名的辅助程序，调试构建仍可自解压启动。
    #[cfg(all(target_os = "macos", feature = "signed-helpers"))]
    {
        let _ = entry;
        let app = std::env::current_exe().map_err(|e| e.to_string())?;
        let helper = app
            .parent()
            .and_then(|v| v.parent())
            .ok_or("找不到应用目录")?
            .join("Helpers")
            .join(name);
        if !helper.is_file() {
            return Err(format!("缺少已签名的 {name}，请重新安装"));
        }
        Ok(helper.to_string_lossy().into_owned())
    }
    #[cfg(not(all(target_os = "macos", feature = "signed-helpers")))]
    {
        // 首次同时启动两套入口时，不能同时写同一份程序。Windows 会拒绝运行
        // 仍在写入的 EXE，故先串行检查，最后才用已关闭写句柄的文件原子替换。
        static EXTRACTION: Mutex<()> = Mutex::new(());
        let _guard = EXTRACTION.lock().map_err(|_| "内核解压锁不可用")?;
        let version = entry
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let expected_hash = entry.get("sha256").and_then(Value::as_str).unwrap_or("");
        let directory = crate::state::app_dir()
            .join("cores")
            .join(target)
            .join(version);
        fs::create_dir_all(&directory).map_err(|e| format!("创建内核目录失败：{e}"))?;
        let executable = if cfg!(target_os = "windows") {
            format!("{name}.exe")
        } else {
            name.to_string()
        };
        let path: PathBuf = directory.join(executable);
        if let Ok(bytes) = fs::read(&path)
            && digest(&bytes) == expected_hash
        {
            return Ok(path.to_string_lossy().into_owned());
        }
        let compressed = match name {
            "mihomo" => MIHOMO_GZIP,
            "xray" => XRAY_GZIP,
            _ => return Err("未知内核".into()),
        };
        let decoder = GzDecoder::new(compressed);
        let mut bytes = Vec::new();
        decoder
            .take(256 * 1024 * 1024)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("解压 {name} 内核失败：{e}"))?;
        if digest(&bytes) != expected_hash {
            return Err(format!("{name} 内核校验失败，请重新安装应用"));
        }
        let tmp = path.with_extension(format!("{}.tmp", crate::state::new_id()));
        fs::write(&tmp, bytes).map_err(|e| format!("保存 {name} 内核失败：{e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("设置 {name} 内核权限失败：{e}"))?;
        }
        fs::rename(&tmp, &path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("安装 {name} 内核失败：{e}")
        })?;
        Ok(path.to_string_lossy().into_owned())
    }
}

/// 提权进程只从程序内置的固定归档读取内核，不执行用户可替换的缓存文件。
pub(crate) fn tun_binary() -> Result<Vec<u8>, String> {
    let manifest: Value = serde_json::from_str(MANIFEST).map_err(|_| "内核清单错误")?;
    let expected = manifest["cores"]
        .as_array()
        .and_then(|items| items.iter().find(|entry| entry["name"] == "mihomo"))
        .ok_or("缺少网卡内核")?;
    let mut bytes = Vec::new();
    GzDecoder::new(MIHOMO_GZIP)
        .take(256 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|_| "网卡内核解压失败")?;
    if manifest["target"] != current_target() || expected["sha256"] != digest(&bytes) {
        return Err("内核校验失败，请重新安装 PortShunt".into());
    }
    Ok(bytes)
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn current_target() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "darwin-arm64",
        ("windows", "x86_64") => "windows-amd64",
        _ => "unsupported",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ProxyNode;

    fn test_node(local_port: u16, xray: bool) -> ProxyNode {
        ProxyNode {
            id: format!("node-{local_port}"),
            name: format!("Node {local_port}"),
            protocol: if xray { "vless-xhttp" } else { "ss" }.into(),
            server: "proxy.example".into(),
            remote_port: 443,
            local_port,
            enabled: true,
            subscription_id: None,
            proxy: json!({"name":format!("Node {local_port}"),"type":"ss","server":"proxy.example","port":443,"cipher":"chacha20-poly1305","password":"secret"}),
            xray_outbound: xray.then(|| json!({"protocol":"vless","settings":{}})),
            favorite: false,
            delay_ms: None,
        }
    }

    #[test]
    fn rejects_duplicate_local_ports() {
        let state = AppState {
            nodes: vec![test_node(20_001, false), test_node(20_001, false)],
            ..Default::default()
        };
        let error =
            generate_configs(&state, &crate::traffic::Channel::new().unwrap().0, None).unwrap_err();
        assert!(error.contains("多个已启用节点"));
    }

    #[test]
    fn embedded_core_payloads_match_the_manifest_hashes() {
        // Catch stale or accidentally replaced engine archives before they reach a release build.
        let manifest: Value = serde_json::from_str(MANIFEST).unwrap();
        for (name, compressed) in [("mihomo", MIHOMO_GZIP), ("xray", XRAY_GZIP)] {
            let expected = manifest["cores"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["name"] == name)
                .and_then(|entry| entry["sha256"].as_str())
                .unwrap();
            let mut decoded = Vec::new();
            GzDecoder::new(compressed)
                .read_to_end(&mut decoded)
                .unwrap();
            assert_eq!(
                digest(&decoded),
                expected,
                "{name} hash differs from manifest"
            );
        }
    }

    #[test]
    fn xray_bridge_avoids_user_listener_ports() {
        let state = AppState {
            nodes: vec![test_node(50_001, true)],
            ..Default::default()
        };
        let (_, config, has_xray) =
            generate_configs(&state, &crate::traffic::Channel::new().unwrap().0, None).unwrap();
        let config: Value = serde_json::from_str(config.as_deref().unwrap()).unwrap();
        let internal_port = config["inbounds"][0]["port"].as_u64().unwrap();
        assert!(has_xray);
        assert_ne!(internal_port, 50_001);
    }
}

#[cfg(all(
    test,
    any(windows, all(target_os = "macos", target_arch = "aarch64")),
    not(feature = "signed-helpers")
))]
mod engine_tests {
    use super::*;
    use crate::routing::{Action, Kind, Rule};
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    // 给两个本地 HTTP 测试出口不同的正文。这样可直接检验实际内核的走向，不依赖外网、
    // 订阅服务或用户设置，也可发现端口之间串线、规则优先级颠倒和统计失效。
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn separate_ports_and_rules_in_real_mihomo() {
        let root = std::env::temp_dir().join(crate::state::new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let manager = CoreManager::new(store.clone());
        struct Cleanup(Arc<CoreManager>, PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = self.0.stop();
                let _ = fs::remove_dir_all(&self.1);
            }
        }
        let _cleanup = Cleanup(manager.clone(), root);
        let mut ports = Vec::new();
        for label in ["first", "second", "direct"] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let upstream = listener.local_addr().unwrap().port();
            let listener = tokio::net::TcpListener::from_std({
                listener.set_nonblocking(true).unwrap();
                listener
            })
            .unwrap();
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let mut stream = stream.into_std().unwrap();
                    stream.set_nonblocking(false).unwrap();
                    tokio::task::spawn_blocking(move || {
                        stream
                            .set_read_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        let mut reader = BufReader::new(stream.try_clone().unwrap());
                        // HTTP 上游先接收 CONNECT 隧道请求，再在同一连接上接收真正的 GET。
                        for _ in 0..2 {
                            let mut first = String::new();
                            if !matches!(reader.read_line(&mut first),Ok(n) if n>0) {
                                return;
                            }
                            loop {
                                let mut line = String::new();
                                if !matches!(reader.read_line(&mut line),Ok(n) if n>0) {
                                    return;
                                }
                                if line == "\r\n" {
                                    break;
                                }
                            }
                            if first.starts_with("CONNECT ") {
                                stream
                                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                                    .unwrap();
                                continue;
                            }
                            if first.contains("/video-segment") {
                                // 模拟播放器批量读取后立刻关闭，故意不依赖连接还在下一帧快照中。
                                write!(stream,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 8388608\r\n\r\n").unwrap();
                                for _ in 0..128 {
                                    stream.write_all(&[0u8; 65536]).unwrap();
                                }
                            } else {
                                write!(stream,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",label.len(),label).unwrap();
                            }
                            return;
                        }
                    });
                }
            });
            if label == "direct" {
                ports.push(upstream);
                break;
            }
            let bind = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = bind.local_addr().unwrap().port();
            let config = format!(
                "proxies:\n  - {{name: '{label}', type: http, server: 127.0.0.1, port: {upstream}}}"
            );
            let mut node = crate::parser::parse_import(&config, None)
                .unwrap()
                .remove(0);
            node.enabled = true;
            node.local_port = port;
            store.data.write().unwrap().nodes.push(node);
            ports.push(port);
        }
        store.data.write().unwrap().settings.rules = vec![
            Rule {
                kind: Kind::Domain,
                value: "keep.example".into(),
                action: Action::Proxy,
            },
            Rule {
                kind: Kind::Suffix,
                value: "example".into(),
                action: Action::Reject,
            },
            Rule {
                kind: Kind::Cidr,
                value: "192.0.2.0/24".into(),
                action: Action::Proxy,
            },
            Rule {
                kind: Kind::Cidr,
                value: "127.0.0.0/8".into(),
                action: Action::Direct,
            },
        ];
        let started = manager.start();
        assert!(started.is_ok(), "{started:?} {:?}", store.logs());
        let sample = tokio::spawn(crate::traffic::sample(manager.clone()));
        // 同时运行独立系统入口与两条固定线路。切换嵌套组、全局、直连，检查真实 HTTP 响应。
        let mut system = store.snapshot();
        let sub = "sample".to_string();
        for node in &mut system.nodes {
            node.subscription_id = Some(sub.clone());
            node.enabled = false;
            node.local_port = 0;
        }
        let profile = crate::profile::Profile::parse(
            "proxy-groups:\n  - {name: Main, type: select, proxies: [first, second]}\n  - {name: Media, type: select, proxies: [Main, DIRECT]}\nrules:\n  - DOMAIN,route.invalid,Media\n  - MATCH,Main",
            &system.nodes,
        );
        system.subscriptions.push(crate::state::Subscription {
            id: sub.clone(),
            name: "local".into(),
            url: String::new(),
            download_route: Default::default(),
            node_ids: vec![],
            profile,
            updated_at: None,
            quota: Default::default(),
        });
        // 让自定义组指向第二条线路，区别于订阅默认的 Main，以实际响应证明命中。
        system.settings.rules.insert(
            0,
            Rule {
                kind: Kind::Domain,
                value: "custom.invalid".into(),
                action: Action::Group {
                    source: sub.clone(),
                    id: "group:Special".into(),
                },
            },
        );
        system.settings.rules.push(Rule {
            kind: Kind::Domain,
            value: "drop.invalid".into(),
            action: Action::Drop,
        });
        system.subscriptions[0]
            .profile
            .groups
            .push(crate::profile::Group {
                name: "Special".into(),
                kind: "select".into(),
                members: vec!["second".into()],
                options: json!({}),
            });
        let request = |port: u16, url: String| {
            let logs = store.clone();
            async move {
                let client = reqwest::Client::builder()
                    .no_proxy()
                    .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{port}")).unwrap())
                    .timeout(Duration::from_secs(4))
                    .build()
                    .unwrap();
                // 内核刚绑定 TCP 时仍在加载首批规则，Windows runner 偶尔会收到暂时的 502。
                // 仅重试网关初始化错误，成功响应的正文必须一次匹配，不允许用重试掩盖串线。
                for attempt in 0..4 {
                    let response = client.get(&url).send().await.unwrap();
                    if response.status().is_success() {
                        return response.text().await.unwrap();
                    }
                    if attempt == 3 || !matches!(response.status().as_u16(), 502 | 503) {
                        panic!("{port} {url} {} {:?}", response.status(), logs.logs());
                    }
                    tokio::time::sleep(Duration::from_millis(180)).await;
                }
                unreachable!()
            }
        };
        for (mode, want) in [
            (crate::profile::Mode::Rule, "first"),
            (crate::profile::Mode::Rule, "second"),
            (crate::profile::Mode::Global, "second"),
            (crate::profile::Mode::Direct, "direct"),
        ] {
            system.selection.mode = mode;
            if want == "second" {
                system
                    .selection
                    .choices
                    .entry(sub.clone())
                    .or_default()
                    .insert("group:Main".into(), system.nodes[1].id.clone());
            }
            let engine = manager
                .prepare_system(&system)
                .unwrap_or_else(|e| panic!("{e}: {:?}", store.logs()));
            let url = if want == "direct" {
                format!("http://127.0.0.1:{}", ports[2])
            } else {
                "http://route.invalid".into()
            };
            if want == "first" {
                assert_eq!(
                    request(engine.port, "http://custom.invalid".into()).await,
                    "second"
                );
            }
            assert_eq!(request(engine.port, url.clone()).await, want);
            assert_eq!(request(ports[0], url.clone()).await, "first");
            assert_eq!(request(ports[1], url).await, "second");
        }
        for (i, label) in ["first", "second"].iter().enumerate() {
            let client = reqwest::Client::builder()
                .no_proxy()
                .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{}", ports[i])).unwrap())
                .timeout(Duration::from_secs(2))
                .build()
                .unwrap();
            for (target, want) in [
                ("http://route.invalid".into(), *label),
                ("http://keep.example".into(), *label),
                (format!("http://127.0.0.1:{}", ports[2]), *label),
                ("http://block.example".into(), *label),
            ] {
                let response = client.get(&target).send().await;
                assert!(
                    response.is_ok(),
                    "{target}: {response:?} {:?}",
                    store.logs()
                );
                assert_eq!(
                    response.unwrap().text().await.unwrap(),
                    want,
                    "{:?}",
                    store.logs()
                );
            }
        }
        let player = reqwest::Client::builder()
            .no_proxy()
            .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{}", ports[0])).unwrap())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        for _ in 0..4 {
            let chunk = player
                .get("http://route.invalid/video-segment")
                .send()
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap();
            assert_eq!(chunk.len(), 8 * 1024 * 1024);
        }
        tokio::time::sleep(Duration::from_millis(1300)).await;
        let traffic = serde_json::to_value(manager.traffic.lock().unwrap().snapshot()).unwrap();
        let recorded = traffic["downloadTotal"].as_u64().unwrap();
        assert!(
            (32 * 1024 * 1024..33 * 1024 * 1024).contains(&recorded),
            "{traffic}"
        );
        let usage = serde_json::to_value(&*manager.usage.lock().unwrap()).unwrap();
        assert_eq!(usage["ports"]["download"], recorded);
        sample.abort();
        manager
            .edit_nodes(|s| {
                s.nodes[0].enabled = false;
                s.assign_selected()
            })
            .unwrap();
        assert!(std::net::TcpStream::connect(("127.0.0.1", ports[0])).is_err());
        assert_eq!(
            request(ports[1], "http://route.invalid".into()).await,
            "second"
        );
        // 模拟订阅刷新后最后一个节点消失。用真正可访问的本地目标验证内核没有直连。
        manager
            .edit_nodes(|s| {
                let lost = s.nodes.remove(1);
                s.ports.entry(lost.local_port).or_default().missing = Some(lost.name);
                Ok(())
            })
            .unwrap();
        assert!(std::net::TcpStream::connect(("127.0.0.1", ports[1])).is_ok());
        let client = reqwest::Client::builder()
            .no_proxy()
            .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{}", ports[1])).unwrap())
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let response = client
            .get(format!("http://127.0.0.1:{}", ports[2]))
            .send()
            .await;
        assert!(!response.is_ok_and(|r| r.status().is_success()));
    }
}
