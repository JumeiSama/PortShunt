//! mihomo 更新整份配置时会短暂暂停新连接。由应用保留对外监听，只在本机等待
//! 配置提交，不重放任何请求。每条会话固定指向接入时的内部端口，换绑即取消旧会话。
use super::fixed::Reserved;
use super::*;
use crate::port_access::{Gate, Preface, Registry};
use std::{io, net::SocketAddr};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener as AsyncListener, TcpStream, UdpSocket as Datagram},
    sync::{RwLock, watch},
    task::JoinSet,
};

type Clients = Arc<Mutex<HashMap<(u16, bool), SocketAddr>>>;
#[derive(Default)]
pub(crate) struct Front {
    entries: Mutex<HashMap<u16, Entry>>,
    barrier: Arc<RwLock<()>>,
}

struct Access {
    gate: Option<Arc<Gate>>,
    ack: Option<std::sync::mpsc::Sender<()>>,
}

pub(super) struct Entry {
    access: watch::Sender<Access>,
    target: watch::Sender<Option<u16>>,
    clients: Clients,
    // 移出端口时需要等到异步监听句柄真正释放，紧接着加回才不会误报占用。
    stopped: std::sync::mpsc::Receiver<()>,
}
impl Drop for Entry {
    fn drop(&mut self) {
        self.target.send_replace(None);
        let _ = self.stopped.recv_timeout(Duration::from_millis(500));
    }
}

struct Registration(Clients, (u16, bool));
impl Drop for Registration {
    fn drop(&mut self) {
        self.0.lock().unwrap().remove(&self.1);
    }
}
fn register(clients: Clients, source: u16, udp: bool, peer: SocketAddr) -> Registration {
    clients.lock().unwrap().insert((source, udp), peer);
    Registration(clients, (source, udp))
}

impl Front {
    pub(super) fn clear(&self) {
        self.entries.lock().unwrap().clear();
    }
    // 共享应用运行时中的采样器可能正在等配置写锁。转发及超时定时器独立调度，
    // 使端口更新期间的握手始终能完成。写锁等待也有上限，失败时保留原配置。
    pub(super) fn pause(&self) -> Result<tokio::sync::OwnedRwLockWriteGuard<()>, String> {
        let gate = self.barrier.clone();
        let task = thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .ok()?
                .block_on(async {
                    tokio::time::timeout(Duration::from_secs(2), gate.write_owned())
                        .await
                        .ok()
                })
        });
        task.join()
            .ok()
            .flatten()
            .ok_or_else(|| "等待在途握手超时，已保留旧绑定".into())
    }
    pub(super) fn isolate(&self, affected: impl Fn(u16) -> bool) {
        for (port, entry) in self.entries.lock().unwrap().iter() {
            if affected(*port) {
                entry.target.send_replace(Some(0));
            }
        }
    }
    pub(crate) fn change_access(&self, port: u16, gate: Option<Arc<Gate>>) -> Result<(), String> {
        let entries = self.entries.lock().unwrap();
        let Some(entry) = entries.get(&port) else {
            return Ok(());
        };
        // 仅取消这一个号码上的旧会话。收到确认才告知用户限制生效，避免把旧连接
        // 留到下一次订阅刷新。异常时停止该入口，交由既有的故障恢复机制接管。
        let (tx, rx) = std::sync::mpsc::channel();
        entry.access.send_replace(Access {
            gate,
            ack: Some(tx),
        });
        if rx.recv_timeout(Duration::from_secs(3)).is_err() {
            entry.target.send_replace(Some(0));
            return Err("端口策略已保存，入口未响应，已暂停此端口".into());
        }
        Ok(())
    }
    pub(super) fn prepare(
        &self,
        held: Vec<Reserved>,
        registry: &Registry,
    ) -> Result<HashMap<u16, Entry>, String> {
        let mut opened = HashMap::new();
        for (tcp, udp) in held {
            let port = tcp.local_addr().map_err(|e| e.to_string())?.port();
            let open = || -> io::Result<Entry> {
                tcp.set_nonblocking(true)?;
                udp.set_nonblocking(true)?;
                static WORKERS: std::sync::OnceLock<io::Result<tokio::runtime::Runtime>> =
                    std::sync::OnceLock::new();
                let runtime = WORKERS
                    .get_or_init(|| {
                        tokio::runtime::Builder::new_multi_thread()
                            .worker_threads(2)
                            .thread_name("portshunt-ports")
                            .enable_all()
                            .build()
                    })
                    .as_ref()
                    .map_err(|e| io::Error::other(e.to_string()))?;
                let _enter = runtime.enter();
                let tcp = AsyncListener::from_std(tcp)?;
                let udp = Arc::new(Datagram::from_std(udp)?);
                let (target, rx) = watch::channel(None);
                let (access, rules) = watch::channel(Access {
                    gate: registry.gate(port),
                    ack: None,
                });
                let clients = Clients::default();
                let (closed, stopped) = std::sync::mpsc::channel();
                let gate = self.barrier.clone();
                let owners = clients.clone();
                runtime.spawn(async move {
                    serve(tcp, udp, rx, owners, gate, rules).await;
                    let _ = closed.send(());
                });
                Ok(Entry {
                    access,
                    target,
                    clients,
                    stopped,
                })
            };
            opened.insert(port, open().map_err(|_| format!("端口 {port} 注册失败"))?);
        }
        Ok(opened)
    }
    pub(super) fn install(&self, mut opened: HashMap<u16, Entry>, dest: &HashMap<u16, u16>) {
        let mut entries = self.entries.lock().unwrap();
        entries.extend(opened.drain());
        entries.retain(|port, entry| {
            let Some(&backend) = dest.get(port) else {
                return false;
            };
            // 未改动的入口不发送更新，原连接继续传输，活动 UDP 会话也保留。
            entry.target.send_if_modified(|old| {
                if *old == Some(backend) {
                    return false;
                }
                *old = Some(backend);
                true
            });
            true
        });
    }
    pub(crate) fn client(&self, port: u16, source: u16, udp: bool) -> Option<SocketAddr> {
        self.entries
            .lock()
            .unwrap()
            .get(&port)?
            .clients
            .lock()
            .unwrap()
            .get(&(source, udp))
            .copied()
    }
}

