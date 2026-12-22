//! TUN 的特权边界只包含一条固定的回环 SOCKS5 转发和虚拟网卡。
//! 订阅、规则、数据库及用户提供的路径一律留在普通权限的系统内核里。
//! 临时助手与已安装的网络服务共用会话协议。应用异常退出时，EOF 会触发网卡清理。
#[path = "tun_options.rs"]
mod options;
use crate::state::new_id;
pub use options::TunOptions;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const LOCAL: &str = "127.0.0.1";
const WAIT: Duration = Duration::from_secs(12);
// Windows 首次安装 Wintun 时，驱动注册和防护软件对新程序的检查可能跨过数个
// 普通健康检查周期。只给冷启动单独预算，避免拖慢运行中的切换、状态查询和退出。
const STARTUP: Duration = if cfg!(windows) {
    Duration::from_secs(40)
} else {
    WAIT
};

/// 将出站都绑到接管前的物理接口。回环仍在本机交付，不能由订阅覆盖接口。
pub fn bind_outbound(cfg: &mut Value, interface: Option<&str>) {
    if let Some(name) = interface {
        cfg["interface-name"] = json!(name);
        if let Some(proxies) = cfg["proxies"].as_array_mut() {
            for p in proxies {
                if let Some(map) = p.as_object_mut() {
                    map.remove("interface-name");
                }
            }
        }
    }
}

#[cfg(any(windows, test))]
#[path = "tun_windows.rs"]
mod platform_windows;
#[cfg(windows)]
use platform_windows::{Launcher, launcher, route};
#[cfg(not(windows))]
type Launcher = Child;

#[cfg(not(windows))]
/// 只查路由表，不发送探测包。用两个不同 /1 网段的保留地址检测已有 VPN 的接管冲突。
fn route(target: &str) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    let result = Command::new("/sbin/route")
        .args(["-n", "get", "-inet", target])
        .output();
    #[cfg(target_os = "linux")]
    let result = {
        let mut ip = Command::new("/usr/sbin/ip");
        // 查看主路由表的真实缺省出口。普通流量使用策略路由，由 ip route get 验证。
        if target == "default" {
            ip.args(["-4", "route", "show", "table", "main", "default"]);
        } else {
            ip.args(["-4", "route", "get", target]);
        }
        ip.output()
    };
    let out = result.map_err(|_| "不能读取系统路由表")?;
    let text = String::from_utf8_lossy(&out.stdout);
    #[cfg(target_os = "macos")]
    let text = text
        .lines()
        .find_map(|s| s.trim().strip_prefix("interface:"))
        .unwrap_or_default();
    #[cfg(target_os = "linux")]
    let text = text
        .split_ascii_whitespace()
        .skip_while(|v| *v != "dev")
        .nth(1)
        .unwrap_or_default();
    let name = text.trim();
    if !out.status.success() || name.is_empty() || name.chars().any(char::is_control) {
        return Err("找不到默认网络，请连接 Wi-Fi 或有线网络后重试".into());
    }
    Ok(name.to_owned())
}
const PROBE: &str = "192.0.2.12";
pub fn uplink() -> Result<String, String> {
    let name = route(PROBE)?;
    if name.starts_with("utun") || name == "PortShunt" || name != route("100.64.0.12")? {
        return Err("检测到其他隧道或多条默认线路，请先停用冲突的 VPN 再开启 TUN".into());
    }
    Ok(name)
}

/// 网卡转发仍在工作时，查询系统保留的物理默认路由。不能用普通目标地址推断出口，
/// 因为此时它们理应命中 TUN。路由被其他 VPN 接管时不替它更改任何设置。
pub fn active_uplink(device: &str) -> Result<String, String> {
    if route(PROBE)? != device {
        return Err("当前路由已更改，请检查其他 VPN 后重新开启 TUN".into());
    }
    #[cfg(target_os = "macos")]
    let physical = route("default")?;
    #[cfg(windows)]
    let physical = platform_windows::default_route()?;
    #[cfg(target_os = "linux")]
    let physical = route("default")?;
    if physical.is_empty()
        || physical == device
        || physical.starts_with("utun")
        || physical == "PortShunt"
        || physical.chars().any(char::is_control)
    {
        return Err("未检测到可用的物理网卡，等待网络恢复或检查其他 VPN".into());
    }
    Ok(physical)
}

