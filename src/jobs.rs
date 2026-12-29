//! 后台任务由桌面进程持有，隐藏窗口或切换页面不会让相同任务重复执行。
use crate::{api::AppContext, state::ProxyNode};
use serde_json::{Value, json};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use tokio::task::JoinSet;
use url::{Host, Url};

pub(crate) const DEFAULT_TARGET: &str = "https://www.gstatic.com/generate_204";

const PROBE_BUDGET: Duration = Duration::from_secs(8);

// 手动测速与 FlClash 的任务池采用同样的 32 路上限，首批无需等待前 8 个节点
// 返回再逐档扩容。反馈只调整后续入队数量，慢网仍可退回 8 路，不截断在途请求。
pub(crate) struct ProbeWindow {
    pub limit: usize,
    completed: usize,
    quick: usize,
}
impl ProbeWindow {
    const MAX: usize = 32;
    const MIN: usize = 8;
    pub fn new() -> Self {
        Self {
            limit: Self::MAX,
            completed: 0,
            quick: 0,
        }
    }

    pub fn observe(&mut self, first_ms: Option<u64>) {
        self.completed += 1;
        self.quick += usize::from(first_ms.is_some_and(|ms| ms <= 1500));
        // 按首连判断拥塞，不用排队时间或第二次请求的低延迟放大拨号压力。
        if self.completed < 8 {
            return;
        }
        if self.quick * 4 >= self.completed * 3 {
            self.limit = (self.limit + 8).min(Self::MAX);
        } else if self.quick * 2 < self.completed {
            self.limit = (self.limit / 2).max(Self::MIN);
        }
        self.completed = 0;
        self.quick = 0;
    }
}

// 订阅提供的组地址和用户手动输入的地址采用同一规则。导入时忽略不可用的
// 可选组地址，避免一个组的错误配置阻止其余所有分组测速。
pub(crate) fn public_target(input: &str) -> Result<Url, &'static str> {
    const ERROR: &str = "请填写公开的 HTTP 或 HTTPS 网址，不能包含账号、密码或片段";
    if input.len() > 2048 || input.contains(['\\', '#']) || input.chars().any(char::is_whitespace) {
        return Err(ERROR);
    }
    let url = Url::parse(input).map_err(|_| ERROR)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || !input.contains("://")
    {
        return Err(ERROR);
    }
    let public = match url.host() {
        Some(Host::Domain(d)) => {
            let host = d.trim_end_matches('.');
            host.contains('.')
                && ![".localhost", ".local", ".lan", ".internal", ".home.arpa"]
                    .iter()
                    .any(|end| host.ends_with(end))
        }
        Some(Host::Ipv4(ip)) => {
            !(ip.is_private()
                || ip.is_link_local()
                || ip.is_loopback()
                || ip.is_multicast()
                || ip.is_broadcast()
                || ip.octets()[0] == 0
                || ip.octets()[0] >= 240
                || (ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1])))
        }
        Some(Host::Ipv6(ip)) => (ip.segments()[0] & 0xe000) == 0x2000,
        None => false,
    };
    public.then_some(url).ok_or(ERROR)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResponsePolicy {
    NoContent,         // 固定端口和自动调度必须确认默认 204，防止认证页面被当成可用出口。
    SuccessOrRedirect, // 其他后台检测使用自定义 URL 时仍检查状态码。
    AnyHeaders,        // 手动统一延迟只测响应头往返，与 FlClash 的空状态码范围一致。
}

/// 一轮只写入一个质量样本。只有两次都成功且确认复用了连接时，才保留额外的首连值。
/// 单次成功沿用旧版的 delayMs，旧配置也就不会被错当成复用结果。
#[derive(Debug)]
pub(crate) struct Latency {
    pub ms: u64,
    pub first_ms: Option<u64>,
    pub retried: bool,
    // 手动统一延迟允许任何状态码，但只有两次都返回 204 的默认目标
    // 才能证明健康。避免把登录页或网关错误写入智能选路记录。
    pub verified_204: bool,
}

pub(crate) async fn latency(local_port: u16) -> Result<Latency, String> {
    measure(local_port, DEFAULT_TARGET, PROBE_BUDGET).await
}

