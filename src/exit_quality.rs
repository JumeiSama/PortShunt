//! 回显、网络类型和服务探测走同一所选入口。名单匹配和评分均在本地进行；
//! 离线输入直接走本地分支，既不会出现在远端查询参数中，也不会触发服务探测。
use super::*;
use ipnet::IpNet;
use maxminddb::{Reader, geoip2::Asn};
use std::{fs, net::IpAddr, path::Path};

#[path = "service_checks.rs"]
mod checks;
#[path = "exit_score.rs"]
mod score;

// 同一份 ICU 地区表校验出口、服务回显和三字码。拒绝 XX 等占位符，避免
// 把无效代码渲染成国旗，或把服务响应里的任意内容拼成资源路径。
fn region_code(raw: &str) -> Option<&'static str> {
    let code = raw.trim();
    if !matches!(code.len(), 2 | 3) || !code.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    include_str!("regions.txt").lines().find_map(|line| {
        let (two, three) = line.split_once(' ')?;
        (two.eq_ignore_ascii_case(code) || three.eq_ignore_ascii_case(code)).then_some(two)
    })
}

pub(super) async fn services(
    State(context): State<AppContext>,
    Json(req): Json<Exit>,
) -> Result<Json<Value>, ApiError> {
    let binding = req.binding(&context.cores)?;
    let results = checks::check(&diagnostic_client(binding.port())?).await;
    if req.binding(&context.cores)? != binding {
        return Err(ApiError::bad_request("检测期间线路已更换，请重新检测"));
    }
    Ok(Json(json!({"services":results})))
}

// 离线输入与节点 ID 分开，避免将用户填写的 IP 当作节点编号或加入网络请求。
#[derive(Deserialize)]
#[serde(tag = "scope", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Exit {
    Local {},
    System {},
    Ports {
        id: String,
    },
    // 手选文件仅本次查询使用，不覆盖自动检测的缓存。
    Offline {
        address: String,
        list: Option<String>,
    },
}

// 此标记只参与内存中的相等性判断。私有控制通道和本机策略修订号不返回给前端。
#[derive(PartialEq)]
enum Binding {
    Local,
    System(u16, crate::traffic::Endpoint),
    Fixed(u16, String),
}
impl Binding {
    fn port(&self) -> Option<u16> {
        match self {
            Self::Local => None,
            Self::System(port, _) | Self::Fixed(port, _) => Some(*port),
        }
    }
}
impl Exit {
    fn binding(&self, cores: &CoreManager) -> Result<Binding, ApiError> {
        // 只接受正在监听的节点编号，由后端决定端口。跳转、失败或切换入口都不能回退到本地网络。
        let binding = match self {
            Self::Local {}
                if !cores.system_entry_active()
                    && !cores.tun_active()
                    && !cores.has_system_proxy() =>
            {
                Some(Binding::Local)
            }
            Self::System {} => cores
                .system_binding()
                .map(|(port, ep)| Binding::System(port, ep)),
            Self::Ports { id } => {
                let state = cores.store.data.read().unwrap();
                state
                    .nodes
                    .iter()
                    .find(|n| n.id == *id && n.enabled && !crate::advanced::port_blocked(&state, n))
                    .and_then(|_| cores.fixed_binding(id))
                    .map(|(port, tag)| Binding::Fixed(port, tag))
            }
            _ => None,
        };
        binding.ok_or_else(|| ApiError::bad_request("入口已关闭或发生变化，请重新选择"))
    }
}

// 两组端点分别只有 A 或 AAAA 记录。HTTP CONNECT 的域名在代理端解析，设置客户端
// 本地网卡的 IP 版本并不能限制出口。再校验响应的地址族，避免把网关错误页当作地址。
const V4: [&str; 2] = ["https://ipv4.icanhazip.com/", "https://ipv4.ident.me/"];
const V6: [&str; 2] = ["https://ipv6.icanhazip.com/", "https://ipv6.ident.me/"];
const DAY: i64 = 86400;
const MAX_LIST_BYTES: usize = 2 * 1024 * 1024;

