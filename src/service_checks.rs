//! 免登录检查公开入口、片目和订阅页面。网络可达与会员权益分开，
//! 不执行登录、验证码或付费内容请求，也不把公共页面可达写成已解锁。
use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Service {
    Netflix,
    ChatGpt,
    Disney,
    Claude,
    Youtube,
    Gemini,
    TikTok,
    GitHub,
}
impl Service {
    fn name(self) -> &'static str {
        match self {
            Self::Netflix => "Netflix",
            Self::ChatGpt => "ChatGPT",
            Self::Disney => "Disney+",
            Self::Claude => "Claude",
            Self::Youtube => "YouTube",
            Self::Gemini => "Gemini",
            Self::TikTok => "TikTok",
            Self::GitHub => "GitHub",
        }
    }
    fn url(self) -> &'static str {
        match self {
            // 检查公开剧集页。测试图样页在部分地区同样可见，不能用来判断片目。
            Self::Netflix => "https://www.netflix.com/title/70143836",
            Self::ChatGpt => "https://chatgpt.com/",
            Self::Disney => "https://www.disneyplus.com/",
            // 从首页发起请求。若官方返回登录跳转，记录入口响应后就停止。
            Self::Claude => "https://claude.ai/",
            Self::Youtube => "https://www.youtube.com/premium?hl=en",
            // 根页面提供游客入口；不把 /app 跳转账号页误判为网络不可用。
            Self::Gemini => "https://gemini.google.com/?hl=en",
            Self::TikTok => "https://www.tiktok.com/",
            Self::GitHub => "https://github.com/",
        }
    }
    fn marker(self) -> &'static str {
        match self {
            Self::Disney => "disney",
            Self::ChatGpt => "chatgpt",
            Self::Youtube => "youtube",
            Self::Netflix => "netflix",
            Self::Claude => "claude",
            Self::Gemini => "gemini",
            Self::TikTok => "tiktok",
            Self::GitHub => "github",
        }
    }
    fn auth_host(self, host: Option<&str>) -> bool {
        matches!(
            (self, host),
            (Self::Gemini | Self::Youtube, Some("accounts.google.com"))
                | (Self::ChatGpt, Some("auth.openai.com"))
        )
    }
}

// 明确区分可达、地区限制和证据不足，前端直接使用枚举样式，不再猜测中文状态。
#[derive(Debug, Serialize)]
struct Assessment {
    status: &'static str,
    state: &'static str,
    detail: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    region: Option<String>,
}
impl Assessment {
    fn new(status: &'static str, state: &'static str, detail: &'static str) -> Self {
        Self {
            status,
            state,
            detail,
            region: None,
        }
    }
    fn geo() -> Self {
        Self::new(
            "地区限制",
            "limited",
            "服务返回了明确的地区限制；无需登录即可识别。",
        )
    }
    // 只判断可否到达官方入口。站点自己返回的交互页已经证明网络可达，
    // 到此即停止，不执行脚本或提交表单，地区仍须来自该服务自己的信号。
    fn entry() -> Self {
        Self::new("入口可达", "reachable", "所选线路已连接到服务入口。")
    }
    fn with_echo(mut self, observed: Option<&Value>) -> Self {
        // 只有同一 HTTPS 主机返回的有效回显能补足无法识别的首页。服务已明确
        // 拒绝、限流或出现错误时保留原结论，不能用另一个端点掩盖故障。
        if let Some(echo) = observed {
            if self.status == "无法确认" {
                self = Self::entry();
            }
            if self.state == "reachable" && self.region.is_none() {
                self.region = echo["region"].as_str().map(str::to_owned);
            }
        }
        self
    }
    fn login() -> Self {
        Self::new(
            "入口可达",
            "reachable",
            "已到达服务登录入口，免登录检测完成；此结果不代表地区或账号权益已解锁。",
        )
    }
}

const BODY_LIMIT: usize = 3 * 1024 * 1024;
static TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<title\b[^>]*>(.*?)</title\s*>").unwrap());
static META: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<meta\b[^>]*>").unwrap());
static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap()
});
static SCRIPT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<script\b[^>]*>.*?(?:</script\s*>|$)").unwrap());
static STYLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<style\b[^>]*>.*?(?:</style\s*>|$)").unwrap());
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[^>]*>").unwrap());
// 只有片目页的结构化数据和标题同时存在时才显示“片目可见”。
// 通用首页、错误页也可能包含 Netflix 的 og:title。
static NETFLIX_TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""@type"\s*:\s*"(?:tvseries|movie)""#).unwrap());
// 只解析当前服务的地区字段。Google 的地区字段可能是三字码，语言偏好、
// CDN 机房和页面上任意一条片目元数据都不足以代表访客所在地。
static VIDEO_REGION: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r#"(?i)\bid\s*=\s*["']country-code["'][^>]*>\s*([a-z]{2,3})\s*<"#,
        r#""GL"\s*:\s*"([A-Za-z]{2})""#,
        r#""(?:contentRegion|countryCode|country_code)"\s*:\s*"([A-Za-z]{2})""#,
    ]
    .map(|s| Regex::new(s).unwrap())
    .into()
});
static GEMINI_REGION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#",\s*2,\s*1,\s*200,\s*"([A-Z]{3})""#).unwrap());
static VIEWER_REGION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#""(?:currentCountry|countryOfRequest|geoCountry|userCountry|countryCode)"\s*:\s*"([A-Za-z]{2,3})""#).unwrap()
});