async fn measure(local_port: u16, url: &str, budget: Duration) -> Result<Latency, String> {
    // 每个端口有自己的连接池。HTTPS 也必须过指定入口，这样会实际经过端口策略、
    // 前置链和候选出口，不能用本机直连或另一个端口已建立的连接代替。
    let proxy =
        reqwest::Proxy::all(format!("http://127.0.0.1:{local_port}")).map_err(|e| e.to_string())?;
    measure_proxy(proxy, url, budget, ResponsePolicy::NoContent).await
}

// 首页、代理组、代理链与固定端口共用同一把计时尺。每次独建连接池，保证第一轮
// 不会从上次测试借连接。只复用第二次确实命中相同 socket 的观测，禁止自动重试。
pub(crate) async fn probe(proxy: reqwest::Proxy, url: &str) -> Result<Latency, String> {
    let policy = if url == DEFAULT_TARGET {
        ResponsePolicy::NoContent
    } else {
        ResponsePolicy::SuccessOrRedirect
    };
    measure_proxy(proxy, url, PROBE_BUDGET, policy).await
}
// 手动测速的目标可能是非 204 的网页。与 FlClash 默认的空 expected-status 一致，
// 任意完整的 HTTP 响应头都能证明往返已完成，健康检查仍执行原有的状态码限制。
pub(crate) async fn manual_probe(proxy: reqwest::Proxy, url: &str) -> Result<Latency, String> {
    measure_proxy(proxy, url, PROBE_BUDGET, ResponsePolicy::AnyHeaders).await
}

// 多条线路共用入口时，某次握手可能先于总预算失败，也可能一直无响应。只给标准
// 204 目标一次重新建连的机会，原请求迟到仍然有效。两次尝试使用同一节点和截止时间。
async fn first_response<T, F: Future<Output = Result<T, String>>>(
    send: impl Fn() -> F,
    budget: Duration,
) -> Result<(T, bool), String> {
    let start = Instant::now();
    let mut first = std::pin::pin!(send());
    match tokio::time::timeout(budget / 2, &mut first).await {
        Ok(Ok(response)) => Ok((response, false)),
        Ok(Err(_)) => {
            // 避免在目标立即断开时连续撞击同一入口。
            tokio::time::sleep((budget / 32).min(Duration::from_millis(150))).await;
            send().await.map(|response| (response, true))
        }
        Err(_) => {
            // 拥塞时不再成倍加压。额外在途连接全应用最多四条，不排队，不延长 8 秒预算。
            static EXTRA: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
            let Ok(_slot) = EXTRA.try_acquire() else {
                return match first.await {
                    Err(_) if start.elapsed() < budget * 7 / 8 => send().await.map(|v| (v, true)),
                    result => result.map(|v| (v, false)),
                };
            };
            let mut retry = std::pin::pin!(send());
            tokio::select! {
                biased;
                result = &mut first => match result {
                    Ok(v) => Ok((v, false)),
                    Err(_) => retry.await.map(|v| (v, true)),
                },
                result = &mut retry => match result {
                    Ok(v) => Ok((v, true)),
                    Err(_) => first.await.map(|v| (v, false)),
                },
            }
        }
    }
}