pub(super) fn public_ip(text: &str) -> Option<IpAddr> {
    let ip: IpAddr = text.trim().parse().ok()?;
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            if v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_documentation()
                || a == 0
                || a >= 224
                || (a == 100 && (64..128).contains(&b))
                || (a == 198 && matches!(b, 18 | 19))
                || (a, b, c) == (192, 0, 0)
            {
                return None;
            }
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            if a & 0xe000 != 0x2000
                || (a, b) == (0x2001, 0xdb8)
                || (a == 0x2001 && b == 2)
                || a == 0x3fff && b < 0x1000
            {
                return None;
            }
        }
    }
    Some(ip)
}

// 回显与名单都只接受小型明文数据。分块读取，在服务器没有声明长度时也能限制内存。
pub(super) async fn fetch(client: &reqwest::Client, url: &str, limit: usize) -> Option<String> {
    // 整份风险名单可能比小型 IP 回显大几千倍，单独给大文件留出下载时间。
    // 连接仍须在 4 秒内建立，服务网页和 IP 回显不因此延长超时。
    let mut request = client.get(url);
    if limit >= MAX_LIST_BYTES {
        request = request.timeout(Duration::from_secs(12));
    }
    let mut response = request.send().await.ok()?;
    if response.status() != StatusCode::OK
        || response
            .content_length()
            .is_some_and(|len| len > limit as u64)
    {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > limit - body.len() {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    String::from_utf8(body).ok()
}
async fn echo(client: &reqwest::Client, url: &str, v4: bool) -> Option<IpAddr> {
    public_ip(&fetch(client, url, 80).await?).filter(|ip| ip.is_ipv4() == v4)
}

struct Ranges {
    networks: Vec<IpNet>,
    published: i64,
}
impl Ranges {
    // 官方文件每行是一条 JSON，末行是元数据。记录数、地址族、日期都通过才可替换缓存。
    // 若下载被截断，不能用部分记录得出“未命中”的结论。
    fn parse(raw: &str, v4: bool, now: i64) -> Option<Self> {
        if raw.len() > MAX_LIST_BYTES {
            return None;
        }
        let mut lines = raw.trim_end().lines();
        let meta: Value = serde_json::from_str(lines.next_back()?).ok()?;
        let published = meta["timestamp"].as_i64()?;
        if meta["type"] != "metadata" || published <= 0 || published > now + 3600 {
            return None;
        }
        let mut networks = Vec::new();
        for line in lines {
            let row: Value = serde_json::from_str(line).ok()?;
            let net: IpNet = row["cidr"].as_str()?.parse().ok()?;
            if net.addr().is_ipv4() != v4 || net.prefix_len() == 0 || net.network() != net.addr() {
                return None;
            }
            networks.push(net);
        }
        if networks.is_empty() || meta["records"].as_u64()? != networks.len() as u64 {
            return None;
        }
        Some(Self {
            networks,
            published,
        })
    }
}

fn cached_ranges(path: &Path, v4: bool, now: i64) -> Option<Ranges> {
    let raw = fs::read_to_string(path).ok()?;
    Ranges::parse(&raw, v4, now)
}

fn list_name(v4: bool) -> &'static str {
    if v4 { "drop_v4.json" } else { "drop_v6.json" }
}

// 两个地址族各有一份原始名单。日期和版权文本保留在缓存中，文件名和请求均不含待查 IP。
// 网络失败时保留旧名单。重复点击、重启应用也会遵守更新间隔，避免每次采样重新下载。
async fn ranges(root: &Path, client: &reqwest::Client, v4: bool) -> Option<Ranges> {
    static V4_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    static V6_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = if v4 {
        V4_LOCK.lock().await
    } else {
        V6_LOCK.lock().await
    };
    let name = list_name(v4);
    let path = root.join(name);
    let now = resources::now();
    let cached = cached_ranges(&path, v4, now);
    let marker = path.with_extension("attempt");
    let recent = |file: &Path, seconds: u64| {
        fs::metadata(file)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|elapsed| elapsed.as_secs() < seconds)
    };
    // 文件刚写入也可能已经过期（例如镜像滞后），这时只遵守每小时一次的重试间隔。
    if (cached
        .as_ref()
        .is_some_and(|db| now - db.published <= 3 * DAY)
        && recent(&path, DAY as u64))
        || recent(&marker, 3600)
    {
        return cached;
    }
    if fs::create_dir_all(root).is_err() || fs::write(&marker, []).is_err() {
        return cached;
    }
    let url = format!("https://www.spamhaus.org/drop/{name}");
    let Some(raw) = fetch(client, &url, MAX_LIST_BYTES).await else {
        return cached;
    };
    let Some(fresh) = Ranges::parse(&raw, v4, now) else {
        return cached;
    };
    if cached
        .as_ref()
        .is_some_and(|old| old.published > fresh.published)
    {
        return cached;
    }
    let temp = path.with_extension(new_id());
    if fs::write(&temp, raw)
        .and_then(|_| fs::rename(&temp, &path))
        .is_err()
    {
        let _ = fs::remove_file(temp);
    }
    Some(fresh)
}

