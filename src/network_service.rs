//! macOS 网络助手。安装由用户单独确认。launchd 持有监听套接字，桌面端只有
//! 两种会话：本机代理的启停、TUN 的固定协议。不接受命令、文件路径或订阅配置。
use crate::system_proxy::{Backend, Controller, Platform};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::net::{UnixListener, UnixStream},
    },
    process::Command,
    sync::Mutex,
    time::Duration,
};

const SOCKET: &str = "/private/var/run/io.jumeisama.portshunt.network.sock";
const PLIST: &str = "/Library/LaunchDaemons/io.jumeisama.portshunt.network.plist";
const BACKUP: &str = "/Library/PrivilegedHelperTools/io.jumeisama.portshunt.network/recovery.plist";
const REPAIR: &str = "网络服务不可用，请在「应用设置 → macOS 网络服务」修复服务";
const PING: u8 = 0;
const PROXY: u8 = 1;
// 扩展协议使用独立操作码。旧服务会拒绝未知帧，避免把列表长度误读为代理端口。
const WITH_BYPASS: u8 = 3;
const TUN: u8 = 2;
const WITH_PAC: u8 = 4;
static PROXY_LINK: Mutex<Option<UnixStream>> = Mutex::new(None);

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Status,
    Install,
    Remove,
}

pub fn installed() -> bool {
    std::path::Path::new(PLIST).exists()
}

// 只使用编译时内置的安装步骤。路径经 AppleScript quoted form 转义，声明文件
// 和可执行文件的摘要在应用中产生，不从 HTTP 请求或用户可写的脚本文件读取。
fn configure(install: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|_| "找不到当前程序")?;
    let uid = unsafe { libc::getuid() };
    if uid == 0 {
        return Err("请使用普通用户运行 PortShunt".into());
    }
    let script = installation_script(install, &exe, uid)?;
    let prompt = if install {
        "安装 PortShunt 网络服务，允许后续切换系统代理与 TUN。"
    } else {
        "移除 PortShunt 网络服务。"
    };
    let command = r#"on run argv
        set cmd to "/bin/sh -c " & quoted form of (item 1 of argv) & " portshunt " & quoted form of (item 2 of argv)
        do shell script cmd with prompt (item 3 of argv) with administrator privileges
    end run"#;
    let result = Command::new("/usr/bin/osascript")
        .args(["-e", command, "--", &script])
        .arg(exe)
        .arg(prompt)
        .output()
        .map_err(|_| "无法显示系统授权窗口")?;
    if !result.status.success() {
        if String::from_utf8_lossy(&result.stderr).contains("-128") {
            return Err("已取消网络服务授权".into());
        }
        return Err("网络服务操作失败，请检查管理员权限及系统设置中的后台项目".into());
    }
    Ok(())
}

// 将生成操作与执行授权分开，测试可以只做语法校验，不会安装、启动或移除系统服务。
fn installation_script(install: bool, exe: &std::path::Path, uid: u32) -> Result<String, String> {
    let mut script = String::from(
        r#"set -eu
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
umask 077
label=io.jumeisama.portshunt.network
dir=/Library/PrivilegedHelperTools/$label
plist=/Library/LaunchDaemons/$label.plist
"#,
    );
    if install {
        let digest = format!(
            "{:x}",
            Sha256::digest(fs::read(exe).map_err(|_| "读取应用失败")?)
        );
        // 读取摘要之后再验证运行映像。安装时对 root 目录里的副本再次核对摘要，
        // 这样在用户确认期间替换磁盘上的应用文件也不会把替换后的内容安装成服务。
        if !unsafe { portshunt_verify_self() } {
            return Err("应用签名已变化，请重新打开 PortShunt 再安装服务".into());
        }
        let plist = include_str!("network_service.plist").replace("OWNER_UID", &uid.to_string());
        script.push_str(&format!(
            r#"
mkdir -p /Library/PrivilegedHelperTools
if [ ! -d "$dir" ]; then mkdir "$dir"; fi
[ ! -L "$dir" ] && [ "$(stat -f %u "$dir")" = 0 ] || exit 1
chmod 700 "$dir"
install -o root -g wheel -m 700 "$1" "$dir/new"
[ "$(shasum -a 256 "$dir/new" | cut -d ' ' -f1)" = '{digest}' ] || exit 1
cat > "$dir/job" <<'END_PLIST'
{plist}
END_PLIST
plutil -lint "$dir/job" >/dev/null
"#
        ));
    }
    // 只操作本应用的固定标签。恢复记录尚未清理时禁止直接卸载，以免丢失原代理值。
    if !install {
        script.push_str(
            r#"[ ! -e "$dir/recovery.plist" ] || exit 1
"#,
        );
    }
    script.push_str(
        r#"
if launchctl print "system/$label" >/dev/null 2>&1; then
    launchctl bootout "system/$label"
fi
"#,
    );
    if install {
        script.push_str(
            r#"
mv -f "$dir/new" "$dir/service"
install -o root -g wheel -m 644 "$dir/job" "$plist"
launchctl bootstrap system "$plist"
"#,
        );
    } else {
        script.push_str(
            r#"
# bootout 会关闭监听，但部分系统会保留套接字文件。只清理本服务的固定路径。
if [ -S "/private/var/run/$label.sock" ]; then rm -f "/private/var/run/$label.sock"; fi
rm -f "$plist" "$dir/service" "$dir/job" "$dir/new"
rmdir "$dir" 2>/dev/null || true
"#,
        );
    }
    Ok(script)
}

