//! LAN 身份只用于接入公开的固定端口。认证在建立内核连接前完成，不能把口令
//! 写入内核 YAML、导出地址或诊断记录。HTTP Basic 和 SOCKS5 本身不提供链路加密。
use super::Gate;
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    hmac, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    io,
    net::IpAddr,
    num::NonZeroU32,
    sync::{LazyLock, OnceLock},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Verifier {
    pub(super) username: String,
    salt: [u8; 16],
    hash: [u8; 32],
}

const ITERATIONS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
impl Verifier {
    pub(super) fn check(&self) -> Result<(), String> {
        if self.username.trim().is_empty()
            || self.username.len() > 128
            || self.username.contains(':')
            || self.username.chars().any(char::is_control)
        {
            return Err("用户名限 1 至 128 字节，不能含冒号或控制字符".into());
        }
        Ok(())
    }
    pub(super) fn new(username: String, password: &[u8]) -> Result<Self, String> {
        if !(8..=255).contains(&password.len()) || password.iter().any(u8::is_ascii_control) {
            return Err("密码需为 8 至 255 字节，不能含控制字符".into());
        }
        let mut value = Self {
            username,
            salt: [0; 16],
            hash: [0; 32],
        };
        value.check()?;
        SystemRandom::new()
            .fill(&mut value.salt)
            .map_err(|_| "无法生成认证凭据")?;
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ITERATIONS,
            &value.salt,
            password,
            &mut value.hash,
        );
        Ok(value)
    }
}

pub(super) struct Login {
    saved: Verifier,
    cached: OnceLock<hmac::Tag>,
}
impl Login {
    pub(super) fn new(saved: Verifier) -> Self {
        Self {
            saved,
            cached: OnceLock::new(),
        }
    }

    async fn matches(&self, username: &[u8], password: Vec<u8>) -> bool {
        if username != self.saved.username.as_bytes() || !(8..=255).contains(&password.len()) {
            return false;
        }
        // 首次成功校验后仅缓存本进程随机密钥下的 HMAC。短连接复用校验结果，
        // 不把原始口令留在内存缓存，也不会把可离线快速猜测的摘要写入磁盘。
        static KEY: LazyLock<Option<hmac::Key>> =
            LazyLock::new(|| hmac::Key::generate(hmac::HMAC_SHA256, &SystemRandom::new()).ok());
        if let (Some(key), Some(tag)) = (KEY.as_ref(), self.cached.get()) {
            return hmac::verify(key, &password, tag.as_ref()).is_ok();
        }
        // 只让少量慢验证同时运行，防止未知客户端耗尽全部转发工作线程。
        static WORK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);
        let Ok(permit) = WORK.try_acquire() else {
            return false;
        };
        let saved = self.saved.clone();
        let verified = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            pbkdf2::verify(
                pbkdf2::PBKDF2_HMAC_SHA256,
                ITERATIONS,
                &saved.salt,
                &password,
                &saved.hash,
            )
            .ok()
            .map(|()| KEY.as_ref().map(|key| hmac::sign(key, &password)))
        })
        .await;
        let Ok(Some(tag)) = verified else {
            return false;
        };
        if let Some(tag) = tag {
            let _ = self.cached.set(tag);
        }
        true
    }
}

fn deny() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

/// Raw 不改变原始协议。Socks 仅已完成客户端认证，需要向内核重新发起免密问候。
/// Http 是已移除认证字段的首个请求，保留与请求头一并抵达的实际内容。
pub(crate) enum Preface {
    Raw,
    Socks([u8; 2]),
    Http(Vec<u8>),
}

impl Gate {
    pub(crate) async fn authorize(
        &self,
        client: &mut TcpStream,
        ip: IpAddr,
        first: u8,
    ) -> io::Result<Preface> {
        if !self.allows(ip, false) {
            return Err(deny());
        }
        let login = self.auth.as_ref().filter(|_| !ip.is_loopback());
        if first == 5 && (login.is_some() || self.metered()) {
            return socks(client, login).await;
        }
        match login {
            Some(auth) => http(client, auth).await,
            None => Ok(Preface::Raw),
        }
    }
}

async fn field(stream: &mut TcpStream) -> io::Result<Vec<u8>> {
    let size = stream.read_u8().await? as usize;
    if size == 0 {
        return Err(deny());
    }
    let mut bytes = vec![0; size];
    stream.read_exact(&mut bytes).await?;
    Ok(bytes)
}