async fn measure_proxy(
    proxy: reqwest::Proxy,
    url: &str,
    budget: Duration,
    policy: ResponsePolicy,
) -> Result<Latency, String> {
    // Concord 的 URL 测试用 HTTP/1.1 顺序发送两次 HEAD。这里也固定协议，
    // 避免目标支持 HTTP/2 时，连接协商与复用方式不同而影响两端读数的可比性。
    let client = reqwest::Client::builder()
        .http1_only()
        .http1_title_case_headers()
        .no_proxy()
        .proxy(proxy)
        .user_agent("Go-http-client/1.1")
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .map_err(|e| e.to_string())?;

    // 从发起请求到收到 HTTP 响应头计时，不包含任务排队或创建客户端的时间。
    // 两次请求共用原有的 8 秒预算，慢节点不会把整批测试的超时上限翻倍。
    let start = Instant::now();
    let client = &client;
    let request = |limit: Duration| async move {
        let remaining = budget.saturating_sub(start.elapsed()).min(limit);
        let timeout = || "连接超时（8 秒）".to_string();
        if remaining.is_zero() {
            return Err(timeout());
        }
        let sent = Instant::now();
        // 两轮都用 HEAD，响应头到达即停止计时，避免下载正文或跟随跳转。
        let request = client.head(url);
        let response = request.timeout(remaining).send().await.map_err(|e| {
            if e.is_timeout() {
                timeout()
            } else if e.is_connect() {
                "无法通过当前端口建立 HTTPS 连接".into()
            } else {
                e.without_url().to_string()
            }
        })?;
        let ms = sent.elapsed().as_millis().max(1) as u64;
        if policy == ResponsePolicy::NoContent
            && response.status() != reqwest::StatusCode::NO_CONTENT
        {
            return Err(format!("期望 HTTP 204，实际收到 {}", response.status()));
        }
        if policy == ResponsePolicy::SuccessOrRedirect
            && !response.status().is_success()
            && !response.status().is_redirection()
        {
            return Err(format!("测速网址返回 HTTP {}", response.status()));
        }
        // 同一个 Client 仍可能在对方关闭连接后重新拨号。核对 TCP 两端地址（含
        // 临时源端口），只把同一条隧道上的第二个响应标为复用，不能简单取较小值。
        let socket = response
            .extensions()
            .get::<hyper_util::client::legacy::connect::HttpInfo>()
            .map(|info| (info.local_addr(), info.remote_addr()));
        let closing = response
            .headers()
            .get(reqwest::header::CONNECTION)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value
                    .split(',')
                    .any(|v| v.trim().eq_ignore_ascii_case("close"))
            });
        Ok((
            ms,
            socket,
            closing,
            response.status() == reqwest::StatusCode::NO_CONTENT,
        ))
    };

    // 自定义网址、固定端口与后台健康检查保持原请求次数。没有拿到 HTTP 响应头才可补测。
    let ((first, connection, closing, first_ok), retried) = if policy == ResponsePolicy::AnyHeaders
        && matches!(url, DEFAULT_TARGET | "http://www.gstatic.com/generate_204")
    {
        first_response(|| request(budget), budget).await?
    } else {
        (request(budget).await?, false)
    };
    // 已经收到有效响应后，复用探测不应占满余下的整个窗口。按首连耗时留出
    // 抖动余量；固定端口、智能组仍沿用原预算和严格的状态码校验。
    let reuse_limit = if policy == ResponsePolicy::AnyHeaders {
        Duration::from_millis((first * 3).clamp(1500, 3500))
    } else {
        budget
    };
    if !closing
        && connection.is_some()
        && let Ok((second, reused, _, second_ok)) = request(reuse_limit).await
        && connection == reused
    {
        return Ok(Latency {
            ms: second,
            first_ms: Some(first),
            retried,
            verified_204: first_ok && second_ok,
        });
    }
    // 二次请求失败、超时或被迫换连接时，首个响应依然有效。只返回那次真实耗时，
    // 不能把第二次等待累加给首连，也不能把成功的首连变成整条线路超时。
    Ok(Latency {
        ms: first,
        first_ms: None,
        retried,
        verified_204: false,
    })
}

// 记录检测时的实际监听版本，用于排除同一号码在排队期间被重绑、切回或耗尽配额的情况。
// 仅索引已启用且属于选择范围的节点，避免给每个检测任务额外复制完整的代理凭据。
pub(crate) struct Target {
    pub index: usize,
    tag: String,
}
impl Target {
    pub fn current(&self, context: &AppContext, node: &ProxyNode) -> bool {
        context
            .cores
            .fixed_binding(&node.id)
            .is_some_and(|(port, tag)| port == node.local_port && tag == self.tag)
    }
}
pub(crate) fn targets(
    context: &AppContext,
    state: &crate::state::AppState,
    ids: Option<&std::collections::HashSet<String>>,
) -> Vec<Target> {
    state
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(index, n)| {
            if !n.enabled
                || ids.is_some_and(|ids| !ids.contains(&n.id))
                || crate::advanced::port_blocked(state, n)
            {
                return None;
            }
            let (port, tag) = context.cores.fixed_binding(&n.id)?;
            (n.local_port == port).then_some(Target { index, tag })
        })
        .collect()
}

/// 增量换绑不会重启内核。除 generation 外还必须比较每一跳的实际凭据与次序。
pub(crate) fn same_path(
    a: &crate::state::AppState,
    left: &ProxyNode,
    b: &crate::state::AppState,
    right: &ProxyNode,
) -> bool {
    let (Ok(before), Ok(after)) = (
        crate::advanced::port_path(a, left),
        crate::advanced::port_path(b, right),
    ) else {
        return false;
    };
    before.len() == after.len()
        && before
            .iter()
            .zip(after)
            .all(|(l, r)| l.id == r.id && l.proxy == r.proxy)
}

