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
    // None 表示上次请求未能确认结果，禁止把未知状态当成已关闭或已成功。
    tun: Option<bool>,
}
struct Relay {
    port: u16,
    destination: Arc<AtomicU16>,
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
        let task = tauri::async_runtime::spawn(async move {
            let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                return;
            };
            while let Ok((mut user, _)) = listener.accept().await {
                let port = target.load(Ordering::Acquire);
                tokio::spawn(async move {
                    if let Ok(mut core) = tokio::net::TcpStream::connect(("127.0.0.1", port)).await
                    {
                        let _ = tokio::io::copy_bidirectional(&mut user, &mut core).await;
                    }
                });
            }
        });
        Ok(Self {
            port: local,
            destination,
            task,
        })
    }
}
pub(crate) struct SystemEngine {
    pub(crate) port: u16,
    channel: crate::traffic::Channel,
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
    pub(super) fn tun_active(&self) -> bool {
        self.system_run
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|r| r.tun != Some(false))
    }
    pub fn set_tun(&self, enable: Option<bool>) -> Result<bool, String> {
        let _guard = self.lifecycle.lock().unwrap();
        let ports_running = self.store.data.read().unwrap().running;
        let mut active = self.system_run.lock().unwrap();
        let Some(run) = active.as_mut() else {
            return if enable == Some(true) {
                Err("请先开启系统代理".into())
            } else {
                Ok(false)
            };
        };
        if enable == Some(true) && ports_running {
            return Err("TUN 会改变默认路由，请先停止分流端口".into());
        }
        if enable.is_none()
            && let Some(known) = run.tun
        {
            return Ok(known);
        }
        Self::change_tun(run, enable)
    }

    fn change_tun(run: &mut SystemRun, enable: Option<bool>) -> Result<bool, String> {
        // PATCH 成功只说明内核收到了请求，驱动或权限不足时仍可能启动失败。
        // 另开线程读回状态，避免托盘、退出事件和异步监视器嵌套 Tokio 运行时。
        let endpoint = run.engine.channel.0.clone();
        let result = std::thread::spawn(move || -> Result<bool, String> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            runtime.block_on(tun_config(&endpoint, enable))
        })
        .join()
        .map_err(|_| "虚拟网卡控制线程中断".to_string())
        .and_then(|r| r);
        run.tun = result.as_ref().ok().copied();
        let actual = result.map_err(|reason| format!("{reason}，请关闭系统代理重置"))?;
        if enable.is_some_and(|want| actual != want) {
            return Err("虚拟网卡切换失败，请检查内核日志、系统权限和驱动".into());
        }
        Ok(actual)
    }
    pub fn system_endpoint(&self) -> Option<crate::traffic::Endpoint> {
        self.system_run
            .lock()
            .unwrap()
            .as_ref()
            .map(|r| r.engine.channel.0.clone())
    }
    // 在临时工作目录中使用与运行时一致的规则配置进行内核自检。-t 不开启监听或系统代理。
    // XHTTP 节点用本机占位地址表示，校验范围限于 mihomo 不包括远端可访问性。
    pub fn validate_profile(&self, source: String) -> Result<usize, String> {
        let mut state = self.store.snapshot();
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
        if self.tun_active() {
            return Err("请先关闭 TUN，再切换系统线路或规则".into());
        }
        let next = self.prepare_system(state)?;
        let mut running = self.system_run.lock().unwrap();
        if let Some(run) = running.as_mut() {
            run.relay.destination.store(next.port, Ordering::Release);
            run.engine = next;
        } else {
            let relay = Relay::open(next.port)?;
            self.system
                .lock()
                .unwrap()
                .enable("system".into(), relay.port)?;
            *running = Some(SystemRun {
                relay,
                engine: next,
                tun: Some(false),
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
                self.replace_system(&state)?;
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
        let mut active = self.system_run.lock().unwrap();
        // 先让内核正常释放虚拟网卡和路由，再停止子进程。即使内核已失联，也要恢复系统代理。
        if let Some(run) = active.as_mut()
            && run.tun != Some(false)
            && let Err(error) = Self::change_tun(run, Some(false))
        {
            self.store
                .log(format!("[TUN] 无法确认关闭，正在停止内核：{error}"));
        }
        self.restore_proxy()?;
        active.take();
        Ok(())
    }
    pub fn shutdown(&self) -> Result<(), String> {
        self.disable_system()?;
        self.stop()
    }
    pub async fn watch_system(self: Arc<Self>) {
        let mut last_guard = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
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
            let mut active = self.system_run.lock().unwrap();
            if active.as_ref().is_some_and(|run| {
                run.engine
                    .children
                    .iter()
                    .any(|c| !matches!(c.process.lock().unwrap().try_wait(), Ok(None)))
            }) {
                self.store.log("[系统代理] 内核意外退出，正在恢复网络设置");
                if let Some(run) = active.as_mut()
                    && run.tun != Some(false)
                {
                    let _ = Self::change_tun(run, Some(false));
                }
                if self.restore_proxy().is_ok() {
                    active.take();
                }
            }
        }
    }
    pub(super) fn sync_system(&self, old: &AppState, next: &AppState) -> Result<(), String> {
        if !self.has_system_proxy() {
            return Ok(());
        }
        let before = Catalog::new(old);
        let after = Catalog::new(next);
        // 删除活动来源时拒绝切到另一个订阅。用户可先关闭系统代理或明确切换来源。
        if before.source != after.source
            && old.selection.source == next.selection.source
            && before.mode != Mode::Direct
        {
            return Err("该订阅正在用于系统代理，请先切换来源或关闭系统代理".into());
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

async fn tun_config(ep: &crate::traffic::Endpoint, enable: Option<bool>) -> Result<bool, String> {
    // 只使用本次运行的内核地址，避免系统代理重入本机控制接口。
    let builder = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5));
    #[cfg(unix)]
    let builder = builder.unix_socket(ep.path.clone());
    let client = builder.build().map_err(|_| "无法连接系统内核")?;
    let url = if ep.secret.is_empty() {
        "http://localhost/configs".to_string()
    } else {
        format!("http://{}/configs", ep.path.display())
    };
    let auth = |req: reqwest::RequestBuilder| {
        if ep.secret.is_empty() {
            req
        } else {
            req.bearer_auth(&ep.secret)
        }
    };
    if let Some(enable) = enable {
        let patch = json!({"tun":{"enable":enable,"stack":"mixed","auto-route":true,"auto-detect-interface":true,"strict-route":false,"mtu":1500}});
        auth(client.patch(&url))
            .json(&patch)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|_| "设置虚拟网卡失败")?;
    }
    let status = auth(client.get(&url))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| "获取虚拟网卡状态失败")?
        .json::<Value>()
        .await
        .map_err(|_| "虚拟网卡状态无效")?;
    status["tun"]["enable"]
        .as_bool()
        .ok_or_else(|| "内核未报告虚拟网卡状态".to_owned())
}