async fn socks(client: &mut TcpStream, login: Option<&Login>) -> io::Result<Preface> {
    if client.read_u8().await? != 5 {
        return Err(deny());
    }
    let methods = field(client).await?;
    let wanted = if login.is_some() { 2 } else { 0 };
    if !methods.contains(&wanted) {
        client.write_all(&[5, 255]).await?;
        return Err(deny());
    }
    if let Some(login) = login {
        client.write_all(&[5, 2]).await?;
        if client.read_u8().await? != 1 {
            return Err(deny());
        }
        let user = field(client).await?;
        let pass = field(client).await?;
        if !login.matches(&user, pass).await {
            client.write_all(&[1, 1]).await?;
            return Err(deny());
        }
    }
    // 免密回环探测和远端成功回复都等实际内核确认后再发，防止把失联误判为健康。
    Ok(Preface::Socks(if login.is_some() {
        [1, 0]
    } else {
        [5, 0]
    }))
}

struct Basic {
    name: Vec<u8>,
    pass: Vec<u8>,
    request: Vec<u8>,
}
fn credentials(buf: &[u8]) -> Option<Basic> {
    let mut headers = [httparse::EMPTY_HEADER; 128];
    let mut req = httparse::Request::new(&mut headers);
    let httparse::Status::Complete(end) = req.parse(buf).ok()? else {
        return None;
    };
    let method = req.method?;
    let target = req.path?;
    if method != "CONNECT" && !target.starts_with("http://") && !target.starts_with("https://") {
        return None;
    }
    let mut credential = None;
    let mut request = format!("{method} {target} HTTP/1.{}\r\n", req.version?).into_bytes();
    for h in req.headers.iter() {
        if h.name.eq_ignore_ascii_case("Proxy-Authorization") {
            if credential.is_some() {
                return None;
            }
            let (kind, encoded) = std::str::from_utf8(h.value).ok()?.split_once(' ')?;
            if !kind.eq_ignore_ascii_case("Basic") || encoded.len() > 520 {
                return None;
            }
            credential = Some(STANDARD.decode(encoded.trim()).ok()?);
        } else if !h.name.eq_ignore_ascii_case("Proxy-Connection")
            && !h.name.eq_ignore_ascii_case("Connection")
        {
            request.extend_from_slice(h.name.as_bytes());
            request.extend_from_slice(b": ");
            request.extend_from_slice(h.value);
            request.extend_from_slice(b"\r\n");
        }
    }
    let decoded = credential?;
    let pos = decoded.iter().position(|b| *b == b':')?;
    if method != "CONNECT" {
        // 普通 HTTP 客户端每次请求单独认证，避免跨站复用带认证的代理连接。
        request.extend_from_slice(b"Connection: close\r\nProxy-Connection: close\r\n");
    }
    request.extend_from_slice(b"\r\n");
    request.extend_from_slice(&buf[end..]);
    Some(Basic {
        name: decoded[..pos].to_vec(),
        pass: decoded[pos + 1..].to_vec(),
        request,
    })
}

async fn http(client: &mut TcpStream, auth: &Login) -> io::Result<Preface> {
    const LIMIT: usize = 16 * 1024;
    let mut buf = Vec::with_capacity(1024);
    let mut part = [0; 1024];
    while buf.len() < LIMIT {
        let start = buf.len().saturating_sub(3);
        let avail = (LIMIT - buf.len()).min(part.len());
        let n = client.read(&mut part[..avail]).await?;
        if n == 0 {
            return Err(deny());
        }
        buf.extend_from_slice(&part[..n]);
        if buf[start..].windows(4).any(|v| v == b"\r\n\r\n") {
            if let Some(creds) = credentials(&buf)
                && auth.matches(&creds.name, creds.pass).await
            {
                return Ok(Preface::Http(creds.request));
            }
            break;
        }
    }
    client.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"PortShunt\", charset=\"UTF-8\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await?;
    Err(deny())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn http_credentials_never_cross_the_local_boundary() {
        let raw = b"CONNECT local:443 HTTP/1.1\r\nHost: local:443\r\npRoXy-AuthorizatioN: Basic YTpi\r\n\r\n\x16\x03\x01";
        let c = credentials(raw).unwrap();
        assert_eq!(c.name, b"a");
        assert_eq!(c.pass, b"b");
        assert_eq!(
            c.request,
            b"CONNECT local:443 HTTP/1.1\r\nHost: local:443\r\n\r\n\x16\x03\x01"
        );
        for v in [
            "GET / HTTP/1.1\r\nProxy-Authorization: Basic YTpi\r\n\r\n",
            "CONNECT h:1 HTTP/1.1\r\nProxy-Authorization: Basic YTpi\r\nProxy-Authorization: Basic YTpi\r\n\r\n",
            "CONNECT h:1 HTTP/1.1\r\nProxy-Authorization: Digest YTpi\r\n\r\n",
        ] {
            assert!(credentials(v.as_bytes()).is_none());
        }
    }
}
