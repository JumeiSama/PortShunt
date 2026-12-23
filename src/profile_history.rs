//! 订阅历史只承载该订阅的配置。账号、端口、跟随关系和用户选中的下载路线
//! 都以当前状态为准。记录不会递归包含旧历史，也不会输出到普通的状态 API。
use crate::{
    profile::Profile,
    resources::hash,
    state::{ProxyNode, Subscription, new_id},
};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub const LIMIT: usize = 8;
pub const BYTES: usize = 64 * 1024 * 1024;
const DECODED: u64 = 128 * 1024 * 1024;
const INVALID: &str = "本地历史已损坏或密钥不匹配，未修改当前配置";
const WRITE: &str = "无法保存本地历史，请检查数据目录和可用空间";

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    Scheduled,
    Refresh,
    Resources,
    File,
    Rules,
    Groups,
    Network,
    Rollback,
    Overrides,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Version {
    pub id: String,
    time: i64,
    reason: Reason,
    nodes: usize,
    rules: usize,
    groups: usize,
    bytes: usize,
}

/// 历史属于可选索引。某次升级新增了原因枚举，或一条记录的时间、长度被改坏时，
/// 不能让整个 state.json 反序列化失败而丢失所有订阅和端口。逐项检查并保留有效项，
/// 文件本身仍要在恢复前通过长度、密钥及内容摘要校验，绝不从索引直接恢复数据。
pub(crate) fn read_index<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Vec<Version>, D::Error> {
    let raw = serde_json::Value::deserialize(input)?;
    let serde_json::Value::Array(rows) = raw else {
        return Ok(Vec::new());
    };
    let mut valid = Vec::<Version>::new();
    let mut left = BYTES;
    for row in rows {
        let Ok(v) = serde_json::from_value::<Version>(row) else {
            continue;
        };
        // 浏览器的 Date 超过范围会在渲染 toISOString() 时抛错；只接收 1970–9999 年。
        if !(0..253402300800).contains(&v.time)
            || !(28..=left).contains(&v.bytes)
            || !valid_record_id(&v.id)
            || valid.iter().any(|prior| prior.id == v.id)
        {
            continue;
        }
        left -= v.bytes;
        valid.push(v);
        if valid.len() == LIMIT {
            break;
        }
    }
    Ok(valid)
}

/// 文件内容只在 Rust 端短暂展开。provider 和规则附件按内容寻址，回滚时通过
/// Asset::read 比对历史摘要，不向服务商发起新的请求，也不会使用同名的新资源。
#[derive(Serialize, Deserialize)]
pub struct Snapshot {
    pub profile: Profile,
    pub nodes: Vec<ProxyNode>,
}

/// 同一份正文和相同的资源摘要只更新上次检查时间及配额。
/// 否则每小时自动刷新会用大量重复版本挤掉真正需要找回的变更。
pub fn changed(old: &Profile, next: &Profile, previous: &[ProxyNode], fresh: &[ProxyNode]) -> bool {
    if old.template != next.template
        || old.local_file != next.local_file
        || old.sections != next.sections
        || old.overrides != next.overrides
        || old.network_patch != next.network_patch
        || old.section_edges != next.section_edges
        || old.rules != next.rules
        || old
            .assets
            .iter()
            .map(|a| (&a.category, &a.name, &a.sha))
            .ne(next.assets.iter().map(|a| (&a.category, &a.name, &a.sha)))
        || previous
            .iter()
            .map(|n| (&n.name, &n.proxy))
            .ne(fresh.iter().map(|n| (&n.name, &n.proxy)))
    {
        return true;
    }
    // 同样的可见规则可能从“整段”变成“增量”，或者调整了锚点。
    // 判定时也比较增量指令和已展开的组，确保这些修改本身也可回退。
    serde_json::to_vec(&(&old.incremental, &old.groups)).ok()
        != serde_json::to_vec(&(&next.incremental, &next.groups)).ok()
}

