//! 只在用户明确开启时接管当前网络服务。每次变更前保存原值，关闭时按协议恢复，
//! 避免覆盖用户或其他应用后来写入的代理、例外地址及无关的网络偏好。
use plist::{Dictionary, Value};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::Mac as Platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::Windows as Platform;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::Gnome as Platform;

#[derive(Clone, Serialize, Deserialize)]
pub struct Network {
    pub id: String,
    pub name: String,
}
pub trait Backend {
    fn primary(&self) -> Result<Network, String>;
    fn read(&self, id: &str) -> Result<(String, Dictionary), String>;
    fn replace(&self, id: &str, expected: &Dictionary, next: &Dictionary) -> Result<(), String>;
    // 明确区分启用/切换端口与恢复原值。原代理也可能是本机地址，不能根据字典猜测操作。
    fn apply(
        &self,
        id: &str,
        expected: &Dictionary,
        next: &Dictionary,
        _port: Option<u16>,
        _extra: &[String],
        _pac: Option<&crate::pac::Endpoint>,
    ) -> Result<(), String> {
        self.replace(id, expected, next)
    }
}

#[derive(Serialize, Deserialize)]
struct Backup {
    network: Network,
    original: Dictionary,
    port: u16,
    // 切换节点时记录上一个端口。即使写入系统之前掉电，也能识别当时生效的是哪份配置。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_port: Option<u16>,
    #[serde(default)]
    extra: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pac: Option<crate::pac::Endpoint>,
}

