use crate::api::AppContext;
use axum::{Extension, Json, extract::State, http::StatusCode};
use semver::Version;
use serde::Serialize;
use serde_json::{Value, json};
use tauri::Manager;
use tauri_plugin_updater::{Update, UpdaterExt};

// 安装接口只接受当前进程校验过的版本，不让 WebView 提供下载地址、路径或安装参数。
struct Ready {
    package: Update,
    bytes: Vec<u8>,
    ticket: String,
}
#[derive(Default)]
pub struct Pending(tokio::sync::Mutex<Option<Ready>>);
type Reply = Result<Json<Value>, (StatusCode, Json<Value>)>;
fn failure(reason: impl ToString) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error":reason.to_string()})),
    )
}
#[derive(serde::Deserialize)]
pub struct Preference {
    enabled: Option<bool>,
}
fn enabled(context: &AppContext) -> bool {
    !context
        .store
        .directory()
        .join("auto-update.disabled")
        .exists()
}
pub async fn preference(State(ctx): State<AppContext>, Json(req): Json<Preference>) -> Reply {
    // 本地服务监听端口随重启而变化，因此开关不能存储在按 origin 隔离的 localStorage。
    let path = ctx.store.directory().join("auto-update.disabled");
    match req.enabled {
        Some(false) => std::fs::write(&path, b"off").map_err(failure)?,
        Some(true) if path.exists() => std::fs::remove_file(&path).map_err(failure)?,
        _ => {}
    }
    Ok(Json(json!({"enabled":enabled(&ctx)})))
}
#[derive(serde::Deserialize)]
pub struct Prepare {
    manual: bool,
}
pub async fn prepare(
    State(ctx): State<AppContext>,
    Extension(app): Extension<tauri::AppHandle>,
    Json(req): Json<Prepare>,
) -> Reply {
    let pending = app.state::<Pending>();
    let mut ready = pending.0.try_lock().map_err(|_| failure("更新正在进行"))?;
    if !req.manual && !enabled(&ctx) {
        return Ok(Json(json!({"disabled":true})));
    }
    if ready.is_none() {
        let info = check_update().await.map_err(failure)?;
        if !info.update_available {
            return Ok(Json(
                json!({"available":false,"current":info.current_version}),
            ));
        }
        let updater = app
            .updater_builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .map_err(failure)?;
        let update = updater
            .check()
            .await
            .map_err(failure)?
            .ok_or_else(|| failure("新版本的签名更新包尚未就绪"))?;
        let url = &update.download_url;
        if update.version != info.latest_version
            || url.scheme() != "https"
            || url.host_str() != Some("github.com")
            || !url.path().starts_with(&format!(
                "/JumeiSama/PortShunt/releases/download/v{}/",
                update.version
            ))
        {
            return Err(failure("更新清单与正式发布版本不符"));
        }
        // 插件在 download 返回之前校验包签名；保持在内存中避免确认后再读取可能变化的文件。
        let bytes = update.download(|_, _| {}, || {}).await.map_err(failure)?;
        if !req.manual && !enabled(&ctx) {
            return Ok(Json(json!({"disabled":true})));
        }
        *ready = Some(Ready {
            package: update,
            bytes,
            ticket: crate::state::new_id(),
        });
    }
    let item = ready.as_ref().expect("prepared package");
    Ok(Json(
        json!({"available":true,"version":item.package.version,"ticket":item.ticket,"size":item.bytes.len()}),
    ))
}
#[derive(serde::Deserialize)]
pub struct Install {
    ticket: String,
    version: String,
}
pub async fn install(
    State(ctx): State<AppContext>,
    Extension(app): Extension<tauri::AppHandle>,
    Json(req): Json<Install>,
) -> Reply {
    let pending = app.state::<Pending>();
    let mut ready = pending.0.try_lock().map_err(|_| failure("更新正在进行"))?;
    if !ready
        .as_ref()
        .is_some_and(|r| r.ticket == req.ticket && r.package.version == req.version)
    {
        return Err(failure("更新已失效，请重新检查"));
    }
    let item = ready.take().expect("confirmed package");
    // 先还原系统网络。取消授权或恢复失败时，仍保留当前可运行的应用。
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        ctx.cores.shutdown()?;
        item.package.install(item.bytes).map_err(|e| e.to_string())
    })
    .await
    .map_err(failure)?
    .map_err(failure)?;
    app.request_restart();
    Ok(Json(json!({"installed":true})))
}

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
    let releases = "https://api.github.com/repos/JumeiSama/PortShunt/releases";
    let endpoint = std::env::var("PORTSHUNT_RELEASES_API").unwrap_or_else(|_| {
        if current.pre.is_empty() {
            format!("{releases}/latest")
        } else {
            format!("{releases}?per_page=100")
        }
    });
    let client = reqwest::Client::builder()
        .user_agent(concat!("PortShunt/", env!("CARGO_PKG_VERSION")))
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