async fn serve(
    tcp: AsyncListener,
    udp: Arc<Datagram>,
    mut rx: watch::Receiver<Option<u16>>,
    clients: Clients,
    gate: Arc<RwLock<()>>,
    mut rules: watch::Receiver<Access>,
) {
    let mut policy = rules.borrow_and_update().gate.clone();
    let mut tasks = JoinSet::new();
    let mut datagrams = HashMap::<SocketAddr, tokio::sync::mpsc::Sender<Vec<u8>>>::new();
    let mut packet = vec![0; 65536];
    let mut active = None;
    loop {
        tokio::select! {
            biased;
            changed=rules.changed()=>{
                if changed.is_err(){break;}
                tasks.shutdown().await;
                datagrams.clear();
                let rule = rules.borrow_and_update();
                policy=rule.gate.clone();
                if let Some(tx)=&rule.ack {let _=tx.send(());}
            }
            changed=rx.changed()=>{
                if changed.is_err(){break;}
                tasks.abort_all();
                datagrams.clear();
                active = *rx.borrow_and_update();
                if active.is_none(){break;}
            }
            _=tasks.join_next(), if !tasks.is_empty()=>{datagrams.retain(|_,v|!v.is_closed());}
            conn=tcp.accept(),if active.is_some()=>{
                let Ok((stream,peer))=conn else{tokio::time::sleep(Duration::from_millis(50)).await;continue;};
                if policy.as_ref().is_some_and(|p|!p.allows(peer.ip(),false)) {continue;}
                let access=policy.clone();
                let route=rx.clone();
                let gate=gate.clone();
                let clients=clients.clone();
                tasks.spawn(async move{let _=forward(stream,peer,route,clients,gate,access).await;});
            }
            result=udp.recv_from(&mut packet),if active.is_some()=>{
                let Ok((len,peer))=result else{continue;};
                // 同一客户端使用独立的回环 UDP 套接字，保留 NAT 对应关系。限制闲置映射和队列。
                if policy.as_ref().is_some_and(|p|!p.allows(peer.ip(),true)) {continue;}
                if len<4 || packet[..3]!=[0,0,0] {continue;}
                if datagrams.len()>=1024 && !datagrams.contains_key(&peer){continue;}
                let sender=datagrams.entry(peer).or_insert_with(||{
                    let (tx,queue)=tokio::sync::mpsc::channel(16);
                    let listener=udp.clone();
                    let access=policy.clone();
                    let route=rx.clone();
                    let owners=clients.clone();
                    let gate=gate.clone();
                    tasks.spawn(async move{let _=datagram(listener,peer,route,queue,owners,gate,access).await;});
                    tx
                });
                let _=sender.try_send(packet[..len].to_vec());
            }
        }
    }
}