// 同一协议的开关、地址、端口和用户名一起比较，不能把另一个工具的新地址配到旧端口上。
const GROUPS: &[&[&str]] = &[
    &["HTTPEnable", "HTTPProxy", "HTTPPort", "HTTPUser"],
    &["HTTPSEnable", "HTTPSProxy", "HTTPSPort", "HTTPSUser"],
    &["SOCKSEnable", "SOCKSProxy", "SOCKSPort", "SOCKSUser"],
    &[
        "ProxyAutoConfigEnable",
        "ProxyAutoConfigURLString",
        "ProxyAutoConfigJavaScript",
    ],
    &["ProxyAutoDiscoveryEnable"],
];
fn fields(data: &Dictionary) -> &'static [&'static [&'static str]] {
    if data.contains_key("GMode") {
        // 模式和 PAC 地址一起比较，以免覆盖切到其他 PAC 的用户。分协议保留手动改动。
        &[
            &["GMode", "GUrl"],
            &["GHttpHost", "GHttpPort", "GAuth"],
            &["GHttpsHost", "GHttpsPort"],
            &["GSocksHost", "GSocksPort"],
        ]
    } else if data.contains_key("WinPac") {
        // WinINet 的自动脚本地址与模式必须一起比较，不能单独把其他程序的 URL 覆写。
        &[&["WinFlags", "WinServer", "WinPac"], &["WinBypass"]]
    } else if data.contains_key("WinFlags") {
        &[&["WinFlags", "WinServer"], &["WinBypass"]]
    } else {
        GROUPS
    }
}
fn compose(
    original: &Dictionary,
    port: u16,
    extra: &[String],
    pac: Option<&crate::pac::Endpoint>,
) -> Dictionary {
    let Some(ep) = pac else {
        return managed(original, port, extra);
    };
    let mut next = original.clone();
    if original.contains_key("GMode") {
        next.insert("GMode".into(), "auto".into());
        next.insert("GUrl".into(), ep.url().into());
    } else if original.contains_key("WinFlags") {
        next.insert("WinFlags".into(), 5.into());
        next.insert("WinPac".into(), ep.url().into());
    } else {
        for key in [
            "HTTPEnable",
            "HTTPSEnable",
            "SOCKSEnable",
            "ProxyAutoDiscoveryEnable",
        ] {
            next.insert(key.into(), 0.into());
        }
        next.remove("ProxyAutoConfigJavaScript");
        next.insert("ProxyAutoConfigEnable".into(), 1.into());
        next.insert("ProxyAutoConfigURLString".into(), ep.url().into());
    }
    next
}
fn managed(original: &Dictionary, port: u16, extra: &[String]) -> Dictionary {
    let mut next = original.clone();
    if original.contains_key("WinFlags") {
        // PROXY_TYPE_DIRECT | PROXY_TYPE_PROXY。保留原有例外项和 PAC 内容，以便关闭时完整恢复。
        next.insert("WinFlags".into(), 3.into());
        next.insert("WinServer".into(), format!("127.0.0.1:{port}").into());
        let old = original["WinBypass"].as_string().unwrap_or_default();
        let mut list: Vec<_> = old.split(';').filter(|s| !s.is_empty()).collect();
        let windows = extra
            .iter()
            .map(|s| {
                if s.contains(':') {
                    format!("[{s}]")
                } else {
                    s.clone()
                }
            })
            .collect::<Vec<_>>();
        for host in ["localhost", "127.0.0.1", "[::1]"]
            .into_iter()
            .chain(windows.iter().map(String::as_str))
        {
            if !list.contains(&host) {
                list.push(host)
            }
        }
        next.insert("WinBypass".into(), list.join(";").into());
        return next;
    }
    if original.contains_key("GMode") {
        next.insert("GMode".into(), "manual".into());
        next.insert("GAuth".into(), false.into());
        for prefix in ["GHttp", "GHttps", "GSocks"] {
            next.insert(format!("{prefix}Host"), "127.0.0.1".into());
            next.insert(format!("{prefix}Port"), i64::from(port).into());
        }
    } else {
        for group in &GROUPS[..3] {
            next.insert(group[0].into(), 1.into());
            next.insert(group[1].into(), "127.0.0.1".into());
            next.insert(group[2].into(), i64::from(port).into());
            next.remove(group[3]);
        }
        for group in &GROUPS[3..] {
            if original.contains_key(group[0]) {
                next.insert(group[0].into(), 0.into());
            }
        }
    }
    // 界面也通过回环地址加载。排除本机访问，避免系统代理把控制台请求转发给远端。
    let mut bypass = original
        .get("ExceptionsList")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for host in ["localhost", "127.0.0.1", "::1"]
        .into_iter()
        .chain(extra.iter().map(String::as_str))
    {
        if !bypass.iter().any(|v| v.as_string() == Some(host)) {
            bypass.push(host.into());
        }
    }
    next.insert("ExceptionsList".into(), Value::Array(bypass));
    next
}
fn restore_values(backup: &Backup, current: &Dictionary) -> Dictionary {
    let expected = compose(
        &backup.original,
        backup.port,
        &backup.extra,
        backup.pac.as_ref(),
    );
    let previous = backup
        .previous_port
        .map(|port| compose(&backup.original, port, &backup.extra, backup.pac.as_ref()));
    let mut next = current.clone();
    for group in fields(&backup.original) {
        let matches =
            |target: &Dictionary| group.iter().all(|key| current.get(key) == target.get(key));
        if matches(&expected) || previous.as_ref().is_some_and(matches) {
            for &key in *group {
                match backup.original.get(key) {
                    Some(value) => {
                        next.insert(key.into(), value.clone());
                    }
                    None => {
                        next.remove(key);
                    }
                }
            }
        }
    }
    // 仅撤销本软件追加的本机例外。例外列表被外部修改时保持其当前内容。
    if current.get("ExceptionsList") == expected.get("ExceptionsList") {
        match backup.original.get("ExceptionsList") {
            Some(value) => {
                next.insert("ExceptionsList".into(), value.clone());
            }
            None => {
                next.remove("ExceptionsList");
            }
        }
    }
    next
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub pac: bool,
    pub node_id: Option<String>,
    pub port: Option<u16>,
    pub network: Option<String>,
    pub pending: bool,
    pub message: Option<String>,
}