fn metadata(text: &str, property: &str) -> Option<String> {
    META.find_iter(text).find_map(|tag| {
        let mut key = None;
        let mut content = None;
        for pair in ATTRIBUTE.captures_iter(tag.as_str()) {
            let value = pair
                .get(2)
                .or_else(|| pair.get(3))
                .or_else(|| pair.get(4))
                .unwrap()
                .as_str();
            match pair[1].to_ascii_lowercase().as_str() {
                "property" | "name" => key = Some(value),
                "content" => content = Some(value),
                _ => {}
            }
        }
        (key == Some(property))
            .then(|| content.map(str::to_owned))
            .flatten()
    })
}
fn restricted(text: &str) -> bool {
    [
        "unsupported_country",
        "unsupported-country",
        "unsupported-region",
        "unsupported_region",
        "unsupported-location",
        "region-unavailable",
        "not available in your country",
        "not available in your region",
        "unavailable in your country",
        "not supported in your country",
        "isn't available in your country",
        "not available in your location",
        "not available to watch in your country",
        "not available to watch in your region",
        "所在的地区尚未",
        "所在的国家/地区不支持",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}
fn login_path(url: &reqwest::Url) -> bool {
    url.path().split('/').any(|part| {
        matches!(
            part.to_ascii_lowercase().as_str(),
            "login" | "signin" | "sign-in"
        )
    })
}
// Disney+ 同一次响应中可能同时包含 physical-location: HK 和 region: us。
// 前者是访客所在地，后者是页面市场，语言、片目产地和页面市场都不能代替访客地区。
fn disney_location(headers: &reqwest::header::HeaderMap) -> Option<&'static str> {
    let mut values = headers.get_all("physical-location").iter();
    let code = super::region_code(values.next()?.to_str().ok()?)?;
    values.next().is_none().then_some(code)
}

fn disney_page_location(body: &str) -> Option<&'static str> {
    // 部分网关会移除非标准响应头。只读取同一页面 Next.js 初始数据的访客字段，
    // 不执行脚本，不把任意 location 或调试信息当成证据，也不再请求第三方 IP 服务。
    static NEXT_DATA: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<script\b[^>]*\sid\s*=\s*["']__NEXT_DATA__["'][^>]*>(.*?)</script\s*>"#)
            .unwrap()
    });
    let payload = NEXT_DATA.captures(body)?.get(1)?.as_str();
    let data: Value = serde_json::from_str(payload).ok()?;
    super::region_code(data.pointer("/props/pageProps/location")?.as_str()?)
}

fn region(service: Service, url: &reqwest::Url, text: &str) -> Option<String> {
    let extract = |pattern: &Regex| {
        let mut codes = pattern
            .captures_iter(text)
            .filter_map(|m| super::region_code(&m[1]));
        let first = codes.next()?;
        // 地区选择菜单常同时包含几十个国家，不能拿菜单第一项冒充测量值。
        codes.all(|v| v == first).then_some(first)
    };
    let result = match service {
        Service::Netflix => {
            let part = url.path_segments()?.next()?.split('-').next()?;
            super::region_code(part).or_else(|| extract(&VIEWER_REGION))
        }
        Service::Disney => {
            // Disney+ 的本地化路径使用语言-地区，例如 /zh-hk/；只读显式地区段。
            let locale = url.path_segments()?.next()?;
            locale
                .split_once('-')
                .and_then(|(_, tail)| super::region_code(tail))
                .or_else(|| extract(&VIEWER_REGION))
        }
        Service::Youtube => VIDEO_REGION.iter().find_map(extract),
        Service::Gemini => extract(&GEMINI_REGION),
        _ => None,
    };
    result.map(str::to_owned)
}

