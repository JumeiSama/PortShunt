//! 后台任务由桌面进程持有，隐藏窗口或切换页面不会让相同任务重复执行。
use crate::{api::AppContext, state::ProxyNode};
use serde_json::{Value, json};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use tokio::task::JoinSet;

pub(crate) const DEFAULT_TARGET: &str = "https://www.gstatic.com/generate_204";

const PROBE_BUDGET: Duration = Duration::from_secs(8);

/// 一轮只写入一个质量样本。只有两次都成功且确认复用了连接时，才保留额外的首连值。
/// 单次成功沿用旧版的 delayMs，旧配置也就不会被错当成复用结果。
#[derive(Debug)]
pub(crate) struct Latency {
    pub ms: u64,
    pub first_ms: Option<u64>,
}

pub(crate) async fn latency(local_port: u16) -> Result<Latency, String> {
    measure(local_port, DEFAULT_TARGET, PROBE_BUDGET).await
}

async fn measure(local_port: u16, url: &str, budget: Duration) -> Result<Latency, String> {
    // 每个端口有自己的连接池。HTTPS 也必须过指定入口，这样会实际经过端口策略、
    // 前置链和候选出口，不能用本机直连或另一个端口已建立的连接代替。
    let proxy =
        reqwest::Proxy::all(format!("http://127.0.0.1:{local_port}")).map_err(|e| e.to_string())?;
    measure_proxy(proxy, url, budget, true).await
}

// 首页、代理组、代理链与固定端口共用同一把计时尺。每次独建连接池，保证第一轮
// 不会从上次测试借连接。只复用第二次确实命中相同 socket 的观测，禁止自动重试。
pub(crate) async fn probe(proxy: reqwest::Proxy, url: &str) -> Result<Latency, String> {
    measure_proxy(proxy, url, PROBE_BUDGET, url == DEFAULT_TARGET).await
}
async fn measure_proxy(
    proxy: reqwest::Proxy,
    url: &str,
    budget: Duration,
    require_204: bool,
) -> Result<Latency, String> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .proxy(proxy)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .map_err(|e| e.to_string())?;

    // 从发起请求到收到 204 响应头计时，不包含任务排队或创建客户端的时间。
    // 两次请求共用原有的 8 秒预算，慢节点不会把整批测试的超时上限翻倍。
    let start = Instant::now();
    let request = || async {
        let remaining = budget.saturating_sub(start.elapsed());
        let timeout = || "连接超时（8 秒）".to_string();
        if remaining.is_zero() {
            return Err(timeout());
        }
        let sent = Instant::now();
        // 自定义网址可能返回大文件。用 HEAD 避免测速下载正文、占住连接池。
        let request = if require_204 {
            client.get(url)
        } else {
            client.head(url)
        };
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
        if require_204 && response.status() != reqwest::StatusCode::NO_CONTENT {
            return Err(format!("期望 HTTP 204，实际收到 {}", response.status()));
        }
        if !require_204 && !response.status().is_success() && !response.status().is_redirection() {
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
        Ok((ms, socket, closing))
    };

    let (first, connection, closing) = request().await?;
    if !closing
        && connection.is_some()
        && let Ok((second, reused, _)) = request().await
        && connection == reused
    {
        return Ok(Latency {
            ms: second,
            first_ms: Some(first),
        });
    }
    // 首次请求已经验证过出口。后续超时、非 204 或重连时明确标作仅首连。
    Ok(Latency {
        ms: first,
        first_ms: None,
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
    loop {
        // 大订阅分批并发，避免同时发出几百个连接。服务切换后丢弃迟到的测量值。
        if context.cores.generation.load(Ordering::SeqCst) != generation {
            return Err("代理服务发生变化，测速已取消".into());
        }
        while tasks.len() < 6 {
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
            if first.is_some() || error.is_some() {
                context
                    .store
                    .quality
                    .lock()
                    .unwrap()
                    .record(&exit.id, u64::try_from(delay).ok());
            }
            state.nodes[index].delay_ms = Some(delay);
            state.nodes[index].first_delay_ms = first;
            results.push(json!({"id":node.id,"name":node.name,"success":error.is_none(),"delayMs":delay,"firstDelayMs":first,"error":error}));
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
        if let Err(e) = test(&context).await {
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

    // 保留域名不能直连。让回环 HTTP 代理直接模拟 204，检查请求目标和 TCP 复用，
    // 无需依赖外网、用户的任何订阅或特定的测试机器响应速度。
    async fn simulate(rounds: &[(u64, u16)], budget: Duration) -> Result<Latency, String> {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let fixture = async {
            let (stream, _) = server.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            for &(delay, status) in rounds {
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                assert_eq!(line.trim(), "GET http://test.invalid/probe HTTP/1.1");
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
        let (sample, ()) = tokio::time::timeout(Duration::from_secs(6), async {
            tokio::join!(measure(port, "http://test.invalid/probe", budget), fixture)
        })
        .await
        .unwrap();
        sample
    }

    #[tokio::test]
    async fn ports_reuse_a_single_connection_without_choosing_the_minimum() {
        let fast = simulate(&[(420, 204), (35, 204)], PROBE_BUDGET)
            .await
            .unwrap();
        println!("first={:?} ms, reused={} ms", fast.first_ms, fast.ms);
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