pub struct Controller<B = Platform> {
    backend: B,
    file: PathBuf,
    active: Option<(String, Backup)>,
}
impl<B: Backend> Controller<B> {
    pub fn new(backend: B, file: PathBuf) -> Self {
        Self {
            backend,
            file,
            active: None,
        }
    }
    pub fn active_id(&self) -> Option<&str> {
        self.active.as_ref().map(|(id, _)| id.as_str())
    }
    pub fn status(&self) -> Status {
        if let Some((id, backup)) = &self.active {
            let message = match self.backend.primary() {
                Ok(current) if current.id != backup.network.id => {
                    Some("默认网络已切换，请先关闭，再为新网络开启系统代理".to_string())
                }
                Err(e) => Some(e),
                _ => self.verify(backup).err(),
            };
            Status {
                node_id: Some(id.clone()),
                pac: backup.pac.is_some(),
                port: Some(backup.port),
                network: Some(backup.network.name.clone()),
                message,
                pending: false,
            }
        } else {
            let pending = self.file.exists();
            let mut status = Status {
                pending,
                ..Status::default()
            };
            if pending {
                status.message = Some("上次的系统设置尚未恢复，请重试恢复".into());
            } else {
                match self.backend.primary() {
                    Ok(network) => status.network = Some(network.name),
                    Err(e) => status.message = Some(e),
                }
            }
            status
        }
    }
    // 只修复同一网络中归本应用管理的字段。休眠后系统可能只重置某一项开关，
    // 也可能同时改变与代理无关的字段，要求整份字典完全相同会漏掉这两种情况。
    pub fn guard(&mut self) -> Result<bool, String> {
        let Some((_, backup)) = &self.active else {
            return Ok(false);
        };
        if self.backend.primary()?.id != backup.network.id {
            return Ok(false);
        }
        let (_, current) = self.backend.read(&backup.network.id)?;
        let expected = compose(
            &backup.original,
            backup.port,
            &backup.extra,
            backup.pac.as_ref(),
        );
        let mut next = current.clone();
        for group in fields(&backup.original) {
            let same = |target: &Dictionary| group.iter().all(|k| current.get(k) == target.get(k));
            if same(&expected) {
                continue;
            }
            // 只接受完整回退到备份或关闭了我方回环代理。外部服务器、PAC、用户和端口
            // 任一项不匹配就放弃整次修复，防止把两套网络配置拼在一起。
            let disabled = match group[0] {
                "HTTPEnable" | "HTTPSEnable" | "SOCKSEnable" | "ProxyAutoConfigEnable" => current
                    .get(group[0])
                    .is_none_or(|v| v.as_signed_integer() == Some(0)),
                "GMode" => current.get("GMode").and_then(Value::as_string) == Some("none"),
                "WinFlags" => current.get("WinFlags").and_then(Value::as_signed_integer) == Some(1),
                _ => false,
            } && group[1..].iter().all(|k| current.get(k) == expected.get(k));
            if !same(&backup.original) && !disabled {
                return Ok(false);
            }
            for &key in *group {
                if let Some(value) = expected.get(key) {
                    next.insert(key.into(), value.clone());
                } else {
                    next.remove(key);
                }
            }
        }
        // 外部程序自行修改的例外列表仍归它所有。仅在列表也被还原时补上本地绕过项。
        if current.get("ExceptionsList") == backup.original.get("ExceptionsList")
            && let Some(list) = expected.get("ExceptionsList")
        {
            next.insert("ExceptionsList".into(), list.clone());
        }
        if next == current {
            return Ok(false);
        }
        self.backend.apply(
            &backup.network.id,
            &current,
            &next,
            Some(backup.port),
            &backup.extra,
            backup.pac.as_ref(),
        )?;
        self.verify(backup)?;
        Ok(true)
    }
    fn verify(&self, backup: &Backup) -> Result<(), String> {
        let (_, current) = self.backend.read(&backup.network.id)?;
        let expected = compose(
            &backup.original,
            backup.port,
            &backup.extra,
            backup.pac.as_ref(),
        );
        if fields(&backup.original)
            .iter()
            .flat_map(|g| g.iter())
            .any(|k| current.get(k) != expected.get(k))
        {
            return Err("系统代理已被其他程序更改，请关闭后重新开启".into());
        }
        Ok(())
    }
    fn persist(&self, backup: &Backup) -> Result<(), String> {
        fs::create_dir_all(self.file.parent().ok_or("缺少代理备份目录")?)
            .map_err(|e| e.to_string())?;
        let temp = self.file.with_extension("tmp");
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temp)
            .map_err(|e| format!("无法创建系统代理备份：{e}"))?;
        plist::to_writer_binary(&mut file, backup).map_err(|e| format!("无法备份原代理：{e}"))?;
        file.sync_all()
            .and_then(|_| fs::rename(temp, &self.file))
            .map_err(|e| format!("保存系统代理备份失败：{e}"))
    }
    #[cfg(test)]
    pub fn enable(&mut self, id: String, port: u16) -> Result<(), String> {
        self.enable_for_network(id, port, None, vec![])
    }
    #[cfg(test)]
    pub(crate) fn enable_for_network(
        &mut self,
        id: String,
        port: u16,
        expected: Option<[u8; 32]>,
        extra: Vec<String>,
    ) -> Result<(), String> {
        self.enable_mode(id, port, expected, extra, None)
    }
    pub(crate) fn enable_mode(
        &mut self,
        id: String,
        port: u16,
        expected: Option<[u8; 32]>,
        extra: Vec<String>,
        pac: Option<crate::pac::Endpoint>,
    ) -> Result<(), String> {
        use sha2::{Digest, Sha256};
        if let Some(ref p) = pac {
            p.validate()?;
        }
        let network = self.backend.primary()?;
        if let Some(expected) = expected
            && Sha256::digest(network.id.as_bytes())[..] != expected
        {
            return Err("网络已切换，请重新开启系统代理".into());
        }
        let (_, current) = self.backend.read(&network.id)?;
        let (original, previous_port) = if let Some((_, old)) = &self.active {
            if old.network.id != network.id {
                return Err("网络已切换，请先关闭原网络的系统代理".into());
            }
            self.verify(old)?;
            if old.pac != pac {
                return Err("请先关闭系统代理，再切换 PAC 模式".into());
            }
            if old.port == port {
                return Ok(());
            }
            (old.original.clone(), Some(old.port))
        } else {
            if self.file.try_exists().map_err(|e| e.to_string())? {
                return Err("请先恢复上次的系统设置".into());
            }
            (current.clone(), None)
        };
        let backup = Backup {
            network,
            original,
            port,
            previous_port,
            extra,
            pac,
        };
        // 用一次系统提交同时切换三种协议，中间不会短暂关闭代理或恢复旧的 PAC。
        let mut next = compose(&current, port, &backup.extra, backup.pac.as_ref());
        if previous_port.is_some()
            && current.get("ExceptionsList")
                != compose(&backup.original, port, &backup.extra, backup.pac.as_ref())
                    .get("ExceptionsList")
        {
            next.remove("ExceptionsList");
            if let Some(list) = current.get("ExceptionsList") {
                next.insert("ExceptionsList".into(), list.clone());
            }
        }
        self.persist(&backup)?;
        let result = self
            .backend
            .apply(
                &backup.network.id,
                &current,
                &next,
                Some(port),
                &backup.extra,
                backup.pac.as_ref(),
            )
            .and_then(|()| self.verify(&backup));
        if let Err(error) = result {
            // 被取消的切换没有改变系统，保留旧线路。已经部分提交的变更由新恢复记录处理。
            if let Some((_, old)) = &self.active
                && self.verify(old).is_ok()
            {
                self.persist(old)?;
                return Err(error);
            }
            self.active = None;
            return match self.restore() {
                Ok(()) => Err(error),
                Err(reason) => Err(format!("{error}。自动恢复失败：{reason}")),
            };
        }
        self.active = Some((id, backup));
        Ok(())
    }
    pub fn restore(&mut self) -> Result<(), String> {
        let saved: Backup;
        let backup = match &self.active {
            Some((_, backup)) => backup,
            None if !self.file.try_exists().map_err(|e| e.to_string())? => return Ok(()),
            None => {
                saved = plist::from_file(&self.file)
                    .map_err(|_| "无法读取原代理备份，请检查系统网络设置")?;
                &saved
            }
        };
        let (_, current) = self.backend.read(&backup.network.id)?;
        let next = restore_values(backup, &current);
        if next != current {
            self.backend
                .apply(&backup.network.id, &current, &next, None, &[], None)?;
            if self.backend.read(&backup.network.id)?.1 != next {
                return Err("系统代理恢复结果与备份不一致，请重试".into());
            }
        }
        self.active = None;
        if let Err(e) = fs::remove_file(&self.file)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(format!("清理系统代理备份失败：{e}"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };
    #[derive(Clone, Default)]
    struct Fake {
        config: Rc<RefCell<Dictionary>>,
        fail_after_commit: Rc<Cell<bool>>,
        cancelled: Rc<Cell<bool>>,
    }
    impl Backend for Fake {
        fn primary(&self) -> Result<Network, String> {
            Ok(Network {
                id: "wifi".into(),
                name: "Wi-Fi".into(),
            })
        }
        fn read(&self, id: &str) -> Result<(String, Dictionary), String> {
            assert_eq!(id, "wifi");
            Ok(("Wi-Fi".into(), self.config.borrow().clone()))
        }
        fn replace(
            &self,
            id: &str,
            expected: &Dictionary,
            next: &Dictionary,
        ) -> Result<(), String> {
            assert_eq!(id, "wifi");
            assert_eq!(&*self.config.borrow(), expected);
            if self.cancelled.get() {
                return Err("用户取消".into());
            }
            *self.config.borrow_mut() = next.clone();
            if self.fail_after_commit.replace(false) {
                return Err("模拟提交后应用失败".into());
            }
            Ok(())
        }
    }
    fn fixture() -> (Controller<Fake>, Fake, Dictionary) {
        let backend = Fake::default();
        let mut initial = Dictionary::new();
        initial.insert("ProxyAutoConfigEnable".into(), 1.into());
        initial.insert(
            "ProxyAutoConfigURLString".into(),
            "https://example.org/test.pac".into(),
        );
        initial.insert("HTTPEnable".into(), 0.into());
        initial.insert("HTTPProxy".into(), "old.local".into());
        initial.insert("HTTPPort".into(), 8080.into());
        initial.insert(
            "ExceptionsList".into(),
            Value::Array(vec!["*.local".into()]),
        );
        *backend.config.borrow_mut() = initial.clone();
        let path = std::env::temp_dir().join(format!("{}.plist", crate::state::new_id()));
        (Controller::new(backend.clone(), path), backend, initial)
    }
    #[test]
    fn pac_restores_both_platforms_and_respects_external_replacement() {
        let ep = crate::pac::Endpoint {
            port: 43002,
            token: crate::state::new_id(),
        };
        let (mut c, fake, original) = fixture();
        c.enable_mode("pac".into(), 43001, None, vec![], Some(ep.clone()))
            .unwrap();
        assert!(c.status().pac);
        assert_eq!(
            fake.config.borrow()["ProxyAutoConfigURLString"].as_string(),
            Some(ep.url().as_str())
        );
        c.restore().unwrap();
        assert_eq!(*fake.config.borrow(), original);
        let entries: [(String, Value); 4] = [
            ("WinFlags".into(), 3.into()),
            ("WinPac".into(), "old.pac".into()),
            ("WinServer".into(), "old".into()),
            ("WinBypass".into(), "".into()),
        ];
        let win = Dictionary::from_iter(entries);
        let mut applied = compose(&win, 12345, &[], Some(&ep));
        assert_eq!(applied["WinFlags"].as_signed_integer(), Some(5));
        let backup = Backup {
            network: Network {
                id: "pc".into(),
                name: "pc".into(),
            },
            port: 12345,
            original: win.clone(),
            previous_port: None,
            extra: vec![],
            pac: Some(ep),
        };
        assert_eq!(restore_values(&backup, &applied), win);
        applied.insert("WinPac".into(), "new.pac".into());
        assert_eq!(restore_values(&backup, &applied), applied);
    }

    #[test]
    fn custom_bypass_keeps_original_on_both_platforms() {
        let extra = vec!["*.example.org".into(), "192.0.2.9".into()];
        for windows in [false, true] {
            let mut original = Dictionary::new();
            if windows {
                original.insert("WinFlags".into(), 1.into());
                original.insert("WinBypass".into(), "prior.test".into());
            } else {
                original.insert(
                    "ExceptionsList".into(),
                    Value::Array(vec!["prior.test".into()]),
                );
            }
            let applied = managed(&original, 20001, &extra);
            if windows {
                assert_eq!(
                    applied["WinBypass"].as_string(),
                    Some("prior.test;localhost;127.0.0.1;[::1];*.example.org;192.0.2.9")
                );
            } else {
                assert_eq!(applied["ExceptionsList"].as_array().unwrap().len(), 6);
            }
            let backup = Backup {
                network: Network {
                    id: "test".into(),
                    name: "test".into(),
                },
                original: original.clone(),
                port: 20001,
                previous_port: None,
                extra: extra.clone(),
                pac: None,
            };
            assert_eq!(restore_values(&backup, &applied), original);
        }
    }
    #[test]
    fn switch_and_recover_after_process_loss() {
        let (mut controller, backend, initial) = fixture();
        controller.enable("first".into(), 20001).unwrap();
        assert_eq!(
            backend.config.borrow()["ProxyAutoConfigEnable"].as_signed_integer(),
            Some(0)
        );
        controller.enable("second".into(), 20002).unwrap();
        for port in ["HTTPPort", "HTTPSPort", "SOCKSPort"] {
            assert_eq!(
                backend.config.borrow()[port].as_signed_integer(),
                Some(20002)
            );
        }
        let file = controller.file.clone();
        drop(controller);
        let mut recovered = Controller::new(backend.clone(), file);
        assert!(recovered.status().pending);
        recovered.restore().unwrap();
        assert_eq!(*backend.config.borrow(), initial);
        assert!(!recovered.file.exists());
    }
    #[test]
    fn guard_recovers_reset_but_respects_another_proxy() {
        let (mut ctrl, backend, initial) = fixture();
        ctrl.enable("system".into(), 20001).unwrap();
        *backend.config.borrow_mut() = initial;
        assert!(ctrl.guard().unwrap());
        assert!(ctrl.status().message.is_none());
        backend
            .config
            .borrow_mut()
            .insert("HTTPPort".into(), 8888.into());
        assert!(!ctrl.guard().unwrap());
        ctrl.restore().unwrap();
        assert_eq!(
            backend.config.borrow()["HTTPPort"].as_signed_integer(),
            Some(8888)
        );
    }
    #[test]
    fn guard_repairs_partial_disable_without_clobbering_another_server() {
        for windows in [false, true] {
            let (mut ctrl, backend, _) = fixture();
            let (flag, off, address) = if windows {
                let mut active = Dictionary::new();
                active.insert("WinFlags".into(), 1.into());
                active.insert("WinServer".into(), "".into());
                active.insert("WinBypass".into(), "old.local".into());
                *backend.config.borrow_mut() = active;
                ("WinFlags", 1, "WinServer")
            } else {
                ("HTTPSEnable", 0, "HTTPSProxy")
            };
            let initial = backend.config.borrow().clone();
            ctrl.enable("system".into(), 20001).unwrap();
            backend.config.borrow_mut().insert(flag.into(), off.into());
            backend
                .config
                .borrow_mut()
                .insert("Unrelated".into(), 42.into());
            assert!(ctrl.guard().unwrap());
            assert!(ctrl.status().message.is_none());
            assert_eq!(
                backend.config.borrow()["Unrelated"].as_signed_integer(),
                Some(42)
            );
            let ours = backend.config.borrow().clone();
            backend.config.borrow_mut().insert(flag.into(), off.into());
            backend
                .config
                .borrow_mut()
                .insert(address.into(), "different.local".into());
            assert!(!ctrl.guard().unwrap());
            assert_eq!(
                backend.config.borrow()[address].as_string(),
                Some("different.local")
            );
            *backend.config.borrow_mut() = ours;
            ctrl.restore().unwrap();
            backend.config.borrow_mut().remove("Unrelated");
            assert_eq!(*backend.config.borrow(), initial);
        }
    }
    #[test]
    fn preserve_other_programs_edits() {
        let (mut controller, backend, initial) = fixture();
        controller.enable("node".into(), 20001).unwrap();
        backend
            .config
            .borrow_mut()
            .insert("HTTPSPort".into(), 9999.into());
        backend
            .config
            .borrow_mut()
            .insert("FTPPassive".into(), 1.into());
        assert!(controller.status().message.is_some());
        controller.restore().unwrap();
        let cfg = backend.config.borrow();
        assert_eq!(cfg["HTTPSPort"].as_signed_integer(), Some(9999));
        assert_eq!(cfg["FTPPassive"].as_signed_integer(), Some(1));
        assert_eq!(cfg["HTTPPort"], initial["HTTPPort"]);
        assert!(!cfg.contains_key("SOCKSProxy"));
    }
    #[test]
    fn cancelled_or_failed_apply_does_not_leave_partial_settings() {
        let (mut controller, backend, initial) = fixture();
        backend.cancelled.set(true);
        assert!(controller.enable("node".into(), 20001).is_err());
        assert_eq!(*backend.config.borrow(), initial);
        backend.cancelled.set(false);
        backend.fail_after_commit.set(true);
        assert!(controller.enable("node".into(), 20001).is_err());
        assert_eq!(*backend.config.borrow(), initial);
        assert!(!controller.file.exists());
    }
    #[test]
    fn failed_restore_can_be_retried() {
        let (mut controller, backend, initial) = fixture();
        controller.enable("node".into(), 20001).unwrap();
        backend.cancelled.set(true);
        assert!(controller.restore().is_err());
        assert!(controller.file.exists());
        backend.cancelled.set(false);
        controller.restore().unwrap();
        assert_eq!(*backend.config.borrow(), initial);
    }

    #[test]
    fn cancelled_switch_keeps_the_running_proxy() {
        let (mut controller, backend, initial) = fixture();
        controller.enable("first".into(), 20001).unwrap();
        backend.cancelled.set(true);
        assert!(controller.enable("second".into(), 20002).is_err());
        assert_eq!(controller.active_id(), Some("first"));
        assert_eq!(
            backend.config.borrow()["HTTPPort"].as_signed_integer(),
            Some(20001)
        );
        backend.cancelled.set(false);
        controller.restore().unwrap();
        assert_eq!(*backend.config.borrow(), initial);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn service_switch_and_disconnect_restore_original_proxy() {
        use sha2::{Digest, Sha256};
        use std::{
            io::{Read, Write},
            os::unix::net::UnixStream,
        };
        for disconnect in [false, true] {
            let (mut proxy, fake, original) = fixture();
            let (mut client, server) = UnixStream::pair().unwrap();
            // 只有测试线程发起请求，服务端通过假网络读写，绝不接触本机系统网络。
            let worker = std::thread::spawn(move || {
                for (id, port, success) in [
                    ("changed", 7890u16, 0),
                    ("wifi", 7890, 1),
                    ("wifi", 7891, 1),
                    ("wifi", 0, 1),
                ] {
                    if disconnect && port == 0 {
                        break;
                    }
                    client.write_all(&Sha256::digest(id.as_bytes())).unwrap();
                    client.write_all(&port.to_be_bytes()).unwrap();
                    let mut response = [0];
                    client.read_exact(&mut response).unwrap();
                    assert_eq!(response, [success]);
                }
            });
            crate::network_service::proxy_protocol(
                server,
                &mut proxy,
                vec!["*.example.org".into()],
                None,
            );
            worker.join().unwrap();
            assert_eq!(*fake.config.borrow(), original);
            assert!(!proxy.file.exists());
        }
    }
}
