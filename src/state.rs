use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::VecDeque,
    fs,
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
};
use uuid::Uuid;

const MAX_LOG_LINES: usize = 500;

// 旧版每次启动都随机申请系统入口。只对缺失的新字段补默认值，不改已分配的节点端口。
fn default_system_port() -> u16 {
    7890
}

// 新装和没有此字段的早期配置应有相同的关窗行为。serde 的 bool 默认值是 false，
// 因此不能只改 AppSettings::default，否则升级用户仍会意外中止正在使用的代理。
fn default_hide_on_close() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    /// 多端口代理的独立共享偏好。不能把旧版的授权迁移到系统出口。
    pub allow_lan: bool,
    #[serde(default = "default_system_port")]
    pub system_port: u16,
    pub base_port: u16,
    /// system 跟随系统。保留 black 对应原来的深蓝色，pure-black 单独保存，避免升级时改变已有偏好。
    pub theme: String,
    #[serde(default)]
    pub appearance: Appearance,
    // 旧版没有这些字段。使用零值关闭后台请求，升级不会自动花费订阅流量。
    #[serde(default)]
    pub refresh_minutes: u32,
    #[serde(default)]
    pub test_minutes: u32,
    #[serde(default = "default_hide_on_close")]
    pub hide_on_close: bool,
    #[serde(default)]
    pub restore_system_proxy: bool,
    #[serde(default)]
    pub network: crate::resources::Network,
    #[serde(default)]
    pub rules: Vec<crate::routing::Rule>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Appearance {
    pub accent: String,
    pub font_size: u8,
    pub blur: u8,
    pub glass: u8,
    /// 阴影强度独立于玻璃透明度。旧配置缺少该字段时走 Default，显式的零表示关闭。
    pub shadow: u8,
}
impl Appearance {
    /// 普通保存与备份恢复共用同一组边界，避免只能由导入生成的非法外观配置。
    pub(crate) fn validate(&self) -> Result<(), String> {
        if !(12..=18).contains(&self.font_size)
            || self.blur > 40
            || self.glass > 100
            || self.shadow > 100
            || (!self.accent.is_empty()
                && !(self.accent.len() == 7
                    && self.accent.starts_with('#')
                    && self.accent[1..].bytes().all(|b| b.is_ascii_hexdigit())))
        {
            return Err("外观设置无效".into());
        }
        Ok(())
    }
}
impl Default for Appearance {
    fn default() -> Self {
        Self {
            accent: String::new(),
            font_size: 14,
            blur: 18,
            glass: 65,
            shadow: 45,
        }
    }
}
impl Default for AppSettings {
    fn default() -> Self {
        Self {
            allow_lan: false,
            system_port: default_system_port(),
            base_port: 20_001,
            theme: "system".into(),
            appearance: Default::default(),
            refresh_minutes: 0,
            test_minutes: 0,
            hide_on_close: default_hide_on_close(),
            restore_system_proxy: false,
            network: Default::default(),
            rules: vec![],
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyNode {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub server: String,
    pub remote_port: u16,
    pub local_port: u16,
    pub enabled: bool,
    #[serde(default)]
    pub favorite: bool,
    pub subscription_id: Option<String>,
    /// 保存 mihomo 原生节点配置，避免订阅里不常见的传输字段在保存时丢失。
    pub proxy: Value,
    /// 只在读取旧状态或加密备份时保留迁移输入。升级后只持久化原生节点，杜绝旧回环占位被再次启用。
    #[serde(default, rename = "xrayOutbound", skip_serializing)]
    pub(crate) legacy_outbound: Option<Value>,
    #[serde(default)]
    pub delay_ms: Option<i64>,
    /// 仅在主读数取自复用请求时存在。旧数据缺少该字段，仍准确表示原来的首连计时。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_delay_ms: Option<u64>,
}

impl ProxyNode {
    /// 两个值必须来自同一轮和同一出口。换绑、改端口或账号轮换时同时失效。
    pub fn clear_delay(&mut self) {
        self.delay_ms = None;
        self.first_delay_ms = None;
    }

    /// 升级时无法可靠还原的账号仍要保留名称和旧端口，方便用户重新导入。
    /// 但不能让它作为正常代理进入内核，或在重绑后把请求送到早期的本地占位地址。
    pub(crate) fn check_credentials(&self) -> Result<(), &'static str> {
        if self.proxy["type"] == "invalid-xhttp"
            || (self.protocol == "trojan" && self.proxy["password"] == "")
        {
            return Err("旧记录缺少代理参数，请刷新订阅或重新导入");
        }
        Ok(())
    }
}

/// 只控制订阅主链接。新建订阅默认直连，旧文件缺字段时保留当时跟随系统的行为。
/// 不存代理服务器和端口，网络切换、系统代理重启后重新读取实际配置。
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DownloadRoute {
    #[default]
    Direct,
    Proxy,
    System,
}
impl DownloadRoute {
    fn legacy() -> Self {
        Self::System
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default = "DownloadRoute::legacy")]
    pub download_route: DownloadRoute,
    pub node_ids: Vec<String>,
    pub updated_at: Option<String>,
    #[serde(default)]
    pub profile: crate::profile::Profile,
    #[serde(default)]
    pub quota: crate::profile::Quota,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub struct AppState {
    #[serde(default)]
    pub pac: crate::pac::Settings,
    #[serde(default)]
    pub display: DisplaySettings,
    // 与节点、模板独立存放。换绑端口或临时移除后不能意外放宽局域网权限。
    #[serde(default)]
    pub port_policies: std::collections::BTreeMap<u16, crate::port_access::Policy>,
    // 与系统的 settings.rules 和订阅覆写分开持久化。旧配置、旧备份升级后
    // 仍只走原绑定，普通偏好提交也无法意外打开端口直连。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub port_rules: Vec<crate::routing::Rule>,
    // 备注归本地端口所有，切换上游不搬动浏览器身份。失效记录只存展示信息，
    // 不保留可被路由选中的旧凭据，防止刷新后误连已经撤销的节点。
    #[serde(default)]
    pub ports: std::collections::BTreeMap<u16, PortInfo>,
    pub settings: AppSettings,
    // 旧客户端在任何一次保存时都会写入 hideOnClose=false，无法据此判断用户是否操作过开关。
    // 独立记录新版开关的主动选择，防止 Windows 下次启动时再次覆盖用户选择的“退出”。
    #[serde(default)]
    pub close_preference_set: bool,
    // 只记本机已成功接管的系统代理。不能根据端口监听、TUN 或多端口运行状态推断。
    #[serde(default)]
    pub resume_system_proxy: bool,
    pub nodes: Vec<ProxyNode>,
    pub subscriptions: Vec<Subscription>,
    pub running: bool,
    #[serde(default)]
    pub databases: crate::resources::Databases,
    #[serde(default)]
    pub selection: crate::profile::Selection,
    // 自定义线路独立于服务商的订阅。旧版本没有该项时保持直达各节点、固定出口的行为。
    #[serde(default)]
    pub advanced: crate::advanced::Plans,
    // 模板只引用本机节点，旧状态和旧备份缺少此字段时从空列表开始。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub port_templates: Vec<crate::port_templates::Template>,
}

/// 仅保存用户选中的卡片键，顺序即显示顺序。由客户端决定卡片内容和布局，
/// 配置和备份中没有模板、选择器或可执行代码，也不依赖每次启动的回环端口。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct DisplaySettings {
    pub language: String,
    pub dashboard: Vec<String>,
}
impl Default for DisplaySettings {
    fn default() -> Self {
        Self {
            language: "zh-CN".into(),
            dashboard: Self::CARDS.iter().map(|s| (*s).into()).collect(),
        }
    }
}
impl DisplaySettings {
    pub const CARDS: [&'static str; 6] = [
        "routes",
        "monitor",
        "quality",
        "services",
        "usage",
        "subscription",
    ];
    pub fn validate(&self) -> Result<(), String> {
        if !matches!(self.language.as_str(), "zh-CN" | "en" | "system") {
            return Err("请选择支持的显示语言".into());
        }
        let mut seen = std::collections::HashSet::new();
        if self.dashboard.is_empty()
            || self
                .dashboard
                .iter()
                .any(|s| !Self::CARDS.contains(&s.as_str()) || !seen.insert(s))
        {
            return Err("仪表盘需要保留至少一项，且卡片不能重复".into());
        }
        Ok(())
    }
}
#[derive(Clone, Default, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct PortInfo {
    pub note: String,
    pub tags: Vec<String>,
    pub missing: Option<String>,
}
impl AppState {
    pub(crate) fn remember_system_proxy(&mut self, active: bool) {
        self.resume_system_proxy = self.settings.restore_system_proxy && active;
    }

