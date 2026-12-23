//! 编辑器默认导出主文件。用户明确选择附件时，额外保存本订阅的本地集合。
//! 即使原文中有绝对路径，路径也只充当内存字典的键，永不据此读写磁盘。
use super::{ApiError, Subscription, SubscriptionRequest, resources};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::path::Path;

// 本地导入 API 的整个 JSON 请求上限是 64 MiB。预留文件名和表单字段的空间，
// 按实际发送的转义后长度判定，让导出成功的文件可以直接送回同一接口。
const REQUEST_BUDGET: usize = 63 * 1024 * 1024;
const TOO_BIG: &str = "订阅文件超过导入上限，请分别导出主文件和保留原附件";
const INVALID: &str = "订阅附件包格式不符或已损坏";
const FORMAT: &str = "PortShunt-subscription-v1";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    format: String,
    text: String,
    files: resources::Files,
}

pub(super) fn encode(
    root: &Path,
    sub: &Subscription,
    raw: String,
    bundle: bool,
) -> Result<(&'static str, String), ApiError> {
    let (ext, body) = if bundle {
        let doc = crate::profile_patch::source_document(&raw).map_err(ApiError::bad_request)?;
        let mut files = resources::Files::new();
        let mut total = raw.len();
        // 只能从所选订阅的已校验缓存取数据，不能由 YAML 路径访问任意文件。
        // 保留原始内容（含 MRS 二进制和 YAML 注释），重新导入时仍按原定义做筛选和重命名。
        for asset in sub.profile.assets.iter().filter(|a| a.kind == "file") {
            let key = format!("{}-providers", asset.category);
            let definition = &doc[&key][&asset.name];
            if definition["type"] != "file" {
                return Err(ApiError::bad_request(INVALID));
            }
            let Some(path) = definition["path"].as_str() else {
                // 无路径的内联备用 payload 已包含在原文里，没有单独附件。
                continue;
            };
            let bytes = asset.read(root).map_err(ApiError::bad_request)?;
            let data = STANDARD.encode(bytes);
            if let Some(previous) = files.get(path) {
                if previous != &data {
                    return Err(ApiError::bad_request(
                        "同一路径的集合内容不同，请使用加密备份",
                    ));
                }
                continue;
            }
            total = total.saturating_add(data.len()).saturating_add(path.len());
            if total > REQUEST_BUDGET {
                return Err(ApiError::bad_request(TOO_BIG));
            }
            files.insert(path.into(), data);
        }
        let body = serde_json::to_string(&Bundle {
            format: FORMAT.into(),
            text: raw,
            files,
        })
        .map_err(|_| ApiError::internal(INVALID))?;
        ("pssub", body)
    } else {
        let ext = if serde_yaml::from_str::<serde_yaml::Value>(&raw).is_ok_and(|v| v.is_mapping()) {
            "yaml"
        } else {
            "txt"
        };
        (ext, raw)
    };
    if serde_json::to_vec(&body)
        .map_err(|_| ApiError::internal(INVALID))?
        .len()
        > REQUEST_BUDGET
    {
        return Err(ApiError::bad_request(TOO_BIG));
    }
    Ok((ext, body))
}