pub async fn test(context: &AppContext) -> Result<Vec<Value>, String> {
    test_ports(context, true, |_| {}).await
}

// 主动测试可逐行推送；后台定时任务仍限制在 6 路，避免与用户的日常连接争用带宽。
// 从固定端口实际拨号，继续执行该入口的规则、认证、配额与严格的 204 校验。
pub(crate) async fn test_ports(
    context: &AppContext,
    manual: bool,
    mut progress: impl FnMut(&Value),
) -> Result<Vec<Value>, String> {
    let _guard = context
        .cores
        .testing
        .try_lock()
        .map_err(|_| "正在测速，请稍后再试")?;
    let generation = context.cores.generation.load(Ordering::SeqCst);
    let (snapshot, mut nodes) = {
        let state = context.store.data.read().unwrap();
        if !state.running {
            return Err("请先启动代理服务".into());
        }
        if context.cores.pending_restart(&state) {
            return Err("请先重启服务以应用节点和分流变更".into());
        }
        (state.clone(), targets(context, &state, None).into_iter())
    };
    let mut tasks = JoinSet::new();
    let mut results = Vec::new();
    let mut window = ProbeWindow::new();
    loop {
        // 大订阅分批并发，避免同时发出几百个连接。服务切换后丢弃迟到的测量值。
        if context.cores.generation.load(Ordering::SeqCst) != generation {
            return Err("代理服务发生变化，测速已取消".into());
        }
        while tasks.len() < if manual { window.limit } else { 6 } {
            let Some(target) = nodes.next() else {
                break;
            };
            let node = &snapshot.nodes[target.index];
            if !target.current(context, node) {
                continue;
            }
            let port = node.local_port;
            tasks.spawn(async move { (target, latency(port).await) });
        }
        let Some(done) = tasks.join_next().await else {
            break;
        };
        let (measurement, result) = done.map_err(|e| e.to_string())?;
        let node = &snapshot.nodes[measurement.index];
        window.observe(
            result
                .as_ref()
                .ok()
                .map(|sample| sample.first_ms.unwrap_or(sample.ms)),
        );
        let (delay, first, error) = match result {
            Ok(sample) => (sample.ms as i64, sample.first_ms, None),
            Err(err) => (-1, None, Some(err)),
        };
        let mut state = context.store.data.write().unwrap();
        if !state.running || context.cores.generation.load(Ordering::SeqCst) != generation {
            return Err("服务已停止，测速已取消".into());
        }
        if let Some(index) = state.nodes.iter().position(|n| {
            n.id == node.id && n.enabled && n.local_port == node.local_port && n.proxy == node.proxy
        }) {
            let target = &state.nodes[index];
            if !measurement.current(context, node) || !same_path(&snapshot, node, &state, target) {
                continue;
            }
            // 端口归属可能仍是原节点，但用户显式授权的智能线路已切至候选出口。
            // 质量记录必须归入本次实测的实际出口，失效链路不产生误导性的失败样本。
            let exit = crate::advanced::port_exit(&state, target);
            // 首连成功但无法复用时保留诊断信息，不让它拉高平均值、抖动或触发误切换。
            // 固定端口可以按目标直连或拒绝。此时端口读数仍然有效，却不能断言
            // 请求经过某一节点，避免把本地直连的速度或策略拒绝写入节点选优历史。
            if state.port_rules.is_empty() && (first.is_some() || error.is_some()) {
                context
                    .store
                    .quality
                    .lock()
                    .unwrap()
                    .record(&exit.id, u64::try_from(delay).ok());
            }
            state.nodes[index].delay_ms = Some(delay);
            state.nodes[index].first_delay_ms = first;
            let row = json!({"id":node.id,"name":node.name,"port":node.local_port,"success":error.is_none(),"delayMs":delay,"firstDelayMs":first,"error":error});
            drop(state);
            progress(&row);
            results.push(row);
        }
    }
    if results.is_empty() {
        return Err("当前没有正在监听的节点".into());
    }
    context.store.save()?;
    let success = results.iter().filter(|v| v["success"] == true).count();
    context
        .store
        .log(format!("[测速] 成功 {success} / {} 个节点", results.len()));
    Ok(results)
}

