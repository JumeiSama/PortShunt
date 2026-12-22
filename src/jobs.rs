//! 后台任务由桌面进程持有，隐藏窗口或切换页面不会让相同任务重复执行。
use crate::{api::AppContext, state::ProxyNode};
use serde_json::{Value, json};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use tokio::task::JoinSet;

pub(crate) const DEFAULT_TARGET: &str = "https://www.gstatic.com/generate_204";

pub(crate) async fn latency(local_port: u16) -> Result<u64, String> {
    let started = Instant::now();
    {
        // 实际目标是 HTTPS。只注册 HTTP 代理时 reqwest 会绕过节点，返回本机网络的延迟。
        let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{local_port}"))
            .map_err(|e| e.to_string())?;
        let response = reqwest::Client::builder()
            .no_proxy()
            .proxy(proxy)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|e| e.to_string())?
            .get(DEFAULT_TARGET)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    "连接超时（8 秒）".into()
                } else if e.is_connect() {
                    "无法通过当前端口建立 HTTPS 连接".into()
                } else {
                    e.without_url().to_string()
                }
            })?;
        if response.status().as_u16() != 204 {
            return Err(format!("期望 HTTP 204，实际收到 {}", response.status()));
        }
        Ok(started.elapsed().as_millis() as u64)
    }
}
async fn measure(node: ProxyNode) -> (ProxyNode, i64, Option<String>) {
    match latency(node.local_port).await {
        Ok(ms) => (node, ms as i64, None),
        Err(err) => (node, -1, Some(err)),
    }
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
    let snapshot = context.store.snapshot();
    if !snapshot.running {
        return Err("请先启动代理服务".into());
    }
    if context.cores.pending_restart(&snapshot) {
        return Err("请先重启服务以应用节点和分流变更".into());
    }
    let (_, listeners) = context.cores.system_status();
    let mut nodes = snapshot
        .nodes
        .iter()
        .filter(|n| {
            n.enabled
                && listeners.get(&n.id) == Some(&n.local_port)
                && !crate::advanced::port_blocked(&snapshot, n)
        })
        .cloned();
    let mut tasks = JoinSet::new();
    let mut results = Vec::new();
    loop {
        // 大订阅分批并发，避免同时发出几百个连接。服务切换后丢弃迟到的测量值。
        if context.cores.generation.load(Ordering::SeqCst) != generation {
            return Err("代理服务发生变化，测速已取消".into());
        }
        while tasks.len() < 6 {
            let Some(node) = nodes.next() else {
                break;
            };
            tasks.spawn(measure(node));
        }
        let Some(done) = tasks.join_next().await else {
            break;
        };
        let (node, delay, error) = done.map_err(|e| e.to_string())?;
        let mut state = context.store.data.write().unwrap();
        if !state.running || context.cores.generation.load(Ordering::SeqCst) != generation {
            return Err("服务已停止，测速已取消".into());
        }
        if let Some(index) = state.nodes.iter().position(|n| {
            n.id == node.id && n.enabled && n.local_port == node.local_port && n.proxy == node.proxy
        }) {
            let target = &state.nodes[index];
            if !same_path(&snapshot, &node, &state, target) {
                continue;
            }
            // 端口归属可能仍是原节点，但用户显式授权的智能线路已切至候选出口。
            // 质量记录必须归入本次实测的实际出口，失效链路不产生误导性的失败样本。
            let exit = crate::advanced::port_exit(&state, target);
            context
                .store
                .quality
                .lock()
                .unwrap()
                .record(&exit.id, u64::try_from(delay).ok());
            state.nodes[index].delay_ms = Some(delay);
            results.push(json!({"id":node.id,"name":node.name,"success":error.is_none(),"delayMs":delay,"error":error}));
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
