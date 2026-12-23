//! 固定端口策略以公开端口号为主键。无论刷新、切换出口还是启用模板，
//! 同一号码都保留原先的局域网限制和用量。管理接口只给出状态，绝不返回校验材料。
#[path = "port_auth.rs"]
mod auth;
#[path = "port_quota.rs"]
mod quota;
use crate::state::{AppState, new_id};
pub(crate) use auth::Preface;
use ipnet::Ipv4Net;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
enum Lan {
    Inherit,
    #[default]
    Local,
    Allow,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
enum Cycle {
    #[default]
    Month,
    Day,
    Manual,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Policy {
    revision: String,
    lan: Lan,
    networks: Vec<String>,
    auth: Option<auth::Verifier>,
    #[serde(rename = "limitMiB")]
    limit_mib: u64,
    warning: u8,
    cycle: Cycle,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Form {
    // 新策略未提交访问范围时收窄为回环。旧策略记录始终显式保存原值。
    #[serde(default)]
    lan: Lan,
    networks: Vec<String>,
    username: String,
    password: String,
    require_auth: bool,
    #[serde(rename = "limitMiB")]
    limit_mib: u64,
    warning: u8,
    cycle: Cycle,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Request {
    List,
    Usage {
        port: u16,
        revision: String,
    },
    Save {
        port: u16,
        revision: String,
        form: Form,
    },
    Reset {
        port: u16,
        revision: String,
    },
    Remove {
        port: u16,
        revision: String,
    },
}

fn parse_networks(lan: Lan, list: &[String]) -> Result<Vec<Ipv4Net>, String> {
    if lan != Lan::Allow && list.is_empty() {
        return Ok(Vec::new());
    }
    if lan != Lan::Allow || list.is_empty() || list.len() > 64 {
        return Err("请填写 1 至 64 个允许访问的 IPv4 地址或网段".into());
    }
    let mut nets = Vec::new();
    for text in list {
        let text = text.trim();
        let net = text
            .parse::<Ipv4Net>()
            .or_else(|_| text.parse::<Ipv4Addr>().map(Ipv4Net::from))
            .map_err(|_| "允许列表只接受 IPv4 地址或 CIDR 网段")?;
        if net.prefix_len() == 0 || net.addr() != net.network() {
            return Err("请填写网段的起始地址，不能使用 /0 放行所有来源".into());
        }
        if !nets.contains(&net) {
            nets.push(net);
        }
    }
    Ok(nets)
}

impl Policy {
    // 端口导入预览只关心策略是否已变更，不读取密码校验材料、网段或其他私有配置。
    pub(crate) fn revision(&self) -> &str {
        &self.revision
    }

    // 状态页仅需知道是否可生成局域网地址，允许列表和认证材料仍只在策略编辑器读取。
    pub(crate) fn permits_lan(&self) -> bool {
        self.lan != Lan::Local && self.check().is_ok()
    }
    fn limit(&self) -> u64 {
        self.limit_mib.saturating_mul(1024 * 1024)
    }
    fn check(&self) -> Result<Vec<Ipv4Net>, String> {
        if !(1..=100).contains(&self.warning) || self.limit_mib > 1_073_741_824 {
            return Err("配额上限为 1 PiB，预警比例需在 1 至 100 之间".into());
        }
        if let Some(auth) = &self.auth {
            auth.check()?;
            if self.lan == Lan::Local {
                return Err("仅本机模式不需要局域网认证".into());
            }
        }
        parse_networks(self.lan, &self.networks)
    }
    fn edited(old: Option<&Self>, form: Form) -> Result<Self, String> {
        let auth = if form.require_auth {
            if form.password.is_empty() {
                // 空密码只表示保留原账号的现有凭据，改名时必须明确设置新密码。
                Some(
                    old.and_then(|s| s.auth.as_ref())
                        .filter(|a| a.username == form.username)
                        .ok_or("首次开启认证或修改用户名时需要填写密码")?
                        .clone(),
                )
            } else {
                Some(auth::Verifier::new(
                    form.username,
                    form.password.as_bytes(),
                )?)
            }
        } else {
            None
        };
        let mut policy = Self {
            revision: new_id(),
            lan: form.lan,
            networks: form.networks,
            auth,
            limit_mib: form.limit_mib,
            warning: form.warning,
            cycle: form.cycle,
        };
        policy.networks = policy.check()?.iter().map(ToString::to_string).collect();
        Ok(policy)
    }
}

pub(crate) fn validate(state: &AppState) -> Result<(), String> {
    for (&port, policy) in &state.port_policies {
        if port < 1024 || policy.revision.is_empty() {
            return Err("无效的端口策略".into());
        }
        policy.check()?;
    }
    Ok(())
}

/// 热路径只读取预编译的白名单。无策略的端口直接走原始转发路径，没有计数或磁盘访问。
pub(crate) struct Gate {
    policy: Policy,
    nets: Option<Vec<Ipv4Net>>,
    auth: Option<auth::Login>,
    quota: Option<Arc<quota::Meter>>,
}
impl Gate {
    fn open(dir: &Path, port: u16, policy: Policy) -> Arc<Self> {
        let nets = policy.check().ok();
        let auth = policy.auth.clone().map(auth::Login::new);
        let quota = (policy.limit_mib != 0).then(|| {
            quota::Meter::open(
                dir.join(format!("{port}.json")),
                policy.limit(),
                policy.cycle,
            )
        });
        Arc::new(Self {
            policy,
            nets,
            auth,
            quota,
        })
    }

    pub(crate) fn allows(&self, ip: IpAddr, udp: bool) -> bool {
        // 全局总开关由监听地址控制，单端口策略只能进一步缩小范围。认证仅约束局域网，
        // 不把凭据注入本机健康探测、浏览器脚本或端口导出。带密码的端口拒绝远端裸 UDP。
        if ip.is_loopback() {
            return true;
        }
        let (IpAddr::V4(ip), Some(nets)) = (ip, &self.nets) else {
            return false;
        };
        if udp && self.auth.is_some() {
            return false;
        }
        match self.policy.lan {
            Lan::Inherit => true,
            Lan::Local => false,
            Lan::Allow => nets.iter().any(|net| net.contains(&ip)),
        }
    }

    // 本机探测同样计入端口配额。额度已尽或账本不可用时跳过，不能把本地拒绝误报为上游失败。
    // 只传回本次策略的修订号，凭据、地址段和具体用量都不需要交给检测任务。
    pub(crate) fn probe_revision(&self) -> Option<&str> {
        if self.quota.as_ref().is_some_and(|m| {
            matches!(
                m.status(self.policy.warning).alert,
                Some("storage" | "limit")
            )
        }) {
            return None;
        }
        Some(&self.policy.revision)
    }

    pub(crate) fn metered(&self) -> bool {
        self.quota.is_some()
    }

    pub(crate) async fn claim(&self, length: usize, datagram: bool) -> std::io::Result<usize> {
        match &self.quota {
            Some(meter) => meter.claim(length, datagram).await,
            None => Ok(length),
        }
    }

    fn usage(&self) -> Value {
        let status = self.quota.as_ref().map(|m| m.status(self.policy.warning));
        json!({"usage":status, "invalid":self.nets.is_none()})
    }
    fn view(&self) -> Value {
        let p = &self.policy;
        let mut data = self.usage();
        data["revision"] = json!(p.revision);
        data["lan"] = json!(p.lan);
        data["networks"] = json!(p.networks);
        data["username"] = json!(p.auth.as_ref().map(|a| &a.username));
        data["requireAuth"] = json!(p.auth.is_some());
        data["limitMiB"] = json!(p.limit_mib);
        data["warning"] = json!(p.warning);
        data["cycle"] = json!(p.cycle);
        data
    }
}

// 生命周期锁串行化策略改动。使用独立注册表，避免每个 TCP 包都去争用全局配置锁，
// 并允许在暂时没有监听器时查看用量、删除策略或重置本机账单。
pub(crate) struct Registry {
    directory: PathBuf,
    gates: Mutex<BTreeMap<u16, Arc<Gate>>>,
}
impl Registry {
    pub(crate) fn open(root: &Path, state: &AppState) -> Self {
        let registry = Self {
            directory: root.join("port-usage"),
            gates: Mutex::default(),
        };
        registry.replace_all(&state.port_policies);
        registry
    }
    pub(crate) fn replace_all(&self, policies: &BTreeMap<u16, Policy>) {
        let mut gates = self.gates.lock().unwrap();
        for gate in gates.values() {
            if let Some(meter) = &gate.quota {
                meter.retire();
            }
        }
        *gates = policies
            .iter()
            .map(|(&p, s)| (p, Gate::open(&self.directory, p, s.clone())))
            .collect();
    }
    pub(crate) fn gate(&self, port: u16) -> Option<Arc<Gate>> {
        self.gates.lock().unwrap().get(&port).cloned()
    }
    pub(crate) fn replace(&self, port: u16, policy: Option<Policy>) -> Option<Arc<Gate>> {
        let mut gates = self.gates.lock().unwrap();
        if let Some(old) = gates.remove(&port)
            && let Some(meter) = &old.quota
        {
            meter.retire();
        }
        let gate = Gate::open(&self.directory, port, policy?);
        gates.insert(port, gate.clone());
        Some(gate)
    }
    pub(crate) fn flush(&self) -> Result<(), String> {
        for gate in self.gates.lock().unwrap().values() {
            if let Some(meter) = &gate.quota {
                meter.flush()?;
            }
        }
        Ok(())
    }
    pub(crate) fn warnings(&self) -> Value {
        let gates = self.gates.lock().unwrap();
        let warnings: BTreeMap<u16, _> = gates
            .iter()
            .filter_map(|(&port, gate)| {
                if gate.nets.is_none() {
                    return Some((port, "invalid"));
                }
                gate.quota
                    .as_ref()?
                    .status(gate.policy.warning)
                    .alert
                    .map(|v| (port, v))
            })
            .collect();
        json!(warnings)
    }
    fn list(&self) -> Value {
        let gates = self.gates.lock().unwrap();
        let views: HashMap<u16, _> = gates.iter().map(|(&p, g)| (p, g.view())).collect();
        json!(views)
    }
}

impl crate::core::CoreManager {
    pub(crate) fn port_policy(&self, req: Request) -> Result<Value, String> {
        let registry = &self.access;
        let (port, revision, form, reset) = match req {
            Request::List => return Ok(registry.list()),
            // 对话框打开期间只取所选号码的统计，避免反复传输所有端口的用户名和允许列表。
            Request::Usage { port, revision } => {
                return registry
                    .gate(port)
                    .filter(|gate| gate.policy.revision == revision)
                    .map(|gate| gate.usage())
                    .ok_or_else(|| "端口策略已经变化，请重新打开".to_owned());
            }
            Request::Save {
                port,
                revision,
                form,
            } => (port, revision, Some(form), false),
            Request::Reset { port, revision } => (port, revision, None, true),
            Request::Remove { port, revision } => (port, revision, None, false),
        };
        let _guard = self.lifecycle.lock().unwrap();
        let old = registry.gate(port);
        if port < 1024 || old.as_ref().map_or("", |g| &g.policy.revision) != revision {
            return Err("端口策略已经变化，请重新打开".into());
        }
        if reset {
            let meter = old
                .as_ref()
                .and_then(|g| g.quota.as_ref())
                .ok_or("此端口未设置配额")?;
            meter.reset()?;
        } else {
            if old.is_none() {
                let state = self.store.data.read().unwrap();
                if !state.ports.contains_key(&port)
                    && !state
                        .nodes
                        .iter()
                        .any(|n| n.enabled && n.local_port == port)
                {
                    return Err("此号码未绑定固定端口".into());
                }
            }
            let next = form
                .map(|form| Policy::edited(old.as_ref().map(|g| &g.policy), form))
                .transpose()?;
            self.store.update_preferences(|state| {
                if let Some(policy) = &next {
                    state.port_policies.insert(port, policy.clone());
                } else {
                    state.port_policies.remove(&port);
                }
            })?;
            let gate = registry.replace(port, next);
            self.front.change_access(port, gate)?;
        }
        Ok(registry.list())
    }
}

#[test]
fn omitted_lan_is_local_and_explicit_inheritance_is_preserved() {
    let mut raw = json!({"networks":[],"username":"","password":"","requireAuth":false,
        "limitMiB":0,"warning":80,"cycle":"month"});
    let form: Form = serde_json::from_value(raw.clone()).unwrap();
    assert!(form.lan == Lan::Local);
    raw["lan"] = json!("inherit");
    assert!(serde_json::from_value::<Form>(raw).unwrap().lan == Lan::Inherit);
}