fn directory(root: &Path, id: &str, create: bool) -> Result<PathBuf, String> {
    let base = root.join("profile-history");
    let dir = base.join(hash(id.as_bytes()));
    if create {
        fs::create_dir_all(root).map_err(|_| WRITE)?;
    }
    for path in [&base, &dir] {
        if create {
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            if let Err(e) = builder.create(path)
                && e.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(WRITE.into());
            }
        }
        // 文件名只由内部标识生成。不要沿用户数据目录中的符号链接写到别处。
        if !fs::symlink_metadata(path).is_ok_and(|v| v.is_dir()) {
            return Err("本地历史目录不可用".into());
        }
    }
    Ok(dir)
}
fn valid_record_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|n| n.is_ascii_hexdigit())
}
fn snapshot_path(dir: &Path, id: &str) -> Result<PathBuf, String> {
    if !valid_record_id(id) {
        return Err(INVALID.into());
    }
    Ok(dir.join(format!("{id}.snap")))
}
fn write_new(path: &Path, data: &[u8]) -> Result<(), String> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path).map_err(|_| WRITE)?;
    if file.write_all(data).and_then(|_| file.sync_all()).is_err() {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(WRITE.into());
    }
    Ok(())
}
fn key(dir: &Path, create: bool) -> Result<aead::LessSafeKey, String> {
    let path = dir.join("local.key");
    // 独立随机密钥与快照分开存放。防止仅复制一份 .snap 即泄露账号，
    // 整个本机账户被读取时仍须依赖操作系统的磁盘加密和访问控制。
    let mut raw = [0; 32];
    if create && !path.try_exists().map_err(|_| WRITE)? {
        SystemRandom::new().fill(&mut raw).map_err(|_| WRITE)?;
        write_new(&path, &raw)?;
    } else {
        if !fs::symlink_metadata(&path).is_ok_and(|v| v.is_file() && v.len() == 32) {
            return Err(INVALID.into());
        }
        fs::File::open(&path)
            .and_then(|mut f| f.read_exact(&mut raw))
            .map_err(|_| INVALID)?;
    }
    Ok(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, &raw).map_err(|_| INVALID)?,
    ))
}
fn aad(source: &str, record: &str) -> String {
    format!("PortShunt-profile-v1/{}/{record}", hash(source.as_bytes()))
}
fn clear_bindings(node: &mut ProxyNode) {
    // 旧 ID 可能仍被固定端口、跨订阅选择或代理链引用。只允许 reconcile 在
    // 能证实账号未变时继承当前 ID，不凭同名或历史端口恢复转发。
    node.id.clear();
    node.enabled = false;
    node.local_port = 0;
    node.clear_delay();
    node.favorite = false;
}

pub struct Staged {
    pending: Option<PathBuf>,
    dir: PathBuf,
    pub versions: Vec<Version>,
}
impl Drop for Staged {
    fn drop(&mut self) {
        if let Some(path) = self.pending.take() {
            let _ = fs::remove_file(path);
        }
    }
}
impl Staged {
    pub fn prepare(
        root: &Path,
        source: &Subscription,
        mut nodes: Vec<ProxyNode>,
        reason: Reason,
    ) -> Result<Self, String> {
        let dir = directory(root, &source.id, true)?;
        let id = new_id();
        let path = snapshot_path(&dir, &id)?;
        let mut profile = source.profile.clone();
        let mut history = std::mem::take(&mut profile.history);
        for node in &mut nodes {
            clear_bindings(node);
        }
        let mut version = Version {
            id: id.clone(),
            time: crate::resources::now(),
            reason,
            nodes: nodes.len(),
            rules: profile.rules.len() + profile.overrides.len(),
            groups: profile.groups.len(),
            bytes: 0,
        };
        let plain = serde_json::to_vec(&Snapshot { profile, nodes }).map_err(|_| WRITE)?;
        if plain.len() as u64 > DECODED {
            return Err("当前配置超过本地历史可恢复大小，未提交修改".into());
        }
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&plain).map_err(|_| WRITE)?;
        let mut compressed = encoder.finish().map_err(|_| WRITE)?;
        let mut nonce = [0; 12];
        SystemRandom::new().fill(&mut nonce).map_err(|_| WRITE)?;
        key(&dir, true)?
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(aad(&source.id, &id).as_bytes()),
                &mut compressed,
            )
            .map_err(|_| WRITE)?;
        version.bytes = nonce.len() + compressed.len();
        if version.bytes > BYTES {
            return Err("当前配置超过本地历史可恢复大小，未提交修改".into());
        }
        let mut data = Vec::with_capacity(version.bytes);
        data.extend(nonce);
        data.extend(compressed);
        // 新建随机文件并同步后才提交索引。历史永远不原地改写，崩溃最多留下
        // 无索引的密文，下次成功提交会一并回收。
        write_new(&path, &data)?;
        history.insert(0, version);
        history.truncate(LIMIT);
        let mut used = 0usize;
        history.retain(|v| {
            used = used.saturating_add(v.bytes);
            used <= BYTES
        });
        Ok(Self {
            pending: Some(path),
            dir,
            versions: history,
        })
    }
    pub fn finish(mut self) {
        self.pending.take();
        // 只能在状态文件原子替换成功后回收旧版本。refreshing 锁覆盖此过程，
        // 不会误删其他正在应用的候选文件。
        if let Ok(entries) = fs::read_dir(&self.dir) {
            for file in entries.flatten() {
                let path = file.path();
                let Some(id) = path.file_stem().and_then(|v| v.to_str()) else {
                    continue;
                };
                if snapshot_path(&self.dir, id).ok().as_ref() == Some(&path)
                    && !self.versions.iter().any(|v| v.id == id)
                {
                    let _ = fs::remove_file(path);
                }
            }
        }
    }
}

