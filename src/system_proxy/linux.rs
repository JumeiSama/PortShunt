//! GNOME 的代理是当前用户会话设置，无需提权。只管理使用的协议和开关，
//! 不读取原 HTTP 代理的用户名与口令，也不改动 FTP、环境变量和其他桌面的偏好。
use super::{Backend, Dictionary, Network, Value};
use gio::{Settings, SettingsSchemaSource, prelude::*};

pub struct Gnome;
const ID: &str = "org.gnome.system.proxy";
const NAME: &str = "GNOME";
const PROTOCOLS: [(&str, &str); 3] = [("http", "GHttp"), ("https", "GHttps"), ("socks", "GSocks")];

fn settings(id: &str) -> Result<Settings, String> {
    if id != ID
        || SettingsSchemaSource::default()
            .and_then(|s| s.lookup(ID, true))
            .is_none()
    {
        return Err("未找到 GNOME 系统代理设置，请安装 gsettings-desktop-schemas".into());
    }
    Ok(Settings::new(ID))
}
fn read(root: &Settings) -> Dictionary {
    let mut result = Dictionary::new();
    result.insert("GMode".into(), root.string("mode").to_string().into());
    result.insert(
        "GUrl".into(),
        root.string("autoconfig-url").to_string().into(),
    );
    result.insert(
        "ExceptionsList".into(),
        Value::Array(
            root.strv("ignore-hosts")
                .iter()
                .map(|s| s.to_string().into())
                .collect(),
        ),
    );
    result.insert(
        "GAuth".into(),
        root.child("http").boolean("use-authentication").into(),
    );
    for (protocol, prefix) in PROTOCOLS {
        let child = root.child(protocol);
        result.insert(
            format!("{prefix}Host"),
            child.string("host").to_string().into(),
        );
        result.insert(format!("{prefix}Port"), i64::from(child.int("port")).into());
    }
    result
}
impl Backend for Gnome {
    fn primary(&self) -> Result<Network, String> {
        settings(ID)?;
        Ok(Network {
            id: ID.into(),
            name: NAME.into(),
        })
    }
    fn read(&self, id: &str) -> Result<(String, Dictionary), String> {
        Ok((NAME.into(), read(&settings(id)?)))
    }
    fn replace(&self, id: &str, expected: &Dictionary, next: &Dictionary) -> Result<(), String> {
        let root = settings(id)?;
        if &read(&root) != expected {
            return Err("系统代理已被其他程序更改，请重试".into());
        }
        let bad = "GNOME 代理备份无效";
        let locked = |_| "GNOME 代理配置已锁定，无法更改".to_string();
        let string = |key: &str| next.get(key).and_then(Value::as_string).ok_or(bad);
        let number = |key: &str| {
            next.get(key)
                .and_then(Value::as_signed_integer)
                .and_then(|n| u16::try_from(n).ok())
                .ok_or(bad)
        };
        // 在 delay 之后获取 child，使所有写入共享根设置的延迟后端。任一字段失败时
        // 丢弃临时设置，完整提交后再由控制器读回验证，避免凭据与地址错配。
        root.delay();
        for (protocol, prefix) in PROTOCOLS {
            let child = root.child(protocol);
            let host = format!("{prefix}Host");
            let port = format!("{prefix}Port");
            if next.get(&host) != expected.get(&host) {
                child.set_string("host", string(&host)?).map_err(locked)?;
            }
            if next.get(&port) != expected.get(&port) {
                child
                    .set_int("port", i32::from(number(&port)?))
                    .map_err(locked)?;
            }
            if protocol == "http" && next.get("GAuth") != expected.get("GAuth") {
                child
                    .set_boolean(
                        "use-authentication",
                        next.get("GAuth").and_then(Value::as_boolean).ok_or(bad)?,
                    )
                    .map_err(locked)?;
            }
        }
        if next.get("ExceptionsList") != expected.get("ExceptionsList") {
            let list = next
                .get("ExceptionsList")
                .and_then(Value::as_array)
                .ok_or(bad)?
                .iter()
                .map(|x| x.as_string().ok_or(bad))
                .collect::<Result<Vec<_>, _>>()?;
            root.set_strv("ignore-hosts", list.as_slice())
                .map_err(locked)?;
        }
        if next.get("GUrl") != expected.get("GUrl") {
            root.set_string("autoconfig-url", string("GUrl")?)
                .map_err(locked)?;
        }
        if next.get("GMode") != expected.get("GMode") {
            root.set_string("mode", string("GMode")?).map_err(locked)?;
        }
        root.apply();
        Settings::sync();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "仅以 GSETTINGS_BACKEND=memory 在隔离会话运行"]
    fn gnome_proxy_and_pac_restore_in_memory() {
        assert_eq!(std::env::var("GSETTINGS_BACKEND").as_deref(), Ok("memory"));
        let initial = Gnome.read(ID).unwrap().1;
        let file = std::env::temp_dir().join(crate::state::new_id());
        let mut c = crate::system_proxy::Controller::new(Gnome, file);
        for pac in [false, true] {
            let ep = pac.then(|| crate::pac::Endpoint {
                port: 40020,
                token: crate::state::new_id(),
            });
            c.enable_mode("system".into(), 40021, None, vec!["example.org".into()], ep)
                .unwrap();
            let applied = Gnome.read(ID).unwrap().1;
            assert_eq!(
                applied["GMode"].as_string(),
                Some(if pac { "auto" } else { "manual" })
            );
            if pac {
                assert!(
                    applied["GUrl"]
                        .as_string()
                        .unwrap()
                        .starts_with("http://127.0.0.1:40020/")
                );
            } else {
                assert_eq!(applied["GSocksPort"].as_signed_integer(), Some(40021));
            }
            c.restore().unwrap();
            assert_eq!(Gnome.read(ID).unwrap().1, initial);
        }
    }
}