// 只读取已有的、校验通过的 ASN 数据库，不为一次出口检测下载几十 MB，
// 也不根据运营商名称猜测住宅属性。磁盘读取和 SHA 校验移出异步执行线程。
pub(super) async fn local_asn(store: Arc<StateStore>) -> Option<Reader<Vec<u8>>> {
    let asset = store.data.read().ok()?.databases.get("IP-ASN")?.clone();
    tokio::task::spawn_blocking(move || {
        Reader::from_source(asset.read(store.directory()).ok()?).ok()
    })
    .await
    .ok()?
}

fn describe(ip: IpAddr, ranges: Option<&Ranges>, asn: Option<&Reader<Vec<u8>>>, now: i64) -> Value {
    let info = asn.and_then(|db| db.lookup(ip).ok()?.decode::<Asn>().ok().flatten());
    let published = ranges.map(|r| r.published);
    // 旧库、缺库与有效库未命中是三种不同的结果。只展示本地可核验的证据，
    // 不把未收录、地址变化或测量失败换算成一个看似精确的“纯净度百分比”。
    let usable = ranges.filter(|r| now - r.published <= 3 * DAY);
    let network = usable.and_then(|r| r.networks.iter().find(|n| n.contains(&ip)));
    json!({"ip":ip,"family":if ip.is_ipv4(){4}else{6},
        "asn":info.as_ref().and_then(|i|i.autonomous_system_number),
        "org":info.and_then(|i|i.autonomous_system_organization),
        "published":published,"listed":usable.map(|_|network.is_some()),"network":network.map(ToString::to_string)})
}

// IPv4 与 IPv6 是两条独立的观测。某一地址族只有一个响应时不声称一致，
// 同一地址族出现不同结果时两个地址分别查表，避免隐藏规则分流或负载均衡的实际出口。
fn report(
    samples: [Option<IpAddr>; 2],
    db: Option<&Ranges>,
    asn: Option<&Reader<Vec<u8>>>,
    now: i64,
) -> Vec<Value> {
    let count = samples.iter().flatten().count();
    let mut addresses = Vec::new();
    for ip in samples.into_iter().flatten() {
        if !addresses.contains(&ip) {
            addresses.push(ip);
        }
    }
    addresses
        .iter()
        .map(|&ip| {
            let mut row = describe(ip, db, asn, now);
            row["samples"] = json!(count);
            row["distinct"] = json!(addresses.len());
            row
        })
        .collect()
}

pub(super) fn diagnostic_client(port: Option<u16>) -> Result<reqwest::Client, ApiError> {
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(6))
        .user_agent(concat!("PortShunt/", env!("CARGO_PKG_VERSION")));
    if let Some(port) = port {
        builder = builder.proxy(
            reqwest::Proxy::all(format!("http://127.0.0.1:{port}"))
                .map_err(|_| ApiError::internal("检测入口不可用"))?,
        );
    }
    builder
        .build()
        .map_err(|_| ApiError::internal("无法创建检测连接"))
}

