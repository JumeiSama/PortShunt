#[path = "fixed.rs"]
mod fixed;
#[path = "fixed_relay.rs"]
mod fixed_relay;
#[path = "smart.rs"]
mod smart;
#[path = "core_system.rs"]
mod system_runtime;
#[path = "template_transaction.rs"]
mod template_transaction;
use crate::{
    state::{AppState, StateStore},
    system_proxy::{Controller, Platform, Status},
};
#[cfg(test)]
pub(crate) use fixed::reserve_test_port;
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

pub const MANIFEST: &str = include_str!(concat!(env!("PORTSHUNT_CORE_DIR"), "/manifest.json"));
const MIHOMO_GZIP: &[u8] = include_bytes!(concat!(env!("PORTSHUNT_CORE_DIR"), "/mihomo.gz"));
// 首次运行、安全检查或高负载时，装载大内核可能耗费数秒。只放宽等待上限，
// 每次仍须完成应用层握手，子进程提前退出立即失败，确认就绪才接管旧实例的流量。
const START_TIMEOUT: Duration = Duration::from_secs(if cfg!(windows) { 18 } else { 12 });

/// 自动分配和模板预览使用与真实固定入口相同的探测方式。仅 TCP 空闲时，
/// 另一程序仍可能占用同号 UDP。探测只判断此刻能否使用，正式启用时仍会再预留。
pub(crate) fn mixed_port_available(lan: bool, port: u16) -> bool {
    let bind = if lan { "0.0.0.0" } else { "127.0.0.1" };
    fixed::reserve(bind, port).is_ok()
}

/// 同时保留内核名称与子进程句柄，供启动错误和运行监控给出具体诊断。
struct ManagedChild {
    name: String,
    process: Arc<Mutex<Child>>,
    upstream: Arc<Mutex<system_runtime::Upstream>>,
}

