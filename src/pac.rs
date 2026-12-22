//! PAC 只随系统代理存活。脚本由普通进程在独立回环端口提供，系统服务仅有能力
//! 指定固定格式的本机 URL。订阅、规则扩展和配置预览都不能注入脚本。
use axum::{
    Router,
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::get,
};
use serde::{Deserialize, Serialize};
use std::{net::TcpListener, sync::Arc, thread};
use tokio::sync::oneshot;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub script: String,
}
impl Settings {
    pub fn check(&self) -> Result<(), String> {
        if self.script.len() > 32768 || self.script.contains('\0') {
            return Err("PAC 脚本限 32 KiB，不能包含空字符".into());
        }
        if !self.script.trim().is_empty()
            && (!self.script.contains("FindProxyForURL") || !self.script.contains("{{PROXY}}"))
        {
            return Err("自定义 PAC 需要 FindProxyForURL 和 {{PROXY}} 占位符".into());
        }
        Ok(())
    }
    fn render(&self, port: u16, extra: &[String]) -> Result<String, String> {
        self.check()?;
        // 用 JSON 处理引号和转义，不将用户输入拼接为可执行表达式。显式覆盖的脚本
        // 原样交给系统 PAC 运行时，应用本身和管理员服务都不执行 JavaScript。
        let proxy = format!("PROXY 127.0.0.1:{port}");
        if !self.script.trim().is_empty() {
            return Ok(self.script.replace("{{PROXY}}", &proxy));
        }
        let bypass = serde_json::to_string(extra).map_err(|_| "无法生成 PAC 绕过列表")?;
        Ok(format!(
            r#"function FindProxyForURL(url, host) {{
    host = host.toLowerCase();
    if (host === "localhost" || host === "::1" || host === "[::1]" || shExpMatch(host,"127.*")) return "DIRECT";
    var bypass = {bypass};
    for (var i=0; i<bypass.length; i++) {{
        if (shExpMatch(host, bypass[i].toLowerCase())) return "DIRECT";
    }}
    return "{proxy}";
}}"#
        ))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub port: u16,
    pub token: String,
}
impl Endpoint {
    pub fn validate(&self) -> Result<(), String> {
        if self.port < 1024
            || self.token.len() != 32
            || !self.token.as_bytes().iter().all(u8::is_ascii_hexdigit)
        {
            return Err("本机 PAC 地址无效".into());
        }
        Ok(())
    }
    fn path(&self) -> String {
        format!("/{}.pac", self.token)
    }
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}{}", self.port, self.path())
    }
}

pub struct Server {
    pub endpoint: Endpoint,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Server {
    pub fn start(settings: &Settings, proxy_port: u16, extra: &[String]) -> Result<Self, String> {
        let script = Arc::new(settings.render(proxy_port, extra)?);
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| "本机 PAC 监听失败")?;
        listener
            .set_nonblocking(true)
            .map_err(|_| "PAC 监听初始化失败")?;
        let addr = listener.local_addr().map_err(|_| "无法读取 PAC 监听地址")?;
        let endpoint = Endpoint {
            port: addr.port(),
            token: crate::state::new_id(),
        };
        endpoint.validate()?;
        let host = addr.to_string();
        let router = Router::new().route(
            &endpoint.path(),
            get(move |headers: HeaderMap| {
                let allowed = headers
                    .get(header::HOST)
                    .is_some_and(|v| v == host.as_str());
                let script = script.clone();
                async move {
                    if !allowed {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                    (
                        [
                            (
                                header::CONTENT_TYPE,
                                "application/x-ns-proxy-autoconfig; charset=utf-8",
                            ),
                            (header::CACHE_CONTROL, "no-store"),
                            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                        ],
                        script.as_ref().clone(),
                    )
                        .into_response()
                }
            }),
        );
        let (tx, rx) = oneshot::channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "无法启动 PAC 服务")?;
        let tcp = {
            let _enter = runtime.enter();
            tokio::net::TcpListener::from_std(listener).map_err(|_| "无法注册 PAC 端口")?
        };
        // 不在退出时等待浏览器的空闲长连接。系统恢复完成后关闭任务，端口即可被回收。
        let handle = thread::Builder::new()
            .name("portshunt-pac".into())
            .spawn(move || {
                runtime.block_on(async move {
                    tokio::select! {_ = rx=>{},_ = axum::serve(tcp, router).into_future()=>{}}
                })
            })
            .map_err(|_| "无法创建 PAC 服务线程")?;
        Ok(Self {
            endpoint,
            shutdown: Some(tx),
            thread: Some(handle),
        })
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(stop) = self.shutdown.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn pac_serves_one_loopback_path_and_stops() {
        let s = Server::start(&Settings::default(), 40001, &["*.example.org".into()]).unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let url = s.endpoint.url();
        let res = client.get(&url).send().await.unwrap();
        assert!(
            res.headers()["content-type"]
                .to_str()
                .unwrap()
                .contains("x-ns-proxy-autoconfig")
        );
        let text = res.text().await.unwrap();
        assert!(text.contains("PROXY 127.0.0.1:40001") && text.contains("*.example.org"));
        assert_eq!(
            client
                .get(&url)
                .header("Host", "another.test")
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
        assert_eq!(
            client.get(format!("{url}x")).send().await.unwrap().status(),
            404
        );
        drop(s);
        assert!(client.get(&url).send().await.is_err());
        let mut settings = Settings {
            enabled: true,
            script: "function FindProxyForURL(url,host){return '{{PROXY}}'}".into(),
        };
        assert!(
            settings
                .render(40002, &[])
                .unwrap()
                .contains("PROXY 127.0.0.1:40002")
        );
        settings.script = "bad".into();
        assert!(settings.check().is_err());
    }
}