fn classify(
    service: Service,
    url: &reqwest::Url,
    code: u16,
    body: &str,
    truncated: bool,
) -> Assessment {
    let text = body.to_ascii_lowercase();
    let without_script = SCRIPT.replace_all(&text, " ");
    let without_style = STYLE.replace_all(&without_script, " ");
    // 标题和元信息也只读取 HTML 本身，避免把脚本里的页面模板当成成功证据。
    let title = TITLE
        .captures(&without_style)
        .map(|c| c[1].to_owned())
        .unwrap_or_default();
    let visible = TAG
        .replace_all(&without_style, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    // JSON 错误只读取结构化 code/type。脚本常包含所有语言的错误文案，
    // 不能因为翻译表里有“不支持地区”就把正常页面标成受限。
    let data = serde_json::from_str::<Value>(&text).ok();
    let geo_error = data.as_ref().is_some_and(|value| {
        ["/error/code", "/error/type", "/code", "/type"]
            .iter()
            .filter_map(|key| value.pointer(key).and_then(Value::as_str))
            .any(restricted)
    });
    if code == 451
        || restricted(&url.path().to_ascii_lowercase())
        || (data.is_none() && restricted(&visible))
        || geo_error
    {
        return Assessment::geo();
    }
    if code == 429 {
        return Assessment::new(
            "已限流",
            "uncertain",
            "服务暂时限制请求频率，请稍后再试；不能据此判断地区可用性。",
        );
    }
    // 正常公开页也可能装载后台浏览器检测脚本。只有明确的验证界面、
    // 挑战流程或拒绝响应中的验证标记才应盖过真实标题。
    let interactive = [
        "just a moment",
        "verify you are human",
        "verify you're human",
        "unusual traffic",
        "checking your browser",
    ]
    .iter()
    .any(|s| visible.contains(s))
        || text.contains("/cdn-cgi/challenge-platform/")
            && (code == 403 || text.contains("/orchestrate") || text.contains("_cf_chl_opt"))
        || (service == Service::TikTok
            && (text.contains("id=\"captcha-verify-container\"")
                || text.contains("class=\"_wafchallengeid\"")));
    if code == 401 || (interactive && matches!(code, 200..=299 | 403)) {
        return Assessment::entry();
    }
    if code == 403 {
        return Assessment::new(
            "访问受限",
            "limited",
            "服务拒绝了匿名请求，但未给出明确地区原因。",
        );
    }
    if !(200..300).contains(&code) {
        return Assessment::new(
            match code {
                404 => "页面不存在",
                500..=599 => "服务异常",
                _ => "请求异常",
            },
            "uncertain",
            "公开入口返回异常响应，当前无法确认可用性。",
        );
    }
    let site = metadata(&without_style, "og:site_name").unwrap_or_default();
    let og_title = metadata(&without_style, "og:title").unwrap_or_default();
    let branded = [&title, &site, &og_title]
        .iter()
        .any(|value| value.contains(service.marker()));
    if branded {
        let mut result = if login_path(url)
            || ["sign in", "log in", "login", "登录"]
                .iter()
                .any(|s| title.contains(s))
        {
            Assessment::login()
        } else if service == Service::Netflix
            && url.path().contains("/title/")
            && !og_title.is_empty()
            && NETFLIX_TITLE.is_match(&text)
        {
            Assessment::new(
                "片目可见",
                "reachable",
                "无需登录即可查看该片目；这不能确认会员播放权益或其他片目的可用性。",
            )
        } else if service == Service::Youtube && title.contains("youtube premium") {
            Assessment::new(
                "订阅页可见",
                "reachable",
                "无需登录即可查看 YouTube Premium 页面；不代表账号可订阅或已获得会员权益。",
            )
        } else {
            Assessment::new(
                "入口可达",
                "reachable",
                "已识别服务官方公开页面，免登录检测完成；不代表地区、账号或付费功能全部可用。",
            )
        };
        result.region = region(service, url, body);
        return result;
    }
    Assessment::new(
        "无法确认",
        "uncertain",
        if truncated {
            "页面超出读取上限且尚无明确证据；不是登录要求，也不能判定为地区限制。"
        } else if body.is_empty() {
            "服务返回空响应，未获得可用性证据。"
        } else {
            "公开页面未返回可识别的服务标识；不是登录要求，可稍后重试。"
        },
    )
}

// 每次跳转先验证 HTTPS 与固定服务的域名关系，再决定是否继续。
// 登录/同意页只是证据边界，不提交表单，也不跟进任意第三方站点。
fn redirect(service: Service, current: &reqwest::Url, next: &reqwest::Url) -> Option<Assessment> {
    if next.scheme() != "https" || !next.username().is_empty() || next.password().is_some() {
        return Some(Assessment::new(
            "无法确认",
            "uncertain",
            "服务返回了不支持的跳转地址。",
        ));
    }
    let same_origin = next.origin() == current.origin();
    let official_auth =
        service.auth_host(next.host_str()) && next.port_or_known_default() == Some(443);
    // 仅信任当前服务的跳转。先判断限制，再判断登录，防止把受限页当成可达。
    if (same_origin || official_auth) && restricted(&next.path().to_ascii_lowercase()) {
        return Some(Assessment::geo());
    }
    if official_auth || (same_origin && login_path(next)) {
        return Some(Assessment::new(
            "入口可达",
            "reachable",
            "官方入口返回登录跳转，已连接到服务入口。",
        ));
    }
    if same_origin {
        return None;
    }
    if matches!(service, Service::Youtube | Service::Gemini)
        && next.port_or_known_default() == Some(443)
        && matches!(
            next.host_str(),
            Some("consent.google.com" | "consent.youtube.com")
        )
    {
        return Some(Assessment::entry());
    }
    Some(Assessment::new(
        "无法确认",
        "uncertain",
        "服务返回跨站跳转，未继续访问，也未据此判断为可用。",
    ))
}

async fn probe_at(
    client: &reqwest::Client,
    service: Service,
    mut target: reqwest::Url,
) -> Result<Assessment, reqwest::Error> {
    for _ in 0..4 {
        let mut response = client
            .get(target.clone())
            .header(
                "Accept",
                "text/html,application/xhtml+xml,application/json;q=0.9,*/*;q=0.8",
            )
            .header("Accept-Language", "en-US,en;q=0.8")
            .header("Accept-Encoding", "identity")
            .send()
            .await?;
        let code = response.status().as_u16();
        // 即使挑战页没有可读标题，仍按响应头区分站点验证与明确的地区封锁。
        let challenge = response
            .headers()
            .get("cf-mitigated")
            .is_some_and(|v| v == "challenge");
        let location = if service == Service::Disney {
            disney_location(response.headers())
        } else {
            None
        };
        if response.status().is_redirection() {
            let Some(next) = response
                .headers()
                .get("location")
                .and_then(|h| h.to_str().ok())
                .and_then(|s| target.join(s).ok())
            else {
                return Ok(Assessment::new(
                    "无法确认",
                    "uncertain",
                    "公开入口返回了无效跳转。",
                ));
            };
            if let Some(mut result) = redirect(service, &target, &next) {
                // 登录跳转不再跟进。只在可信入口可达时使用本次响应的访客地区。
                if result.state == "reachable" {
                    result.region = location.map(str::to_owned);
                }
                return Ok(result);
            }
            target = next;
            continue;
        }
        // Google 的样式经常排在标题之前，384 KiB 会在约 800 KiB 的标题出现前截断。
        // 保留 3 MiB 的硬上限，分块读取且不执行页面脚本，防止无限响应占用内存。
        let mut body = Vec::new();
        let mut truncated = false;
        while let Some(chunk) = response.chunk().await? {
            let remaining = BODY_LIMIT - body.len();
            if chunk.len() > remaining {
                body.extend_from_slice(&chunk[..remaining]);
                truncated = true;
                break;
            }
            body.extend_from_slice(&chunk);
        }
        let body = String::from_utf8_lossy(&body);
        let mut result = classify(service, &target, code, &body, truncated);
        if challenge && matches!(code, 200..=299 | 403) && result.status != "地区限制" {
            result = Assessment::entry();
        }
        if service == Service::Disney && result.state == "reachable" {
            // 即使本地化路径含地区，也优先采用服务对这次连接的判断。
            result.region = location
                .or_else(|| disney_page_location(&body))
                .map(str::to_owned)
                .or(result.region);
        }
        return Ok(result);
    }
    Ok(Assessment::new(
        "无法确认",
        "uncertain",
        "公开入口跳转次数过多，已停止检测。",
    ))
}

// 只有同一 HTTPS 主机在专属端点返回的地址，才能作为该服务回显。
// 分流和出口池会让通用 IP 查询与服务实际看到的 IP 不同；没有证据时保留未知。
// 客户端禁用了重定向，响应还必须包含唯一且匹配的主机名与合法公网 IP，拒绝 HTML 挑战页。
fn service_echo(body: &str, host: &str) -> Option<Value> {
    let mut ip = None;
    let mut region = None;
    let mut found_host = false;
    for line in body.lines().filter(|s| !s.is_empty()) {
        let (key, value) = line.split_once('=')?;
        match key {
            "h" if !found_host && host.eq_ignore_ascii_case(value) => found_host = true,
            "ip" if ip.is_none() => ip = Some(super::public_ip(value)?),
            "loc"
                if region.is_none()
                    && value.len() == 2
                    && value.bytes().all(|b| b.is_ascii_uppercase()) =>
            {
                region = super::region_code(value)
            }
            "h" | "ip" | "loc" => return None,
            _ => {}
        }
    }
    let ip = ip?;
    found_host.then(|| json!({"ip":ip,"region":region}))
}

async fn echo(client: &reqwest::Client, service: Service) -> Option<Value> {
    if !matches!(service, Service::ChatGpt | Service::Claude) {
        return None;
    }
    let endpoint = reqwest::Url::parse(service.url())
        .ok()?
        .join("/cdn-cgi/trace")
        .ok()?;
    let body = super::fetch(client, endpoint.as_str(), 4096).await?;
    service_echo(&body, endpoint.host_str()?)
}

async fn netflix_redirect_region(client: &reqwest::Client) -> Option<String> {
    let url = reqwest::Url::parse("https://www.netflix.com/title/80018499").ok()?;
    let reply = client
        .get(url.clone())
        .timeout(std::time::Duration::from_secs(3))
        .send()
        .await
        .ok()?;
    if !reply.status().is_redirection() {
        return None;
    }
    let target = url
        .join(reply.headers().get("location")?.to_str().ok()?)
        .ok()?;
    if target.origin() != url.origin() || !target.path().contains("/title/") {
        return None;
    }
    region(Service::Netflix, &target, "")
}

pub(super) async fn check(client: &reqwest::Client) -> Vec<Value> {
    let services = [
        Service::Netflix,
        Service::ChatGpt,
        Service::Disney,
        Service::Claude,
        Service::Youtube,
        Service::Gemini,
        Service::TikTok,
        Service::GitHub,
    ];
    futures_util::future::join_all(services.map(|service| async move {
        let (probe, observed) = tokio::join!(
            tokio::time::timeout(
                std::time::Duration::from_secs(12),
                probe_at(client, service, reqwest::Url::parse(service.url()).unwrap()),
            ),
            echo(client, service)
        );
        let result = match probe {
            Ok(Ok(result)) => result,
            Ok(Err(e)) if !e.is_timeout() => Assessment::new(
                "连接失败",
                "uncertain",
                "所选入口无法建立连接，未改用其他线路重试。",
            ),
            _ => Assessment::new(
                "超时",
                "uncertain",
                "所选入口未在时限内返回结果，请稍后重试。",
            ),
        };
        let mut result = result.with_echo(observed.as_ref());
        if service == Service::Netflix && result.state == "reachable" && result.region.is_none() {
            // Netflix 普通片目不总是跳转到带地区的路径。只读官方 HTTPS 页面
            // 的 Location，不跟随外站，也不以默认美区等固定值补齐缺失信息。
            result.region = netflix_redirect_region(client).await;
        }
        let mut row = json!(result);
        row["name"] = json!(service.name());
        if let Some(echo) = observed {
            row["observed"] = echo;
        }
        row
    }))
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_exact_host_unique_public_service_echo_is_evidence() {
        let raw = "fl=one\nh=chatgpt.com\nip=1.1.1.1\nloc=AU\n";
        assert_eq!(
            service_echo(raw, "chatgpt.com"),
            Some(json!({"ip":"1.1.1.1","region":"AU"}))
        );
        assert!(service_echo(raw, "claude.ai").is_none());
        for bad in [
            raw.to_string() + "ip=8.8.8.8\n",
            raw.to_string() + "h=other.example\n",
            raw.replace("1.1.1.1", "127.0.0.1"),
            raw.replace("h=chatgpt.com\n", ""),
            raw.replace("loc=AU", "<html>"),
        ] {
            assert!(service_echo(&bad, "chatgpt.com").is_none());
        }
        assert!(service_echo("h=claude.ai\nip=2606:4700:4700::1111", "claude.ai").is_some());
    }
    fn assess(service: Service, code: u16, text: &str) -> Assessment {
        classify(
            service,
            &reqwest::Url::parse(service.url()).unwrap(),
            code,
            text,
            false,
        )
    }
    #[test]
    fn service_regions_are_specific_and_validated() {
        for (service, link, body, expected) in [
            (
                Service::Youtube,
                Service::Youtube.url(),
                r#"{"GL":"hk"}"#,
                Some("HK"),
            ),
            (
                Service::Youtube,
                Service::Youtube.url(),
                r#"<span id="country-code">JP</span>"#,
                Some("JP"),
            ),
            (
                Service::Gemini,
                Service::Gemini.url(),
                r#"[1,2,1,200,"SGP"]"#,
                Some("SG"),
            ),
            (
                Service::Netflix,
                "https://www.netflix.com/hk-en/title/1",
                "",
                Some("HK"),
            ),
            (
                Service::Disney,
                "https://www.disneyplus.com/en-au/",
                "",
                Some("AU"),
            ),
            (
                Service::Disney,
                Service::Disney.url(),
                r#"{"countryCode":"CN"}"#,
                Some("CN"),
            ),
            (
                Service::Disney,
                Service::Disney.url(),
                r#"[{"countryCode":"HK"},{"countryCode":"JP"}]"#,
                None,
            ),
            (
                Service::Gemini,
                Service::Gemini.url(),
                r#"{"GL":"HK"}"#,
                None,
            ),
            (
                Service::ChatGpt,
                Service::ChatGpt.url(),
                r#"{"countryCode":"US"}"#,
                None,
            ),
        ] {
            assert_eq!(
                region(service, &reqwest::Url::parse(link).unwrap(), body).as_deref(),
                expected
            );
        }
    }

    #[test]
    fn anonymous_login_page_is_reachable_but_not_unlocked() {
        let result = assess(Service::Claude, 200, "<title>Log in - Claude</title>");
        assert_eq!((result.status, result.state), ("入口可达", "reachable"));
        assert!(result.detail.contains("不代表"));
        assert_eq!(assess(Service::Gemini, 401, "").state, "reachable");
        let current = reqwest::Url::parse(Service::Gemini.url()).unwrap();
        let auth = reqwest::Url::parse("https://accounts.google.com/ServiceLogin").unwrap();
        assert_eq!(
            redirect(Service::Gemini, &current, &auth).unwrap().status,
            "入口可达"
        );
        assert_eq!(
            redirect(Service::Netflix, &current, &auth).unwrap().state,
            "uncertain"
        );
    }
    #[test]
    fn netflix_needs_catalog_evidence_and_not_just_a_brand() {
        let generic = r#"<title>Netflix</title><meta property="og:title" content="Netflix">"#;
        assert_eq!(assess(Service::Netflix, 200, generic).status, "入口可达");
        let url = reqwest::Url::parse("https://www.netflix.com/sg/title/70143836").unwrap();
        let page = r#"<title>Watch Series | Netflix</title><meta property="og:title" content="Watch Series | Netflix"><script type="application/ld+json">{"@type": "TVSeries"}</script>"#;
        let result = classify(Service::Netflix, &url, 200, page, false);
        assert_eq!(result.status, "片目可见");
        assert_eq!(result.region.as_deref(), Some("SG"));
        assert_eq!(assess(Service::Netflix, 404, page).state, "uncertain");
    }
    #[test]
    fn public_metadata_and_late_titles_do_not_require_script_execution() {
        assert_eq!(
            assess(
                Service::Gemini,
                200,
                "<meta content='Gemini' property='og:site_name'><script>boot()</script>"
            )
            .status,
            "入口可达"
        );
        let late = format!(
            "<style>{}</style><title>YouTube Premium</title><script>var c={{\"contentRegion\":\"HK\"}};</script>",
            " ".repeat(900_000)
        );
        let result = assess(Service::Youtube, 200, &late);
        assert_eq!(result.status, "订阅页可见");
        assert_eq!(result.region.as_deref(), Some("HK"));
    }
    #[test]
    fn restrictions_take_priority_but_translation_bundles_do_not() {
        assert_eq!(
            assess(
                Service::ChatGpt,
                403,
                r#"{"error":{"code":"unsupported_country_region_territory"}}"#
            )
            .status,
            "地区限制"
        );
        assert_eq!(
            assess(
                Service::ChatGpt,
                401,
                r#"{"error":{"code":"denied","type":"unsupported_region"}}"#
            )
            .status,
            "地区限制"
        );
        assert_eq!(
            assess(
                Service::Youtube,
                200,
                "<title>YouTube Premium</title><p>Premium is not available in your country</p>"
            )
            .status,
            "地区限制"
        );
        assert_eq!(assess(Service::Gemini, 200, "<title>Gemini</title><script>translations = {unsupported_country:'not available in your country'};</script>").status, "入口可达");
        assert_eq!(
            assess(
                Service::Gemini,
                200,
                "<title>Gemini</title><script>not available in your country"
            )
            .status,
            "入口可达"
        );
    }
    #[test]
    fn eight_public_pages_keep_network_and_region_evidence_separate() {
        for service in [
            Service::Netflix,
            Service::ChatGpt,
            Service::Disney,
            Service::Claude,
            Service::Youtube,
            Service::Gemini,
            Service::TikTok,
            Service::GitHub,
        ] {
            let page = format!(
                "<title>{}</title><script src='/cdn-cgi/challenge-platform/scripts/jsd/main.js'></script>",
                service.name()
            );
            let result = assess(service, 200, &page);
            assert_eq!(result.state, "reachable");
            assert_eq!(result.region, None);
            for (code, body, status) in [
                (403, "Just a moment", "入口可达"),
                (451, "", "地区限制"),
                (429, "", "已限流"),
                (502, "", "服务异常"),
            ] {
                assert_eq!(assess(service, code, body).status, status);
            }
            let url = reqwest::Url::parse(service.url()).unwrap();
            assert_eq!(
                redirect(service, &url, &url.join("/login").unwrap())
                    .unwrap()
                    .state,
                "reachable"
            );
            assert_eq!(
                redirect(
                    service,
                    &url,
                    &url.join("https://unrelated.example/login").unwrap()
                )
                .unwrap()
                .state,
                "uncertain"
            );
        }
        assert_eq!(
            assess(
                Service::TikTok,
                200,
                r#"<title>TikTok</title><div id="captcha-verify-container">"#
            )
            .status,
            "入口可达"
        );
        assert_eq!(
            assess(
                Service::TikTok,
                200,
                r#"<p id="wci" class="_wafchallengeid"></p>"#
            )
            .status,
            "入口可达"
        );
        assert_eq!(
            service_echo("h=claude.ai\nip=1.1.1.1\nloc=TW", "claude.ai").unwrap()["region"],
            "TW"
        );
    }
    #[test]
    fn same_origin_echo_confirms_an_unknown_page_but_never_overrides_failures() {
        let echo = service_echo("h=claude.ai\nip=1.1.1.1\nloc=US", "claude.ai").unwrap();
        let result = assess(Service::Claude, 200, "").with_echo(Some(&echo));
        assert_eq!(
            (result.state, result.region.as_deref()),
            ("reachable", Some("US"))
        );
        for code in [403, 429, 451, 503] {
            let result = assess(Service::Claude, code, "").with_echo(Some(&echo));
            assert_ne!(result.state, "reachable");
            assert!(result.region.is_none());
        }
    }
    #[test]
    fn interactive_entries_are_reachable_but_errors_and_unknown_pages_are_not() {
        for (code, text, expected) in [
            (403, "<title>Just a moment...</title>", "入口可达"),
            (
                200,
                "<title>Claude</title><script src='/cdn-cgi/challenge-platform/h/g/orchestrate'></script>",
                "入口可达",
            ),
            (403, "Access denied", "访问受限"),
            (
                403,
                "Just a moment. Not available in your country",
                "地区限制",
            ),
            (429, "Just a moment", "已限流"),
            (503, "Just a moment", "服务异常"),
            (429, "<title>Claude</title>", "已限流"),
            (503, "<title>Gemini</title>", "服务异常"),
            (200, "<script>gemini</script>", "无法确认"),
            (
                200,
                "<script>template = '<title>Claude</title>'</script>",
                "无法确认",
            ),
            (200, "", "无法确认"),
        ] {
            assert_eq!(assess(Service::Claude, code, text).status, expected);
        }
    }
    #[test]
    fn redirects_stay_with_the_selected_service() {
        let current = reqwest::Url::parse(Service::Claude.url()).unwrap();
        assert_eq!(
            redirect(
                Service::Claude,
                &current,
                &current.join("/unsupported-country").unwrap()
            )
            .unwrap()
            .status,
            "地区限制"
        );
        // 返回结果即停止，不再请求登录页。普通同源路径仍允许跟进。
        for path in ["/login", "/en/sign-in?next=/", "/signin"] {
            let result = redirect(Service::Claude, &current, &current.join(path).unwrap()).unwrap();
            assert_eq!(result.status, "入口可达");
            assert!(result.detail.contains("跳转"));
        }
        assert!(redirect(Service::Claude, &current, &current.join("/en/").unwrap()).is_none());
        for target in [
            "http://claude.ai/login",
            "https://claude.ai.evil.example/login",
            "https://claude.ai@other.example/login",
            "https://accounts.google.com:8443/login",
        ] {
            assert_eq!(
                redirect(
                    Service::Claude,
                    &current,
                    &reqwest::Url::parse(target).unwrap()
                )
                .unwrap()
                .state,
                "uncertain"
            );
        }
    }
    // 测试上游只接收无正文的 GET。TCP 可能将请求头拆成多个片段，等到完整空行
    // 再回复，既不会提前关闭连接，也不会漏检后到的 Cookie 或 Authorization。
    async fn read_test_headers(stream: &mut tokio::net::TcpStream) -> String {
        use tokio::io::AsyncReadExt;
        let mut buffer = [0; 8192];
        let mut end = 0;
        loop {
            assert!(end < buffer.len(), "测试请求头超出缓冲区");
            let count = stream.read(&mut buffer[end..]).await.unwrap();
            assert!(count > 0, "请求头未发送完整就关闭了连接");
            end += count;
            if buffer[..end].windows(4).any(|v| v == b"\r\n\r\n") {
                return String::from_utf8_lossy(&buffer[..end]).to_ascii_lowercase();
            }
        }
    }

    #[tokio::test]
    async fn disney_uses_visitor_location_and_preserves_restrictions() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let page = r#"<title>Disney+</title><script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"location":"sg","region":"us"}}}</script>"#;
        // 在回环上重放响应格式。覆盖响应头和页面不同、网关丢头及受限、未知的情况。
        for (status, headers, path, body, expected) in [
            (
                200,
                "physical-location: HK\r\n",
                "/en-us/",
                page,
                Some("HK"),
            ),
            (200, "", "/", page, Some("SG")),
            (200, "Physical-Location: ??\r\n", "/", page, Some("SG")),
            (
                200,
                "physical-location: HK\r\nphysical-location: CA\r\n",
                "/",
                "<title>Disney+</title>",
                None,
            ),
            (
                200,
                "",
                "/",
                r#"<title>Disney+</title><script>{"location":"US"}</script>"#,
                None,
            ),
            (451, "physical-location: HK\r\n", "/", page, None),
            (
                200,
                "physical-location: HK\r\n",
                "/",
                "<title>Just a moment</title>",
                Some("HK"),
            ),
            (
                403,
                "cf-mitigated: challenge\r\nphysical-location: HK\r\n",
                "/",
                "",
                Some("HK"),
            ),
            (
                451,
                "cf-mitigated: challenge\r\nphysical-location: HK\r\n",
                "/",
                "",
                None,
            ),
        ] {
            let server = async {
                let (mut stream, _) = listener.accept().await.unwrap();
                read_test_headers(&mut stream).await;
                let reply = format!(
                    "HTTP/1.1 {status} Test\r\n{headers}region: us\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            };
            let url = reqwest::Url::parse(&format!("http://{address}{path}")).unwrap();
            let (result, ()) = tokio::join!(probe_at(&client, Service::Disney, url), server);
            let result = result.unwrap();
            assert_eq!(result.region.as_deref(), expected);
            if status == 451 {
                assert_eq!(result.state, "limited");
            }
        }
    }

    #[tokio::test]
    async fn reads_late_metadata_without_cookies_or_authorization_and_caps_response() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for text in [
                format!(
                    "<style>{}</style><title>YouTube Premium</title>",
                    " ".repeat(900_000)
                ),
                "x".repeat(BODY_LIMIT + 4096),
            ] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let headers = read_test_headers(&mut stream).await;
                assert!(!headers.contains("authorization:") && !headers.contains("cookie:"));
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    text.len()
                );
                stream.write_all(header.as_bytes()).await.unwrap();
                let _ = stream.write_all(text.as_bytes()).await;
            }
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap();
        let url = reqwest::Url::parse(&format!("http://{address}/")).unwrap();
        assert_eq!(
            probe_at(&client, Service::Youtube, url.clone())
                .await
                .unwrap()
                .status,
            "订阅页可见"
        );
        let oversized = probe_at(&client, Service::Youtube, url).await.unwrap();
        assert_eq!(oversized.state, "uncertain");
        assert!(oversized.detail.contains("上限"));
        server.await.unwrap();
    }

    #[tokio::test]
    #[ignore = "需联网请求八个公开页面，输出匿名检测结果，不使用账户"]
    async fn live_anonymous_service_observation() {
        // 使用与应用完全相同的超时、User-Agent 和禁止系统代理回退配置。
        // 站点可能限制当前出口，因此在线检查记录证据，不强求所有服务都成功。
        // 显式指定回环端口即可复查所选系统入口，测试不需要读取订阅或修改选路。
        let port = std::env::var("PORTSHUNT_TEST_LOCAL_PROXY")
            .ok()
            .map(|v| v.parse::<u16>().unwrap());
        let client = super::super::diagnostic_client(port)
            .map_err(|e| e.message)
            .unwrap();
        let rows = check(&client).await;
        assert_eq!(rows.len(), 8);
        for row in rows {
            // 在线观察只报告状态和地区，不在构建日志中保留当前访问者的公网 IP。
            eprintln!(
                "{} {} {} echo={}",
                row["name"], row["status"], row["region"], row["observed"]["region"]
            );
            assert!(matches!(
                row["state"].as_str(),
                Some("reachable" | "limited" | "uncertain")
            ));
            assert!(!row["detail"].as_str().unwrap().is_empty());
        }
    }
}