#[cfg(not(windows))]
fn launcher(port: u16, nonce: &str) -> Result<Child, String> {
    let exe = std::env::current_exe().map_err(|_| "无法定位 PortShunt")?;
    let args = ["--tun-session", &port.to_string(), nonce];
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut cmd = Command::new("/usr/bin/osascript");
        // AppleScript 的 quoted form 逐一引用参数，应用路径里即使有空格和单引号也不会被 shell 解释。
        cmd.args(["-e",r#"on run argv
            set commandLine to "exec "
            repeat with part in argv
                set commandLine to commandLine & quoted form of (contents of part) & " "
            end repeat
            do shell script commandLine with prompt "PortShunt 需要创建临时虚拟网卡。关闭 TUN 或退出应用时释放。" with administrator privileges
        end run"#,"--"]).arg(exe).args(args);
        cmd
    };
    #[cfg(target_os = "linux")]
    let mut cmd = {
        // 交由发行版的 PolicyKit 授权，不保存密码，也不给应用或内核永久能力。
        let mut cmd = Command::new("/usr/bin/pkexec");
        cmd.arg(exe).args(args);
        cmd
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "无法打开管理员授权窗口".to_owned())
}

// macOS 服务使用本地套接字，临时授权和 Windows 仍使用原有回环通道。
// 两条路径共用读写、超时和析构逻辑，避免断开时漏掉网卡清理。
trait SessionIo: Read + Write + Send {
    fn set_read_timeout(&self, wait: Option<Duration>) -> std::io::Result<()>;
    fn shutdown(&self, how: std::net::Shutdown) -> std::io::Result<()>;
}
macro_rules! session_io {
    ($ty:ty) => {
        impl SessionIo for $ty {
            fn set_read_timeout(&self, wait: Option<Duration>) -> std::io::Result<()> {
                <$ty>::set_read_timeout(self, wait)
            }
            fn shutdown(&self, how: std::net::Shutdown) -> std::io::Result<()> {
                <$ty>::shutdown(self, how)
            }
        }
    };
}
session_io!(TcpStream);
#[cfg(target_os = "macos")]
session_io!(std::os::unix::net::UnixStream);

pub struct Session {
    stream: Box<dyn SessionIo>,
    launcher: Option<Launcher>,
    pub warning: Option<String>,
    pub device: String,
    pub uplink: String,
    pub ipv6: bool,
    pub options: TunOptions,
}
impl Session {
    pub fn open(
        port: u16,
        uplink: String,
        ipv6: bool,
        options: TunOptions,
    ) -> Result<Self, String> {
        #[cfg(target_os = "macos")]
        if crate::network_service::installed() {
            // 已选择服务模式时若服务失效，只提示修复，不悄悄退回到反复弹窗的临时模式。
            return Self::attach(
                Box::new(crate::network_service::open_tun()?),
                None,
                port,
                uplink,
                ipv6,
                options,
            );
        }
        let listener = TcpListener::bind((LOCAL, 0)).map_err(|_| "无法分配授权通道")?;
        listener
            .set_nonblocking(true)
            .map_err(|_| "无法设置授权通道")?;
        let nonce = new_id();
        #[cfg(windows)]
        let mut launcher = launcher(&listener, &nonce)?;
        #[cfg(not(windows))]
        let mut launcher = launcher(
            listener
                .local_addr()
                .map_err(|_| "无法读取授权通道")?
                .port(),
            &nonce,
        )?;
        let start = Instant::now();
        let stream = loop {
            if let Ok((mut s, _)) = listener.accept() {
                // Windows 的 accept 会继承监听器的非阻塞模式。认证字节可能已经抵达，
                // 但后续网卡初始化需要数秒，必须先恢复阻塞读取才能让读超时真正生效。
                s.set_nonblocking(false).map_err(|_| "无法初始化网卡会话")?;
                s.set_read_timeout(Some(Duration::from_millis(750)))
                    .map_err(|_| "无法设置授权超时")?;
                let mut auth = [0u8; 32];
                if s.read_exact(&mut auth).is_ok() && auth == nonce.as_bytes() {
                    break s;
                }
            }
            if !matches!(launcher.try_wait(), Ok(None)) {
                return Err("管理员授权已取消或未通过，系统线路保持原状".into());
            }
            if start.elapsed() > Duration::from_secs(100) {
                // Windows 的 UAC 对话框由系统拥有。交给授权线程保留原端口，
                // 迟到的助手收不到会话参数，会自行退出，无需强杀高权限进程。
                #[cfg(not(windows))]
                {
                    let _ = launcher.kill();
                    let _ = launcher.wait();
                }
                return Err("管理员授权超时，请重试".into());
            }
            thread::sleep(Duration::from_millis(50));
        };
        #[cfg(windows)]
        launcher.connected();
        Self::attach(
            Box::new(stream),
            Some(launcher),
            port,
            uplink,
            ipv6,
            options,
        )
    }
    fn attach(
        mut stream: Box<dyn SessionIo>,
        launcher: Option<Launcher>,
        port: u16,
        uplink: String,
        ipv6: bool,
        options: TunOptions,
    ) -> Result<Self, String> {
        stream
            .set_read_timeout(Some(WAIT))
            .map_err(|_| "授权通道异常")?;
        options.send(&mut stream, ipv6)?;
        let mut this = Self {
            stream,
            launcher,
            device: String::new(),
            warning: None,
            uplink,
            ipv6,
            options,
        };
        if let Err(error) = this.switch(port) {
            let _ = this.close();
            return Err(error);
        }
        Ok(this)
    }
    #[cfg(target_os = "macos")]
    pub fn pause(&mut self) -> Result<(), String> {
        if self.launcher.is_none() {
            return self.close();
        }
        self.switch(2)
    }
    #[cfg(target_os = "macos")]
    pub fn still_running(&mut self) -> bool {
        self.launcher
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }
    // 3 只允许读取当前网卡的计量结果。与切换操作共享同一个互斥会话，不开放通用控制接口。
    pub fn apps(&mut self) -> Option<crate::traffic::TunReport> {
        let mut header = [0; 4];
        self.stream.write_all(&3u16.to_be_bytes()).ok()?;
        self.stream.read_exact(&mut header).ok()?;
        let n = u32::from_be_bytes(header) as usize;
        if n > 512 * 1024 {
            // 帧损坏后不能将剩余数据误读为下一次切换结果。
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
            return None;
        }
        let mut buf = vec![0; n];
        self.stream.read_exact(&mut buf).ok()?;
        serde_json::from_slice(&buf).ok()
    }
    // 0 退出，1 自检，2 暂停，3 读取用量，1024 及以上为本机非特权端口。
    pub fn switch(&mut self, port: u16) -> Result<(), String> {
        // 第一次和暂停后重开都要等待内核启动及路由生效，时间可能超过一次健康检查。
        let starting = port >= 1024 && self.device.is_empty();
        if starting {
            self.stream
                .set_read_timeout(Some(STARTUP + Duration::from_secs(18)))
                .map_err(|_| "授权通道异常")?;
        }
        let mut reply = [0u8; 40];
        let result = self
            .stream
            .write_all(&port.to_be_bytes())
            .and_then(|_| self.stream.read_exact(&mut reply));
        if starting {
            let _ = self.stream.set_read_timeout(Some(WAIT));
        }
        if let Err(err) = result {
            // 读超时可能只收到了半帧。关闭通道让助手按 EOF 回收网卡，禁止把
            // 迟到的成功答复当作下一次关闭或切换命令的结果。
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
            return Err(format!("虚拟网卡通信失败，请重试（{err}）"));
        }
        self.device = match reply[0] {
            1 => String::from_utf8_lossy(&reply[1..])
                .trim_end_matches('\0')
                .to_owned(),
            2 => return Err("无法建立虚拟网卡，请检查网络权限、驱动或其他 VPN 占用".into()),
            3 => return Err("TUN 默认路由未生效，请检查其他 VPN 或网络策略".into()),
            4 => return Err("TUN 内核未能启动，请检查应用完整性和系统权限".into()),
            5 => return Err("TUN 内核控制接口未就绪，请检查本机防火墙后重试".into()),
            _ => return Err("虚拟网卡状态检查失败".into()),
        };
        Ok(())
    }
    pub fn close(&mut self) -> Result<(), String> {
        let result = self.switch(0);
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        result
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        let Some(launcher) = self.launcher.as_mut() else {
            return;
        };
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) && matches!(launcher.try_wait(), Ok(None)) {
            thread::sleep(Duration::from_millis(50));
        }
    }
}

