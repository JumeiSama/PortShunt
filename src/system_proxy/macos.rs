//! 对 SystemConfiguration 的最小封装。所有授权句柄和 CF 对象都在创建它们的线程释放。
//! 直接读写代理字典，避免解析本地化的命令输出，也不会分三次修改不同的协议。
use super::{Backend, Network};
use core_foundation::{
    base::{CFType, TCFType},
    data::CFData,
    propertylist,
    string::CFString,
};
use plist::{Dictionary, Value};
use std::{
    ffi::c_void,
    io::Cursor,
    ptr::{null, null_mut},
};

type Ref = *const c_void;
type Auth = *mut c_void;

#[link(name = "SystemConfiguration", kind = "framework")]
unsafe extern "C" {
    fn SCDynamicStoreCopyValue(store: Ref, key: Ref) -> Ref;
    fn SCPreferencesCreate(allocator: Ref, name: Ref, id: Ref) -> Ref;
    fn SCPreferencesCreateWithAuthorization(allocator: Ref, name: Ref, id: Ref, auth: Auth) -> Ref;
    fn SCPreferencesLock(prefs: Ref, wait: u8) -> u8;
    fn SCPreferencesUnlock(prefs: Ref) -> u8;
    fn SCPreferencesCommitChanges(prefs: Ref) -> u8;
    fn SCPreferencesApplyChanges(prefs: Ref) -> u8;
    fn SCNetworkServiceCopy(prefs: Ref, id: Ref) -> Ref;
    fn SCNetworkServiceGetName(service: Ref) -> Ref;
    fn SCNetworkServiceCopyProtocol(service: Ref, kind: Ref) -> Ref;
    fn SCNetworkProtocolGetConfiguration(protocol: Ref) -> Ref;
    fn SCNetworkProtocolGetEnabled(protocol: Ref) -> u8;
    fn SCNetworkProtocolSetConfiguration(protocol: Ref, config: Ref) -> u8;
    fn SCError() -> i32;
}
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn AuthorizationCreate(rights: Ref, environment: Ref, flags: u32, auth: *mut Auth) -> i32;
    fn AuthorizationFree(auth: Auth, flags: u32) -> i32;
}

// 只包装名称中含 Create/Copy 的返回值。Get 返回的借用对象始终在父对象释放前读取。
unsafe fn owned(value: Ref, message: &str) -> Result<CFType, String> {
    if value.is_null() {
        return Err(format!("{message}（系统错误 {}）", unsafe {
            SCError()
        }));
    }
    Ok(unsafe { CFType::wrap_under_create_rule(value) })
}
struct Authorization(Auth);
// 授权始终归属同一个线程。系统可自行使其过期，应用不保存密码或可导出的授权数据。
thread_local! {static SESSION: std::cell::RefCell<Option<Authorization>> = const {std::cell::RefCell::new(None)};}
type ProxyChange = (
    String,
    Dictionary,
    Dictionary,
    std::sync::mpsc::SyncSender<Result<(), String>>,
);
impl Drop for Authorization {
    fn drop(&mut self) {
        unsafe {
            AuthorizationFree(self.0, 0);
        }
    }
}
struct Lock<'a>(&'a CFType);
impl Drop for Lock<'_> {
    fn drop(&mut self) {
        unsafe {
            SCPreferencesUnlock(self.0.as_CFTypeRef());
        }
    }
}
fn decode(value: Ref) -> Result<Dictionary, String> {
    let data = propertylist::create_data(value, propertylist::kCFPropertyListBinaryFormat_v1_0)
        .map_err(|_| "无法读取网络设置")?;
    Value::from_reader(Cursor::new(data.bytes()))
        .ok()
        .and_then(Value::into_dictionary)
        .ok_or_else(|| "系统代理配置格式异常".into())
}
fn encode(value: &Dictionary) -> Result<CFType, String> {
    let mut bytes = Vec::new();
    Value::Dictionary(value.clone())
        .to_writer_binary(&mut bytes)
        .map_err(|_| "无法编码系统代理配置")?;
    let (obj, _) = propertylist::create_with_data(CFData::from_buffer(&bytes), 0)
        .map_err(|_| "无法转换系统代理配置")?;
    unsafe { owned(obj, "代理字典为空") }
}
fn protocol(prefs: &CFType, id: &str) -> Result<(CFType, String, Dictionary), String> {
    unsafe {
        let service = owned(
            SCNetworkServiceCopy(prefs.as_CFTypeRef(), CFString::new(id).as_CFTypeRef()),
            "网络服务已不可用",
        )?;
        let name = SCNetworkServiceGetName(service.as_CFTypeRef());
        let label = if name.is_null() {
            "当前网络".into()
        } else {
            CFString::wrap_under_get_rule(name.cast()).to_string()
        };
        let proto = owned(
            SCNetworkServiceCopyProtocol(
                service.as_CFTypeRef(),
                CFString::new("Proxies").as_CFTypeRef(),
            ),
            "该网络不支持代理",
        )?;
        if SCNetworkProtocolGetEnabled(proto.as_CFTypeRef()) == 0 {
            return Err("此网络已禁用代理配置，请检查系统设置".into());
        }
        let obj = SCNetworkProtocolGetConfiguration(proto.as_CFTypeRef());
        let dict = if obj.is_null() {
            Dictionary::new()
        } else {
            decode(obj)?
        };
        Ok((proto, label, dict))
    }
}