pub fn load(root: &Path, sub: &Subscription, record: &str) -> Result<Snapshot, String> {
    let meta = sub
        .profile
        .history
        .iter()
        .find(|v| v.id == record)
        .ok_or("该历史版本已过期，请刷新列表")?;
    let dir = directory(root, &sub.id, false)?;
    let path = snapshot_path(&dir, record)?;
    if !(28..=BYTES).contains(&meta.bytes)
        || !fs::symlink_metadata(&path).is_ok_and(|v| v.is_file() && v.len() == meta.bytes as u64)
    {
        return Err(INVALID.into());
    }
    let mut data = vec![0; meta.bytes];
    fs::File::open(&path)
        .and_then(|mut f| f.read_exact(&mut data))
        .map_err(|_| INVALID)?;
    let (nonce, encrypted) = data.split_at_mut(12);
    let compressed = key(&dir, false)?
        .open_in_place(
            aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| INVALID)?,
            aead::Aad::from(aad(&sub.id, record).as_bytes()),
            encrypted,
        )
        .map_err(|_| INVALID)?;
    let mut raw = vec![];
    GzDecoder::new(&*compressed)
        .take(DECODED + 1)
        .read_to_end(&mut raw)
        .map_err(|_| INVALID)?;
    if raw.len() as u64 > DECODED {
        return Err(INVALID.into());
    }
    let mut snapshot: Snapshot = serde_json::from_slice(&raw).map_err(|_| INVALID)?;
    snapshot.profile.history.clear();
    for asset in &snapshot.profile.assets {
        asset.read(root)?;
    }
    for node in &mut snapshot.nodes {
        clear_bindings(node);
        node.id = new_id();
        node.subscription_id = Some(sub.id.clone());
    }
    crate::dns::restore_node_aliases(&snapshot.profile.template, &sub.id, &mut snapshot.nodes);
    Ok(snapshot)
}

/// 列出版本时只做有界的元数据检查，不要为了显示历史页解密几十 MiB 的敏感内容。
/// 即使索引已空，损坏的残留密钥也会阻止下次写入，此时同样保留用户清理入口。
pub fn incomplete(root: &Path, sub: &Subscription) -> bool {
    let index = &sub.profile.history;
    let Ok(dir) = directory(root, &sub.id, false) else {
        return !index.is_empty();
    };
    match fs::symlink_metadata(dir.join("local.key")) {
        Ok(v) if v.is_file() && v.len() == 32 => (),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && index.is_empty() => return false,
        _ => return true,
    }
    index.iter().any(|v| {
        !snapshot_path(&dir, &v.id).is_ok_and(|p| {
            fs::symlink_metadata(p).is_ok_and(|file| file.is_file() && file.len() == v.bytes as u64)
        })
    })
}