    pub(crate) fn should_resume_system_proxy(&self) -> bool {
        self.settings.restore_system_proxy && self.resume_system_proxy
    }

    pub fn upgrade_close_preference(&mut self, windows: bool) {
        if windows && !self.close_preference_set {
            self.settings.hide_on_close = default_hide_on_close();
        }
    }

    pub fn blocked(&self) -> Vec<u16> {
        self.ports
            .iter()
            .filter_map(|(p, v)| v.missing.as_ref().map(|_| *p))
            .collect()
    }
    /// 保留待重绑的端口。老用户恰好已将 7890 分给节点时，保留原用途并提示改系统端口。
    pub fn check_system_port(&self, port: u16) -> Result<(), String> {
        if port < 1024 || (23456..=23465).contains(&port) {
            return Err("系统代理端口范围为 1024–65535，23456–23465 为管理接口保留".into());
        }
        if self.nodes.iter().any(|n| n.enabled && n.local_port == port)
            || self.blocked().contains(&port)
        {
            return Err(format!(
                "端口 {port} 已由多端口代理保留，请在应用设置中更改系统代理端口"
            ));
        }
        Ok(())
    }

    pub fn assign_selected(&mut self) -> Result<usize, String> {
        let mut used = self
            .nodes
            .iter()
            .filter(|n| n.enabled && n.local_port != 0)
            .map(|n| n.local_port)
            .collect::<std::collections::HashSet<_>>();
        used.extend(
            self.ports
                .iter()
                .filter_map(|(p, v)| v.missing.as_ref().map(|_| *p)),
        );
        // 即使系统代理暂时关闭，后续启动也要能取回同一个端口。
        used.insert(self.settings.system_port);
        let mut range = self.settings.base_port.max(1024)..=60000;
        let lan = self.settings.allow_lan;
        let mut count = 0;
        for node in &mut self.nodes {
            if !node.enabled {
                node.local_port = 0;
                node.clear_delay();
                continue;
            }
            if node.local_port != 0 {
                continue;
            }
            // 跳过其它进程占用的端口，批量添加失败时由调用方丢弃整个副本。
            let port = range
                .find(|p| {
                    !used.contains(p)
                        && !(23456..=23465).contains(p)
                        && crate::core::mixed_port_available(lan, *p)
                })
                .ok_or("没有可用端口，请降低起始端口")?;
            node.local_port = port;
            used.insert(port);
            count += 1;
        }
        Ok(count)
    }
}

