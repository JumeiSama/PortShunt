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

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub allow_lan: bool,
    pub base_port: u16,
    /// "system" 由前端监听系统深浅色，白/黑/绿则固定使用对应色板。
    pub theme: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            allow_lan: false,
            base_port: 20_001,
            theme: "system".into(),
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
    pub subscription_id: Option<String>,
    /// 保存 mihomo 原生节点配置，避免订阅里不常见的传输字段在保存时丢失。
    pub proxy: Value,
    /// Xray 专用出站只在节点使用 XHTTP 时存在。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xray_outbound: Option<Value>,
    #[serde(default)]
    pub delay_ms: Option<i64>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    pub id: String,
    pub name: String,
    pub url: String,
    pub node_ids: Vec<String>,
    pub updated_at: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppState {
    pub settings: AppSettings,
    pub nodes: Vec<ProxyNode>,
    pub subscriptions: Vec<Subscription>,
    pub running: bool,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            settings: AppSettings::default(),
            nodes: Vec::new(),
            subscriptions: Vec::new(),
            running: false,
        }
    }
}

pub struct StateStore {
    pub data: RwLock<AppState>,
    logs: Mutex<VecDeque<String>>,
    file: PathBuf,
}

impl StateStore {
    pub fn load() -> Arc<Self> {
        let directory = dirs_path().join("PortWeaver-Rust");
        let file = directory.join("state.json");
        let initial = fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<AppState>(&bytes).ok())
            .unwrap_or_default();
        Arc::new(Self {
            data: RwLock::new(initial),
            logs: Mutex::new(VecDeque::new()),
            file,
        })
    }

    pub fn snapshot(&self) -> AppState {
        self.data.read().expect("state lock poisoned").clone()
    }

    pub fn save(&self) -> Result<(), String> {
        let snapshot = self.snapshot();
        let parent = self.file.parent().ok_or("无法确定应用数据目录")?;
        fs::create_dir_all(parent).map_err(|e| format!("创建应用数据目录失败：{e}"))?;
        let bytes =
            serde_json::to_vec_pretty(&snapshot).map_err(|e| format!("序列化配置失败：{e}"))?;
        let temporary = self
            .file
            .with_extension(format!("{}.tmp", std::process::id()));
        let mut output =
            fs::File::create(&temporary).map_err(|e| format!("写入临时配置失败：{e}"))?;
        output
            .write_all(&bytes)
            .map_err(|e| format!("保存配置失败：{e}"))?;
        output
            .sync_all()
            .map_err(|e| format!("同步配置失败：{e}"))?;
        // 同目录原子替换能避免应用在写入中途退出后留下半份 JSON。
        fs::rename(&temporary, &self.file).map_err(|e| format!("替换配置文件失败：{e}"))
    }

    pub fn log(&self, message: impl Into<String>) {
        let mut logs = self.logs.lock().expect("log lock poisoned");
        logs.push_back(message.into());
        while logs.len() > MAX_LOG_LINES {
            logs.pop_front();
        }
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

fn dirs_path() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir)
}