pub struct CoreManager {
    children: Mutex<Vec<ManagedChild>>,
    /// 序列化启动/停止，避免快速点击时旧服务与新服务交叠。
    pub(crate) lifecycle: Mutex<()>,
    pub(crate) access: crate::port_access::Registry,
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
    pub(crate) front: fixed_relay::Front,
    fixed: Mutex<fixed::Runtime>,
    fixed_health: Mutex<fixed::Health>,
    pub(crate) store: Arc<StateStore>,
    system: Mutex<Controller>,
    pac_server: Mutex<Option<crate::pac::Server>>,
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
            front: Default::default(),
            access: crate::port_access::Registry::open(
                store.directory(),
                &store.data.read().unwrap(),
            ),
            fixed: Mutex::default(),
            fixed_health: Mutex::default(),
            store: store.clone(),
            system_run: Mutex::default(),
            recovery: Mutex::default(),
            tun: Mutex::default(),
            #[cfg(target_os = "macos")]
            idle_tun: Mutex::default(),
            uplink: Mutex::default(),
            pac_server: Mutex::default(),
            system: Mutex::new(Controller::new(
                Platform,
                store.directory().join("system-proxy.plist"),
            )),
            listeners: Mutex::new(HashMap::new()),
        })
    }

    /// PAC 与系统代理共享生命周期。检查与写入不可分开，否则恰好启动时可能留下一份旧脚本。
    pub fn set_pac(&self, settings: crate::pac::Settings) -> Result<(), String> {
        settings.check()?;
        let _guard = self.lifecycle.lock().expect("lifecycle lock poisoned");
        if self.has_system_proxy() {
            return Err("请先关闭系统代理，再修改 PAC".into());
        }
        self.store.update_preferences(|s| s.pac = settings)
    }

    pub fn start(self: &Arc<Self>) -> Result<(), String> {
        let _lifecycle = self.lifecycle.lock().expect("lifecycle lock poisoned");
        self.start_locked()
    }
    // 共享和启动同属一次用户操作。持有同一生命周期锁，避免启动与托盘启停交错，
    // 也避免在开关已保存但端口还未监听时向前端报告成功。
    pub(crate) fn set_lan(self: &Arc<Self>, enabled: bool, start: bool) -> Result<(), String> {
        let _guard = self.lifecycle.lock().unwrap();
        let running = self.store.data.read().unwrap().running;
        let launch = enabled && start && !running;
        self.store
            .update_preferences(|s| s.settings.allow_lan = enabled)?;
        if !running && !launch {
            return Ok(());
        }
        // 显式启动时也要和普通“启动多端口”一样持久化运行状态。重绑已有端口时
        // 运行状态没有改变，无需再写一次。只更新共享开关，不提交设置页其它草稿。
        let result = self
            .start_locked()
            .and_then(|()| if launch { self.store.save() } else { Ok(()) });
        if let Err(error) = result {
            // 新网卡上可能有同号端口。失败时撤销通配监听，只恢复原来已运行的服务，
            // 保证原先停止的端口不会在出错后意外启动，下一次也不会自动对外共享。
            self.stop_processes();
            self.store
                .update_preferences(|s| s.settings.allow_lan = false)?;
            if running {
                self.start_locked()
                    .map_err(|restore| format!("{error}。恢复本机端口失败：{restore}"))?;
                self.store.save()?;
            }
            return Err(error);
        }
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
        let policies = next.port_policies.clone();
        self.store.replace_snapshot(next, backup)?;
        // 恢复只允许在所有入口停止时发生，持有生命周期锁到本机策略同步完成。
        self.access.replace_all(&policies);
        Ok(())
    }

    /// 在副本上生成新配置。新线路启动失败时，保留原有进程和用户选择。
    pub fn edit_nodes<T>(
        self: &Arc<Self>,
        edit: impl FnOnce(&mut AppState) -> Result<T, String>,
    ) -> Result<T, String> {
        self.edit_nodes_inner(edit, false)
    }

    /// 订阅变更必须同时提交运行状态、磁盘配置和历史索引。保存失败时让调用方
    /// 清理尚未引用的新历史记录，不能留下只在当前界面生效的半次刷新。
    pub(crate) fn edit_nodes_saved<T>(
        self: &Arc<Self>,
        edit: impl FnOnce(&mut AppState) -> Result<T, String>,
    ) -> Result<T, String> {
        self.edit_nodes_inner(edit, true)
    }
    fn edit_nodes_inner<T>(
        self: &Arc<Self>,
        edit: impl FnOnce(&mut AppState) -> Result<T, String>,
        persist: bool,
    ) -> Result<T, String> {
        let _lifecycle = self.lifecycle.lock().expect("lifecycle lock poisoned");
        // 与 restore_offline、改名和保存设置一致，先锁写入序列再锁状态，
        // 持有 data 时不能再次调用 store.save()，否则两个线程会相互等待。
        let _writes = persist.then(|| self.store.writes.lock().expect("save lock poisoned"));
        let mut state = self.store.data.write().expect("state lock poisoned");
        let mut next = state.clone();
        let result = edit(&mut next)?;
        crate::advanced::prune(&mut next);
        // 主动移出/删除时清理备注，后续分配同一个号码不能继承上一个账号的标记。
        let assigned: std::collections::HashSet<_> = next
            .nodes
            .iter()
            .filter(|n| n.enabled)
            .map(|n| n.local_port)
            .collect();
        next.ports
            .retain(|p, meta| meta.missing.is_some() || assigned.contains(p));
        // 先完成固定端口预检和热更新，再提交界面状态。同步期间一直持有生命周期锁，
        // 因此自动恢复不会与重绑交叉。系统入口失败时使用原快照撤销固定入口变化。
        let rebind = state.running && fixed::changed(&state, &next);
        let any = !next.blocked().is_empty() || next.nodes.iter().any(|n| n.enabled);
        if rebind && !any {
            next.running = false;
        }
        let prepared = persist
            .then(|| self.store.prepare_snapshot(&next))
            .transpose()?;
        if rebind && any {
            self.reload_fixed(&next)?;
        }
        let mut applied = false;
        let result_sync = self.sync_system(&state, &next).and_then(|()| {
            applied = true;
            prepared.map_or(Ok(()), |file| file.commit())
        });
        if let Err(mut error) = result_sync {
            // 极少数情况下写入和 sync_all 已成功，最后的同目录替换仍可能失败。
            // 此时两套入口都已切换，必须完整撤销并向用户说明任何回滚故障。
            if applied && let Err(undo) = self.sync_system(&next, &state) {
                let _ = self.stop_tun_locked(false);
                let _ = self.restore_proxy();
                self.system_run.lock().unwrap().take();
                error = format!("{error}。系统入口回滚失败，已停止转发：{undo}");
            }
            if rebind
                && any
                && let Err(undo) = self.reload_fixed(&state)
            {
                drop(state);
                self.generation.fetch_add(1, Ordering::SeqCst);
                self.stop_processes();
                return Err(format!("{error}。端口回滚失败，已停止转发：{undo}"));
            }
            return Err(error);
        }
        *state = next;
        drop(state);
        if rebind && !any {
            self.generation.fetch_add(1, Ordering::SeqCst);
            self.stop_processes();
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
        if result.is_ok() {
            self.pac_server.lock().unwrap().take();
        }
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
                old.get(&n.id)
                    .is_none_or(|o| o.local_port != n.local_port || o.proxy != n.proxy)
            })
    }

    fn stop_processes(&self) {
        *self.applied.lock().unwrap() = None;
        self.front.clear();
        if let Err(error) = self.access.flush() {
            self.store.log(format!("[端口配额] {error}"));
        }
        *self.fixed.lock().unwrap() = Default::default();
        *self.fixed_health.lock().unwrap() = Default::default();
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
                    // DNS 开启 debug 会连带输出每个成功请求、控制通道地址和原始 DNS 结果。
                    // 三类内核都丢弃调试行。仅正式系统内核把合法的 DNS 事件送到独立内存表。
                    // 保持读取权限直到插入结束，关闭设置并清空后，旧内核迟到的行就不能回填。
                    // 换线时主线程可能在写锁内等待子进程退出，读取管道绝不能反过来等写锁。
                    if text.contains("level=debug ") || text.contains("[DNS]") {
                        if label == "系统 mihomo"
                            && let Some((_, event)) = text.split_once("msg=\"[DNS] ")
                            && let Ok(state) = store.data.try_read()
                            && state.settings.network.dns_log
                        {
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
                    if (label == "系统 mihomo" && text.contains("[TCP] dial "))
                        || (label == "mihomo" && text.contains("[TCP]"))
                    {
                        upstream.lock().unwrap().observe(&text, Instant::now());
                    }
                    // 固定端口的成功行已在上面只提取了结果。测速不属于用户访问；
                    // 不把临时内核的拨号失败误存为正式入口的失败记录。
                    if text.starts_with("info ")
                        || (label == "测速 mihomo" && text.contains("] dial "))
                    {
                        continue;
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

#[cfg(test)]
fn generate_configs(
    state: &AppState,
    socket: &crate::traffic::Endpoint,
    uplink: Option<&str>,
) -> Result<Value, String> {
    Ok(fixed::plan(state, socket, uplink, None)?.config)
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
        // 所有入口都复验磁盘内容，不以修改时间代替校验。按块读取并复用
        // ring 的平台加速，避免多个入口在同一把锁里反复分配整份内核。
        if let Ok(file) = fs::File::open(&path)
            && digest_file(file).is_ok_and(|value| value == expected_hash)
        {
            return Ok(path.to_string_lossy().into_owned());
        }
        let compressed = match name {
            "mihomo" => MIHOMO_GZIP,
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

#[cfg(not(all(target_os = "macos", feature = "signed-helpers")))]
fn digest_file(mut file: fs::File) -> std::io::Result<String> {
    let mut buffer = [0u8; 64 * 1024];
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            return Ok(digest_hex(hash.finish()));
        }
        hash.update(&buffer[..n]);
    }
}

fn digest(bytes: &[u8]) -> String {
    digest_hex(ring::digest::digest(&ring::digest::SHA256, bytes))
}

fn digest_hex(value: ring::digest::Digest) -> String {
    value
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn current_target() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "darwin-arm64",
        ("macos", "x86_64") => "darwin-amd64",
        ("windows", "x86_64") => "windows-amd64",
        ("windows", "aarch64") => "windows-arm64",
        ("linux", "aarch64") => "linux-arm64",
        ("linux", "x86_64") => "linux-amd64",
        _ => "unsupported",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ProxyNode;

    fn test_node(local_port: u16) -> ProxyNode {
        ProxyNode {
            id: format!("node-{local_port}"),
            name: format!("Node {local_port}"),
            protocol: "ss".into(),
            server: "proxy.example".into(),
            remote_port: 443,
            local_port,
            enabled: true,
            subscription_id: None,
            proxy: json!({"name":format!("Node {local_port}"),"type":"ss","server":"proxy.example","port":443,"cipher":"chacha20-poly1305","password":"secret"}),
            legacy_outbound: None,
            favorite: false,
            delay_ms: None,
            first_delay_ms: None,
        }
    }

    #[test]
    fn automatic_assignment_skips_udp_only_conflicts_without_moving_saved_ports() {
        // 只释放 TCP，模拟 Windows 上一个被 DNS 等 UDP 流量占用的号码。
        // 不依赖碰巧分到特定的临时端口，也不访问公网。
        let (port, (tcp, udp)) = reserve_test_port();
        drop(tcp);
        assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_ok());
        let mut state = AppState {
            nodes: vec![test_node(20_001), test_node(0)],
            ..Default::default()
        };
        state.settings.base_port = port;
        assert_eq!(state.assign_selected().unwrap(), 1);
        assert_eq!(state.nodes[0].local_port, 20_001);
        assert!(state.nodes[1].local_port > port);
        // 冲突解除后可用于新分配，但不自动迁移已选端口。
        drop(udp);
        assert!(mixed_port_available(false, port));
        assert_eq!(state.assign_selected().unwrap(), 0);
        assert!(state.nodes[1].local_port > port);
    }

    #[test]
    fn lan_shortcut_updates_only_one_preference_and_leaves_stopped_ports_off() {
        let root = std::env::temp_dir().join(crate::state::new_id());
        let file = root.join("state.json");
        let store = StateStore::from_file(file.clone());
        store.data.write().unwrap().settings.base_port = 23517;
        let manager = CoreManager::new(store.clone());
        for enabled in [true, false] {
            manager.set_lan(enabled, false).unwrap();
            let saved = StateStore::from_file(file.clone()).snapshot();
            assert_eq!(saved.settings.allow_lan, enabled);
            assert_eq!(saved.settings.base_port, 23517);
            assert!(!store.snapshot().running && manager.listeners.lock().unwrap().is_empty());
        }
        drop(manager);
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(all(
        any(windows, target_os = "macos", target_os = "linux"),
        not(feature = "signed-helpers")
    ))]
    #[test]
    fn lan_start_rolls_back_on_conflict_and_rebinds_the_same_port() {
        let root = std::env::temp_dir().join(crate::state::new_id());
        let file = root.join("state.json");
        let store = StateStore::from_file(file.clone());
        let manager = CoreManager::new(store.clone());
        struct Guard(Arc<CoreManager>, std::path::PathBuf);
        impl Drop for Guard {
            fn drop(&mut self) {
                let _ = self.0.stop();
                let _ = fs::remove_dir_all(&self.1);
            }
        }
        let _cleanup = Guard(manager.clone(), root);
        // 只启用临时测试节点，目的地限于本机丢弃端口。即使短暂开启通配监听，
        // 这条线路也不会经过用户的订阅、系统代理或任何公网服务器。
        let (port, held) = reserve_test_port();
        let mut nodes = crate::parser::parse_import(
            "proxies:\n  - {name: lan, type: http, server: 127.0.0.1, port: 9}",
            None,
        )
        .unwrap();
        nodes[0].enabled = true;
        nodes[0].local_port = port;
        let id = nodes[0].id.clone();
        store.data.write().unwrap().nodes = nodes;
        assert!(manager.set_lan(true, true).is_err());
        let saved = StateStore::from_file(file.clone()).snapshot();
        assert!(!saved.settings.allow_lan && !saved.running);
        assert_eq!(manager.listening_port(&id), None);
        drop(held);

        for (enabled, start) in [(true, true), (false, false), (true, false), (false, false)] {
            manager.set_lan(enabled, start).unwrap();
            let saved = StateStore::from_file(file.clone()).snapshot();
            assert_eq!(saved.settings.allow_lan, enabled);
            assert!(store.snapshot().running);
            assert_eq!(manager.listening_port(&id), Some(port));
            assert!(system_runtime::handshake(port));
            assert!(!manager.pending_restart(&store.snapshot()));
        }
    }

    #[test]
    fn rejects_duplicate_local_ports() {
        let state = AppState {
            nodes: vec![test_node(20_001), test_node(20_001)],
            ..Default::default()
        };
        let error =
            generate_configs(&state, &crate::traffic::Channel::new().unwrap().0, None).unwrap_err();
        assert!(error.contains("多个已启用节点"));
    }

    #[test]
    fn embedded_core_payloads_match_the_manifest_hashes() {
        // 打包的清单与提权进程解出的原始文件必须一致，不允许混入第二个运行时。
        let manifest: Value = serde_json::from_str(MANIFEST).unwrap();
        assert_eq!(manifest["cores"].as_array().unwrap().len(), 1);
        assert_eq!(manifest["cores"][0]["name"], "mihomo");
        assert!(!tun_binary().unwrap().is_empty());
    }

    #[test]
    fn xhttp_has_one_native_outbound_and_no_extra_listener() {
        let mut nodes = crate::parser::parse_import("vless://00000000-0000-4000-8000-000000000000@edge.example:443?type=splithttp&security=tls&host=a.example&path=%2Fv&mode=auto#A", None).unwrap();
        nodes[0].enabled = true;
        nodes[0].local_port = 50001;
        let state = AppState {
            nodes,
            ..Default::default()
        };
        let config =
            generate_configs(&state, &crate::traffic::Channel::new().unwrap().0, None).unwrap();
        assert_eq!(config["proxies"][0]["network"], "xhttp");
        assert_eq!(config["proxies"][0]["type"], "vless");
        assert_eq!(config["proxies"][0]["xhttp-opts"]["path"], "/v");
        assert_eq!(config["listeners"].as_array().unwrap().len(), 1);
        assert_eq!(config["proxies"][0]["server"], "edge.example");
    }
}

#[cfg(all(
    test,
    any(windows, target_os = "macos", target_os = "linux"),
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
        let mut held = Vec::new();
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
            let (port, sockets) = reserve_test_port();
            held.push(sockets);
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
        drop(held);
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
