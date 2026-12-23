//! 备份是独立的加密文件。订阅链接、代理参数、本地集合始终在 Rust 端处理，
//! 不让明文数据经过 WebView 或远端存储。运行中的代理恢复记录仅属于本机，不参与同步。
use crate::{
    api::AppContext,
    resources,
    state::{AppState, new_id},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, num::NonZeroU32, path::Path, time::Duration};
const MAGIC: &[u8] = b"PortShunt1";
const LIMIT: usize = 64 * 1024 * 1024;
#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase")]
#[derive(Default)]
pub struct Request {
    action: String,
    passphrase: String,
    data: String,
    url: String,
    user: String,
    password: String,
}
#[derive(Serialize, Deserialize)]
struct Archive {
    state: AppState,
    assets: BTreeMap<String, String>,
}
fn key(password: &str, salt: &[u8]) -> Result<aead::LessSafeKey, String> {
    if password.chars().count() < 10 {
        return Err("备份口令至少需要 10 个字符".into());
    }
    let mut raw = [0u8; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(600_000).unwrap(),
        salt,
        password.as_bytes(),
        &mut raw,
    );
    let k = aead::UnboundKey::new(&aead::AES_256_GCM, &raw).map_err(|_| "密钥初始化失败")?;
    Ok(aead::LessSafeKey::new(k))
}
fn encrypt(password: &str, mut data: Vec<u8>) -> Result<Vec<u8>, String> {
    // 每份备份独立生成盐和随机数。文件头作为附加认证数据，防止格式混淆。
    let mut random = [0; 28];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| "随机数生成失败")?;
    key(password, &random[..16])?
        .seal_in_place_append_tag(
            aead::Nonce::try_assume_unique_for_key(&random[16..]).unwrap(),
            aead::Aad::from(MAGIC),
            &mut data,
        )
        .map_err(|_| "备份加密失败")?;
    let result = [MAGIC, &random, &data].concat();
    if result.len() > LIMIT {
        return Err("备份超过 64 MiB".into());
    }
    Ok(result)
}
fn decrypt(password: &str, data: &mut [u8]) -> Result<Archive, String> {
    if data.len() < MAGIC.len() + 44 || data.len() > LIMIT || !data.starts_with(MAGIC) {
        return Err("备份文件格式不符".into());
    }
    let (random, encrypted) = data[MAGIC.len()..].split_at_mut(28);
    let raw = key(password, &random[..16])?
        .open_in_place(
            aead::Nonce::try_assume_unique_for_key(&random[16..]).unwrap(),
            aead::Aad::from(MAGIC),
            encrypted,
        )
        .map_err(|_| "口令不正确或备份已损坏")?;
    serde_json::from_slice(raw).map_err(|_| "备份版本不兼容".into())
}
fn pack(mut state: AppState, root: &Path, password: &str) -> Result<Vec<u8>, String> {
    state.running = false;
    // 地理文件很大，可在恢复时按摘要重新下载。用户的自定义附件必须随备份保存。
    state.databases.clear();
    for sub in &mut state.subscriptions {
        sub.profile.history.clear();
    }
    let mut assets = BTreeMap::new();
    for a in state.subscriptions.iter().flat_map(|s| &s.profile.assets) {
        if !assets.contains_key(&a.sha) {
            assets.insert(a.sha.clone(), STANDARD.encode(a.read(root)?));
        }
    }
    encrypt(
        password,
        serde_json::to_vec(&Archive { state, assets }).map_err(|_| "备份序列化失败")?,
    )
}
async fn restore(
    context: &AppContext,
    archive: Archive,
    password: String,
) -> Result<Value, String> {
    let Archive { mut state, assets } = archive;
    let root = context.store.directory();
    state.running = false;
    state.upgrade_close_preference(cfg!(windows));
    // 恢复备份不代表信任其中可执行的自动代理脚本。保留内容供审阅，需明确重新启用。
    state.display.validate()?;
    crate::port_access::validate(&state)?;
    state.pac.check()?;
    if !state.pac.script.trim().is_empty() {
        state.pac.enabled = false;
    }
    for sub in &mut state.subscriptions {
        sub.profile.history.clear();
    }
    crate::parser::upgrade_nodes(&mut state);
    state.assign_selected()?;
    let mut rules = crate::routing::compile(&state.settings.rules, "default")?;
    rules.extend(crate::routing::compile_ports(&state.port_rules, "bound")?);
    state.settings.network.apply(&mut json!({}))?;
    crate::advanced::prune(&mut state);
    state.advanced.revision = new_id();
    for profile in &state.advanced.profiles {
        // 旧备份中的离线订阅可能暂时为空，仍须保留拒绝策略，便于恢复后手动修复。
        rules.extend(profile.catalog(&state, false)?.compiled);
    }
    for sub in &state.subscriptions {
        crate::profile::Catalog::check_overrides(&state, &sub.id)?;
        crate::profile_patch::effective_network(&state, &sub.id)?.apply(&mut json!({}))?;
        rules.extend(sub.profile.rules.iter().cloned());
        rules.extend(sub.profile.overrides.iter().cloned());
        for a in &sub.profile.assets {
            rules.extend(a.dependencies.iter().map(|key| format!("{key},")));
            let bytes = STANDARD
                .decode(assets.get(&a.sha).ok_or("备份缺少附件")?)
                .map_err(|_| "附件编码错误")?;
            if resources::hash(&bytes) != a.sha
                || !matches!(a.format.as_str(), "" | "yaml" | "text" | "mrs")
            {
                return Err("附件与清单不匹配".into());
            }
            // 规则附件在启动时要拼出文件名，因此只接受内核支持的三种扩展名。
            if a.category == "rule" && a.format.is_empty() {
                return Err("规则附件缺少格式".into());
            }
            let mut copy = a.clone();
            copy.save(root, &bytes)?;
        }
    }
    state.databases =
        resources::geo(root, &context.store.snapshot().databases, &rules, false).await?;
    let count = state.nodes.len();
    // 快照和普通导出的格式相同，沿用本次恢复口令。只有加密快照和新配置都写入成功，
    // 才替换内存中的状态，避免磁盘写满时丢失原有订阅。
    let ctx = context.clone();
    let name = tokio::task::spawn_blocking(move || {
        let root = ctx.store.directory();
        let name = format!("before-restore-{}.psbackup", new_id());
        let _history = ctx.store.history_writes.lock().unwrap();
        let mut replaced = Vec::new();
        ctx.cores.restore_offline(state, |old| {
            replaced.extend(old.subscriptions.iter().map(|s| s.id.clone()));
            let encrypted = pack(old.clone(), root, &password)?;
            fs::create_dir_all(root).map_err(|e| e.to_string())?;
            fs::write(root.join(&name), encrypted)
                .map_err(|_| "无法保存恢复前的加密快照".to_owned())
        })?;
        ctx.store.reviews.lock().unwrap().clear();
        for id in replaced {
            if let Err(error) = crate::profile_history::clear(root, &id) {
                ctx.store.log(format!("[备份恢复] {error}"));
            }
        }
        Ok::<_, String>(name)
    })
    .await
    .map_err(|_| "恢复任务中断")??;
    Ok(json!({"count":count,"snapshot":name}))
}
pub async fn run(context: AppContext, req: Request) -> Result<Value, String> {
    let _lock = context.cores.refreshing.lock().await;
    let remote = matches!(req.action.as_str(), "pull" | "push");
    let exporting = matches!(req.action.as_str(), "push" | "export");
    if !exporting
        && (context.store.data.read().unwrap().running
            || context.cores.system_entry_active()
            || context.cores.has_system_proxy()
            || context.cores.tun_active())
    {
        return Err("请先关闭系统代理、局域网代理、TUN 和多端口代理".into());
    }
    let mut data = if exporting {
        let ctx = context.clone();
        let pass = req.passphrase.clone();
        tokio::task::spawn_blocking(move || {
            pack(ctx.store.snapshot(), ctx.store.directory(), &pass)
        })
        .await
        .map_err(|_| "备份任务中断")??
    } else if req.action == "restore" {
        STANDARD.decode(&req.data).map_err(|_| "备份编码无效")?
    } else if remote {
        vec![]
    } else {
        return Err("备份操作无效".into());
    };
    if remote {
        let url = url::Url::parse(&req.url).map_err(|_| "请填写完整 WebDAV 文件地址")?;
        if url.scheme() != "https"
            || url.cannot_be_a_base()
            || url.path().ends_with('/')
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("请填写以 HTTPS 开头的 WebDAV 文件地址".into());
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(90))
            .build()
            .map_err(|_| "无法连接 WebDAV")?;
        let request = if exporting {
            client.put(url).body(std::mem::take(&mut data))
        } else {
            client.get(url)
        };
        let res = request
            .basic_auth(&req.user, Some(&req.password))
            .send()
            .await
            .map_err(|_| "WebDAV 请求失败")?;
        if !res.status().is_success() {
            return Err(format!("WebDAV 返回 {}", res.status()));
        }
        if exporting {
            return Ok(json!({"saved":true}));
        }
        data = resources::bounded(res, LIMIT).await?;
    }
    if exporting {
        let destination = dirs::download_dir()
            .ok_or("找不到系统下载目录")?
            .join(format!(
                "PortShunt-{}-{}.psbackup",
                chrono::Utc::now().format("%Y%m%d"),
                &new_id()[..8]
            ));
        fs::write(&destination, data).map_err(|_| "无法将备份保存到下载目录")?;
        return Ok(json!({"name":destination.file_name().and_then(|n|n.to_str())}));
    }
    let pass = req.passphrase.clone();
    let archive = tokio::task::spawn_blocking(move || decrypt(&pass, &mut data))
        .await
        .map_err(|_| "解密中断")??;
    restore(&context, archive, req.passphrase).await
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn encrypted_restore_preserves_explicit_routes_and_quarantines_damaged_old_xhttp() {
        use crate::{
            advanced, parser,
            profile::{Catalog, alias},
            profile_history::{Reason, Staged},
            state::StateStore,
        };
        let root = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let ctx = AppContext {
            cores: crate::core::CoreManager::new(store.clone()),
            store: store.clone(),
        };
        let password = "isolated-test";
        let text = "vless://00000000-0000-4000-8000-000000000000@edge.example:443?type=xhttp&security=tls&sni=example.org&path=%2Fprivate#Primary";
        let mut s = AppState {
            nodes: parser::parse_import(text, Some("feed".into())).unwrap(),
            ..Default::default()
        };
        let original = s.nodes[0].proxy.clone();
        s.nodes[0].id = "retained".into();
        let mut broken = s.nodes[0].clone();
        broken.id = "broken".into();
        broken.name = "Broken".into();
        s.nodes.push(broken);
        let mut local = parser::parse_import(
            "proxies: [{name: Local,type: http,server: localhost,port: 9988}]",
            None,
        )
        .unwrap()
        .remove(0);
        local.id = "local".into();
        s.nodes.push(local);
        for (i, n) in s.nodes.iter_mut().enumerate() {
            n.local_port = 21121 + i as u16;
            n.enabled = true;
        }
        s.ports.entry(21122).or_default().note = "keep".into();
        s.subscriptions.push(
            serde_json::from_value(json!({
                "id":"feed","name":"Feed","url":"","nodeIds":["retained","broken"],
                "profile":{"groups":[],"rules":[],"network_patch":{"mtu":1410,"fakeIp":false}}
            }))
            .unwrap(),
        );
        s.settings.network.fake_ip = true;
        s.advanced=serde_json::from_value(json!({
            "profiles":[{"id":"custom:test","name":"Custom","groups":[{"id":"group:a","kind":"select","name":"Work","sources":["feed"]}]}],
            "links":{"local":"broken"},
            "ports":{"retained":{"candidates":["local"]},"broken":{"via":"retained"}}
        })).unwrap();
        s.selection.source = "custom:test".into();
        s.pac.enabled = true;
        s.pac.script = "function FindProxyForURL(url,host){return '{{PROXY}}'}".into();
        // 同 ID 的本机历史不能随跨设备导入而复活。这里同时模拟本机现存快照和
        // 备份中错误携带的元数据，确保前者及时清理，后者不可作为本机记录使用。
        let snapshot = Staged::prepare(
            &root,
            &s.subscriptions[0],
            s.nodes[..2].to_vec(),
            Reason::Refresh,
        )
        .unwrap();
        s.subscriptions[0].profile.history = snapshot.versions.clone();
        snapshot.finish();
        *store.data.write().unwrap() = s.clone();
        // 旧字段只读，现代序列化会自动移除。直接写历史 JSON 测通整个解密、迁移和落盘过程。
        let mut file = json!({"state":s,"assets":{}});
        for i in 0..2 {
            let node = &mut file["state"]["nodes"][i];
            node["proxy"] = json!({"type":"socks5","server":"127.0.0.1","port":444});
            node["xrayOutbound"] = json!({"protocol":"vless","settings":{"vnext":[{"users":[{"id":original["uuid"]}]}]},
                "streamSettings":{"network":"xhttp","security":"tls","tlsSettings":{"serverName":"example.org"},"xhttpSettings":{"path":"/private"}}});
        }
        file["state"]["nodes"][1]["xrayOutbound"]["settings"] = json!({});
        file["state"]["nodes"][1]["protocol"] = json!("socks5");
        let encrypted = encrypt(password, serde_json::to_vec(&file).unwrap()).unwrap();
        let saved = run(
            ctx.clone(),
            Request {
                action: "restore".into(),
                passphrase: password.into(),
                data: STANDARD.encode(encrypted),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let restored = StateStore::from_file(root.join("state.json")).snapshot();
        assert_eq!(restored.nodes[0].proxy, original);
        assert_eq!(restored.nodes[0].local_port, 21121);
        assert_eq!(restored.nodes[0].id, "retained");
        assert_eq!(restored.advanced.ports["retained"].candidates, ["local"]);
        assert!(restored.nodes[1].check_credentials().is_err());
        assert!(!restored.nodes[1].enabled);
        assert_eq!(restored.blocked(), [21122]);
        assert_eq!(restored.ports[&21122].note, "keep");
        assert!(!restored.advanced.ports.contains_key("broken"));
        assert!(advanced::port_blocked(&restored, &restored.nodes[2]));
        assert!(restored.subscriptions[0].profile.history.is_empty());
        assert!(!restored.pac.enabled && !restored.pac.script.is_empty());
        assert_eq!(
            restored.subscriptions[0].profile.network_patch.mtu,
            Some(1410)
        );
        assert_eq!(
            fs::read_dir(root.join("profile-history")).unwrap().count(),
            0
        );
        let compiled = Catalog::new(&restored).config(&restored, 0).unwrap();
        assert_eq!(
            compiled["proxies"][1],
            json!({"name":alias("broken"),"type":"reject"})
        );
        assert_eq!(compiled["proxies"][0]["network"], "xhttp");
        assert!(!compiled.to_string().contains("127.0.0.1"));
        assert!(!json!(restored).to_string().contains("xrayOutbound"));
        assert!(ctx.cores.validate_profile("custom:test".into()).is_ok());
        let mut previous = fs::read(root.join(saved["snapshot"].as_str().unwrap())).unwrap();
        let old = decrypt(password, &mut previous).unwrap();
        assert!(old.state.subscriptions[0].profile.history.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn restoring_an_archive_writes_a_reusable_encrypted_rollback() {
        let root = std::env::temp_dir().join(new_id());
        let store = crate::state::StateStore::from_file(root.join("state.json"));
        let ctx = AppContext {
            cores: crate::core::CoreManager::new(store.clone()),
            store: store.clone(),
        };
        store.data.write().unwrap().settings.theme = "green".into();
        let password = "sample-phrase";
        let request = |data| Request {
            action: "restore".into(),
            data,
            passphrase: password.into(),
            ..Default::default()
        };
        let data = pack(AppState::default(), &root, password).unwrap();
        let result = run(ctx.clone(), request(STANDARD.encode(data)))
            .await
            .unwrap();
        assert_eq!(store.snapshot().settings.theme, "system");
        let previous = fs::read(root.join(result["snapshot"].as_str().unwrap())).unwrap();
        assert!(previous.starts_with(MAGIC));
        run(ctx, request(STANDARD.encode(previous))).await.unwrap();
        assert_eq!(
            crate::state::StateStore::from_file(root.join("state.json"))
                .snapshot()
                .settings
                .theme,
            "green"
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn encrypted_backup_roundtrip_and_tamper() {
        let archive = Archive {
            state: Default::default(),
            assets: BTreeMap::from([("test".into(), "private-data".into())]),
        };
        let mut bytes = encrypt("sample-phrase", serde_json::to_vec(&archive).unwrap()).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("private-data"));
        assert_eq!(
            decrypt("sample-phrase", &mut bytes.clone()).unwrap().assets["test"],
            "private-data"
        );
        *bytes.last_mut().unwrap() ^= 1;
        assert!(decrypt("sample-phrase", &mut bytes).is_err());
    }
}