/// 只移除由本模块生成的文件，忽略其他命名。即使清理被中断也不影响已提交的配置。
pub fn clear(root: &Path, id: &str) -> Result<(), String> {
    if !root
        .join("profile-history")
        .join(hash(id.as_bytes()))
        .try_exists()
        .map_err(|_| WRITE)?
    {
        return Ok(());
    }
    let dir = directory(root, id, false)?;
    let error = "历史索引已清除，部分本地文件无法移除";
    for entry in fs::read_dir(&dir).map_err(|_| error)? {
        let path = entry.map_err(|_| error)?.path();
        let Some(stem) = path.file_stem().and_then(|v| v.to_str()) else {
            continue;
        };
        if path == dir.join("local.key") || snapshot_path(&dir, stem).ok().as_ref() == Some(&path) {
            fs::remove_file(path).map_err(|_| error)?;
        }
    }
    let _ = fs::remove_dir(&dir);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Subscription, Vec<ProxyNode>) {
        let id = new_id();
        let raw = "proxies:\n - { name: A, type: http, server: localhost, port: 8000, username: user, password: SUPER-PRIVATE }";
        let mut nodes = crate::parser::parse_import(raw, Some(id.clone())).unwrap();
        nodes[0].favorite = true;
        nodes[0].enabled = true;
        nodes[0].local_port = 20112;
        let mut profile = Profile::parse(raw, &nodes);
        profile.template = raw.into();
        (
            Subscription {
                id,
                name: "Test".into(),
                url: "https://example.com/private-url".into(),
                download_route: Default::default(),
                node_ids: vec![nodes[0].id.clone()],
                updated_at: None,
                profile,
                quota: Default::default(),
            },
            nodes,
        )
    }

    #[test]
    fn history_is_bounded_authenticated_and_does_not_restore_bindings() {
        let root = std::env::temp_dir().join(new_id());
        let (mut sub, nodes) = sample();
        for i in 0..LIMIT + 2 {
            sub.profile.rules = vec![format!("DOMAIN,{i}.test,DIRECT")];
            let staged = Staged::prepare(&root, &sub, nodes.clone(), Reason::Scheduled).unwrap();
            sub.profile.history = staged.versions.clone();
            staged.finish();
        }
        let dir = directory(&root, &sub.id, false).unwrap();
        assert_eq!(sub.profile.history.len(), LIMIT);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), LIMIT + 1);
        assert!(!incomplete(&root, &sub));
        assert!(sub.profile.history.iter().map(|v| v.bytes).sum::<usize>() <= BYTES);
        let id = &sub.profile.history[0].id;
        let path = snapshot_path(&dir, id).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("SUPER-PRIVATE"));
        assert!(snapshot_path(&dir, "../../outside").is_err());
        let restored = load(&root, &sub, id).unwrap();
        assert_eq!(restored.profile.rules, sub.profile.rules);
        assert!(restored.profile.history.is_empty());
        let node = &restored.nodes[0];
        assert_eq!(node.proxy["password"], "SUPER-PRIVATE");
        assert_ne!(node.id, nodes[0].id);
        assert!(!node.enabled && !node.favorite && node.local_port == 0);
        bytes[15] ^= 1;
        fs::write(path, bytes).unwrap();
        assert!(load(&root, &sub, id).is_err());
        // 模拟状态文件保存失败。新文件随未提交对象清理，旧版本没有被提前回收。
        drop(Staged::prepare(&root, &sub, nodes, Reason::Rules).unwrap());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), LIMIT + 1);
        fs::write(dir.join("local.key"), b"short").unwrap();
        assert!(incomplete(&root, &sub));
        assert!(load(&root, &sub, id).is_err());
        sub.profile.history.clear();
        assert!(incomplete(&root, &sub));
        clear(&root, &sub.id).unwrap();
        assert!(!incomplete(&root, &sub));
        assert!(!dir.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn malformed_rows_cannot_reset_the_application_or_hide_other_valid_versions() {
        use crate::state::{AppState, StateStore};
        use serde_json::json;
        let root = std::env::temp_dir().join(new_id());
        let (sub, nodes) = sample();
        let staged = Staged::prepare(&root, &sub, nodes.clone(), Reason::Rules).unwrap();
        let good = json!(staged.versions[0]);
        staged.finish();
        let mut state = json!(AppState {
            subscriptions: vec![sub],
            nodes,
            ..Default::default()
        });
        let path = root.join("state.json");
        let mut rows = vec![json!(null), json!({"id":"not-a-record"})];
        for (key, value) in [
            ("id", json!("../bad")),
            ("time", json!(i64::MAX)),
            ("bytes", json!(BYTES + 1)),
            ("reason", json!("unknown")),
        ] {
            let mut broken = good.clone();
            broken[key] = value;
            rows.push(broken);
        }
        rows.extend([good.clone(), good.clone()]);
        state["subscriptions"][0]["profile"]["history"] = json!(rows);
        fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
        let restored = StateStore::from_file(path.clone()).snapshot();
        assert_eq!(restored.nodes[0].local_port, 20112);
        let sub = &restored.subscriptions[0];
        assert_eq!(json!(sub.profile.history), json!([good]));
        assert!(load(&root, sub, &sub.profile.history[0].id).is_ok());
        state["subscriptions"][0]["profile"]["history"] = json!("broken");
        fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
        let restored = StateStore::from_file(path).snapshot();
        assert_eq!(restored.nodes[0].id, sub.node_ids[0]);
        assert!(restored.subscriptions[0].profile.history.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn identical_refresh_or_quota_update_does_not_evict_history() {
        let (mut old, nodes) = sample();
        old.profile.assets.push(Default::default());
        let mut next = old.profile.clone();
        next.assets[0].updated = 999;
        next.assets[0].quota.download = Some(222);
        next.assets[0].stale = true;
        assert!(!changed(&old.profile, &next, &nodes, &nodes));
        next.assets[0].sha = "new".into();
        assert!(changed(&old.profile, &next, &nodes, &nodes));
    }
}