pub struct Mac;
impl Backend for Mac {
    fn primary(&self) -> Result<Network, String> {
        // 按系统的默认路由查服务 UUID，可处理重命名的 Wi-Fi、有线网络及仅 IPv6 的环境。
        for family in ["IPv4", "IPv6"] {
            let key = CFString::new(&format!("State:/Network/Global/{family}"));
            let Ok(global) = (unsafe {
                owned(
                    SCDynamicStoreCopyValue(null(), key.as_CFTypeRef()),
                    "没有活动网络",
                )
            }) else {
                continue;
            };
            let info = decode(global.as_CFTypeRef())?;
            if let Some(id) = info.get("PrimaryService").and_then(Value::as_string) {
                let (name, _) = self.read(id)?;
                return Ok(Network {
                    id: id.to_string(),
                    name,
                });
            }
        }
        Err("没有可用的默认网络，请连接 Wi-Fi 或有线网络后重试".into())
    }
    fn read(&self, id: &str) -> Result<(String, Dictionary), String> {
        let prefs = unsafe {
            owned(
                SCPreferencesCreate(null(), CFString::new("PortShunt").as_CFTypeRef(), null()),
                "无法读取网络服务",
            )?
        };
        let (_, name, dict) = protocol(&prefs, id)?;
        Ok((name, dict))
    }
    fn apply(
        &self,
        id: &str,
        expected: &Dictionary,
        next: &Dictionary,
        port: Option<u16>,
        extra: &[String],
        pac: Option<&crate::pac::Endpoint>,
    ) -> Result<(), String> {
        if unsafe { libc::geteuid() } != 0 && crate::network_service::installed() {
            return crate::network_service::change_proxy(id, port.unwrap_or_default(), extra, pac);
        }
        self.replace(id, expected, next)
    }
    fn replace(&self, id: &str, expected: &Dictionary, next: &Dictionary) -> Result<(), String> {
        static WRITER: std::sync::OnceLock<std::sync::mpsc::Sender<ProxyChange>> =
            std::sync::OnceLock::new();
        let sender = WRITER.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel::<ProxyChange>();
            std::thread::spawn(move || {
                for (id, expected, next, reply) in rx {
                    let result = Self::commit(&id, &expected, &next);
                    if result.is_err() {
                        SESSION.with(|slot| slot.borrow_mut().take());
                    }
                    let _ = reply.send(result);
                }
            });
            tx
        });
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        sender
            .send((id.to_owned(), expected.clone(), next.clone(), tx))
            .map_err(|_| "网络设置服务不可用")?;
        rx.recv().map_err(|_| "网络设置会话已结束")?
    }
}
impl Mac {
    fn commit(id: &str, expected: &Dictionary, next: &Dictionary) -> Result<(), String> {
        let data = encode(next)?;
        unsafe {
            // launchd 服务已有写入权限，不创建交互式授权句柄，也不依赖桌面登录会话。
            let prefs = if libc::geteuid() == 0 {
                owned(
                    SCPreferencesCreate(null(), CFString::new("PortShunt").as_CFTypeRef(), null()),
                    "无法访问网络偏好设置",
                )?
            } else {
                // 请求由 macOS 管理的权限。应用不接触密码，也不以管理员身份启动整个代理程序。
                let auth = SESSION.with(|slot| -> Result<Auth, String> {
                    let mut slot = slot.borrow_mut();
                    if let Some(a) = slot.as_ref() {
                        return Ok(a.0);
                    }
                    let mut raw = null_mut();
                    if AuthorizationCreate(null(), null(), 0, &mut raw) != 0 || raw.is_null() {
                        return Err("未获得网络设置授权".into());
                    }
                    *slot = Some(Authorization(raw));
                    Ok(raw)
                })?;
                owned(
                    SCPreferencesCreateWithAuthorization(
                        null(),
                        CFString::new("PortShunt").as_CFTypeRef(),
                        null(),
                        auth,
                    ),
                    "无法访问网络偏好设置",
                )?
            };
            let p = prefs.as_CFTypeRef();
            if SCPreferencesLock(p, 0) == 0 {
                return Err(format!("网络设置正忙或授权被取消，请重试（{}）", SCError()));
            }
            let _lock = Lock(&prefs);
            // 授权弹窗可能停留很久。持锁后重读，避免覆盖另一款工具刚写进去的设置。
            let (proto, _, current) = protocol(&prefs, id)?;
            if current != *expected {
                return Err("网络配置已发生变化，请重试".into());
            }
            if SCNetworkProtocolSetConfiguration(proto.as_CFTypeRef(), data.as_CFTypeRef()) == 0
                || SCPreferencesCommitChanges(p) == 0
            {
                return Err(format!(
                    "无法保存系统代理，请检查网络设置权限（{}）",
                    SCError()
                ));
            }
            if SCPreferencesApplyChanges(p) == 0 {
                return Err(format!("网络设置未生效，请重试恢复（{}）", SCError()));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "需要联网的 macOS，仅做只读检查"]
    fn current_preferences_roundtrip_without_writing() {
        let network = Mac.primary().unwrap();
        let (_, dict) = Mac.read(&network.id).unwrap();
        let copy = encode(&dict).unwrap();
        assert_eq!(decode(copy.as_CFTypeRef()).unwrap(), dict);
    }
}

#[cfg(test)]
mod isolated_preferences {
    use super::*;
    use crate::system_proxy::Controller;
    use std::path::PathBuf;
    // 在独立的 macOS 偏好会话中使用真实的网络协议读写接口，无需向系统提交或激活测试网络。
    struct Fixture(CFType);
    impl Fixture {
        fn open(file: PathBuf) -> Result<CFType, String> {
            let path = CFString::new(file.to_str().unwrap());
            unsafe {
                owned(
                    SCPreferencesCreate(
                        null(),
                        CFString::new("PortShunt-test").as_CFTypeRef(),
                        path.as_CFTypeRef(),
                    ),
                    "无法打开临时配置",
                )
            }
        }
    }
    impl Backend for Fixture {
        fn primary(&self) -> Result<Network, String> {
            Ok(Network {
                id: "fixture".into(),
                name: "Test network".into(),
            })
        }
        fn read(&self, id: &str) -> Result<(String, Dictionary), String> {
            let (_, name, dict) = protocol(&self.0, id)?;
            Ok((name, dict))
        }
        fn replace(
            &self,
            id: &str,
            expected: &Dictionary,
            next: &Dictionary,
        ) -> Result<(), String> {
            let prefs = &self.0;
            let (proto, _, current) = protocol(prefs, id)?;
            assert_eq!(&current, expected);
            let data = encode(next)?;
            unsafe {
                assert_ne!(
                    SCNetworkProtocolSetConfiguration(proto.as_CFTypeRef(), data.as_CFTypeRef()),
                    0
                );
            }
            Ok(())
        }
    }
    #[test]
    fn write_switch_restore_in_isolated_macos_preferences() {
        let dir = std::env::temp_dir().join(crate::state::new_id());
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("network.plist");
        let initial = serde_json::json!({"NetworkServices":{"fixture":{"UserDefinedName":"Test network","Interface":{"DeviceName":"en0","Hardware":"Ethernet","Type":"Ethernet"},"Proxies":{"HTTPEnable":0,"HTTPProxy":"local.invalid","HTTPPort":8888}}}});
        plist::to_file_xml(&path, &initial).unwrap();
        let reader = Fixture(Fixture::open(path.clone()).unwrap());
        let original = reader.read("fixture").unwrap().1;
        let mut controller = Controller::new(Fixture(reader.0.clone()), dir.join("backup.plist"));
        for port in [21001, 21002] {
            controller.enable(format!("id-{port}"), port).unwrap();
            let active = reader.read("fixture").unwrap().1;
            for key in ["HTTPPort", "HTTPSPort", "SOCKSPort"] {
                assert_eq!(active[key].as_signed_integer(), Some(port.into()));
            }
        }
        controller.restore().unwrap();
        assert_eq!(reader.read("fixture").unwrap().1, original);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