fn destination(route: &watch::Receiver<Option<u16>>) -> io::Result<SocketAddr> {
    // 等待更新的会话若已被撤销，即使任务取消尚未调度也只能关闭，绝不读取新的绑定。
    let current = route.borrow();
    if !matches!(route.has_changed(), Ok(false)) {
        return Err(io::ErrorKind::ConnectionAborted.into());
    }
    let port = (*current)
        .filter(|p| *p != 0)
        .ok_or(io::ErrorKind::NotConnected)?;
    Ok(([127, 0, 0, 1], port).into())
}

// 计量的是交给转发器的双向字节。应用自身的 SOCKS5 问候不占用额度。
// 无上限的端口直接沿用 Tokio 的流复制，不做逐块会计和文件系统访问。
async fn send_bytes<W: tokio::io::AsyncWrite + Unpin>(
    output: &mut W,
    bytes: &[u8],
    policy: Option<&Gate>,
) -> io::Result<()> {
    let n = match policy {
        Some(p) => p.claim(bytes.len(), false).await?,
        None => bytes.len(),
    };
    output.write_all(&bytes[..n]).await?;
    if n != bytes.len() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}
async fn transfer<R: tokio::io::AsyncRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    input: &mut R,
    output: &mut W,
    policy: Option<&Gate>,
) -> io::Result<()> {
    if let Some(policy) = policy.filter(|p| p.metered()) {
        let mut buf = vec![0; 32 * 1024];
        loop {
            let n = input.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            send_bytes(output, &buf[..n], Some(policy)).await?;
        }
    } else {
        tokio::io::copy(input, &mut *output).await?;
    }
    output.shutdown().await
}