pub(super) async fn exit(
    State(context): State<AppContext>,
    Json(req): Json<Exit>,
) -> Result<Json<Value>, ApiError> {
    let root = context.store.directory().join("exit-lists");
    // 此分支在创建客户端之前返回，用户填入的 IP 不会出现在请求、配置或日志里。
    if let Exit::Offline { address, list } = req {
        let ip = public_ip(&address)
            .ok_or_else(|| ApiError::bad_request("请输入有效的公网 IPv4 或 IPv6 地址"))?;
        // 缓存通过原子替换更新。离线读取无需等待在线任务的网络锁，即使上一条线路正在超时也能查询。
        let v4 = ip.is_ipv4();
        let now = resources::now();
        let db = match list {
            Some(raw) => Some(Ranges::parse(&raw, v4, now).ok_or_else(|| {
                ApiError::bad_request(format!(
                    "名单无效或地址族不符，请选择完整的 {}",
                    list_name(v4)
                ))
            })?),
            None => cached_ranges(&root.join(list_name(v4)), v4, now),
        };
        let asn = local_asn(context.store).await;
        return Ok(Json(
            json!({"reports":[describe(ip,db.as_ref(),asn.as_ref(),resources::now())]}),
        ));
    }
    let binding = req.binding(&context.cores)?;
    let client = diagnostic_client(binding.port())?;
    // 名单下载和地址回显都走同一个入口，失败不切换到本机直连。固定 URL 不含查询的 IP。
    let (a, b, c, d, v4, v6, asn, recent, flags) = tokio::join!(
        echo(&client, V4[0], true),
        echo(&client, V4[1], true),
        echo(&client, V6[0], false),
        echo(&client, V6[1], false),
        ranges(&root, &client, true),
        ranges(&root, &client, false),
        local_asn(context.store),
        score::recent(&client),
        score::network(&client)
    );
    if req.binding(&context.cores)? != binding {
        return Err(ApiError::bad_request("检测期间线路已更换，请重新检测"));
    }
    let now = resources::now();
    let mut reports = report([a, b], v4.as_ref(), asn.as_ref(), now);
    reports.extend(report([c, d], v6.as_ref(), asn.as_ref(), now));
    // IPQuery 的回显也可能是唯一可用的地址。与其他回显分流时不拼接两条线路的属性。
    // 缺少地区才走一次备用自查，不把已知 IP 作为查询参数发送给第三方。
    let mut location = flags.as_ref().and_then(|n| n.country().map(|c| (n.ip, c)));
    if location.is_none_or(|(ip, _)| {
        !reports.is_empty() && !reports.iter().any(|r| r["ip"] == ip.to_string())
    }) {
        let fallback = async {
            let raw = fetch(&client, "https://api.country.is/", 4096).await?;
            let json: Value = serde_json::from_str(&raw).ok()?;
            Some((
                public_ip(json["ip"].as_str()?)?,
                region_code(json["country"].as_str()?)?,
            ))
        };
        location = tokio::time::timeout(Duration::from_secs(3), fallback)
            .await
            .ok()
            .flatten()
            .or(location);
        if req.binding(&context.cores)? != binding {
            return Err(ApiError::bad_request("检测期间线路已更换，请重新检测"));
        }
    }
    if reports.is_empty()
        && let Some(ip) = location
            .map(|v| v.0)
            .or_else(|| flags.as_ref().map(|n| n.ip))
    {
        reports.push(describe(
            ip,
            if ip.is_ipv4() {
                v4.as_ref()
            } else {
                v6.as_ref()
            },
            asn.as_ref(),
            now,
        ));
    }
    if let Some((ip, country)) = location {
        attach_country(&mut reports, ip, country);
    }
    if reports.is_empty() {
        return Err(ApiError::bad_request(
            "当前入口没有收到有效的公网地址回显，可切换至离线查询",
        ));
    }
    let rating = score::rating(&reports, recent.as_deref(), flags.as_ref());
    Ok(Json(json!({"reports":reports,"rating":rating})))
}