pub struct StateStore {
    pub data: RwLock<AppState>,
    logs: Mutex<VecDeque<String>>,
    pub dns: Mutex<crate::dns::Journal>,
    pub requests: Mutex<crate::traffic::requests::Journal>,
    pub quality: Mutex<crate::quality::QualityBook>,
    pub port_health: Mutex<crate::api::port_health::Health>,
    // 等待确认的正文只保留在当前实例的内存里，不通过状态轮询或备份序列化。
    pub(crate) reviews: Mutex<crate::api::config_api::Reviews>,
    pub(crate) history_writes: Mutex<()>,
    file: PathBuf,
    /// 自动刷新订阅和手动改名可能同时结束，串行落盘才能避免旧快照覆盖新名称。
    pub(crate) writes: Mutex<()>,
}

/// 文件同步与最终替换分开。配置验证或内核重载失败时，临时文件随对象释放，
/// 旧的 state.json 可在下次启动时直接使用，也不会留下含订阅凭据的半份明文。
pub(crate) struct PreparedState {
    temporary: PathBuf,
    target: PathBuf,
}
impl PreparedState {
    pub(crate) fn commit(self) -> Result<(), String> {
        fs::rename(&self.temporary, &self.target).map_err(|e| format!("替换配置文件失败：{e}"))
    }
}
impl Drop for PreparedState {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.temporary);
    }
}

