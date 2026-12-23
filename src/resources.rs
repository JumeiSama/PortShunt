//! 远程配置只能提供数据，不能控制本机文件路径、管理接口或监听地址。
//! 先将候选资源写入以内容摘要命名的缓存，确认整份配置可用才提交对它的引用。
//! 这样旧内核运行期间即使刷新失败，也不会读到半份新数据或覆盖用户的旧规则。
use crate::{
    parser,
    profile::{Profile, Quota},
    state::{AppState, ProxyNode, new_id},
};
use futures_util::{StreamExt, TryStreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

pub const GEO: [(&str, &str); 3] = [
    ("GEOIP", "geoip.dat"),
    ("GEOSITE", "geosite.dat"),
    ("IP-ASN", "GeoLite2-ASN.mmdb"),
];
const MIB: usize = 1024 * 1024;
pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
pub(crate) fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

// 备份、恢复前快照、订阅附件和导出文件都可能包含凭据。仅写入本次独占创建的文件，
// 避免同名覆盖和意外跟随符号链接。写入或同步失败时清理半份文件，令调用者保留旧状态。
pub(crate) fn write_private_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    if let Err(error) = file.write_all(data).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Asset {
    pub name: String,
    pub category: String,
    pub kind: String,
    pub behavior: String,
    pub format: String,
    pub sha: String,
    pub updated: i64,
    pub interval: i64,
    pub size: usize,
    pub count: usize,
    pub quota: Quota,
    // 规则集和代理集允许同名。只在相同来源、相同定义下复用缓存。
    pub definition: String,
    pub members: Vec<String>,
    pub dependencies: Vec<String>,
    pub health: Value,
    pub stale: bool,
}
impl Asset {
    pub fn due(&self) -> bool {
        self.interval > 0 && now().saturating_sub(self.updated) >= self.interval
    }
    pub fn view(&self) -> Value {
        json!({"name":self.name,"category":self.category,"kind":self.kind,"behavior":self.behavior,"format":self.format,"updated":self.updated,"interval":self.interval,"size":self.size,"count":self.count,"quota":self.quota,"stale":self.stale})
    }
    fn path(&self, root: &Path) -> Result<PathBuf, String> {
        if self.sha.len() != 64 || !self.sha.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("缓存标识无效".into());
        }
        Ok(root.join("assets").join(&self.sha))
    }
    pub(crate) fn read(&self, root: &Path) -> Result<Vec<u8>, String> {
        let data = fs::read(self.path(root)?)
            .map_err(|_| format!("{} 缓存缺失，请更新资源", self.name))?;
        if hash(&data) != self.sha {
            return Err(format!("{} 缓存校验失败，请重新更新", self.name));
        }
        Ok(data)
    }
    pub(crate) fn save(&mut self, root: &Path, data: &[u8]) -> Result<(), String> {
        self.sha = hash(data);
        self.updated = now();
        self.size = data.len();
        let path = self.path(root)?;
        let tmp = path.with_extension(new_id());
        fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        write_private_file(&tmp, data).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &path).map_err(|e| {
            let _ = fs::remove_file(tmp);
            e.to_string()
        })
    }
}
pub type Databases = BTreeMap<String, Asset>;

