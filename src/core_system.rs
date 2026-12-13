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
pub(super) struct SystemEngine {
    pub(super) port: u16,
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
    pub(super) fn prepare_system(&self, state: &AppState) -> Result<SystemEngine, String> {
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
        };
        let mut bridges = HashMap::new();
        // 分享链接中的 XHTTP 节点没有原生订阅分组。仅为当前选中的 XHTTP 启动内部桥接。
        if catalog.mode != Mode::Direct
            && let Some(root) = catalog.groups.first()
            && let Some(node) = state.nodes.iter().find(|n| n.id == root.selected)
            && let Some(outbound) = &node.xray_outbound
        {
            let bridge = spare()?;
            let internal = bridge.local_addr().map_err(|e| e.to_string())?.port();
            let cfg = engine.dir.join("xray.json");
            fs::write(&cfg,json!({"inbounds":[{"listen":"127.0.0.1","port":internal,"protocol":"socks","settings":{"auth":"noauth","udp":true}}],"outbounds":[outbound]}).to_string()).map_err(|e|e.to_string())?;
            drop(bridge);
            engine.children.push(self.spawn(
                "系统 Xray",
                &extract_core("xray")?,
                ["run", "-c", cfg.to_str().ok_or("路径无效")?],
            )?);
            bridges.insert(node.id.clone(), internal);
        }
        let config = catalog.config(state, port, &bridges)?;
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
        self.restore_proxy()?;
        self.system_run.lock().unwrap().take();
        Ok(())
    }
    pub fn shutdown(&self) -> Result<(), String> {
        self.disable_system()?;
        self.stop()
    }
    pub async fn watch_system(self: Arc<Self>) {
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let Ok(_guard) = self.lifecycle.try_lock() else {
                continue;
            };
            let mut active = self.system_run.lock().unwrap();
            if active.as_ref().is_some_and(|run| {
                run.engine
                    .children
                    .iter()
                    .any(|c| !matches!(c.process.lock().unwrap().try_wait(), Ok(None)))
            }) {
                self.store.log("[系统代理] 内核意外退出，正在恢复网络设置");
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
