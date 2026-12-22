//! 外部链接仅生成待确认草稿。保留在内存中、最多四份、五分钟后失效。
//! 不把令牌放入 URL 日志、前端查询串、通用状态或磁盘队列。
use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant},
};
use url::Url;

#[derive(Serialize, Clone, PartialEq, Eq)]
pub struct Draft {
    kind: &'static str,
    label: String,
    name: String,
    value: String,
}
static QUEUE: Mutex<VecDeque<(Instant, Draft)>> = Mutex::new(VecDeque::new());
fn current() -> std::sync::MutexGuard<'static, VecDeque<(Instant, Draft)>> {
    let mut items = QUEUE.lock().unwrap();
    items.retain(|(when, _)| when.elapsed() < Duration::from_secs(300));
    items
}
pub fn pending() -> bool {
    !current().is_empty()
}
pub fn take() -> Option<Draft> {
    current().pop_front().map(|(_, v)| v)
}
pub fn enqueue(s: &str) {
    if !s
        .get(..12)
        .is_some_and(|v| v.eq_ignore_ascii_case("portshunt://"))
    {
        return;
    }
    if let Ok(draft) = preview(s) {
        let mut items = current();
        if items.len() < 4 && !items.iter().any(|(_, v)| v == &draft) {
            items.push_back((Instant::now(), draft));
        }
    }
}
pub fn preview(s: &str) -> Result<Draft, String> {
    let bad = "请使用有效的订阅链接、节点链接或 PortShunt 导入链接";
    if s.is_empty() || s.len() > 16 * 1024 || s.chars().any(char::is_control) {
        return Err(bad.into());
    }
    let mut value = s.to_owned();
    let mut name = String::new();
    if s.get(..12)
        .is_some_and(|v| v.eq_ignore_ascii_case("portshunt://"))
    {
        let uri = Url::parse(s).map_err(|_| bad)?;
        if uri.host_str() != Some("import")
            || !matches!(uri.path(), "" | "/")
            || uri.fragment().is_some()
            || uri.port().is_some()
            || !uri.username().is_empty()
            || uri.password().is_some()
        {
            return Err(bad.into());
        }
        let mut source = None;
        let mut label = None;
        for (key, text) in uri.query_pairs() {
            match key.as_ref() {
                "url" if source.is_none() => source = Some(text.into_owned()),
                "name" if label.is_none() => label = Some(text.into_owned()),
                _ => return Err(bad.into()),
            }
        }
        value = source.ok_or(bad)?;
        name = label.unwrap_or_default();
    }
    if value.len() > 8192
        || value.chars().any(char::is_whitespace)
        || value.chars().any(char::is_control)
        || name.chars().count() > 80
        || name.chars().any(char::is_control)
    {
        return Err(bad.into());
    }
    let (scheme, _) = value.split_once("://").ok_or(bad)?;
    if matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") {
        let uri = Url::parse(&value).map_err(|_| bad)?;
        // 链接仅展示真实站点来源，禁用用户名伪装域名，避免路径中的令牌出现在提示中。
        if !uri.username().is_empty()
            || uri.password().is_some()
            || uri.host_str().is_none()
            || value.contains('\\')
        {
            return Err(bad.into());
        }
        return Ok(Draft {
            kind: "subscription",
            label: uri.origin().ascii_serialization(),
            name,
            value,
        });
    }
    if !matches!(
        scheme,
        "ss" | "trojan" | "vless" | "vmess" | "hysteria2" | "hy2"
    ) {
        return Err(bad.into());
    }
    let node = crate::parser::parse_import(&value, None)
        .ok()
        .and_then(|v| v.into_iter().next())
        .ok_or(bad)?;
    Ok(Draft {
        kind: "node",
        label: format!("{} · {}:{}", node.protocol, node.server, node.remote_port),
        name,
        value,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn external_import_only_queues_valid_bounded_drafts() {
        let link =
            "portshunt://import?url=https%3A%2F%2Fsub.example%2Fq%3Ftoken%3Dprivate&name=%E5%AE%B6";
        enqueue(link);
        enqueue(link);
        enqueue("https://direct.example");
        assert!(pending());
        let d = take().unwrap();
        assert_eq!(d.kind, "subscription");
        assert_eq!(d.name, "家");
        assert_eq!(d.label, "https://sub.example");
        assert_eq!(d.value, "https://sub.example/q?token=private");
        assert!(!pending());
        assert_eq!(
            preview("trojan://test@edge.example:443#name").unwrap().kind,
            "node"
        );
        for s in [
            "file:///tmp/node",
            "javascript:alert(1)",
            "https://a.example@b.example",
            "portshunt://import?url=http://a&url=http://b",
            "portshunt://import?url=https://host/%0D%0A",
            "portshunt://start?url=https://a",
            "portshunt://import?url=https://a&run=yes",
            "portshunt://import?url=portshunt://import",
            "https://a\\b",
            "portshunt://import?url=https://host&name=%00",
        ] {
            assert!(preview(s).is_err());
        }
    }
}