// 逐块限制解码前的字节数。服务端不返回 Content-Length 时也不能无限消耗内存。
pub async fn bounded(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    if !response.status().is_success() {
        return Err(format!("服务器返回 {}", response.status()));
    }
    let mut data = vec![];
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        if error.is_timeout() {
            "下载超时，请检查网络后重试"
        } else {
            "资源读取中断"
        }
    })? {
        if data.len() + chunk.len() > limit {
            return Err("资源超过大小限制".into());
        }
        data.extend_from_slice(&chunk);
    }
    if data.is_empty() {
        return Err("服务器返回空文件".into());
    }
    Ok(data)
}
async fn download(raw: &str, definition: &Value, limit: usize) -> Result<(Vec<u8>, Quota), String> {
    let mut url = url::Url::parse(raw).map_err(|_| "资源 URL 无效")?;
    let initial = url.origin();
    for _ in 0..6 {
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("资源只允许使用 HTTP(S) 地址".into());
        }
        let host = url.host_str().ok_or("缺少资源主机")?;
        // 远程订阅不能借由二次请求读取本机服务。固定本次解析结果并逐跳复核重定向。
        let ips = tokio::time::timeout(
            Duration::from_secs(8),
            tokio::net::lookup_host((
                host.trim_matches(['[', ']']),
                url.port_or_known_default().unwrap(),
            )),
        )
        .await
        .map_err(|_| "域名解析超时")?
        .map_err(|_| "资源域名解析失败")?
        .collect::<Vec<_>>();
        if ips.is_empty()
            || ips.iter().any(|addr| {
                let ip = addr.ip().to_canonical();
                if cfg!(test) && ip.is_loopback() {
                    return false;
                }
                ip.is_loopback()
                    || ip.is_unspecified()
                    || ip.is_multicast()
                    || match ip {
                        std::net::IpAddr::V4(ip) => {
                            ip.is_private()
                                || ip.is_link_local()
                                || ip.is_broadcast()
                                || ip.octets()[0] == 0
                                || (ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]))
                        }
                        std::net::IpAddr::V6(ip) => {
                            ip.is_unique_local() || ip.is_unicast_link_local()
                        }
                    }
            })
        {
            return Err("外部资源需要公网地址，本地集合请使用文件导入".into());
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(host, &ips)
            .timeout(Duration::from_secs(60))
            .user_agent(concat!("clash.meta PortShunt/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| "无法创建下载请求")?;
        let mut req = client.get(url.clone());
        if url.origin() == initial
            && let Some(headers) = definition["header"].as_object()
        {
            for (key, val) in headers {
                if matches!(
                    key.to_ascii_lowercase().as_str(),
                    "host"
                        | "connection"
                        | "content-length"
                        | "transfer-encoding"
                        | "proxy-authorization"
                        | "accept-encoding"
                ) {
                    continue;
                }
                for v in val
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(std::slice::from_ref(val))
                {
                    req = req.header(key, v.as_str().ok_or("请求头格式错误")?);
                }
            }
        }
        let res = req
            .send()
            .await
            .map_err(|e| format!("请求失败 {}", e.without_url()))?;
        if res.status().is_redirection() {
            let next = url
                .join(
                    res.headers()
                        .get("location")
                        .and_then(|v| v.to_str().ok())
                        .ok_or("资源重定向无效")?,
                )
                .map_err(|_| "资源重定向无效")?;
            if url.scheme() == "https" && next.scheme() != "https" {
                return Err("资源重定向降级".into());
            }
            url = next;
            continue;
        }
        let quota = Quota::parse(res.headers());
        return Ok((bounded(res, limit).await?, quota));
    }
    Err("资源重定向次数过多".into())
}

// 地理库的 URL 全部由本程序指定。允许它们使用系统代理，避免直连 GitHub
// 不可达时卡住首次导入。订阅提供的集合仍走上面的公网校验和逐跳固定地址。
const GEO_SOURCES: [&str; 2] = [
    "https://raw.githubusercontent.com/MetaCubeX/meta-rules-dat/release",
    "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest",
];

async fn geo_pair(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    let get = |url: String, limit| async move {
        let response = client.get(url).send().await.map_err(|e| {
            if e.is_timeout() {
                "下载超时"
            } else {
                "无法连接地理库下载服务器，请检查网络或系统代理"
            }
        })?;
        bounded(response, limit).await
    };
    // 摘要与数据必须来自同一发布入口。发布切换或内容损坏时整对重试，
    // 绝不将未通过校验的字节写入缓存。
    let (digest, data) = tokio::try_join!(
        get(format!("{url}.sha256sum"), 4096),
        get(url.to_owned(), 128 * MIB)
    )?;
    if String::from_utf8_lossy(&digest).split_whitespace().next() != Some(hash(&data).as_str()) {
        return Err("SHA-256 不一致，请稍后重试".into());
    }
    Ok(data)
}

pub(crate) async fn fetch_geo(file: &'static str) -> Result<Vec<u8>, String> {
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            // GitHub Release 会重定向到签名下载地址。只跟随官方 HTTPS 主机，
            // 错误信息不包含重定向参数，也不转发任何订阅请求头。
            let url = attempt.url();
            if attempt.previous().len() < 5
                && url.scheme() == "https"
                && matches!(
                    url.host_str(),
                    Some(
                        "github.com"
                            | "raw.githubusercontent.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                    )
                )
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(45))
        .user_agent(concat!("PortShunt/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| "无法创建地理库请求")?;
    let [primary, backup] = GEO_SOURCES;
    match geo_pair(&client, &format!("{primary}/{file}")).await {
        Ok(data) => Ok(data),
        Err(first) => geo_pair(&client, &format!("{backup}/{file}"))
            .await
            .map_err(|second| format!("主下载源{first}，备用源{second}")),
    }
}

pub(crate) fn references_geo(rules: &[String], kind: &str) -> bool {
    let marker = format!("{kind},");
    rules.iter().any(|rule| rule.contains(&marker))
}

// 用已保存的规则和缓存索引推导缺项。手动补齐地理库后提示自动消失，
// 不需要重下订阅，也不在五秒一次的状态查询中读取几十 MB 的文件。
pub fn missing_geo(profile: &Profile, db: &Databases) -> Vec<&'static str> {
    GEO.into_iter()
        .filter_map(|(kind, _)| {
            (!db.contains_key(kind)
                && (references_geo(&profile.rules, kind)
                    || references_geo(&profile.overrides, kind)
                    || profile
                        .assets
                        .iter()
                        .any(|a| a.dependencies.iter().any(|d| d == kind))))
            .then_some(kind)
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum GeoMode {
    Import,
    Required,
    Update,
}

pub async fn geo(
    root: &Path,
    previous: &Databases,
    rules: &[String],
    force: bool,
) -> Result<Databases, String> {
    let mode = if force {
        GeoMode::Update
    } else {
        GeoMode::Required
    };
    prepare_geo(root, previous, rules, mode, fetch_geo).await
}

pub(crate) async fn prepare_geo<F, Fut>(
    root: &Path,
    previous: &Databases,
    rules: &[String],
    mode: GeoMode,
    fetch: F,
) -> Result<Databases, String>
where
    F: Fn(&'static str) -> Fut,
    Fut: Future<Output = Result<Vec<u8>, String>>,
{
    let mut next = previous.clone();
    // 三个库互不依赖。并发等待使首次导入最多等待一轮，单项失败不丢弃其他成功的库。
    let mut pending = futures_util::stream::FuturesUnordered::new();
    for (kind, file) in GEO {
        if !references_geo(rules, kind) {
            continue;
        }
        if mode != GeoMode::Update && next.get(kind).is_some_and(|a| a.read(root).is_ok()) {
            continue;
        }
        let request = fetch(file);
        pending.push(async move {
            let result = if mode == GeoMode::Import {
                tokio::time::timeout(Duration::from_secs(15), request)
                    .await
                    .unwrap_or_else(|_| Err("下载超时".into()))
            } else {
                request.await
            };
            (kind, file, result)
        });
    }
    while let Some((kind, file, result)) = pending.next().await {
        let data = match result {
            Ok(data) => data,
            Err(_) if mode == GeoMode::Import => {
                // 只允许导入阶段暂缺数据库。移除已损坏的索引，原规则保留，
                // 启用规则模式时 configure 仍会拒绝缺库配置，防止悄悄改变分流。
                next.remove(kind);
                continue;
            }
            Err(e) => return Err(format!("{kind} 更新失败，{e}")),
        };
        let mut asset = Asset {
            name: kind.into(),
            category: "geo".into(),
            format: file.into(),
            kind: "http".into(),
            interval: 86400,
            ..Default::default()
        };
        asset.save(root, &data)?;
        next.insert(kind.into(), asset);
    }
    Ok(next)
}

// 文件类型只从用户主动选入的附件中取值。远程 YAML 的 path 永远不解释为操作系统路径。
pub type Files = BTreeMap<String, String>;
fn content(a: &Asset, d: &Value, files: &Files) -> Result<Vec<u8>, String> {
    if a.kind == "file"
        && let Some(path) = d["path"].as_str()
    {
        use base64::Engine;
        if let Some(bytes) = files
            .get(path)
            .or_else(|| files.get(path.trim_start_matches("./")))
            .or_else(|| files.get(path.rsplit(['/', '\\']).next()?))
        {
            return base64::engine::general_purpose::STANDARD
                .decode(bytes)
                .map_err(|_| "文件编码无效".into());
        }
    }
    let payload = d["payload"]
        .as_array()
        .ok_or("缺少本地附件或备用 payload")?;
    if a.format == "text" {
        return Ok(payload
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n")
            .into_bytes());
    }
    let key = if a.category == "proxy" {
        "proxies"
    } else {
        "payload"
    };
    serde_yaml::to_string(&json!({(key):payload}))
        .map(String::into_bytes)
        .map_err(|_| "内联数据无效".into())
}
// 旧版把集合覆写保存在节点的 mihomo 部分，XHTTP 出站本身并不包含这些值。
// 迁移和刷新复用同一份允许列表，显式 false 必须和未提供该字段区别处理。
pub(crate) fn apply_proxy_options(proxy: &mut Value, opts: &Value) {
    for key in [
        "udp",
        "tfo",
        "mptcp",
        "up",
        "down",
        "udp-over-tcp",
        "skip-cert-verify",
        "ip-version",
        "name-cert-verify",
    ] {
        if !opts[key].is_null() {
            proxy[key] = opts[key].clone();
        }
    }
}

fn parse_data(a: &mut Asset, d: &Value, bytes: &[u8], id: &str) -> Result<Vec<ProxyNode>, String> {
    if a.category == "rule" {
        a.count = match a.format.as_str() {
            "yaml" => serde_yaml::from_slice::<serde_yaml::Value>(bytes)
                .ok()
                .and_then(|v| v.get("payload")?.as_sequence().map(Vec::len))
                .unwrap_or(0),
            "text" => std::str::from_utf8(bytes)
                .map_err(|_| "规则文本编码无效")?
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.starts_with(['#', '<']))
                .count(),
            "mrs" if bytes.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) && a.behavior != "classical" => {
                return Ok(vec![]);
            }
            _ => return Err("规则格式无效，MRS 仅支持 domain 和 ipcidr".into()),
        };
        // classical 集合也可能引用地理库。将依赖持久化才能在离线启动时提前准备好数据库。
        if a.behavior == "classical" {
            let raw = String::from_utf8_lossy(bytes);
            a.dependencies = GEO
                .iter()
                .filter(|(k, _)| raw.contains(&format!("{k},")))
                .map(|(k, _)| k.to_string())
                .collect();
        }
        if a.count == 0 {
            return Err("规则集为空或格式不符".into());
        }
        return Ok(vec![]);
    }
    let mut nodes = parser::parse_import(
        std::str::from_utf8(bytes).map_err(|_| "节点内容编码无效")?,
        Some(id.into()),
    )?;
    filter(&mut nodes, d)?;
    if d["health-check"]["enable"] == true {
        a.health = json!({});
        for k in ["url", "interval", "timeout", "lazy", "expected-status"] {
            if let Some(v) = d["health-check"].get(k) {
                a.health[k] = v.clone()
            }
        }
    }
    let opts = &d["override"];
    for node in &mut nodes {
        for op in opts["proxy-name"].as_array().into_iter().flatten() {
            let pattern = regex::Regex::new(op["pattern"].as_str().ok_or("缺少重命名表达式")?)
                .map_err(|_| "重命名表达式有误")?;
            node.name = pattern
                .replace_all(&node.name, op["target"].as_str().unwrap_or(""))
                .into_owned();
        }
        node.name = format!(
            "{}{}{}",
            opts["additional-prefix"].as_str().unwrap_or(""),
            node.name,
            opts["additional-suffix"].as_str().unwrap_or("")
        );
        apply_proxy_options(&mut node.proxy, opts);
    }
    a.count = nodes.len();
    Ok(nodes)
}
fn filter(nodes: &mut Vec<ProxyNode>, d: &Value) -> Result<(), String> {
    let regex = |key: &str| {
        d[key]
            .as_str()
            .filter(|p| !p.is_empty())
            .map(|p| regex::Regex::new(&p.replace('`', "|")))
            .transpose()
            .map_err(|_| format!("{key} 正则表达式无效"))
    };
    let include = regex("filter")?;
    let exclude = regex("exclude-filter")?;
    let lower = d["exclude-type"]
        .as_str()
        .unwrap_or("")
        .to_ascii_lowercase()
        .replace("shadowsocksr", "ssr")
        .replace("shadowsocks", "ss");
    let skip = lower.split('|').collect::<HashSet<_>>();
    nodes.retain(|n| {
        // 保留细分协议筛选，同时尊重上游按原生类型排除整类节点的配置。
        !skip.contains(n.protocol.as_str())
            && !n.proxy["type"]
                .as_str()
                .is_some_and(|kind| skip.contains(kind))
            && include.as_ref().is_none_or(|r| r.is_match(&n.name))
            && exclude.as_ref().is_none_or(|r| !r.is_match(&n.name))
    });
    Ok(())
}
struct Loader<'a> {
    editing: bool,
    root: &'a Path,
    id: &'a str,
    old: &'a [Asset],
    files: &'a Files,
    force: bool,
    target: Option<(&'a str, &'a str)>,
}
impl Loader<'_> {
    async fn one(
        &self,
        cat: &str,
        name: &str,
        d: &Value,
    ) -> Result<(Asset, Vec<ProxyNode>), String> {
        let kind = d["type"].as_str().unwrap_or("http");
        if !matches!(kind, "http" | "inline" | "file") {
            return Err("未知集合类型".into());
        }
        let mut a = Asset {
            name: name.into(),
            category: cat.into(),
            kind: kind.into(),
            definition: hash(d.to_string().as_bytes()),
            ..Default::default()
        };
        if cat == "rule" {
            a.behavior = d["behavior"].as_str().unwrap_or("classical").into();
            a.format = d["format"].as_str().unwrap_or("yaml").into();
            if !matches!(a.behavior.as_str(), "domain" | "ipcidr" | "classical") {
                return Err("不支持的规则类型".into());
            }
        }
        if kind == "http" {
            let s = d["interval"].as_i64().unwrap_or(0);
            if s > 0 {
                a.interval = s.max(60)
            }
        }
        let old = self
            .old
            .iter()
            .find(|o| o.name == name && o.category == cat && o.definition == a.definition);
        let restore = |old: &Asset, stale: bool| -> Result<_, String> {
            let mut old = old.clone();
            old.members.clear();
            old.stale = stale;
            let bytes = old.read(self.root)?;
            let nodes = parse_data(&mut old, d, &bytes, self.id)?;
            Ok((old, nodes))
        };
        // 单项刷新必须保持其他集合原样，即使它们也到期。若缺少缓存，提示改用完整更新。
        if self.target.is_some_and(|key| key != (cat, name)) {
            let previous = old.ok_or("缺少原集合，请更新全部集合")?;
            return restore(previous, previous.stale);
        }
        if let Some(o) = old
            && ((kind == "file" && self.files.is_empty())
                || self.editing
                || (!self.force && !o.due() && !o.stale))
            && let Ok(pair) = restore(o, o.stale)
        {
            return Ok(pair);
        }
        let load = async {
            let limit = d["size-limit"]
                .as_u64()
                .filter(|s| *s > 0)
                .unwrap_or(u64::MAX)
                .min((if cat == "rule" { 32 } else { 8 }) * MIB as u64)
                as usize;
            let bytes = if kind == "http" {
                let (bytes, quota) =
                    download(d["url"].as_str().ok_or("缺少资源网址")?, d, limit).await?;
                a.quota = quota;
                bytes
            } else {
                content(&a, d, self.files)?
            };
            if bytes.len() > limit {
                return Err(String::from("资源过大"));
            }
            let nodes = parse_data(&mut a, d, &bytes, self.id)?;
            a.save(self.root, &bytes)?;
            Ok(nodes)
        }
        .await;
        match load {
            Ok(nodes) => Ok((a, nodes)),
            Err(e) => {
                if let Some(o) = old
                    && let Ok(pair) = restore(o, true)
                {
                    return Ok(pair);
                }
                if kind == "http"
                    && let Ok(bytes) = content(&a, d, self.files)
                {
                    let nodes = parse_data(&mut a, d, &bytes, self.id)?;
                    a.stale = true;
                    a.save(self.root, &bytes)?;
                    return Ok((a, nodes));
                }
                Err(e)
            }
        }
    }
}

pub struct Import<'a> {
    pub root: &'a Path,
    pub id: &'a str,
    pub state: &'a AppState,
    pub files: &'a Files,
    pub force: bool,
    pub target: Option<(&'a str, &'a str)>,
}
impl Import<'_> {
    pub async fn load(&self, body: &str) -> Result<(Vec<ProxyNode>, Profile, Databases), String> {
        self.load_with_geo(body, fetch_geo).await
    }

    // 本地编辑复用相同定义的集合，包括已过期的缓存，避免保存规则触发一次额外刷新。
    pub async fn edit(&self, body: &str) -> Result<(Vec<ProxyNode>, Profile, Databases), String> {
        self.parse_body(body, fetch_geo, true).await
    }
    // 允许离线测试模拟 GitHub 无法访问，不改变系统代理，也不需要真实订阅。
    async fn load_with_geo<F, Fut>(
        &self,
        body: &str,
        fetch: F,
    ) -> Result<(Vec<ProxyNode>, Profile, Databases), String>
    where
        F: Fn(&'static str) -> Fut,
        Fut: Future<Output = Result<Vec<u8>, String>>,
    {
        self.parse_body(body, fetch, false).await
    }
    async fn parse_body<F, Fut>(
        &self,
        body: &str,
        fetch: F,
        editing: bool,
    ) -> Result<(Vec<ProxyNode>, Profile, Databases), String>
    where
        F: Fn(&'static str) -> Fut,
        Fut: Future<Output = Result<Vec<u8>, String>>,
    {
        let text = parser::decode_subscription(body.trim());
        let mut yaml = serde_yaml::from_str::<serde_yaml::Value>(&text).unwrap_or_default();
        yaml.apply_merge().map_err(|_| "YAML 合并字段无效")?;
        let mut doc = serde_json::to_value(&yaml).unwrap_or_default();
        // 内联配置和纯分享链接共用此入口。覆盖只允许两个区块，不能修改监听地址和控制端口。
        let source = self
            .state
            .subscriptions
            .iter()
            .find(|s| s.id == self.id)
            .map(|s| &s.profile);
        // 必须在展开动态成员和 provider 之前合并。这样服务商新加的节点和筛选条件
        // 仍可生效，用户也可以在不同区块分别使用整段与增量覆写。
        if let Some(previous) = source {
            for key in ["rules", "proxy-groups"] {
                if previous.customized(key) {
                    if !doc.is_object() {
                        doc = json!({});
                    }
                    doc[key] = crate::profile_patch::section(previous, key, &doc[key])?;
                }
            }
        }
        let old = source.map(|p| p.assets.as_slice()).unwrap_or_default();
        let loader = Loader {
            editing,
            root: self.root,
            id: self.id,
            files: self.files,
            force: self.force,
            target: self.target,
            old,
        };
        let mut nodes = match parser::parse_import(&text, Some(self.id.into())) {
            Ok(n) => n,
            Err(_) if doc["proxy-providers"].is_object() => vec![],
            Err(e) => return Err(e),
        };
        let inline = nodes.len();
        let mut names = nodes.iter().map(|n| n.name.clone()).collect::<HashSet<_>>();
        let mut assets = vec![];
        // 保留 YAML 声明顺序。即使网络请求乱序完成，界面首选项也不能漂移。
        for cat in ["proxy", "rule"] {
            let key = format!("{cat}-providers");
            if let Some(map) = yaml.get(&key).and_then(|v| v.as_mapping()) {
                if map.len() > 256 {
                    return Err("单份配置的同类集合超过 256 个".into());
                }
                // 同时处理最多四个集合。buffered 保证仍按声明顺序合并，
                // 否则网络快慢会改变同名节点的后缀以及代理组选中的默认出口。
                let loader = &loader;
                let definitions = &doc[&key];
                let mut requests = stream::iter(map.keys().cloned())
                    .map(|raw| async move {
                        let name = raw.as_str().ok_or("集合名称需为字符串")?;
                        if name.is_empty() || name.contains([',', '\n', '\r']) {
                            return Err("集合名称无效".to_owned());
                        }
                        loader
                            .one(cat, name, &definitions[name])
                            .await
                            .map_err(|e| format!("集合 {name} 加载失败，{e}"))
                    })
                    .buffered(4);
                while let Some((mut a, mut values)) = requests.try_next().await? {
                    let name = &a.name;
                    for n in &mut values {
                        let original = n.name.clone();
                        let mut seq = 1;
                        while !names.insert(n.name.clone()) {
                            n.name = format!("{original} · {name} {seq}");
                            seq += 1;
                        }
                        n.proxy["name"] = json!(n.name);
                        a.members.push(n.name.clone());
                    }
                    nodes.extend(values);
                    assets.push(a);
                }
            }
        }
        if nodes.is_empty() {
            return Err("订阅和代理集合中没有可用节点".into());
        }
        if let Some(groups) = doc.get_mut("proxy-groups").and_then(Value::as_array_mut) {
            for g in groups {
                if !g.is_object() {
                    continue;
                }
                let mut members = g["proxies"].as_array().cloned().unwrap_or_default();
                let all = g["include-all"] == true;
                let mut included = if all || g["include-all-proxies"] == true {
                    nodes[..inline].to_vec()
                } else {
                    vec![]
                };
                let uses = if all || g["include-all-providers"] == true {
                    assets
                        .iter()
                        .filter(|a| a.category == "proxy")
                        .map(|a| a.name.as_str())
                        .collect::<Vec<_>>()
                } else {
                    g["use"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect()
                };
                for provider in uses {
                    let a = assets
                        .iter()
                        .find(|a| a.category == "proxy" && a.name == provider)
                        .ok_or_else(|| format!("缺少代理集合 {provider}"))?;
                    let set = a.members.iter().collect::<HashSet<_>>();
                    included.extend(
                        nodes[inline..]
                            .iter()
                            .filter(|n| set.contains(&n.name))
                            .cloned(),
                    );
                }
                filter(&mut included, g)?;
                members.extend(included.iter().map(|n| json!(n.name)));
                let mut seen = HashSet::new();
                members.retain(|m| seen.insert(m.clone()));
                if let Some(default) = g["default-selected"].as_str() {
                    members.sort_by_key(|m| m != default);
                }
                g["proxies"] = json!(members);
                g["include-all"] = json!(false);
                g["include-all-proxies"] = json!(false);
            }
        }
        // 内联节点和展开后的集合只使用当前订阅的入口别名。
        crate::dns::apply_node_aliases(&doc, &mut nodes);
        let mut profile = Profile::parse(&doc.to_string(), &nodes);
        profile.assets = assets;
        // 仅存储在本机配置中。常规状态接口不返回原文，打开编辑器才按需读取。
        profile.template = text;
        // 用户覆写随订阅 ID 保存，每次刷新都先验证它引用的规则集仍然存在。
        if let Some(old) = source {
            profile.sections = old.sections.clone();
            profile.incremental = old.incremental.clone();
            profile.network_patch = old.network_patch.clone();
            profile.overrides = old.overrides.clone();
            profile.section_edges = old.section_edges.clone();
        }
        let mut rules = profile.rules.clone();
        rules.extend(profile.overrides.iter().cloned());
        for a in &profile.assets {
            rules.extend(a.dependencies.iter().map(|key| format!("{key},")));
        }
        for rule in &rules {
            let mut parts = rule.split(',').map(str::trim);
            if parts.next() == Some("RULE-SET")
                && let Some(name) = parts.next()
                && !profile
                    .assets
                    .iter()
                    .any(|a| a.category == "rule" && a.name == name)
            {
                return Err(format!("规则引用的集合 {name} 不存在"));
            }
        }
        if editing {
            return Ok((nodes, profile, self.state.databases.clone()));
        }
        let databases = prepare_geo(
            self.root,
            &self.state.databases,
            &rules,
            GeoMode::Import,
            fetch,
        )
        .await?;
        Ok((nodes, profile, databases))
    }
}

// 仅系统入口携带订阅来源，固定端口只安装所需地理库，不能加载系统订阅的规则集。
pub fn configure(
    state: &AppState,
    source: &str,
    cfg: &mut Value,
    paths: Option<(&Path, &Path)>,
) -> Result<(), String> {
    let mut resources = json!({});
    let mut put = |a: &Asset, file: &str| -> Result<(), String> {
        if let Some((root, dir)) = paths {
            fs::write(dir.join(file), a.read(root)?).map_err(|e| e.to_string())?;
        }
        resources[file] = json!(a.sha);
        Ok(())
    };
    let mut dependencies = HashSet::new();
    if !source.is_empty()
        && let Some(sub) = state.subscriptions.iter().find(|s| s.id == source)
    {
        for a in sub.profile.assets.iter().filter(|a| a.category == "rule") {
            dependencies.extend(a.dependencies.iter().map(String::as_str));
            let file = format!("rule-{}.{}", a.sha, a.format);
            put(a, &file)?;
            cfg["rule-providers"][&a.name] = json!({"type":"file","behavior":a.behavior,"format":a.format,"path":format!("./{file}")});
        }
    }
    cfg["geodata-mode"] = json!(true);
    cfg["geo-auto-update"] = json!(false);
    for (kind, file) in GEO {
        // 上游发布名为 GeoLite2-ASN.mmdb，mihomo 只在运行目录查找 ASN.mmdb。
        let file = if kind == "IP-ASN" { "ASN.mmdb" } else { file };
        if dependencies.contains(kind)
            || cfg["rules"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|r| r.as_str().is_some_and(|s| s.contains(&format!("{kind},"))))
        {
            put(
                state.databases.get(kind).ok_or_else(|| {
                    format!("规则模式缺少 {kind}，请到「订阅管理 → 资源与检查」下载")
                })?,
                file,
            )?;
        }
    }
    // 仅用来比较两份配置是否等价，绝不向内核或 WebView 传递缓存索引。
    if paths.is_none() {
        cfg["asset-revisions"] = resources
    }
    Ok(())
}

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct Network {
    pub tun: crate::tun::TunOptions,
    pub dns: String,
    pub dns_policy: String,
    pub fake_ip: bool,
    pub fake_filter: String,
    pub dns_log: bool,
    pub bypass: String,
    pub ipv6: bool,
    pub tcp_concurrent: bool,
    pub unified_delay: bool,
    pub sniff: bool,
    pub geo_auto: bool,
    pub guard: bool,
    // None 表示旧版本尚未配置。开关默认开启，用户可明确选择保留唤醒前的会话。
    pub wake_restart: Option<bool>,
}
impl Network {
    pub fn bypass_list(&self) -> Result<Vec<String>, String> {
        let mut list = vec![];
        for host in self.bypass.lines().map(str::trim).filter(|v| !v.is_empty()) {
            if !crate::dns::bypass_valid(host) || list.len() >= 128 {
                return Err("绕过列表最多 128 条，仅支持域名、*.域名或 IP 地址".into());
            }
            if !list.iter().any(|s: &String| s.eq_ignore_ascii_case(host)) {
                list.push(host.to_owned());
            }
        }
        Ok(list)
    }
    pub fn apply(&self, cfg: &mut Value) -> Result<(), String> {
        self.tun.validate()?;
        let servers = self
            .dns
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let valid = |s: &str| {
            s.parse::<std::net::IpAddr>().is_ok()
                || url::Url::parse(s).is_ok_and(|u| {
                    matches!(u.scheme(), "https" | "tls" | "quic" | "tcp" | "udp")
                        && u.has_host()
                        && u.username().is_empty()
                        && u.password().is_none()
                        && u.query().is_none()
                        && u.fragment().is_none()
                        && !s.chars().any(char::is_whitespace)
                        && !s.contains(['#', '?', '@'])
                })
        };
        if servers.len() > 12 || servers.iter().any(|s| !valid(s)) {
            return Err("请每行填写一个 DNS IP 或 DNS 服务网址，不含账户和查询参数".into());
        }
        let mut policy = json!({});
        for line in self
            .dns_policy
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let (host, resolver) = line.split_once('=').ok_or("DNS 分流需使用 域名=服务器")?;
            let key = host.trim().to_ascii_lowercase();
            if !crate::dns::domain(&key) || !valid(resolver.trim()) || policy.get(&key).is_some() {
                return Err("DNS 分流包含重复域名、无效域名或服务器".into());
            }
            policy[&key] = json!(resolver.trim());
        }
        let filters = self
            .fake_filter
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        if filters.len() > 256
            || policy.as_object().unwrap().len() > 256
            || filters.iter().any(|h| !crate::dns::domain(h))
        {
            return Err("DNS 列表最多各 256 条，请检查 Fake-IP 排除域名".into());
        }
        self.bypass_list()?;
        if !servers.is_empty() || self.fake_ip || self.dns_log || !self.dns_policy.trim().is_empty()
        {
            // 不为开启日志指定额外公共解析器。没有显式上游时沿用系统解析。
            let servers = if servers.is_empty() {
                vec!["system"]
            } else {
                servers
            };
            cfg["dns"] = json!({"enable":true,"ipv6":self.ipv6,"enhanced-mode":if self.fake_ip{"fake-ip"}else{"redir-host"},
                "nameserver":servers,"nameserver-policy":policy});
            if self.fake_ip {
                cfg["dns"]["fake-ip-filter"] = json!(filters);
            }
            if self.dns_log {
                cfg["log-level"] = json!("debug");
            }
        }
        cfg["ipv6"] = json!(self.ipv6);
        cfg["tcp-concurrent"] = json!(self.tcp_concurrent);
        cfg["unified-delay"] = json!(self.unified_delay);
        if self.sniff {
            cfg["sniffer"] = json!({"enable":true,"override-destination":false,"sniff":{"HTTP":{"ports":[80,"8080-8880"]},"TLS":{"ports":[443,8443]},"QUIC":{"ports":[443,8443]}}})
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn xhttp_filter_and_provider_overrides_survive_the_engine_migration() {
        let mut asset = Asset {
            category: "proxy".into(),
            ..Default::default()
        };
        let opts = json!({"override":{
            "udp":false, "tfo":true, "mptcp":false, "up":"12 Mbps", "down":"54 Mbps",
            "udp-over-tcp":false, "skip-cert-verify":false, "ip-version":"ipv4-prefer",
            "name-cert-verify":"example.invalid"
        }});
        let link = b"vless://00000000-0000-4000-8000-000000000000@edge.invalid:443?type=xhttp&path=%2Ftest&security=tls&insecure=1#Demo";
        let fresh = parse_data(&mut asset, &opts, link, "sample").unwrap();
        let mut old = fresh[0].clone();
        old.proxy["type"] = json!("socks5");
        old.proxy["server"] = json!("127.0.0.1");
        old.proxy["port"] = json!(444);
        old.proxy.as_object_mut().unwrap().remove("network");
        old.proxy.as_object_mut().unwrap().remove("xhttp-opts");
        old.legacy_outbound = Some(json!({
            "protocol":"vless", "settings":{"vnext":[{"address":"edge.invalid","port":443,"users":[{"id":old.proxy["uuid"]}]}]},
            "streamSettings":{"network":"xhttp","security":"tls","xhttpSettings":{"path":"/test"}}
        }));
        let mut state = AppState {
            nodes: vec![old],
            ..Default::default()
        };
        parser::upgrade_nodes(&mut state);
        assert_eq!(state.nodes[0].proxy, fresh[0].proxy);
        // XHTTP 是 VLESS 的传输方式。协议级筛选和只排除该传输的筛选都应有效。
        for exclude in ["VLESS", "ss|vless", "vless-xhttp"] {
            let mut nodes = fresh.clone();
            filter(&mut nodes, &json!({"exclude-type":exclude})).unwrap();
            assert!(nodes.is_empty());
        }
        let mut normal = parser::parse_import(
            "vless://00000000-0000-4000-8000-000000000000@edge.invalid:443?type=ws",
            None,
        )
        .unwrap();
        filter(&mut normal, &json!({"exclude-type":"vless-xhttp"})).unwrap();
        assert_eq!(normal.len(), 1);
    }

    use crate::{
        core::CoreManager,
        profile::Catalog,
        state::{StateStore, Subscription},
    };
    use axum::{Router, routing::get};
    // 给两个订阅相同的节点名，只有自己的 hosts 可参与 SS 拨号。原名和 obfs Host
    // 保持不变；切勿把订阅里的监听参数、任意网站映射或 DNS 上游复制给运行内核。
    #[tokio::test]
    async fn subscription_aliases_are_local_to_the_node_on_import_and_upgrade() {
        let text = r#"
dns: {enable: true, use-hosts: true, listen: '0.0.0.0:53', nameserver: [192.0.2.2]}
hosts:
  EDGE.example: relay.example
  relay.example: final.example
  www.gstatic.com: unrelated.example
  loop.example: loop.example
  '*.example': trap.example
  bad.example: 127.0.0.1
proxies:
  - {name: A, type: ss, server: edge.example, port: 443, plugin: obfs, plugin-opts: {mode: http, host: cover.example}}
  - {name: B, type: ss, server: loop.example, port: 443}
  - {name: C, type: ss, server: bad.example, port: 443}
  - {name: D, type: ss, server: other.example, port: 443}
  - {name: E, type: trojan, server: edge.example, port: 443}
  - {name: F, type: ss, server: edge.example, port: 443, plugin: shadow-tls}
"#;
        let root = std::env::temp_dir().join(new_id());
        let mut state = AppState::default();
        let (nodes, profile, _) = Import {
            root: &root,
            id: "chosen",
            state: &state,
            files: &Files::new(),
            force: false,
            target: None,
        }
        .load(text)
        .await
        .unwrap();
        let raw = parser::parse_import(text, Some("chosen".into())).unwrap();
        assert_eq!(nodes[0].server, "edge.example");
        assert_eq!(nodes[0].proxy["server"], "final.example");
        assert_eq!(nodes[0].proxy["plugin-opts"]["host"], "cover.example");
        for (n, original) in nodes.iter().zip(&raw).skip(1) {
            assert_eq!(n.proxy, original.proxy);
        }
        state.nodes = raw;
        state.nodes[0].delay_ms = Some(999);
        let mut other = state.nodes[0].clone();
        other.subscription_id = Some("other".into());
        other.id = new_id();
        state.nodes.push(other);
        state.subscriptions.push(Subscription {
            id: "chosen".into(),
            name: "example".into(),
            url: String::new(),
            download_route: Default::default(),
            node_ids: vec![],
            updated_at: None,
            profile,
            quota: Default::default(),
        });
        parser::upgrade_nodes(&mut state);
        assert_eq!(state.nodes[0].proxy, nodes[0].proxy);
        assert_eq!(state.nodes[0].delay_ms, None);
        assert_eq!(state.nodes.last().unwrap().proxy["server"], "edge.example");
        let config = Catalog::new(&state).config(&state, 0).unwrap();
        assert_eq!(config["proxies"][0]["server"], "final.example");
        assert!(config.get("hosts").is_none() && config.get("dns").is_none());
        let mut disabled = parser::parse_import(text, Some("chosen".into())).unwrap();
        crate::dns::restore_node_aliases(
            &text.replace("use-hosts: true", "use-hosts: false"),
            "chosen",
            &mut disabled,
        );
        assert_eq!(disabled[0].proxy["server"], "edge.example");
        // 不允许大小写、尾点和映射顺序决定去往哪个入口。格式异常的插件也不应
        // 被当成普通 SS 处理，以免替换掉插件用来推导身份的服务器名。
        for hosts in [
            json!({"edge.example":"relay.example","EDGE.example.":"other.example"}),
            json!({"edge.example":"relay.example","relay.example":"localhost.local"}),
            json!({"edge.example":"invalid.example.."}),
            json!({"edge.example":["relay.example"]}),
        ] {
            crate::dns::apply_node_aliases(&json!({"hosts":hosts}), &mut disabled);
            assert_eq!(disabled[0].proxy["server"], "edge.example");
        }
        disabled[0].proxy["plugin"] = json!(false);
        crate::dns::apply_node_aliases(
            &json!({"hosts":{"edge.example":"relay.example"}}),
            &mut disabled,
        );
        assert_eq!(disabled[0].proxy["server"], "edge.example");
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn offline_geo_keeps_nodes_and_blocks_incomplete_rule_mode() {
        let root = std::env::temp_dir().join(new_id());
        let mut state = AppState::default();
        // 模拟损坏的旧索引和一个仍然可用的缓存。只应请求缺失或损坏的库。
        state.databases.insert("GEOIP".into(), Asset::default());
        let mut cached = Asset::default();
        cached.save(&root, b"cached").unwrap();
        state.databases.insert("GEOSITE".into(), cached);
        let text = "proxies: [{name: A, type: http, server: localhost, port: 9099}]\nrules:\n - GEOIP,CN,DIRECT,no-resolve\n - GEOSITE,cn,DIRECT\n - IP-ASN,13335,DIRECT,no-resolve\n - MATCH,A";
        let (nodes, profile, db) = Import {
            root: &root,
            id: "demo",
            state: &state,
            files: &Files::new(),
            force: true,
            target: None,
        }
        .load_with_geo(text, |file| async move {
            match file {
                "geoip.dat" => Err("连接失败".into()),
                "GeoLite2-ASN.mmdb" => Ok(b"asn".to_vec()),
                _ => panic!("不应重新下载有效缓存"),
            }
        })
        .await
        .unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(profile.rules.len(), 4);
        assert_eq!(missing_geo(&profile, &db), ["GEOIP"]);
        assert_eq!(db["IP-ASN"].read(&root).unwrap(), b"asn");
        state.nodes = nodes;
        state.databases = db;
        state.subscriptions.push(Subscription {
            id: "demo".into(),
            name: "demo".into(),
            url: String::new(),
            download_route: Default::default(),
            node_ids: vec![],
            updated_at: None,
            profile,
            quota: Default::default(),
        });
        let config = |s: &AppState| Catalog::new(s).config(s, 0);
        assert!(config(&state).unwrap_err().contains("GEOIP"));
        state.selection.mode = crate::profile::Mode::Global;
        assert!(config(&state).is_ok());
        state.selection.mode = crate::profile::Mode::Rule;
        let rules = &state.subscriptions[0].profile.rules;
        let failed = prepare_geo(
            &root,
            &state.databases,
            rules,
            GeoMode::Required,
            |_| async { Err("离线".into()) },
        )
        .await;
        assert!(failed.is_err());
        state.databases = prepare_geo(
            &root,
            &state.databases,
            rules,
            GeoMode::Required,
            |_| async { Ok(b"geo".to_vec()) },
        )
        .await
        .unwrap();
        assert!(missing_geo(&state.subscriptions[0].profile, &state.databases).is_empty());
        assert!(config(&state).is_ok());
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn geo_pair_rejects_a_mismatched_checksum() {
        let server = Router::new()
            .route("/db", get(|| async { "data" }))
            .route("/db.sha256sum", get(|| async { hash(b"different") }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let error = geo_pair(&client, &format!("http://{addr}/db"))
            .await
            .unwrap_err();
        assert!(error.contains("SHA-256"));
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn provider_only_real_route_and_offline_refresh() {
        let dir = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(dir.join("state.json"));
        let manager = CoreManager::new(store.clone());
        let app=Router::new().route("/nodes",get(||async{([("subscription-userinfo","upload=1;download=2;total=100")],"proxies:\n - {name: HK1, type: http, server: 127.0.0.1, port: 9901}\n - {name: US1, type: http, server: 127.0.0.1, port: 9902}")})).route("/domains",get(||async{"payload:\n - '+.example.org'\n"})).route("/ok",get(||async{"direct route"}));
        let listen = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listen.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listen, app).await.unwrap() });
        let text = format!(
            r#"proxy-providers:
  remote: {{type: http, url: 'http://{addr}/nodes?private=hidden', health-check: {{enable: true, url: 'http://{addr}/ok', interval: 120}}, interval: 3600, filter: HK, path: ../ignored}}
  archive: {{type: inline, payload: [{{name: HK1, type: http, server: localhost, port: 9903}}]}}
proxy-groups:
 - {{name: Main, type: select, use: [archive]}}
 - {{name: All, type: select, include-all-providers: true}}
rule-providers:
  domains: {{type: http, url: 'http://{addr}/domains', behavior: domain}}
  local: {{type: file, path: ./lists/local.txt, behavior: ipcidr, format: text}}
rules:
 - RULE-SET,local,DIRECT,no-resolve
 - RULE-SET,domains,REJECT
 - MATCH,Main"#
        );
        use base64::Engine;
        let files = Files::from([(
            "lists/local.txt".into(),
            base64::engine::general_purpose::STANDARD.encode("127.0.0.0/8"),
        )]);
        let mut state = AppState::default();
        let (nodes, profile, _) = Import {
            root: &dir,
            id: "a",
            state: &state,
            files: &files,
            force: true,
            target: None,
        }
        .load(&text)
        .await
        .unwrap();
        assert_eq!(nodes.len(), 2);
        assert_ne!(nodes[0].name, nodes[1].name);
        assert!(nodes.iter().all(|n| !n.enabled && n.local_port == 0));
        assert_eq!(profile.assets[0].quota.total, Some(100));
        assert!(!profile.assets[0].view().to_string().contains("hidden"));
        state.nodes = nodes;
        state.subscriptions.push(Subscription {
            id: "a".into(),
            name: "demo".into(),
            url: String::new(),
            download_route: Default::default(),
            node_ids: vec![],
            updated_at: None,
            profile,
            quota: Default::default(),
        });
        let catalog = Catalog::new(&state);
        assert_eq!(catalog.rules, 3);
        // 健康检查只测所属集合的成员，不给用户的代理组菜单掺入辅助组。
        let cfg = catalog.config(&state, 0).unwrap();
        let probe = cfg["proxy-groups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["hidden"] == true)
            .unwrap();
        assert_eq!(probe["interval"], 120);
        assert_eq!(
            probe["proxies"],
            json!([crate::profile::alias(&state.nodes[0].id)])
        );
        assert_eq!(catalog.groups[1].members, vec![state.nodes[1].id.clone()]);
        assert_eq!(catalog.groups[2].members.len(), 2);
        *store.data.write().unwrap() = state.clone();
        assert_eq!(manager.validate_profile("a".into()).unwrap(), 0);
        assert!(!manager.has_system_proxy());
        let run = manager.prepare_system(&state).unwrap();
        let client = reqwest::Client::builder()
            .proxy(reqwest::Proxy::http(format!("http://127.0.0.1:{}", run.port)).unwrap())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let response = client
            .get(format!("http://{addr}/ok"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            200,
            "本机规则请求失败，{:?}",
            store.logs()
        );
        assert_eq!(
            response.text().await.unwrap(),
            "direct route",
            "规则执行异常，{:?}",
            store.logs()
        );
        drop(run);
        task.abort();
        let _ = task.await;
        let (nodes, profile, _) = Import {
            root: &dir,
            id: "a",
            state: &state,
            files: &Files::new(),
            force: true,
            target: None,
        }
        .load(&text)
        .await
        .unwrap();
        assert_eq!(nodes.len(), 2);
        assert_eq!(profile.assets.iter().filter(|a| a.stale).count(), 2);
        // 两个 HTTP 地址此刻均已离线，单独刷新规则只应让这一项标为回退。
        let (_, partial, _) = Import {
            root: &dir,
            id: "a",
            state: &state,
            files: &Files::new(),
            force: true,
            target: Some(("rule", "domains")),
        }
        .load(&text)
        .await
        .unwrap();
        let stale = partial
            .assets
            .iter()
            .filter(|a| a.stale)
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(stale, ["domains"]);
        fs::remove_dir_all(dir).unwrap();
    }
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "需要联网下载真实数据库和 MRS，仅发布前运行"]
    async fn upstream_databases_and_mrs() {
        let dir = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(dir.join("state.json"));
        let manager = CoreManager::new(store.clone());
        let yaml = "proxies: [{name: A,type: http,server: localhost,port: 9099}]\nrule-providers:\n  google: {type: http, behavior: domain, format: mrs, url: 'https://raw.githubusercontent.com/MetaCubeX/meta-rules-dat/meta/geo/geosite/google.mrs'}\nrules:\n - RULE-SET,google,REJECT\n - GEOIP,CN,DIRECT,no-resolve\n - GEOSITE,cn,DIRECT\n - IP-ASN,13335,DIRECT,no-resolve\n - MATCH,A";
        let mut state = AppState::default();
        let (nodes, profile, db) = Import {
            root: &dir,
            id: "test",
            state: &state,
            files: &Files::new(),
            force: true,
            target: None,
        }
        .load(yaml)
        .await
        .unwrap();
        assert_eq!(db.len(), 3);
        state.nodes = nodes;
        state.databases = db;
        state.subscriptions.push(Subscription {
            id: "test".into(),
            name: "test".into(),
            url: String::new(),
            download_route: Default::default(),
            node_ids: vec![],
            updated_at: None,
            profile,
            quota: Default::default(),
        });
        assert_eq!(Catalog::new(&state).rules, 5);
        let engine = manager
            .prepare_system(&state)
            .unwrap_or_else(|e| panic!("{e} {:?}", store.logs()));
        assert!(
            !store
                .logs()
                .iter()
                .any(|line| line.contains("start download")),
            "内核尝试绕过持久缓存重新下载数据库"
        );
        drop(engine);
        fs::remove_dir_all(dir).unwrap();
    }
}