// 此配置完全由程序生成。DNS 映射把域名交给普通内核匹配，SOCKS5 传递 TCP 和 UDP，
// 即使系统规则或代理组更换，也无需重新创建网卡。只有回环地址和数字端口能进入转发目标。
fn config(port: u16, ipv6: bool, control: u16, secret: &str, options: &TunOptions) -> Value {
    let mut cfg = json!({
        "allow-lan":false,"find-process-mode":"always","mode":"rule","log-level":"warning","ipv6":ipv6,
        "external-controller":format!("127.0.0.1:{control}"),"secret":secret,
        "tun":{"enable":true,"auto-route":true,"auto-detect-interface":true},
        "dns":{"enable":true,"enhanced-mode":"redir-host","ipv6":ipv6,"nameserver":["system","1.1.1.1","8.8.8.8"]},
        "proxies":[{"name":"local","type":"socks5","server":"127.0.0.1","port":port,"udp":true}],
        "rules":["MATCH,local"]
    });
    options.configure(&mut cfg["tun"]);
    if cfg!(any(windows, target_os = "linux")) {
        cfg["tun"]["device"] = json!("PortShunt");
    }
    cfg
}

struct WorkDir(PathBuf);
impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl WorkDir {
    fn new() -> Result<Self, String> {
        // 只在管理员可写的目录中新建随机子目录，不复用普通用户的数据目录和解压缓存。
        let root = if cfg!(windows) {
            r"C:\Program Files"
        } else if cfg!(target_os = "linux") {
            // /run 常以 noexec 挂载；私有临时目录只在特权会话存活时存在。
            "/var/lib"
        } else {
            "/private/var/run"
        };
        let dir = PathBuf::from(root).join(format!("PortShunt-{}", new_id()));
        let b = fs::DirBuilder::new();
        #[cfg(unix)]
        let b = {
            use std::os::unix::fs::DirBuilderExt;
            let mut private = b;
            private.mode(0o700);
            private
        };
        b.create(&dir)
            .map_err(|_| "需要管理员权限创建网卡工作目录")?;
        Ok(Self(dir))
    }
}
// 控制器、虚拟网卡、路由的就绪次序由操作系统决定。首次启动时曾见过
// 控制器就绪但网卡尚未出现的中间状态，不能在独立的 4 秒计时器上提前失败。
#[derive(Default)]
struct StartProbe {
    controller: bool,
    interface: bool,
    stable: u8,
}
impl StartProbe {
    fn observe(&mut self, ready: bool, elapsed: Duration) -> Result<bool, u8> {
        // 连续三次确认同一网卡及实际路由。中间一次失败就重新计数，
        // 不向外网发送探测，不重放用户请求。
        self.stable = if ready { self.stable + 1 } else { 0 };
        if self.stable >= 3 {
            return Ok(true);
        }
        if elapsed >= STARTUP {
            return Err(if self.interface {
                3
            } else if self.controller {
                2
            } else {
                5
            });
        }
        Ok(false)
    }
}

