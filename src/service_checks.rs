//! 只读取公开页面的有限前缀；不使用账户、不播放内容，也不将 200 或登录跳转当成解锁。
use serde_json::{Value, json};

const TARGETS: [(&str, &str); 6] = [
    ("Netflix", "https://www.netflix.com/title/80018499"),
    ("ChatGPT", "https://chatgpt.com/"),
    ("Disney+", "https://www.disneyplus.com/"),
    ("Claude", "https://claude.ai/"),
    ("YouTube", "https://www.youtube.com/premium"),
    ("Gemini", "https://gemini.google.com/app"),
];

fn classify(name: &str, code: u16, text: &str) -> &'static str {
    if code == 451
        || [
            "unsupported_country",
            "unsupported-region",
            "region-unavailable",
            "not available in your country",
            "not available in your region",
            "unavailable in your country",
            "not supported in your country",
            "isn't available in your country",
            "not available in your location",
            "所在的地区尚未",
            "所在的国家/地区不支持",
        ]
        .iter()
        .any(|s| text.contains(s))
    {
        return "地区限制";
    }
    if code == 429 {
        return "已限流";
    }
    if [
        "just a moment...",
        "cf-chl-",
        "verify you are human",
        "verify you're human",
        "unusual traffic",
    ]
    .iter()
    .any(|s| text.contains(s))
    {
        return "需验证";
    }
    // 部分服务的登录入口返回 200；此时页面标题虽含品牌，也不能标为已解锁。
    let title = text
        .split_once("<title")
        .and_then(|(_, rest)| rest.split_once('>'))
        .and_then(|(_, t)| t.split_once("</title>"))
        .map_or("", |(t, _)| t);
    if code == 401
        || ["sign in", "log in", "login", "登录"]
            .iter()
            .any(|s| title.contains(s))
    {
        return "需登录";
    }
    if code == 403 {
        return "访问受限";
    }
    if !(200..300).contains(&code) {
        return match code {
            404 => "页面不存在",
            500..=599 => "服务异常",
            _ => "请求异常",
        };
    }
    if text.contains("not available to watch in your country")
        || text.contains("not available to watch in your region")
    {
        return "地区限制";
    }
    if name == "Netflix"
        && text.contains("netflix")
        && text.contains("og:title")
        && (text.contains("tvseries") || text.contains("\"movie\""))
    {
        return "片目可见";
    }
    if name == "YouTube" && text.contains("youtube premium") && text.contains("ypcgetoffers") {
        return "订阅页可见";
    }
    // 匹配站点标识，不能让门户页、网关错误或未完成的跳转冒充成功。
    let marker = match name {
        "Disney+" => "disney",
        "YouTube" => "youtube",
        "Netflix" => "netflix",
        "Claude" => "claude",
        "ChatGPT" => "chatgpt",
        "Gemini" => "gemini",
        _ => return "未知服务",
    };
    if title.contains(marker) {
        "可访问"
    } else if text.is_empty() {
        "空响应"
    } else if text.contains("<script") && title.is_empty() {
        "需浏览器加载"
    } else {
        "页面未识别"
    }
}

async fn probe(
    client: &reqwest::Client,
    name: &str,
    url: &str,
) -> Result<&'static str, reqwest::Error> {
    let mut target = reqwest::Url::parse(url).expect("fixed HTTPS URL");
    for _ in 0..3 {
        let mut response = client
            .get(target.clone())
            .header("Accept-Language", "en-US,en;q=0.8")
            .header("Accept-Encoding", "identity")
            .send()
            .await?;
        let code = response.status().as_u16();
        if response.status().is_redirection() {
            let Some(next) = response
                .headers()
                .get("location")
                .and_then(|h| h.to_str().ok())
                .and_then(|s| target.join(s).ok())
            else {
                return Ok("跳转地址无效");
            };
            let path = next.path().to_lowercase();
            if classify(name, code, &path) == "地区限制" {
                return Ok("地区限制");
            }
            if matches!(
                next.host_str(),
                Some("accounts.google.com" | "auth.openai.com")
            ) || path.contains("/login")
                || path.contains("/signin")
            {
                return Ok("需登录");
            }
            // 仅跟进同源本地化路径，跨站跳转和用户认证流程不在诊断范围内。
            if matches!(
                next.host_str(),
                Some("consent.google.com" | "consent.youtube.com")
            ) {
                return Ok("需同意条款");
            }
            if next.origin() != target.origin() {
                return Ok("跨站跳转");
            }
            target = next;
            continue;
        }
        let mut body = Vec::new();
        const LIMIT: usize = 384 * 1024;
        while body.len() < LIMIT {
            let Some(chunk) = response.chunk().await? else {
                break;
            };
            body.extend_from_slice(&chunk[..chunk.len().min(LIMIT - body.len())]);
        }
        return Ok(classify(
            name,
            code,
            &String::from_utf8_lossy(&body).to_ascii_lowercase(),
        ));
    }
    Ok("跳转过多")
}

pub(super) async fn check(client: &reqwest::Client) -> Vec<Value> {
    // 一项超时不影响其余结果，不串行等待所有服务相加的超时。
    futures_util::future::join_all(TARGETS.map(|(name, url)| async move {
        let status =
            match tokio::time::timeout(std::time::Duration::from_secs(8), probe(client, name, url))
                .await
            {
                Ok(Ok(status)) => status,
                Ok(Err(e)) if !e.is_timeout() => "连接失败",
                _ => "超时",
            };
        json!({"name":name,"status":status})
    }))
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguishes_geo_from_challenges_and_login() {
        assert_eq!(
            classify("ChatGPT", 403, "unsupported_country_region_territory"),
            "地区限制"
        );
        assert_eq!(
            classify("Claude", 403, "<title>just a moment...</title>"),
            "需验证"
        );
        assert_eq!(classify("Netflix", 200, "<title>netflix</title>"), "可访问");
        assert_eq!(
            classify("Gemini", 200, "<script>gemini</script>"),
            "需浏览器加载"
        );
        assert_eq!(classify("YouTube", 503, ""), "服务异常");
        assert_eq!(classify("Gemini", 401, "gemini"), "需登录");
        assert_eq!(
            classify("Gemini", 200, "<title>sign in - gemini</title>"),
            "需登录"
        );
        assert_eq!(classify("YouTube", 429, ""), "已限流");
        assert_eq!(
            classify(
                "YouTube",
                200,
                "<title>youtube premium</title>not available in your country"
            ),
            "地区限制"
        );
        assert_eq!(classify("ChatGPT", 200, "<title>chatgpt</title>"), "可访问");
    }
}