impl StateStore {
    pub fn load() -> Arc<Self> {
        Self::from_file(app_dir().join("state.json"))
    }

    pub(crate) fn from_file(file: PathBuf) -> Arc<Self> {
        let mut initial = fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<AppState>(&bytes).ok())
            .unwrap_or_default();
        initial.upgrade_close_preference(cfg!(windows));
        crate::parser::upgrade_nodes(&mut initial);
        // 升级时回收旧版分给未选节点的端口。已绑定端口不重新排序，浏览器配置无需修改。
        for node in initial.nodes.iter_mut().filter(|n| !n.enabled) {
            node.local_port = 0;
        }
        Arc::new(Self {
            data: RwLock::new(initial),
            logs: Mutex::new(VecDeque::new()),
            dns: Default::default(),
            requests: Default::default(),
            port_health: Default::default(),
            quality: Mutex::new(crate::quality::QualityBook::open(
                file.with_extension("quality.json"),
            )),
            reviews: Default::default(),
            history_writes: Default::default(),
            file,
            writes: Mutex::new(()),
        })
    }

    // 独立实例与测试使用各自配置对应的历史，自动备份不会打包本机用量。
    pub fn history_path(&self) -> PathBuf {
        self.file.with_extension("traffic.json")
    }

    pub fn directory(&self) -> &std::path::Path {
        self.file.parent().expect("应用配置必须具有父目录")
    }

    pub fn snapshot(&self) -> AppState {
        self.data.read().expect("state lock poisoned").clone()
    }

    pub fn save(&self) -> Result<(), String> {
        let _guard = self.writes.lock().expect("save lock poisoned");
        self.write_snapshot(&self.snapshot())
    }

    /// 在磁盘提交成功前持有写锁，防止轮询读到随后需要撤销的临时值。
    /// 仅用于不需要重载内核的设置，避免在写锁范围内等待外部程序和网络。
    pub fn update_preferences(&self, apply: impl FnOnce(&mut AppState)) -> Result<(), String> {
        let _guard = self.writes.lock().expect("save lock poisoned");
        let mut state = self.data.write().expect("state lock poisoned");
        let mut next = state.clone();
        apply(&mut next);
        self.write_snapshot(&next)?;
        *state = next;
        Ok(())
    }

    pub fn set_hide_on_close(&self, enabled: bool) -> Result<(), String> {
        // 此开关随时可改，不触碰代理内核或尚未提交的网络表单。沿用配置写锁顺序，
        // 在落盘失败时恢复两个字段，保证关窗时读取到的行为与界面显示一致。
        let _guard = self.writes.lock().expect("save lock poisoned");
        let mut state = self.data.write().expect("state lock poisoned");
        let previous = (state.settings.hide_on_close, state.close_preference_set);
        state.settings.hide_on_close = enabled;
        state.close_preference_set = true;
        if let Err(error) = self.write_snapshot(&state) {
            (state.settings.hide_on_close, state.close_preference_set) = previous;
            return Err(error);
        }
        Ok(())
    }

    pub fn update_subscription_info(
        &self,
        id: &str,
        name: &str,
        route: Option<DownloadRoute>,
    ) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err("请输入 1 至 80 个字符的单行订阅名称".into());
        }
        let _guard = self.writes.lock().expect("save lock poisoned");
        let mut state = self.data.write().expect("state lock poisoned");
        // 名称和路线一起落盘成功后才替换内存中的记录。订阅 ID、链接、更新时间和各节点都不动。
        let mut next = state.clone();
        let sub = next
            .subscriptions
            .iter_mut()
            .find(|sub| sub.id == id)
            .ok_or("订阅已不存在，请刷新后重试")?;
        if let Some(route) = route {
            if sub.url.is_empty() {
                return Err("本地订阅无需选择下载路线".into());
            }
            sub.download_route = route;
        }
        sub.name = name.to_owned();
        self.write_snapshot(&next)?;
        *state = next;
        Ok(())
    }

    // 锁顺序与保存、重命名一致，保证回滚快照覆盖最后一次用户改动。
    pub fn replace_snapshot(
        &self,
        next: AppState,
        backup: impl FnOnce(&AppState) -> Result<(), String>,
    ) -> Result<(), String> {
        let _guard = self.writes.lock().unwrap();
        let mut current = self.data.write().unwrap();
        backup(&current)?;
        self.write_snapshot(&next)?;
        // 恢复时也可能关闭 DNS 记录。与从界面保存偏好保持一致，立即移除上一份配置的访问痕迹。
        if !next.settings.network.dns_log {
            *self.dns.lock().unwrap() = Default::default();
        }
        *current = next;
        Ok(())
    }

    // 模板与普通保存共用同一把锁。调用方须先取写入锁，再取 data，避免反向等待。
    pub(crate) fn lock_writes(&self) -> std::sync::MutexGuard<'_, ()> {
        self.writes.lock().expect("save lock poisoned")
    }

    fn write_snapshot(&self, snapshot: &AppState) -> Result<(), String> {
        self.prepare_snapshot(snapshot)?.commit()
    }

    // 调用方已持有 writes。先同步临时文件，磁盘不足时不用尝试切换正在转发的内核。
    pub(crate) fn prepare_snapshot(&self, snapshot: &AppState) -> Result<PreparedState, String> {
        let parent = self.file.parent().ok_or("无法确定应用数据目录")?;
        fs::create_dir_all(parent).map_err(|e| format!("创建应用数据目录失败：{e}"))?;
        let bytes =
            serde_json::to_vec_pretty(snapshot).map_err(|e| format!("序列化配置失败：{e}"))?;
        let temporary = self.file.with_extension(format!("{}.tmp", new_id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options
            .open(&temporary)
            .map_err(|e| format!("写入临时配置失败：{e}"))?;
        let prepared = PreparedState {
            temporary,
            target: self.file.clone(),
        };
        output
            .write_all(&bytes)
            .map_err(|e| format!("保存配置失败：{e}"))?;
        output
            .sync_all()
            .map_err(|e| format!("同步配置失败：{e}"))?;
        // 同目录原子替换能避免应用在写入中途退出后留下半份 JSON。
        Ok(prepared)
    }

    pub fn log(&self, message: impl Into<String>) {
        let mut message: String = message.into();
        if message.contains("] dial ")
            && let Some(summary) = self.requests.lock().unwrap().on_log(&message)
        {
            message = summary;
        }
        let mut logs = self.logs.lock().expect("log lock poisoned");
        // 保留统一的本地时分秒，内核的时区、纳秒和重复字段不再进入显示缓冲区。
        logs.push_back(format!(
            "{}  {}",
            chrono::Local::now().format("%H:%M:%S"),
            message.replace(['\n', '\r'], " ")
        ));
        while logs.len() > MAX_LOG_LINES {
            logs.pop_front();
        }
    }

    pub fn clear_logs(&self) {
        self.logs.lock().unwrap().clear();
        self.requests.lock().unwrap().clear_failures();
    }
    pub fn logs(&self) -> Vec<String> {
        self.logs
            .lock()
            .expect("log lock poisoned")
            .iter()
            .cloned()
            .collect()
    }
}

pub fn new_id() -> String {
    Uuid::new_v4().simple().to_string()
}

pub fn app_dir() -> PathBuf {
    // 保持早期版本的目录名，升级后已有订阅、端口和主题可以原地沿用。
    let base = dirs::data_local_dir().unwrap_or_else(std::env::temp_dir);
    let previous = base.join("PortWeaver-Rust");
    // 旧客户端和新版必须共用运行锁与系统代理恢复记录。新安装只创建 PortShunt。
    if previous.is_dir() {
        previous
    } else {
        base.join("PortShunt")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_defaults_migrate_windows_and_preserve_saved_choices() {
        assert!(AppState::default().settings.hide_on_close);
        let mut legacy = serde_json::json!(AppState::default());
        legacy.as_object_mut().unwrap().remove("closePreferenceSet");
        legacy["settings"]
            .as_object_mut()
            .unwrap()
            .remove("hideOnClose");
        let missing: AppState = serde_json::from_value(legacy.clone()).unwrap();
        assert!(missing.settings.hide_on_close);
        legacy["settings"]["hideOnClose"] = false.into();
        let mut old: AppState = serde_json::from_value(legacy).unwrap();
        old.upgrade_close_preference(false);
        assert!(!old.settings.hide_on_close);
        old.upgrade_close_preference(true);
        assert!(old.settings.hide_on_close);

        let path = std::env::temp_dir().join(format!("{}.json", new_id()));
        for enabled in [false, true, false] {
            StateStore::from_file(path.clone())
                .set_hide_on_close(enabled)
                .unwrap();
            let mut reloaded = StateStore::from_file(path.clone()).snapshot();
            reloaded.upgrade_close_preference(true);
            assert_eq!(reloaded.settings.hide_on_close, enabled);
        }
        // 将文件当作父目录，稳定制造一次写入失败，不依赖运行测试的用户权限。
        let failed = StateStore::from_file(path.join("state.json"));
        assert!(failed.set_hide_on_close(false).is_err());
        assert!(failed.snapshot().settings.hide_on_close);
        assert!(!failed.snapshot().close_preference_set);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn rename_one_of_two_same_host_subscriptions_and_reload() {
        let path = std::env::temp_dir().join(format!("{}.json", new_id()));
        let store = StateStore::from_file(path.clone());
        let mut state = store.data.write().unwrap();
        for id in ["first", "second"] {
            state.subscriptions.push(Subscription {
                id: id.into(),
                name: "example.org".into(),
                url: format!("https://example.org/{id}"),
                download_route: Default::default(),
                node_ids: vec![format!("node-{id}")],
                profile: Default::default(),
                quota: Default::default(),
                updated_at: Some("2026-12-13".into()),
            });
        }
        state.nodes.push(ProxyNode {
            id: "node-second".into(),
            name: "Test".into(),
            protocol: "ss".into(),
            server: "localhost".into(),
            remote_port: 80,
            local_port: 20002,
            enabled: true,
            subscription_id: Some("second".into()),
            proxy: Value::Null,
            legacy_outbound: None,
            favorite: false,
            delay_ms: Some(23),
            first_delay_ms: None,
        });
        let mut expected = state.clone();
        drop(state);
        assert!(
            store
                .update_subscription_info("second", "   ", None)
                .is_err()
        );
        assert!(
            store
                .update_subscription_info("missing", "测试", None)
                .is_err()
        );
        store
            .update_subscription_info("second", "  家用线路 ", Some(DownloadRoute::Proxy))
            .unwrap();
        expected.subscriptions[1].download_route = DownloadRoute::Proxy;
        expected.subscriptions[1].name = "家用线路".into();
        let loaded = StateStore::from_file(path.clone()).snapshot();
        assert_eq!(
            serde_json::to_value(loaded).unwrap(),
            serde_json::to_value(expected).unwrap()
        );
        fs::remove_file(path).unwrap();
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;
    #[test]
    fn shadow_preserves_zero_and_supports_old_appearance() {
        let mut old: Appearance = serde_json::from_str(r#"{"glass":20}"#).unwrap();
        assert_eq!((old.glass, old.shadow), (20, 45));
        for level in [0, 45, 100, 101] {
            old.shadow = level;
            let loaded: Appearance =
                serde_json::from_slice(&serde_json::to_vec(&old).unwrap()).unwrap();
            assert_eq!(loaded.shadow, level);
            assert_eq!(loaded.validate().is_ok(), level <= 100);
        }
    }

    #[test]
    fn display_settings_are_bounded_and_restore_order() {
        let prefs: DisplaySettings =
            serde_json::from_str(r#"{"language":"en","dashboard":["monitor","routes"]}"#).unwrap();
        prefs.validate().unwrap();
        assert_eq!(prefs.dashboard, ["monitor", "routes"]);
        for value in [
            r#"{"language":"foo"}"#,
            r#"{"dashboard":[]}"#,
            r#"{"dashboard":["quality","quality"]}"#,
            r#"{"dashboard":["invalid"]}"#,
        ] {
            assert!(
                serde_json::from_str::<DisplaySettings>(value)
                    .unwrap()
                    .validate()
                    .is_err()
            );
        }
        let old: DisplaySettings = serde_json::from_str("{}").unwrap();
        assert_eq!(old, DisplaySettings::default());
    }
}
