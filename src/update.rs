use semver::Version;
use serde::Serialize;

#[derive(Serialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: String,
    pub published_at: Option<String>,
    pub notes: Option<String>,
}

#[derive(serde::Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    published_at: Option<String>,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
}

pub async fn check_update() -> Result<UpdateInfo, String> {
    // 环境变量便于后续将发行仓库迁到全新项目，而无需改动更新检查逻辑。
    let endpoint = std::env::var("PORTWEAVER_RELEASES_API").unwrap_or_else(|_| {
        "https://api.github.com/repos/JumeiSama/PortWeaver-Rust/releases/latest".into()
    });
    let client = reqwest::Client::builder()
        .user_agent(concat!("YunlumeProxy/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|e| format!("创建更新检查请求失败：{e}"))?;
    let response = client
        .get(endpoint)
        .send()
        .await
        .map_err(|e| format!("连接 GitHub 失败：{e}"))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err("更新仓库尚未发布正式版本，请稍后再试".into());
    }
    if !response.status().is_success() {
        return Err(format!("GitHub 返回状态 {}，请稍后重试", response.status()));
    }
    let release: GithubRelease = response
        .json()
        .await
        .map_err(|e| format!("读取版本信息失败：{e}"))?;
    if release.draft || release.prerelease {
        return Err("当前最新发布为预览版本，暂不用于稳定更新检查".into());
    }
    let current_text = env!("CARGO_PKG_VERSION");
    let current = Version::parse(current_text).map_err(|e| format!("应用版本号无效：{e}"))?;
    let latest_text = release.tag_name.trim_start_matches('v');
    let latest = Version::parse(latest_text)
        .map_err(|_| format!("发行版本号格式无法识别：{}", release.tag_name))?;
    Ok(UpdateInfo {
        current_version: current_text.into(),
        latest_version: latest.to_string(),
        update_available: latest > current,
        release_url: release.html_url,
        published_at: release.published_at,
        notes: release.body,
    })
}