pub fn manage(action: Action) -> Result<Value, String> {
    if action != Action::Status {
        disconnect_proxy();
        configure(action == Action::Install)?;
    }
    let installed = installed();
    // bootstrap 返回时 launchd 可能还没有创建套接字。只重试无副作用的探测，
    // 不能重复执行安装命令，也不能重发会改变网络状态的请求。
    let ready = installed
        && if action == Action::Install {
            wait_for_service(|| connect(PING).is_ok())
        } else {
            connect(PING).is_ok()
        };
    if action == Action::Install && !ready {
        return Err(REPAIR.into());
    }
    Ok(json!({"installed":installed,"ready":ready}))
}

fn wait_for_service(mut probe: impl FnMut() -> bool) -> bool {
    let start = std::time::Instant::now();
    while !probe() {
        if start.elapsed() >= Duration::from_secs(5) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

fn connect(kind: u8) -> Result<UnixStream, String> {
    let mut stream = UnixStream::connect(SOCKET).map_err(|_| REPAIR)?;
    // launchd 在 root 独占的 /var/run 创建监听端。客户端也检查连接另一端的身份。
    let (mut uid, mut gid) = (u32::MAX, u32::MAX);
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 || uid != 0 {
        return Err(REPAIR.into());
    }
    let wait = Some(Duration::from_secs(8));
    let mut ok = [0u8; 1];
    stream
        .set_read_timeout(wait)
        .and_then(|_| stream.set_write_timeout(wait))
        .and_then(|_| stream.write_all(&[kind]))
        .and_then(|_| stream.read_exact(&mut ok))
        .map_err(|_| REPAIR)?;
    if ok != [1] {
        return Err(REPAIR.into());
    }
    Ok(stream)
}
pub fn open_tun() -> Result<UnixStream, String> {
    connect(TUN)
}

// 连接的生命周期就是代理的生命周期。若桌面端崩溃，服务收到 EOF 后仍会主动恢复。
pub fn change_proxy(
    id: &str,
    port: u16,
    extra: &[String],
    pac: Option<&crate::pac::Endpoint>,
) -> Result<(), String> {
    let mut link = PROXY_LINK.lock().unwrap();
    if link.is_none() {
        let mut session = connect(if pac.is_some() {
            WITH_PAC
        } else if extra.is_empty() {
            PROXY
        } else {
            WITH_BYPASS
        })?;
        if let Some(pac) = pac {
            pac.validate()?;
            session
                .write_all(&pac.port.to_be_bytes())
                .and_then(|_| session.write_all(pac.token.as_bytes()))
                .map_err(|_| REPAIR)?;
        } else if !extra.is_empty() {
            let list = extra.join("\n");
            let n = u16::try_from(list.len()).map_err(|_| "绕过列表过长")?;
            session
                .write_all(&n.to_be_bytes())
                .and_then(|_| session.write_all(list.as_bytes()))
                .map_err(|_| REPAIR)?;
        }
        *link = Some(session);
    }
    let stream = link.as_mut().unwrap();
    let mut answer = [0];
    // 只传固定长度的网络标识摘要，防止切换 Wi-Fi 时误写新网络。
    if stream
        .write_all(&Sha256::digest(id.as_bytes()))
        .and_then(|_| stream.write_all(&port.to_be_bytes()))
        .and_then(|_| stream.read_exact(&mut answer))
        .is_err()
    {
        link.take();
        return Err(REPAIR.into());
    }
    if port == 0 {
        link.take();
    }
    if answer != [1] {
        return Err("网络服务无法应用设置，请检查当前网络是否已被其他程序更改".into());
    }
    Ok(())
}
pub fn disconnect_proxy() {
    PROXY_LINK.lock().unwrap().take();
}

unsafe extern "C" {
    fn launch_activate_socket(name: *const libc::c_char, fds: *mut *mut i32, n: *mut usize) -> i32;
    fn portshunt_verify_self() -> bool;
    fn portshunt_verify_peer(fd: i32, owner: u32) -> bool;
}

fn proxy_session(stream: UnixStream, extra: Vec<String>, pac: Option<crate::pac::Endpoint>) {
    // 不信任客户端提交的旧代理地址或恢复路径。由管理员端独立读取、备份、逐字段恢复。
    let mut proxy = Controller::new(Platform, BACKUP.into());
    proxy_protocol(stream, &mut proxy, extra, pac);
}
pub(crate) fn proxy_protocol<B: Backend>(
    mut stream: UnixStream,
    proxy: &mut Controller<B>,
    extra: Vec<String>,
    pac: Option<crate::pac::Endpoint>,
) {
    let mut buf = [0u8; 2];
    let mut network = [0u8; 32];
    if proxy.restore().is_err() {
        return;
    }
    while stream
        .read_exact(&mut network)
        .and_then(|_| stream.read_exact(&mut buf))
        .is_ok()
    {
        let port = u16::from_be_bytes(buf);
        let result = match port {
            0 => proxy.restore(),
            1024.. if proxy.status().port == Some(port) => proxy.guard().map(|_| ()),
            1024.. => proxy.enable_mode(
                "system".into(),
                port,
                Some(network),
                extra.clone(),
                pac.clone(),
            ),
            _ => break,
        };
        if stream.write_all(&[u8::from(result.is_ok())]).is_err() || port == 0 {
            break;
        }
    }
    let _ = proxy.restore();
}

static PROXY_SLOT: Mutex<()> = Mutex::new(());
static TUN_SLOT: Mutex<()> = Mutex::new(());
fn handle(mut stream: UnixStream) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(4)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut op = [0];
    stream.read_exact(&mut op)?;
    match op[0] {
        PING => stream.write_all(&[1])?,
        PROXY | WITH_BYPASS | WITH_PAC => {
            let Ok(_exclusive) = PROXY_SLOT.try_lock() else {
                return Ok(());
            };
            stream.write_all(&[1])?;
            let mut extra = vec![];
            if op[0] == WITH_BYPASS {
                // 管理员端独立校验长度与字符，协议只允许域名及地址，不接受任意网络配置字典。
                let mut n = [0; 2];
                stream.read_exact(&mut n)?;
                let mut bytes = vec![0; u16::from_be_bytes(n) as usize];
                stream.read_exact(&mut bytes)?;
                let Ok(text) = String::from_utf8(bytes) else {
                    return Ok(());
                };
                for host in text.lines() {
                    if extra.len() >= 128 || !crate::dns::bypass_valid(host) {
                        return Ok(());
                    }
                    extra.push(host.to_owned());
                }
            }
            // PAC 只能指向本机的随机令牌文件，服务不接收外部 URL 或脚本。
            let pac = if op[0] == WITH_PAC {
                let mut p = [0; 2];
                let mut token = [0; 32];
                stream.read_exact(&mut p)?;
                stream.read_exact(&mut token)?;
                let ep = crate::pac::Endpoint {
                    port: u16::from_be_bytes(p),
                    token: String::from_utf8_lossy(&token).into_owned(),
                };
                if ep.validate().is_err() {
                    return Ok(());
                }
                Some(ep)
            } else {
                None
            };
            stream.set_read_timeout(None)?;
            proxy_session(stream, extra, pac);
        }
        TUN => {
            let Ok(_exclusive) = TUN_SLOT.try_lock() else {
                return Ok(());
            };
            stream.write_all(&[1])?;
            let mut ipv6 = [0];
            stream.read_exact(&mut ipv6)?;
            if let Ok(options) = crate::tun::TunOptions::receive(&mut stream, ipv6[0]) {
                stream.set_read_timeout(None)?;
                let _ = crate::tun::serve(stream, ipv6[0] & 1 == 1, options);
            }
        }
        _ => {}
    }
    Ok(())
}

pub fn run() -> Result<(), String> {
    let uid = std::env::args()
        .nth(2)
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|v| *v > 0)
        .ok_or("无效安装用户")?;
    if unsafe { libc::geteuid() } != 0 {
        return Err("只允许由系统启动服务".into());
    }
    let mut fds = std::ptr::null_mut();
    let mut count = 0;
    // 描述符由 launchd 创建，验证只有一个监听端再接管所有权。返回数组由调用者释放。
    if unsafe { launch_activate_socket(c"Control".as_ptr(), &mut fds, &mut count) } != 0
        || fds.is_null()
        || count != 1
    {
        return Err("未取得系统服务套接字".into());
    }
    let listener = unsafe {
        let socket = UnixListener::from_raw_fd(*fds);
        libc::free(fds.cast());
        socket
    };
    listener.set_nonblocking(false).map_err(|e| e.to_string())?;
    for stream in listener.incoming().flatten() {
        // 在读取任何指令前，限制到安装用户及其经签名校验的同一版本程序。
        if unsafe { portshunt_verify_peer(stream.as_raw_fd(), uid) } {
            std::thread::spawn(move || {
                let _ = handle(stream);
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installation_is_fixed_and_parses_without_privileges() {
        for install in [true, false] {
            let script = installation_script(
                install,
                std::path::Path::new("src/network_service.plist"),
                501,
            )
            .unwrap();
            assert!(!script.contains("OWNER_UID"));
            assert_eq!(script.contains("<string>501</string>"), install);
            assert!(
                Command::new("/bin/sh")
                    .args(["-n", "-c", &script])
                    .status()
                    .unwrap()
                    .success()
            );
        }
    }

    #[test]
    fn delayed_launchd_socket_is_not_an_install_failure() {
        let mut attempts = 0;
        assert!(wait_for_service(|| {
            attempts += 1;
            attempts == 3
        }));
        assert_eq!(attempts, 3);
    }

    #[test]
    fn check_socket_credentials_and_code_identity() {
        // 用当前进程创建真实本地连接。即使签名一致，也不能通过其他用户的身份检查。
        let path = format!("/tmp/ps-{}.sock", crate::state::new_id());
        let listener = UnixListener::bind(&path).unwrap();
        let client = UnixStream::connect(&path).unwrap();
        let (peer, _) = listener.accept().unwrap();
        fs::remove_file(path).unwrap();
        let uid = unsafe { libc::getuid() };
        let (mut actual, mut gid) = (u32::MAX, u32::MAX);
        assert_eq!(
            unsafe { libc::getpeereid(client.as_raw_fd(), &mut actual, &mut gid) },
            0
        );
        assert_eq!(actual, uid);
        assert!(!unsafe { portshunt_verify_peer(peer.as_raw_fd(), uid + 1) });
        assert!(unsafe { portshunt_verify_peer(peer.as_raw_fd(), uid) });
    }
    #[test]
    fn health_and_tun_sessions_do_not_require_gui_or_create_an_adapter() {
        for op in [PING, TUN, TUN, 255] {
            let (mut client, server) = UnixStream::pair().unwrap();
            let thread = std::thread::spawn(move || handle(server).unwrap());
            client.write_all(&[op]).unwrap();
            let mut ok = [0];
            if op == 255 {
                assert_eq!(client.read(&mut ok).unwrap(), 0);
            } else {
                client.read_exact(&mut ok).unwrap();
                assert_eq!(ok, [1]);
                if op == TUN {
                    client.write_all(&[0, 0, 2, 0, 0]).unwrap();
                    for _ in 0..2 {
                        let mut reply = [0; 40];
                        client.read_exact(&mut reply).unwrap();
                        assert_eq!(reply[0], 1);
                    }
                }
            }
            thread.join().unwrap();
        }
    }
}