pub async fn schedule_tests(context: AppContext) {
    let mut previous = None;
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let (minutes, running) = {
            let state = context.store.data.read().unwrap();
            (state.settings.test_minutes, state.running)
        };
        if minutes == 0 || !running {
            previous = None;
            continue;
        }
        let key = (minutes, context.cores.generation.load(Ordering::SeqCst));
        if previous.is_some_and(|(k, at): ((u32, u64), Instant)| {
            k == key && at.elapsed() < Duration::from_secs(60 * u64::from(minutes))
        }) {
            continue;
        }
        if let Err(e) = test_ports(&context, false, |_| {}).await {
            context.store.log(format!("[自动测速] {e}"));
        }
        previous = Some((key, Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    #[test]
    fn manual_window_starts_full_and_recovers_after_congestion() {
        let mut window = ProbeWindow::new();
        assert_eq!(window.limit, 32);
        for expected in [16, 8, 8] {
            for first in [
                None,
                None,
                None,
                Some(2000),
                Some(2400),
                Some(1),
                Some(50),
                Some(250),
            ] {
                window.observe(first);
            }
            assert_eq!(window.limit, expected);
        }
        for expected in [16, 24, 32, 32] {
            for _ in 0..8 {
                window.observe(Some(300));
            }
            assert_eq!(window.limit, expected);
        }
    }

    // 保留域名不能直连。让回环 HTTP 代理直接模拟 204，检查请求目标和 TCP 复用，
    // 无需依赖外网、用户的任何订阅或特定的测试机器响应速度。
    async fn simulate(rounds: &[(u64, u16)], budget: Duration) -> Result<Latency, String> {
        simulate_policy(rounds, budget, ResponsePolicy::NoContent).await
    }
    async fn simulate_policy(
        rounds: &[(u64, u16)],
        budget: Duration,
        policy: ResponsePolicy,
    ) -> Result<Latency, String> {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let fixture = async {
            let (stream, _) = server.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            for &(delay, status) in rounds {
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                assert_eq!(line.trim(), "HEAD http://test.invalid/probe HTTP/1.1");
                loop {
                    line.clear();
                    assert!(reader.read_line(&mut line).await.unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(delay)).await;
                let response = format!("HTTP/1.1 {status} Test\r\nContent-Length: 0\r\n\r\n");
                let _ = reader.get_mut().write_all(response.as_bytes()).await;
            }
        };
        let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{port}")).unwrap();
        let (sample, ()) = tokio::time::timeout(Duration::from_secs(6), async {
            tokio::join!(
                measure_proxy(proxy, "http://test.invalid/probe", budget, policy),
                fixture
            )
        })
        .await
        .unwrap();
        sample
    }

    #[tokio::test]
    async fn standard_target_recovers_one_stalled_or_failed_first_request() {
        use std::sync::atomic::AtomicUsize;
        for (fail_fast, second_works) in [(true, true), (false, true), (false, false)] {
            let attempts = AtomicUsize::new(0);
            let gate = tokio::sync::Notify::new();
            let send = || async {
                if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                    if fail_fast {
                        return Err("early".to_string());
                    }
                    gate.notified().await;
                    return Ok(1);
                }
                if second_works {
                    return Ok(2);
                }
                gate.notify_one();
                Err("second".to_string())
            };
            let sample = tokio::time::timeout(
                Duration::from_secs(2),
                first_response(send, Duration::from_millis(160)),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(sample, if second_works { (2, true) } else { (1, false) });
            assert_eq!(attempts.into_inner(), 2);
        }
    }

    #[tokio::test]
    async fn default_http_retries_once_on_same_proxy_and_reuses_the_winning_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy =
            reqwest::Proxy::all(format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let serve = async {
            for attempt in 0..2 {
                let mut reader = BufReader::new(listener.accept().await.unwrap().0);
                for _ in 0..2 {
                    let mut head = String::new();
                    while !head.ends_with("\r\n\r\n") {
                        assert!(reader.read_line(&mut head).await.unwrap() > 0);
                    }
                    assert!(head.starts_with("HEAD http://www.gstatic.com/generate_204 "));
                    if attempt == 0 {
                        break;
                    }
                    reader
                        .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                        .await
                        .unwrap();
                }
            }
        };
        let probe = measure_proxy(
            proxy,
            "http://www.gstatic.com/generate_204",
            Duration::from_secs(2),
            ResponsePolicy::AnyHeaders,
        );
        let (sample, ()) =
            tokio::time::timeout(Duration::from_secs(4), async { tokio::join!(probe, serve) })
                .await
                .unwrap();
        let sample = sample.unwrap();
        assert!(sample.retried && sample.verified_204 && sample.first_ms.is_some());
    }

    #[tokio::test]
    async fn stalled_manual_attempts_share_one_budget_and_cancel_together() {
        use tokio::io::AsyncReadExt;
        for cancel in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy =
                reqwest::Proxy::all(format!("http://{}", listener.local_addr().unwrap())).unwrap();
            let budget = Duration::from_millis(1200);
            let started = Instant::now();
            let probe = tokio::spawn(async move {
                measure_proxy(
                    proxy,
                    "http://www.gstatic.com/generate_204",
                    budget,
                    ResponsePolicy::AnyHeaders,
                )
                .await
            });
            let deadline = tokio::time::Instant::now() + budget + Duration::from_millis(400);
            tokio::time::timeout_at(deadline, async {
                let mut original = BufReader::new(listener.accept().await.unwrap().0);
                let mut retry = BufReader::new(listener.accept().await.unwrap().0);
                for stream in [&mut original, &mut retry] {
                    let mut head = String::new();
                    while !head.ends_with("\r\n\r\n") {
                        assert!(stream.read_line(&mut head).await.unwrap() > 0);
                    }
                }
                if cancel {
                    probe.abort();
                    assert!(probe.await.unwrap_err().is_cancelled());
                } else {
                    assert!(probe.await.unwrap().unwrap_err().contains("超时"));
                    assert!(started.elapsed() >= budget - Duration::from_millis(10));
                }
                // 两条连接都应随同一个任务退出，不留下跑满新预算的后台补测。
                for stream in [&mut original, &mut retry] {
                    let mut buf = Vec::new();
                    if let Err(e) = stream.read_to_end(&mut buf).await {
                        assert_eq!(e.kind(), std::io::ErrorKind::ConnectionReset);
                    }
                }
            })
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn slow_second_head_keeps_the_first_reading_without_inflating_it() {
        // 首次返回 204，第二次拖过总预算。手动结果必须保留首连，不能报超时，
        // 也不能把等待时间写入复用延迟或智能选路样本。
        let sample = simulate_policy(
            &[(40, 204), (1000, 204)],
            Duration::from_millis(750),
            ResponsePolicy::AnyHeaders,
        )
        .await
        .unwrap();
        assert!((35..600).contains(&sample.ms), "{sample:?}");
        assert!(sample.first_ms.is_none() && !sample.verified_204);
        let timeout = simulate_policy(
            &[(800, 204)],
            Duration::from_millis(500),
            ResponsePolicy::AnyHeaders,
        )
        .await
        .unwrap_err();
        assert!(timeout.contains("超时"));
    }

    #[tokio::test]
    async fn ports_reuse_a_single_connection_without_choosing_the_minimum() {
        let fast = simulate(&[(420, 204), (35, 204)], PROBE_BUDGET)
            .await
            .unwrap();
        println!("first={:?} ms, reused={} ms", fast.first_ms, fast.ms);
        assert!(fast.verified_204);
        assert!(fast.first_ms.unwrap() >= 400 && fast.ms >= 30 && fast.ms < fast.first_ms.unwrap());
        let slow = simulate(&[(5, 204), (250, 204)], PROBE_BUDGET)
            .await
            .unwrap();
        assert!(slow.ms >= 240 && slow.ms > slow.first_ms.unwrap());
    }

    #[tokio::test]
    async fn ports_reject_false_success_and_label_incomplete_samples() {
        let err = simulate(&[(0, 302)], PROBE_BUDGET).await.unwrap_err();
        assert!(err.contains("302"));
        let invalid = simulate(&[(15, 204), (0, 200)], PROBE_BUDGET)
            .await
            .unwrap();
        assert!(invalid.ms >= 10 && invalid.first_ms.is_none());
        let late = simulate(&[(260, 204), (300, 204)], Duration::from_millis(450))
            .await
            .unwrap();
        assert!(late.ms >= 250 && late.first_ms.is_none());
    }
}