async fn forward(
    mut user: TcpStream,
    peer: SocketAddr,
    route: watch::Receiver<Option<u16>>,
    clients: Clients,
    gate: Arc<RwLock<()>>,
    access: Option<Arc<Gate>>,
) -> io::Result<()> {
    let mut first = [0; 1];
    let policy = access.as_deref();
    if tokio::time::timeout(Duration::from_secs(30), user.peek(&mut first)).await?? == 0 {
        return Ok(());
    }
    let preface = match policy {
        Some(p) => {
            tokio::time::timeout(
                Duration::from_secs(12),
                p.authorize(&mut user, peer.ip(), first[0]),
            )
            .await??
        }
        None => Preface::Raw,
    };
    let guard = gate.read().await;
    let mut core = TcpStream::connect(destination(&route)?).await?;
    let _owner = register(clients, core.local_addr()?.port(), false, peer);
    user.set_nodelay(true)?;
    core.set_nodelay(true)?;
    let local = user.local_addr()?;
    let pre_negotiated = matches!(preface, Preface::Socks(_));
    if let Preface::Socks(response) = preface {
        // 只有内核的问候确实通过，才通知客户端成功。这样本机监控仍可发现内核失联。
        let mut hello = [0; 2];
        core.write_all(&[5, 1, 0]).await?;
        tokio::time::timeout(Duration::from_millis(600), core.read_exact(&mut hello)).await??;
        if hello != [5, 0] {
            return Err(io::ErrorKind::InvalidData.into());
        }
        user.write_all(&response).await?;
        if response[0] == 1 {
            // 远端认证不授予无状态的 UDP 通行权。直接拒绝 UDP ASSOCIATE，
            // 避免客户端以为握手成功却不断等待不会到来的数据报。
            let mut head = [0; 4];
            tokio::time::timeout(Duration::from_millis(800), user.read_exact(&mut head)).await??;
            if head[..3] != [5, 1, 0] {
                // 先向客户端返回完整的拒绝帧，再短暂读取此请求剩余的目的地址。
                // Winsock 在未读数据还留在接收缓冲区时关闭可能发 RST，导致客户端
                // 看不到“命令不支持”的明确原因。最多消费一帧，且不持有切换锁。
                drop(guard);
                user.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                user.shutdown().await?;
                let _ = tokio::time::timeout(Duration::from_millis(350), async {
                    let n = match head[3] {
                        1 => 4,
                        3 => usize::from(user.read_u8().await?),
                        4 => 16,
                        _ => return Ok(0),
                    };
                    let mut address = [0u8; 257];
                    user.read_exact(&mut address[..n + 2]).await
                })
                .await;
                return Ok(());
            }
            send_bytes(&mut core, &head, policy).await?;
        }
    }
    let (mut ur, mut uw) = user.split();
    let (mut cr, mut cw) = core.split();
    // 仅在建立代理连接时持有读锁，收到首个拨号回复即放行热更新。慢上游和空闲握手
    // 最多阻挡更新 300 毫秒，超时只释放锁，保持实际连接和协议字节不变。
    let send = async {
        if let Preface::Http(bytes) = preface {
            send_bytes(&mut cw, &bytes, policy).await?;
        }
        transfer(&mut ur, &mut cw, policy).await
    };
    let receive = async {
        {
            let handshake = async {
                if first[0] == 5 {
                    let mut hello = [5, 0];
                    if !pre_negotiated {
                        cr.read_exact(&mut hello).await?;
                        uw.write_all(&hello).await?;
                    }
                    if hello == [5, 0] {
                        let mut header = [0; 4];
                        cr.read_exact(&mut header).await?;
                        if header == [5, 0, 0, 1] {
                            let mut addr = [0; 6];
                            cr.read_exact(&mut addr).await?;
                            // UDP ASSOCIATE 使用内核监听地址，向局域网和本机客户端返回真正的公开入口。
                            if u16::from_be_bytes([addr[4], addr[5]]) == destination(&route)?.port()
                                && let std::net::IpAddr::V4(ip) = local.ip()
                            {
                                addr[..4].copy_from_slice(&ip.octets());
                                addr[4..].copy_from_slice(&local.port().to_be_bytes());
                            }
                            send_bytes(&mut uw, &header, policy).await?;
                            send_bytes(&mut uw, &addr, policy).await?;
                        } else {
                            send_bytes(&mut uw, &header, policy).await?;
                        }
                    }
                } else {
                    let byte = cr.read_u8().await?;
                    send_bytes(&mut uw, &[byte], policy).await?;
                }
                Ok::<_, io::Error>(())
            };
            tokio::pin!(handshake);
            tokio::select! {
                result=&mut handshake=>{drop(guard);result?;}
                _=tokio::time::sleep(Duration::from_millis(300))=>{drop(guard);handshake.await?;}
            }
        }
        transfer(&mut cr, &mut uw, policy).await
    };
    tokio::try_join!(send, receive)?;
    Ok(())
}

async fn datagram(
    listener: Arc<Datagram>,
    peer: SocketAddr,
    route: watch::Receiver<Option<u16>>,
    mut input: tokio::sync::mpsc::Receiver<Vec<u8>>,
    clients: Clients,
    gate: Arc<RwLock<()>>,
    access: Option<Arc<Gate>>,
) -> io::Result<()> {
    let socket = Datagram::bind("127.0.0.1:0").await?;
    socket.connect(destination(&route)?).await?;
    let _owner = register(clients, socket.local_addr()?.port(), true, peer);
    let mut buf = vec![0; 65536];
    loop {
        tokio::select! {
            packet=input.recv()=>{
                let Some(packet)=packet else{break;};
                let _guard=gate.read().await;
                destination(&route)?;
                if let Some(p) = &access {p.claim(packet.len(), true).await?;}
                socket.send(&packet).await?;
            }
            n=socket.recv(&mut buf)=>{
                let n=n?;
                if let Some(p) = &access {p.claim(n,true).await?;}
                listener.send_to(&buf[..n],peer).await?;
            }
            _=tokio::time::sleep(Duration::from_secs(60))=>break,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queued_connections_cannot_read_a_replacement_destination() {
        let (sender, before) = watch::channel(Some(21001));
        assert_eq!(destination(&before).unwrap().port(), 21001);
        sender.send_replace(Some(21002));
        assert!(destination(&before).is_err());
        let next = sender.subscribe();
        assert_eq!(destination(&next).unwrap().port(), 21002);
        sender.send_replace(Some(0));
        assert!(destination(&next).is_err());
        assert!(destination(&sender.subscribe()).is_err());
    }
}

#[cfg(test)]
#[path = "access_tests.rs"]
mod access_tests;