struct Adapter {
    child: Child,
    _dir: WorkDir,
    client: reqwest::Client,
    usage: crate::traffic::Baseline,
    url: String,
    control: u16,
    secret: String,
    ipv6: bool,
    options: TunOptions,
    device: String,
}
impl Drop for Adapter {
    fn drop(&mut self) {
        // 正常路径已先关闭网卡。初始化中途失败也要回收子进程，避免半启动的驱动继续接管。
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Adapter {
    fn start(port: u16, ipv6: bool, options: TunOptions) -> Result<Self, String> {
        let dir = WorkDir::new()?;
        let path = dir.0.join(if cfg!(windows) {
            "mihomo.exe"
        } else {
            "mihomo"
        });
        fs::write(&path, crate::core::tun_binary()?).map_err(|_| "写入网卡内核失败")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
                .map_err(|_| "无法设置执行权限")?;
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            // 只访问本机控制器。首次监听之前 Windows 对连接拒绝可能延迟数秒，
            // 给单次连接一个较短的窗口，从而在启动预算内多次读取真实状态。
            .connect_timeout(Duration::from_millis(700))
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| "无法初始化网卡控制器")?;
        let control = TcpListener::bind((LOCAL, 0))
            .and_then(|s| s.local_addr())
            .map_err(|_| "无法分配控制端口")?
            .port();
        let secret = new_id();
        let mut cmd = Command::new(path);
        // 不继承用户提供的 CLASH_* 配置或启动脚本，控制口令只走匿名管道。
        cmd.env_clear()
            .current_dir(&dir.0)
            .env("HOME", &dir.0)
            .env("TMPDIR", &dir.0)
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000)
                .env("SystemRoot", r"C:\Windows")
                .env("WINDIR", r"C:\Windows")
                .env("PATH", r"C:\Windows\System32;C:\Windows")
                .env("TEMP", &dir.0)
                .env("TMP", &dir.0);
        }
        let child = cmd
            .arg("-d")
            .arg(&dir.0)
            .args(["-f", "-"])
            .stdin(Stdio::piped())
            .stdout(if cfg!(debug_assertions) {
                Stdio::inherit()
            } else {
                Stdio::null()
            })
            .stderr(if cfg!(debug_assertions) {
                Stdio::inherit()
            } else {
                Stdio::null()
            })
            .spawn()
            .map_err(|_| "启动网卡内核失败")?;
        let mut run = Self {
            child,
            _dir: dir,
            usage: Default::default(),
            client,
            url: format!("http://127.0.0.1:{control}/configs"),
            control,
            secret,
            ipv6,
            options,
            device: String::new(),
        };
        let cfg = config(port, ipv6, control, &run.secret, &run.options);
        run.child
            .stdin
            .take()
            .ok_or("网卡管道不可用")?
            .write_all(cfg.to_string().as_bytes())
            .map_err(|_| "发送网卡配置失败")?;
        Ok(run)
    }
    async fn check(&mut self, first: bool) -> Result<(), u8> {
        let start = Instant::now();
        let mut probe = StartProbe::default();
        loop {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return Err(4);
            }
            // 不把异常响应的内容传回调用者。状态码仅区分控制器、网卡和路由，
            // 没有完整的授权响应时不读取或信任任何网卡名。
            let mut ready = false;
            if let Ok(res) = self
                .client
                .get(&self.url)
                .bearer_auth(&self.secret)
                .send()
                .await
                && res.status().is_success()
                && let Ok(data) = res.json::<Value>().await
            {
                probe.controller = true;
                let tun = &data["tun"];
                if tun["enable"] == true
                    && tun["auto-route"] == true
                    && let Some(device) = tun["device"].as_str().filter(|s| !s.is_empty())
                {
                    if self.device != device {
                        probe.stable = 0;
                        self.device = device.to_owned();
                    }
                    if !first {
                        return Ok(());
                    }
                    probe.interface = true;
                    ready = route(PROBE).is_ok_and(|r| r == device);
                }
            }
            if !first {
                return Err(if probe.controller { 2 } else { 5 });
            }
            if probe.observe(ready, start.elapsed())? {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(160)).await;
        }
    }
    async fn update(&mut self, port: u16) -> Result<(), u8> {
        let payload =
            config(port, self.ipv6, self.control, &self.secret, &self.options).to_string();
        self.client
            .put(&self.url)
            .bearer_auth(&self.secret)
            .json(&json!({"payload":payload}))
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|_| 2u8)?;
        self.check(false).await
    }
    async fn stop(mut self) -> Result<(), u8> {
        // 先让内核撤销路由、DNS 和驱动，再回收进程。关闭失败也要释放进程持有的网卡句柄。
        let _ = self
            .client
            .patch(&self.url)
            .bearer_auth(&self.secret)
            .json(&json!({"tun":{"enable":false}}))
            .send()
            .await;
        let device = std::mem::take(&mut self.device);
        drop(self);
        if !device.is_empty() {
            let start = Instant::now();
            while route(PROBE).is_ok_and(|r| r == device) {
                if start.elapsed() > Duration::from_secs(5) {
                    return Err(3);
                }
                thread::sleep(Duration::from_millis(150));
            }
        }
        Ok(())
    }
}