fn attach_country(reports: &mut [Value], ip: IpAddr, country: &str) {
    let key = ip.to_string();
    for report in reports.iter_mut().filter(|row| row["ip"] == key) {
        report["country"] = json!(country);
    }
}

#[test]
fn region_matches_only_its_own_exit() {
    assert_eq!(region_code("HKG"), Some("HK"));
    assert_eq!(region_code("cn"), Some("CN"));
    assert_eq!(region_code("XX"), None);
    let mut reports = [json!({"ip":"1.1.1.1"}), json!({"ip":"8.8.8.8"})];
    attach_country(&mut reports, "8.8.8.8".parse().unwrap(), "US");
    assert!(reports[0]["country"].is_null());
    assert_eq!(reports[1]["country"], "US");
}

pub(super) async fn addresses(client: &reqwest::Client) -> [Option<IpAddr>; 2] {
    let query = |urls: [&'static str; 2], v4| {
        let c = client.clone();
        async move {
            match echo(&c, urls[0], v4).await {
                Some(v) => Some(v),
                None => echo(&c, urls[1], v4).await,
            }
        }
    };
    let (v4, v6) = tokio::join!(query(V4, true), query(V6, false));
    [v4, v6]
}

// 批量对比仅请求 IP 回显，不下载风险名单。每次都核验监听归属，避免把换线前的地址标在新节点上。
pub(super) async fn port_ip(
    State(context): State<AppContext>,
    Json(req): Json<Exit>,
) -> Result<Json<Value>, ApiError> {
    if !matches!(req, Exit::Ports { .. }) {
        return Err(ApiError::bad_request("请选择固定端口"));
    }
    let binding = req.binding(&context.cores)?;
    let p = binding.port();
    let client = diagnostic_client(p)?;
    let [v4, v6] = addresses(&client).await;
    if req.binding(&context.cores)? != binding {
        return Err(ApiError::bad_request("端口已更换"));
    }
    Ok(Json(
        json!({"port":p,"addresses":([v4,v6].into_iter().flatten().collect::<Vec<_>>())}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    const TIME: i64 = 1_800_000_000;
    fn fixture(net: &str) -> String {
        format!(
            "{{\"cidr\":\"{net}\"}}\n{{\"type\":\"metadata\",\"timestamp\":{TIME},\"records\":1}}\n"
        )
    }
    #[test]
    fn only_fresh_complete_family_lists_can_clear_an_address() {
        let raw = fixture("192.0.2.0/24");
        let db = Ranges::parse(&raw, true, TIME).unwrap();
        assert!(Ranges::parse(&raw, false, TIME).is_none());
        assert!(
            Ranges::parse(&raw.replace("\"records\":1", "\"records\":2"), true, TIME).is_none()
        );
        assert!(Ranges::parse(&fixture("0.0.0.0/0"), true, TIME).is_none());
        assert!(Ranges::parse(&raw, true, TIME - DAY).is_none());
        let a = "192.0.2.12".parse().unwrap();
        let b = "203.0.113.1".parse().unwrap();
        let both = report([Some(a), Some(b)], Some(&db), None, TIME);
        assert_eq!(both[0]["listed"], true);
        assert_eq!(both[0]["network"], "192.0.2.0/24");
        assert_eq!(both[1]["listed"], false);
        assert_eq!(both[0]["distinct"], 2);
        assert!(describe(b, Some(&db), None, TIME + 4 * DAY)["listed"].is_null());
        assert!(describe(b, None, None, TIME)["listed"].is_null());
        let v6 = "2001:db8::1".parse().unwrap();
        let db = Ranges::parse(&fixture("2001:db8::/32"), false, TIME).unwrap();
        let one = report([Some(v6), Some(v6)], Some(&db), None, TIME);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0]["family"], 6);
        assert_eq!(one[0]["listed"], true);
        assert_eq!(one[0]["samples"], 2);
        assert_eq!(report([None, Some(v6)], None, None, TIME)[0]["samples"], 1);
    }
    #[tokio::test]
    async fn offline_uses_only_local_files_and_closed_ports_never_fall_back() {
        for bad in [
            "::1",
            "127.0.0.1",
            "192.168.1.5",
            "100.64.1.1",
            "198.18.0.1",
            "2001:db8::1",
            "::ffff:10.0.0.1",
            "http://example.org",
            "{\"ip\":\"8.8.8.8\"}",
        ] {
            assert!(public_ip(bad).is_none());
        }
        let root = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let ctx = AppContext {
            cores: CoreManager::new(store.clone()),
            store,
        };
        let dir = root.join("exit-lists");
        fs::create_dir_all(&dir).unwrap();
        let raw = fixture("8.8.8.0/24").replace(&TIME.to_string(), &resources::now().to_string());
        fs::write(dir.join("drop_v4.json"), raw).unwrap();
        let data = exit(
            State(ctx.clone()),
            Json(Exit::Offline {
                address: "8.8.8.8".into(),
                list: None,
            }),
        )
        .await
        .map_err(|e| e.message)
        .unwrap()
        .0;
        assert_eq!(data["reports"][0]["listed"], true);
        assert!(!dir.join("drop_v4.attempt").exists());
        // 手动文件不会覆盖在线缓存。即使本机还没有 IPv6 名单也能直接查询。
        let v6 =
            fixture("2606:4700::/32").replace(&TIME.to_string(), &resources::now().to_string());
        let offline = |address: &str| {
            Json(Exit::Offline {
                address: address.into(),
                list: Some(v6.clone()),
            })
        };
        let result = exit(State(ctx.clone()), offline("2606:4700:4700::1111"))
            .await
            .map_err(|e| e.message)
            .unwrap();
        assert_eq!(result.0["reports"][0]["listed"], true);
        assert!(!dir.join("drop_v6.json").exists());
        assert!(exit(State(ctx.clone()), offline("8.8.8.8")).await.is_err());
        assert!(
            serde_json::from_value::<Exit>(json!({"scope":"local","address":"8.8.8.8"})).is_err()
        );
        for entry in [
            Exit::System {},
            Exit::Ports {
                id: "missing".into(),
            },
        ] {
            assert!(exit(State(ctx.clone()), Json(entry)).await.is_err());
        }
        let _ = fs::remove_dir_all(root);
    }
    #[tokio::test]
    #[ignore = "需联网验证公网回显，不输出 IP 地址"]
    async fn live_exit_observation() {
        let root = std::env::temp_dir().join(new_id());
        let store = StateStore::from_file(root.join("state.json"));
        let ctx = AppContext {
            cores: CoreManager::new(store.clone()),
            store,
        };
        let dir = root.join("exit-lists");
        // 可复用当日原始名单，实测时避免反复下载。只在本测试中读取这个目录。
        if let Some(src) = std::env::var_os("PORTSHUNT_TEST_LISTS") {
            fs::create_dir_all(&dir).unwrap();
            for name in ["drop_v4.json", "drop_v6.json"] {
                fs::copy(Path::new(&src).join(name), dir.join(name)).unwrap();
            }
        }
        let data = exit(State(ctx), Json(Exit::Local {}))
            .await
            .map_err(|e| e.message)
            .unwrap()
            .0;
        let reports = data["reports"].as_array().unwrap();
        assert!(!reports.is_empty());
        for r in reports {
            eprintln!(
                "IPv{} samples={} has_region={} database_available={}",
                r["family"],
                r["samples"],
                r["country"].is_string(),
                r["listed"].is_boolean()
            );
            assert!(public_ip(r["ip"].as_str().unwrap()).is_some());
            assert!(r["listed"].is_boolean());
        }
        let _ = fs::remove_dir_all(root);
    }
}
