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
    let current_text = env!("CARGO_PKG_VERSION");
    let current = Version::parse(current_text).map_err(|e| e.to_string())?;
    let releases = "https://api.github.com/repos/JumeiSama/PortWeaver-Rust/releases";
    let endpoint = std::env::var("PORTWEAVER_RELEASES_API").unwrap_or_else(|_| {
        if current.pre.is_empty() {
            format!("{releases}/latest")
        } else {
            format!("{releases}?per_page=100")
        }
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
    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("读取版本信息失败：{e}"))?;
    let candidates: Vec<GithubRelease> = serde_json::from_value(if body.is_array() {
        body
    } else {
        serde_json::json!([body])
    })
    .map_err(|e| format!("发行信息格式异常：{e}"))?;
    let (latest, release) =
        choose(candidates, !current.pre.is_empty()).ok_or("尚无适用于当前更新渠道的版本")?;
    Ok(UpdateInfo {
        current_version: current_text.into(),
        latest_version: latest.to_string(),
        update_available: latest > current,
        release_url: release.html_url,
        published_at: release.published_at,
        notes: release.body,
    })
}

// GitHub 列表按发布时间排列。按语义版本比较才能避免把刚回补的旧版本误认为更新。
fn choose(releases: Vec<GithubRelease>, previews: bool) -> Option<(Version, GithubRelease)> {
    releases
        .into_iter()
        .filter_map(|r| {
            let version = Version::parse(r.tag_name.trim_start_matches('v')).ok()?;
            if r.draft
                || (!previews && (r.prerelease || !version.pre.is_empty()))
                || !r.html_url.starts_with("https://")
            {
                return None;
            }
            Some((version, r))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_and_preview_tracks_exclude_drafts() {
        let releases = || {
            [
                ("v0.3.0-preview.1", true, false),
                ("v0.2.0", false, false),
                ("v1.0.0", false, true),
                ("v0.1.0", false, false),
            ]
            .into_iter()
            .map(|(tag, prerelease, draft)| GithubRelease {
                tag_name: tag.into(),
                html_url: "https://github.com/example".into(),
                published_at: None,
                body: None,
                draft,
                prerelease,
            })
            .collect()
        };
        assert_eq!(
            choose(releases(), true).unwrap().0.to_string(),
            "0.3.0-preview.1"
        );
        assert_eq!(choose(releases(), false).unwrap().0.to_string(), "0.2.0");
    }
}