pub(super) fn unpack(req: &mut SubscriptionRequest) -> Result<(), ApiError> {
    // 拒绝混合来源，不允许文件夹中的同名附件盖过包内内容。只传主文和附件给
    // 现有解析器，不能把 URL、路由、端口等请求参数从包中带入。
    if req.url.is_some() || !req.files.is_empty() {
        return Err(ApiError::bad_request("导入 .pssub 文件时无需另选附件"));
    }
    let raw = req
        .text
        .take()
        .ok_or_else(|| ApiError::bad_request(INVALID))?;
    let bundle: Bundle = serde_json::from_str(&raw).map_err(|_| ApiError::bad_request(INVALID))?;
    if bundle.format != FORMAT || bundle.text.trim().is_empty() {
        return Err(ApiError::bad_request(INVALID));
    }
    req.text = Some(bundle.text);
    req.files = bundle.files;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        api::{AppContext, DocumentRequest, add_subscription, document, document_key, ports},
        core::CoreManager,
        state::{StateStore, new_id},
    };
    use axum::{Json, extract::State};
    use std::{fs, path::PathBuf};

    fn fixture(root: &Path) -> AppContext {
        let store = StateStore::from_file(root.join("state.json"));
        AppContext {
            cores: CoreManager::new(store.clone()),
            store,
        }
    }

    // 与编辑器调用同一份原文和编码逻辑。始终从生成的文件读回，而非把原输入直接传给导入器。
    fn write(ctx: &AppContext, bundle: bool) -> PathBuf {
        let state = ctx.store.snapshot();
        let sub = &state.subscriptions[0];
        let raw = ports::local_document(&state, sub).unwrap();
        let dir = ctx.store.directory();
        let (ext, body) = encode(dir, sub, raw, bundle).unwrap();
        let path = ports::write_export_in(dir, "subscription", ext, &body)
            .unwrap()
            .0;
        PathBuf::from(path["path"].as_str().unwrap())
    }

    async fn import(
        ctx: &AppContext,
        text: String,
        files: resources::Files,
        bundle: bool,
    ) -> Result<(), ApiError> {
        add_subscription(
            State(ctx.clone()),
            Json(SubscriptionRequest {
                text: Some(text),
                files,
                bundle,
                ..Default::default()
            }),
        )
        .await
        .map(|_| ())
    }

    #[tokio::test]
    async fn saved_yaml_and_base64_links_round_trip_through_local_files() {
        let link = "trojan://sample%2Bkey@edge.example:443#Example";
        let yaml = "# Keep this comment\nproxies: [{name: 入口, type: http, server: localhost, port: 9099}]\nproxy-groups: [{name: Group, type: select, proxies: [入口]}]\nrules: ['MATCH,Group']";
        for (text, expected, ext) in [
            (yaml.to_owned(), yaml, "yaml"),
            (link.to_owned(), link, "txt"),
            (STANDARD.encode(link), link, "txt"),
        ] {
            let root = std::env::temp_dir().join(new_id());
            let src = fixture(&root.join("from"));
            let dst = fixture(&root.join("to"));
            import(&src, text, Default::default(), false).await.unwrap();
            let path = write(&src, false);
            assert_eq!(path.extension().unwrap(), ext);
            let raw = fs::read_to_string(path).unwrap();
            assert_eq!(raw, expected);
            import(&dst, raw, Default::default(), false).await.unwrap();
            let saved = StateStore::from_file(root.join("to/state.json")).snapshot();
            assert_eq!(saved.subscriptions[0].profile.template, expected);
            assert_eq!(src.store.snapshot().nodes[0].proxy, saved.nodes[0].proxy);
            assert!(!saved.nodes[0].enabled && saved.nodes[0].local_port == 0);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[tokio::test]
    async fn selected_local_providers_round_trip_with_original_paths_and_no_unrelated_data() {
        let root = std::env::temp_dir().join(new_id());
        let src = fixture(&root.join("from"));
        let dst = fixture(&root.join("to"));
        let raw = "proxy-providers:\n  Team: {type: file, path: ./nodes/list.yaml, override: {additional-prefix: '工作 '}}\nrule-providers:\n  Team: {type: file, path: ./rules/domains.txt, format: text, behavior: domain}\nproxy-groups: [{name: Group, type: select, use: [Team]}]\nrules: ['RULE-SET,Team,Group', 'MATCH,DIRECT']";
        let files = resources::Files::from([
            ("list.yaml".into(), STANDARD.encode("proxies: [{name: A, type: http, server: localhost, port: 9010, username: test, password: local-only}]")),
            ("domains.txt".into(), STANDARD.encode("example.org\n")),
            ("other.txt".into(), STANDARD.encode("not-referenced")),
        ]);
        import(&src, raw.into(), files.clone(), false)
            .await
            .unwrap();
        let id = {
            let mut state = src.store.data.write().unwrap();
            state.subscriptions[0].url = "https://example.org/?token=not-in-bundle".into();
            state.subscriptions[0]
                .profile
                .overrides
                .push("DOMAIN,secret.example,REJECT".into());
            state.subscriptions[0].id.clone()
        };
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("x-portshunt-editor", document_key().parse().unwrap());
        let stale = document(
            State(src.clone()),
            headers,
            Json(DocumentRequest {
                id,
                section: "export-bundle".into(),
                revision: Some("stale".into()),
            }),
        )
        .await
        .unwrap_err();
        assert!(stale.message.contains("订阅内容已变化"));

        let plain = fs::read_to_string(write(&src, false)).unwrap();
        assert_eq!(plain, raw);
        assert!(
            import(&dst, plain.clone(), Default::default(), false)
                .await
                .is_err()
        );
        let path = write(&src, true);
        assert_eq!(path.extension().unwrap(), "pssub");
        let package = fs::read_to_string(path).unwrap();
        assert!(!package.contains("not-in-bundle") && !package.contains("secret.example"));
        let doc: Bundle = serde_json::from_str(&package).unwrap();
        assert_eq!(doc.files.len(), 2);
        assert_eq!(doc.files["./nodes/list.yaml"], files["list.yaml"]);
        assert_eq!(doc.files["./rules/domains.txt"], files["domains.txt"]);
        assert!(
            import(&dst, package.clone(), files.clone(), true)
                .await
                .is_err()
        );
        for invalid in [
            "{}",
            &package.replace(FORMAT, "unknown-version"),
            &package.replace(&files["list.yaml"], "bad%"),
        ] {
            assert!(
                import(&dst, invalid.into(), Default::default(), true)
                    .await
                    .is_err()
            );
        }
        assert!(dst.store.snapshot().subscriptions.is_empty());
        import(&dst, package, Default::default(), true)
            .await
            .unwrap();
        import(&dst, plain, files, false).await.unwrap();
        let state = dst.store.snapshot();
        assert_eq!(state.nodes.len(), 2);
        for n in state.nodes {
            assert_eq!(n.name, "工作 A");
            assert_eq!(n.proxy["password"], "local-only");
        }
        for s in state.subscriptions {
            assert_eq!(s.profile.template, raw);
            assert!(s.url.is_empty());
            assert_eq!(s.profile.assets.len(), 2);
            for a in s.profile.assets {
                assert_eq!(
                    a.read(src.store.directory()).unwrap(),
                    a.read(dst.store.directory()).unwrap()
                );
            }
        }
        fs::remove_dir_all(root).unwrap();
    }
}