pub fn helper() -> Result<(), String> {
    let mut args = std::env::args().skip(2);
    let port = args
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|p| *p >= 1024)
        .ok_or("授权地址错误")?;
    let nonce = args
        .next()
        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("授权标识错误")?;
    let mut stream = TcpStream::connect((LOCAL, port)).map_err(|_| "应用已退出")?;
    stream
        .set_read_timeout(Some(WAIT))
        .map_err(|_| "无法设置连接超时")?;
    let mut flags = [0; 1];
    stream
        .write_all(nonce.as_bytes())
        .and_then(|_| stream.read_exact(&mut flags))
        .map_err(|_| "无法确认会话")?;
    let options = TunOptions::receive(&mut stream, flags[0])?;
    stream.set_read_timeout(None).map_err(|_| "授权通道异常")?;
    serve(stream, flags[0] & 1 == 1, options)
}

// 只接受固定长度的控制字和本机端口，不接受调用方提供的程序路径或内核配置。
pub(crate) fn serve(
    mut stream: impl Read + Write,
    ipv6: bool,
    options: TunOptions,
) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "网卡运行时启动失败")?;
    runtime.block_on(async {
        let mut active: Option<Adapter> = None;
        loop {
            let mut bytes = [0u8; 2];
            if stream.read_exact(&mut bytes).is_err() {
                break;
            }
            let port = u16::from_be_bytes(bytes);
            if port == 3 {
                let apps = match active.as_mut() {
                    Some(a) => {
                        crate::traffic::tun_apps(&a.client, a.control, &a.secret, &mut a.usage)
                            .await
                    }
                    None => None,
                };
                let mut data = serde_json::to_vec(&apps.unwrap_or_default()).unwrap_or_default();
                if data.len() > 512 * 1024 {
                    // 超大快照只跳过本次统计，不能因日志影响虚拟网卡的连接。
                    data = serde_json::to_vec(&crate::traffic::TunReport::default())
                        .unwrap_or_default();
                }
                if stream
                    .write_all(&(data.len() as u32).to_be_bytes())
                    .and_then(|_| stream.write_all(&data))
                    .is_err()
                {
                    break;
                }
                continue;
            }
            let mut reply = [0u8; 40];
            let result = match (port, active.as_mut()) {
                (0 | 2, _) => {
                    if let Some(run) = active.take() {
                        run.stop().await
                    } else {
                        Ok(())
                    }
                }
                (1, Some(run)) => run.check(false).await,
                (1024.., Some(run)) => run.update(port).await,
                (1024.., None) => match Adapter::start(port, ipv6, options.clone()) {
                    Ok(mut run) => {
                        let result = run.check(true).await;
                        active = Some(run);
                        result
                    }
                    Err(error) => {
                        // 错误只包含固定阶段，不含用户目标或口令，方便隔离测试定位权限问题。
                        #[cfg(debug_assertions)]
                        eprintln!("TUN: {error}");
                        let _ = error;
                        Err(4)
                    }
                },
                _ => Err(2),
            };
            reply[0] = result.err().unwrap_or(1);
            if let Some(run) = &active {
                let bytes = run.device.as_bytes();
                let n = bytes.len().min(39);
                reply[1..1 + n].copy_from_slice(&bytes[..n]);
            }
            if stream.write_all(&reply).is_err() || port == 0 {
                break;
            }
        }
        if let Some(run) = active {
            let _ = run.stop().await;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_waits_for_the_driver_and_uninterrupted_routes() {
        // 故意让网卡在旧的 4 秒界限以后出现。单次路由抖动必须重新等三个采样。
        let mut probe = StartProbe {
            controller: true,
            ..Default::default()
        };
        assert_eq!(probe.observe(false, Duration::from_secs(6)), Ok(false));
        probe.interface = true;
        for (i, ready) in [true, true, false, true, true, true]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                probe.observe(ready, Duration::from_millis(6500 + i as u64 * 160)),
                Ok(i == 5)
            );
        }
    }
    #[test]
    fn startup_timeout_identifies_the_unfinished_stage() {
        let mut probe = StartProbe::default();
        assert_eq!(probe.observe(false, STARTUP), Err(5));
        probe.controller = true;
        assert_eq!(probe.observe(false, STARTUP), Err(2));
        probe.interface = true;
        assert_eq!(probe.observe(false, STARTUP), Err(3));
    }
}
