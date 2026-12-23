use crate::api::AppContext;
use axum::{Extension, Json, extract::State, http::StatusCode};
use semver::Version;
use serde::Serialize;
use serde_json::{Value, json};
#[cfg(any(unix, test))]
use std::path::Path;
use std::{sync::Arc, time::Duration};
use tauri::Manager;
use tauri_plugin_updater::{Update, UpdaterExt};

// 安装接口只接受当前进程校验过的版本，不让 WebView 提供下载地址、路径或安装参数。
struct Ready {
    package: Update,
    bytes: Vec<u8>,
    ticket: String,
}
#[derive(Default)]
pub struct Pending(Arc<tokio::sync::Mutex<Option<Ready>>>);

const UPDATE_TIMEOUT: Duration = Duration::from_secs(120);

async fn download_verified(update: &mut Update) -> Result<Vec<u8>, String> {
    use tauri_plugin_updater::Error;
    // 2.14.1 仅在 check() 中注册 TLS 提供程序。我们直接复用已校验的清单，
    // restore_update() 不经过那一步，reqwest 0.13 首次创建客户端时会 panic，
    // 导致回环请求断开。安装只会成功一次，已有的进程级提供程序始终优先。
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        // 与锁定的更新插件选用同一个 ring 实现，仅在此处兼容其上游弃用提示。
        #[allow(deprecated, reason = "沿用 tauri-plugin-updater 2.14.1 的 TLS 后端")]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    // 恢复的包不继承 builder 的超时。保留下载期限和插件内置的内容、版本验签，
    // 任何阶段出错都不能发放安装凭据，也不向界面泄露 GitHub 临时链接的参数。
    update.timeout = Some(UPDATE_TIMEOUT);
    update
        .download(|_, _| {}, || {})
        .await
        .map_err(|error| match error {
            Error::Reqwest(e) if e.is_timeout() => "下载更新包超时，请检查网络后重试".into(),
            Error::Reqwest(e) => format!("下载更新包失败：{}", e.without_url()),
            Error::Network(reason) => format!("下载更新包失败：{reason}"),
            Error::SignedVersionMismatch { .. } | Error::MissingSignedVersion => {
                "更新包签名与发布版本不符".into()
            }
            Error::Minisign(_) | Error::Base64(_) | Error::SignatureUtf8(_) => {
                "更新包签名验证失败，请重新检查更新".into()
            }
            other => format!("准备更新包失败：{other}"),
        })
}

// 发布清单按「系统 + 当前程序架构」分包。清单的多项资源可以拥有同一版本的有效签名，
// 仍需独立核对文件名，以免人工整理发布资产时把另一架构的应用装进当前目录。
fn official_asset(target: &str, version: &str, url: &url::Url) -> bool {
    let suffix = match target {
        "darwin-aarch64" => "aarch64.app.tar.gz",
        "windows-x86_64" => "windows_x64_setup.exe",
        "windows-aarch64" => "windows_arm64_setup.exe",
        "linux-x86_64" => "linux_amd64.deb",
        "linux-aarch64" => "linux_arm64.deb",
        _ => return false,
    };
    url.as_str()
        == format!(
            "https://github.com/JumeiSama/PortShunt/releases/download/v{version}/PortShunt_{version}_{suffix}"
        )
}

#[cfg(any(target_os = "macos", test))]
fn mac_bundle(exe: &Path) -> Option<&Path> {
    // 裸二进制的上一级可能是工作目录。插件默认会把它当成整个更新目标，
    // 因此只允许标准 .app/Contents/MacOS/布局，应用本身允许改名或移到其他目录。
    let parent = exe.parent()?;
    let root = parent.parent()?.parent()?;
    (parent.ends_with("Contents/MacOS")
        && root.extension().is_some_and(|s| s == "app")
        && !root.iter().any(|s| s == "AppTranslocation"))
    .then_some(root)
}

fn check_location() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let exe = tauri::utils::platform::current_exe().map_err(|e| e.to_string())?;
        let app =
            mac_bundle(&exe).ok_or("请将 PortShunt.app 移到应用程序目录并重新打开后再更新")?;
        // 直接从 DMG 运行会在服务停止后才遇到只读错误。先只读查询卷属性，
        // 允许可写卷上的 /Applications 使用系统授权，不在签名包内写入探测文件。
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(app.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let mut fs = std::mem::MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: path 仍持有 NUL 结尾字符串，仅在 statfs 成功写入结构后读取标志。
        if unsafe { libc::statfs(path.as_ptr(), fs.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        if unsafe { fs.assume_init() }.f_flags & libc::MNT_RDONLY as u32 != 0 {
            return Err("应用位于只读磁盘，请移到应用程序目录并重新打开后再更新".into());
        }
    }
    #[cfg(windows)]
    if !matches!(
        tauri::utils::platform::bundle_type(),
        Some(tauri::utils::config::BundleType::Nsis)
    ) {
        return Err("请从 Windows 安装版启动 PortShunt 后再更新".into());
    }
    #[cfg(target_os = "linux")]
    if !matches!(
        tauri::utils::platform::bundle_type(),
        Some(tauri::utils::config::BundleType::Deb)
    ) || tauri::utils::platform::current_exe().map_err(|e| e.to_string())?
        != Path::new("/usr/bin/portshunt")
    {
        return Err("请从已安装的 Debian 软件包启动 PortShunt 后再更新".into());
    }
    Ok(())
}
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
        let info = check_update(&app).await.map_err(failure)?;
        if !info.update_available {
            return Ok(Json(
                json!({"available":false,"current":info.current_version}),
            ));
        }
        check_location().map_err(failure)?;
        if !req.manual && !enabled(&ctx) {
            return Ok(Json(json!({"disabled":true})));
        }
        // 明确指定刚才检查的系统和架构，避免插件优先选取另一条带安装器后缀的记录。
        let builder = app.updater_builder().target(info.target);
        // 默认钩子在 ShellExecuteW 之前销毁窗口资源和托盘。NSIS 启动被拒绝时
        // 当前进程仍在运行，因此仅暂时隐藏图标；失败可原样显示并允许再次确认。
        #[cfg(windows)]
        let builder = builder.on_before_exit({
            let handle = app.clone();
            move || set_tray_visible(&handle, false)
        });
        let updater = builder.build().map_err(failure)?;
        // 直接交给插件同一次请求取得的清单。再次调用 check 会重复联网，发布切换时
        // 还可能读取两个不同版本。restore_update 强制校验包签名中绑定的版本。
        let mut update = updater
            .restore_update(info.manifest)
            .map_err(failure)?
            .ok_or_else(|| failure("新版本的签名更新包尚未就绪"))?;
        if update.version != info.latest_version
            || !official_asset(&update.target, &update.version, &update.download_url)
        {
            return Err(failure("更新清单与正式发布版本不符"));
        }
        // 直接缓存验签后的字节，避免用户确认后又去读取可被替换的磁盘文件。
        let bytes = download_verified(&mut update).await.map_err(failure)?;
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
// 失败后 UI 会清空确认弹窗，下一次 prepare 可以复用已验签的内存包。
// 每次确认只能使用一次，避免重复点击、上一次请求重发或网页刷新导致重复提权。
fn confirm(ticket: &mut String, version: &str, request: &Install) -> Result<(), &'static str> {
    if ticket != &request.ticket || version != request.version {
        return Err("更新已失效，请重新检查");
    }
    *ticket = crate::state::new_id();
    Ok(())
}

#[cfg(windows)]
fn set_tray_visible(app: &tauri::AppHandle, visible: bool) {
    if let Some(icon) = app.tray_by_id("portshunt") {
        let _ = icon.set_visible(visible);
    }
}

#[cfg(any(target_os = "linux", test))]
fn deb_fields_match(fields: &str, version: &str, arch: &str) -> bool {
    // 包名由 Tauri 按 productName 转 kebab-case，和 /usr/bin/portshunt 不同。
    let architecture = match arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => return false,
    };
    let lines: Vec<_> = fields.lines().collect();
    lines.len() == 3
        && lines.contains(&"Package: port-shunt")
        && lines.contains(&format!("Version: {version}").as_str())
        && lines.contains(&format!("Architecture: {architecture}").as_str())
}

// 插件 2.14.1 在 pkexec 被取消后仍会继续调用图形密码框和终端 sudo。
// 沿用插件的发布清单和两次验签，仅将 DEB 交付阶段限定为一次系统授权。
#[cfg(target_os = "linux")]
mod debian {
    use super::{Ready, deb_fields_match};
    use std::{
        ffi::{c_char, c_int, c_uint},
        fs::File,
        io::{self, Read, Seek, Write},
        os::fd::{AsRawFd, FromRawFd},
        path::Path,
        process::Command,
    };

    // 仅使用 glibc 和 Linux 公开 ABI，常量来自 linux/memfd.h 与 linux/fcntl.h。
    // 先封存再验签才可传入提权进程。仅把文件写到 0700 临时目录仍有同用户置换风险。
    fn sealed(bytes: &[u8]) -> io::Result<File> {
        unsafe extern "C" {
            fn memfd_create(name: *const c_char, flags: c_uint) -> c_int;
            fn fcntl(fd: c_int, command: c_int, ...) -> c_int;
        }
        const MFD_CLOEXEC: c_uint = 1;
        const MFD_ALLOW_SEALING: c_uint = 2;
        const F_ADD_SEALS: c_int = 1033;
        const F_SEAL_SEAL: c_int = 1;
        const F_SEAL_SHRINK: c_int = 2;
        const F_SEAL_GROW: c_int = 4;
        const F_SEAL_WRITE: c_int = 8;
        // SAFETY: 名称是静态 C 字符串，成功返回的描述符仅由这个 File 持有和关闭。
        let fd =
            unsafe { memfd_create(c"portshunt.deb".as_ptr(), MFD_CLOEXEC | MFD_ALLOW_SEALING) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        file.write_all(bytes)?;
        // SAFETY: F_ADD_SEALS 的第三参数是 int。内核拒绝任意一项时停止，不能回落到磁盘路径。
        let seals = F_SEAL_WRITE | F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_SEAL;
        if unsafe { fcntl(file.as_raw_fd(), F_ADD_SEALS, seals) } < 0 {
            return Err(io::Error::last_os_error());
        }
        file.rewind()?;
        Ok(file)
    }

    fn package_fields(file: &File) -> io::Result<std::process::Output> {
        Command::new("/usr/bin/dpkg-deb")
            .args([
                "--field",
                "/proc/self/fd/0",
                "Package",
                "Version",
                "Architecture",
            ])
            .env("LC_ALL", "C")
            .stdin(file.try_clone()?)
            .output()
    }

    pub(super) struct Package(File);
    impl Package {
        pub(super) fn prepare(item: &Ready) -> Result<Self, String> {
            if !["/usr/bin/pkexec", "/usr/bin/dpkg", "/usr/bin/dpkg-deb"]
                .iter()
                .all(|path| Path::new(path).is_file())
            {
                return Err("缺少 pkexec 或 dpkg，请使用系统软件管理器更新".into());
            }
            let mut file = sealed(&item.bytes).map_err(|e| e.to_string())?;
            let mut frozen = Vec::with_capacity(item.bytes.len());
            (&mut file)
                .take(item.bytes.len() as u64 + 1)
                .read_to_end(&mut frozen)
                .map_err(|e| e.to_string())?;
            // 防止封存前被替换成同一发布版本下的另一份合法包，或被附加额外内容。
            if frozen != item.bytes {
                return Err("更新包内容已变化，已中止安装".into());
            }
            item.package.verify(&frozen).map_err(|e| e.to_string())?;
            drop(frozen);
            file.rewind().map_err(|e| e.to_string())?;
            // 先用普通权限从同一个密封文件读取包元数据，错误或缺少字段都在停服前终止。
            let metadata = package_fields(&file).map_err(|e| e.to_string())?;
            if !metadata.status.success()
                || !deb_fields_match(
                    &String::from_utf8_lossy(&metadata.stdout),
                    &item.package.version,
                    std::env::consts::ARCH,
                )
            {
                return Err("Debian 软件包的名称、版本或架构与当前应用不符".into());
            }
            file.rewind().map_err(|e| e.to_string())?;
            Ok(Self(file))
        }

        pub(super) fn install(self) -> Result<(), String> {
            // pkexec 保留标准描述符。给自身 fd 0 的固定路径让 dpkg 可多次打开同一文件，
            // 不依赖调用方 PID，也没有 WebView 传入的路径、参数、shell 或密码。
            let status = Command::new("/usr/bin/pkexec")
                .args([
                    "--disable-internal-agent",
                    "/usr/bin/dpkg",
                    "--refuse-downgrade",
                    "--install",
                    "/proc/self/fd/0",
                ])
                .stdin(self.0)
                .status()
                .map_err(|e| e.to_string())?;
            match status.code() {
                Some(0) => Ok(()),
                Some(126) => Err("已取消安装授权".into()),
                Some(127) => Err("未获得系统授权，请检查图形认证服务".into()),
                _ => Err(format!("Debian 安装失败，请检查软件包管理器（{status}）")),
            }
        }
    }

    #[test]
    #[ignore = "仅在 GitHub 托管的一次性 Linux 虚拟机上运行真实软件包重装"]
    fn hosted_signed_debian_reinstall() {
        use tauri_plugin_updater::UpdaterExt;
        // 正常测试、开发机及自托管执行器均不应进入安装流程。只有 CI 明确指定本测试，
        // 且已经在一次性虚拟机上安装同一版本软件包，才允许重复执行系统安装步骤。
        assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(
            std::env::var("RUNNER_ENVIRONMENT").as_deref(),
            Ok("github-hosted")
        );
        let root = std::path::PathBuf::from(std::env::var_os("PORTSHUNT_DEB_TEST_DIR").unwrap());
        let version = env!("CARGO_PKG_VERSION");
        let installed = Command::new("/usr/bin/dpkg-query")
            .args(["-W", "-f=${Status} ${Version}", "port-shunt"])
            .output()
            .unwrap();
        assert!(installed.status.success());
        assert_eq!(
            String::from_utf8(installed.stdout).unwrap(),
            format!("install ok installed {version}")
        );

        // 使用一次性测试公钥和真实 Tauri 更新器；仅模拟旧客户端版本。清单解析、平台选择、
        // 版本比较、签名、封存、软件包元数据和最终安装命令都通过正式代码，绝不请求生产密钥。
        let mut context = tauri::generate_context!();
        context.package_info_mut().version = "0.8.4".parse().unwrap();
        let public = std::fs::read_to_string(root.join("fixture.pub")).unwrap();
        let app = tauri::Builder::default()
            .any_thread()
            .plugin(
                tauri_plugin_updater::Builder::new()
                    .pubkey(public.trim())
                    .build(),
            )
            .build(context)
            .unwrap();
        let target = tauri_plugin_updater::target().unwrap();
        let arch = match target.as_str() {
            "linux-aarch64" => "arm64",
            "linux-x86_64" => "amd64",
            _ => panic!("unsupported hosted target"),
        };
        let name = format!("PortShunt_{version}_linux_{arch}.deb");
        let signature = std::fs::read_to_string(root.join(format!("{name}.sig"))).unwrap();
        let manifest = serde_json::json!({
            "version": version,
            "platforms": { (target.clone()): {
                "url": format!("https://github.com/JumeiSama/PortShunt/releases/download/v{version}/{name}"),
                "signature": signature.trim()
            }}
        });
        // 走正式清单解析与精确平台选择，防止安装测试绕过应用实际使用的检查。
        let info = super::manifest_info(
            manifest.clone(),
            &app.package_info().version,
            target.clone(),
        )
        .unwrap();
        assert!(info.update_available);
        let updater = app.updater_builder().target(info.target).build().unwrap();
        let package = updater.restore_update(info.manifest).unwrap().unwrap();
        assert_eq!(package.version, version);
        assert_eq!(package.target, target);
        assert!(super::official_asset(
            &package.target,
            version,
            &package.download_url
        ));
        let mut bytes = std::fs::read(root.join(name)).unwrap();
        package.verify(&bytes).unwrap();
        let mut incorrect = manifest;
        incorrect["version"] = serde_json::json!("9999.0.0");
        assert!(
            updater
                .restore_update(incorrect)
                .unwrap()
                .unwrap()
                .verify(&bytes)
                .is_err()
        );
        bytes[0] ^= 1;
        assert!(package.verify(&bytes).is_err());
        bytes[0] ^= 1;
        let item = Ready {
            package,
            bytes,
            ticket: crate::state::new_id(),
        };
        Package::prepare(&item).unwrap().install().unwrap();
        std::fs::write(root.join("installed"), version).unwrap();
    }

    #[test]
    fn sealed_install_input_is_immutable_and_passes_through_standard_input() {
        // 只构建无脚本、无程序的临时包，使用正式元数据查询路径，不执行安装或提权。
        if !Path::new("/usr/bin/dpkg-deb").is_file() {
            return; // 非 Debian 开发环境没有这个工具。
        }
        let root = std::env::temp_dir().join(crate::state::new_id());
        let src = root.join("fixture");
        let deb = root.join("fixture.deb");
        std::fs::create_dir_all(src.join("DEBIAN")).unwrap();
        std::fs::write(
            src.join("DEBIAN/control"),
            concat!(
                "Package: port-shunt\nVersion: 1.0.0\nArchitecture: amd64\n",
                "Maintainer: Fixture <test@example.invalid>\nDescription: test package\n"
            ),
        )
        .unwrap();
        let built = Command::new("/usr/bin/dpkg-deb")
            .args(["--build", "--root-owner-group"])
            .arg(&src)
            .arg(&deb)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let mut file = sealed(&std::fs::read(deb).unwrap()).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(file.write_all(b"modified").is_err());
        assert!(file.set_len(1).is_err());
        assert!(file.set_len(128).is_err());
        // 临时包已删除，子进程必须仍可重复读取封存的文件。
        for _ in 0..2 {
            let result = package_fields(&file).unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(deb_fields_match(
                &String::from_utf8_lossy(&result.stdout),
                "1.0.0",
                "x86_64"
            ));
        }
    }
}

pub async fn install(
    State(ctx): State<AppContext>,
    Extension(app): Extension<tauri::AppHandle>,
    Json(req): Json<Install>,
) -> Reply {
    // 授权弹窗可能比本地 HTTP 请求活得更久。由安装线程持有锁和待安装包，
    // 即使页面关闭也不能并发启动第二次安装，成功后的重启同样不依赖请求存活。
    let mut ready = app
        .state::<Pending>()
        .0
        .clone()
        .try_lock_owned()
        .map_err(|_| failure("更新正在进行"))?;
    let item = ready
        .as_mut()
        .ok_or_else(|| failure("更新已失效，请重新检查"))?;
    confirm(&mut item.ticket, &item.package.version, &req).map_err(failure)?;
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let item = ready.as_ref().expect("confirmed package");
        check_location()?;
        // Windows 上插件启动安装器成功后直接退出进程，正常 Exit 事件不会再到达。
        // 在停止服务前提交近期样本，写入失败时保留运行环境并向用户报告。
        #[cfg(windows)]
        {
            ctx.store.quality.lock().unwrap().flush()?;
            ctx.cores.history.lock().unwrap().flush()?;
        }
        #[cfg(target_os = "linux")]
        let deb = debian::Package::prepare(item)?;
        let active = ctx.cores.system_entry_active()
            || ctx.cores.has_system_proxy()
            || ctx.cores.tun_active()
            || ctx.store.data.read().unwrap().running;
        ctx.cores.shutdown()?;
        #[cfg(target_os = "linux")]
        let result = deb.install();
        #[cfg(not(target_os = "linux"))]
        let result = item.package.install(&item.bytes).map_err(|e| e.to_string());
        if let Err(error) = result {
            #[cfg(windows)]
            set_tray_visible(&app, true);
            // 用户可能在授权阶段取消。不要再次触发系统代理或 TUN 授权请求。
            return Err(if active {
                format!("{error}。代理服务已停止，请按需重新开启")
            } else {
                error
            });
        }
        *ready = None;
        app.request_restart();
        Ok(())
    })
    .await
    .map_err(failure)?
    .map_err(failure)?;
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
    // 本地查询继续返回原来的摘要字段。清单只留在进程内，安装流程不接受界面回传的 URL。
    #[serde(skip)]
    target: String,
    #[serde(skip)]
    manifest: Value,
}

// 正式清单只有几 KB。即使服务器未声明 Content-Length，也限制实际读取量，
// 避免重定向错误时把安装包或很大的 HTML 页面当成版本信息读入内存。
const MAX_MANIFEST_BYTES: usize = 256 * 1024;

async fn fetch_manifest(client: &reqwest::Client, endpoint: &str) -> Result<Value, String> {
    let mut response = client
        .get(endpoint)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        // 请求可能已经跟随 GitHub 的临时签名地址，报错时不要显示其查询参数。
        .map_err(|e| format!("连接 GitHub 失败：{}", e.without_url()))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err("未找到更新清单 latest.json，请稍后重试".into());
    }
    if !response.status().is_success() {
        return Err(format!("获取更新清单失败，HTTP {}", response.status()));
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_MANIFEST_BYTES as u64)
    {
        return Err("更新清单过大".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("读取版本信息失败：{}", e.without_url()))?
    {
        if chunk.len() > MAX_MANIFEST_BYTES - bytes.len() {
            return Err("更新清单过大".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "更新清单格式无效".into())
}

fn manifest_info(manifest: Value, current: &Version, target: String) -> Result<UpdateInfo, String> {
    // 与下载阶段使用同一套 Tauri 解析规则。只接受按平台列出的正式发布清单，
    // 不让动态 URL、预览版、缺少签名的条目或错误架构触发大文件下载。
    let release: tauri_plugin_updater::RemoteRelease =
        serde_json::from_value(manifest.clone()).map_err(|_| "更新清单格式无效")?;
    let latest = release.version.to_string();
    if !release.version.pre.is_empty()
        || !matches!(
            release.data,
            tauri_plugin_updater::RemoteReleaseInner::Static { .. }
        )
        || !release
            .download_url(&target)
            .is_ok_and(|url| official_asset(&target, &latest, url))
    {
        return Err("更新清单与正式发布版本不符".into());
    }
    if !release
        .signature(&target)
        .is_ok_and(|s| !s.trim().is_empty())
    {
        return Err("新版本的签名更新包尚未就绪".into());
    }
    Ok(UpdateInfo {
        current_version: current.to_string(),
        update_available: release.version.cmp_precedence(current).is_gt(),
        release_url: format!("https://github.com/JumeiSama/PortShunt/releases/tag/v{latest}"),
        latest_version: latest,
        published_at: manifest["pub_date"].as_str().map(str::to_owned),
        notes: release.notes,
        target,
        manifest,
    })
}

pub async fn check_update<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> Result<UpdateInfo, String> {
    // 自动、手动和只读查询共用应用内置的 latest.json 地址。直接访问发布附件，
    // 共享出口的 GitHub REST API 配额用尽时也可以检查更新，不需要用户提供令牌。
    let endpoint = app
        .config()
        .plugins
        .0
        .get("updater")
        .and_then(|config| config["endpoints"][0].as_str())
        .ok_or("更新清单地址未配置")?;
    let target = tauri_plugin_updater::target().ok_or("当前平台不支持应用内更新")?;
    let client = reqwest::Client::builder()
        .user_agent(concat!("PortShunt/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|e| format!("创建更新检查请求失败：{e}"))?;
    let manifest = fetch_manifest(&client, endpoint).await?;
    manifest_info(manifest, &app.package_info().version, target)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_update_resolves_only_the_five_supported_targets() {
        // 使用锁定版本的插件解析与 0.8.4 客户端相同的静态清单，全部使用合成数据。
        let files = [
            ("darwin-aarch64", "aarch64.app.tar.gz"),
            ("windows-x86_64", "windows_x64_setup.exe"),
            ("windows-aarch64", "windows_arm64_setup.exe"),
            ("linux-x86_64", "linux_amd64.deb"),
            ("linux-aarch64", "linux_arm64.deb"),
        ];
        let mut manifest = json!({"version": "1.0.0", "platforms": {}});
        for (target, suffix) in files {
            manifest["platforms"][target] = json!({
                "url": format!("https://github.com/JumeiSama/PortShunt/releases/download/v1.0.0/PortShunt_1.0.0_{suffix}"),
                "signature": format!("fixture-{target}")
            });
        }
        let release: tauri_plugin_updater::RemoteRelease =
            serde_json::from_value(manifest).unwrap();
        assert!(release.version > Version::parse("0.8.4").unwrap());
        // 旧版 Mac 即使找到最新清单也不能回退到 ARM 包，手工拼出的旧地址同样应被拒绝。
        assert!(release.download_url("darwin-x86_64").is_err());
        let retired = "https://github.com/JumeiSama/PortShunt/releases/download/v1.0.0/PortShunt_1.0.0_x86_64.app.tar.gz"
            .parse()
            .unwrap();
        assert!(!official_asset("darwin-x86_64", "1.0.0", &retired));
        for (target, _) in files {
            let url = release.download_url(target).unwrap();
            assert_eq!(
                release.signature(target).unwrap(),
                &format!("fixture-{target}")
            );
            for (other, _) in files {
                assert_eq!(official_asset(other, "1.0.0", url), target == other);
            }
            assert!(!official_asset(target, "0.8.4", url));
            for extra in ["?file=other", "/another", ".sig"] {
                let wrong = format!("{url}{extra}").parse().unwrap();
                assert!(!official_asset(target, "1.0.0", &wrong));
            }
            let insecure = url.as_str().replace("https:", "http:").parse().unwrap();
            assert!(!official_asset(target, "1.0.0", &insecure));
        }
    }

    #[test]
    fn never_replace_an_unbundled_or_translocated_directory() {
        let folder = Path::new("/Applications/PortShunt Custom.app");
        assert_eq!(
            mac_bundle(&folder.join("Contents/MacOS/portshunt")),
            Some(folder)
        );
        for path in [
            "/work/target/release/portshunt",
            "/work/Contents/MacOS/portshunt",
            "/work/AppTranslocation/id/PortShunt.app/Contents/MacOS/portshunt",
            "/work/PortShunt.app/Contents/MacOS/bin/portshunt",
        ] {
            assert!(mac_bundle(Path::new(path)).is_none(), "{path}");
        }
    }

    #[test]
    fn debian_package_must_match_the_binary_and_signed_release() {
        let fields = "Package: port-shunt\nVersion: 1.0.0\nArchitecture: amd64\n";
        assert!(deb_fields_match(fields, "1.0.0", "x86_64"));
        assert!(deb_fields_match(
            &fields.replace("amd64", "arm64"),
            "1.0.0",
            "aarch64"
        ));
        assert!(!deb_fields_match(fields, "1.0.0", "aarch64"));
        assert!(!deb_fields_match(fields, "1.0.1", "x86_64"));
        assert!(!deb_fields_match(
            &fields.replace("port-shunt", "other"),
            "1.0.0",
            "x86_64"
        ));
    }

    #[test]
    fn failed_install_requires_a_fresh_confirmation() {
        let mut ticket = "fixture".to_string();
        let mut first = Install {
            ticket: ticket.clone(),
            version: "1.0.0".to_string(),
        };
        assert!(confirm(&mut ticket, "1.0.1", &first).is_err());
        assert_eq!(ticket, first.ticket);
        confirm(&mut ticket, "1.0.0", &first).unwrap();
        assert_ne!(ticket, first.ticket);
        assert!(confirm(&mut ticket, "1.0.0", &first).is_err());
        first.ticket = ticket.clone();
        confirm(&mut ticket, "1.0.0", &first).unwrap();
    }

    fn fixture(version: &str) -> Value {
        json!({
            "version": version,
            "platforms": {"darwin-aarch64": {
                "url": format!("https://github.com/JumeiSama/PortShunt/releases/download/v{version}/PortShunt_{version}_aarch64.app.tar.gz"),
                "signature": "test-signature"
            }}
        })
    }

    #[test]
    fn manifest_is_the_only_release_source_and_preserves_query_fields() {
        let cfg: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let settings = &cfg["plugins"]["updater"];
        assert_eq!(
            settings["endpoints"],
            json!(["https://github.com/JumeiSama/PortShunt/releases/latest/download/latest.json"])
        );
        assert_eq!(settings["requireSignedVersion"], true);
        let mut data = fixture("1.10.0");
        data["pub_date"] = json!("2026-12-23T00:00:00Z");
        data["notes"] = json!("Release notes");
        let info = manifest_info(
            data.clone(),
            &Version::new(1, 9, 9),
            "darwin-aarch64".into(),
        )
        .unwrap();
        assert_eq!(info.manifest, data);
        assert_eq!(
            serde_json::to_value(info).unwrap(),
            json!({
                "current_version": "1.9.9", "latest_version": "1.10.0", "update_available": true,
                "release_url": "https://github.com/JumeiSama/PortShunt/releases/tag/v1.10.0",
                "published_at": data["pub_date"], "notes": "Release notes"
            })
        );
    }

    #[test]
    fn never_offer_same_older_preview_unsigned_or_wrong_platform_packages() {
        let inspect = |value| manifest_info(value, &Version::new(1, 0, 8), "darwin-aarch64".into());
        for v in ["1.0.7", "1.0.8", "1.0.8+rebuild"] {
            assert!(!inspect(fixture(v)).unwrap().update_available);
        }
        assert!(inspect(fixture("1.0.9")).unwrap().update_available);
        assert!(inspect(fixture("1.1.0-beta.1")).is_err());
        assert!(inspect(fixture("bad")).is_err());
        for signature in [Value::Null, json!("  ")] {
            let mut data = fixture("1.0.9");
            data["platforms"]["darwin-aarch64"]["signature"] = signature;
            assert!(inspect(data).is_err());
        }
        let data = fixture("1.0.9");
        let item = &data["platforms"]["darwin-aarch64"];
        assert!(inspect(json!({"version":"1.0.9","url":item["url"],"signature":"test"})).is_err());
        assert!(inspect(json!({"version":"1.0.9","platforms":{"linux-aarch64":item}})).is_err());
        let mut mismatch = data;
        mismatch["version"] = json!("1.0.10");
        assert!(inspect(mismatch).is_err());
    }

    #[tokio::test]
    async fn one_manifest_request_handles_redirect_and_reports_invalid_responses() {
        use axum::{Router, response::Redirect, routing::get};
        use std::sync::atomic::{AtomicUsize, Ordering};
        // 在回环接口模拟发布附件的重定向。失败测试不访问公网，也不会下载真实安装包。
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        let router = Router::new()
            .route(
                "/latest/download/latest.json",
                get(|| async { Redirect::temporary("/file") }),
            )
            .route(
                "/file",
                get(move || async move {
                    count.fetch_add(1, Ordering::Relaxed);
                    Json(fixture("1.0.9"))
                }),
            )
            .route("/denied", get(|| async { StatusCode::FORBIDDEN }))
            .route(
                "/large",
                get(|| async { "x".repeat(MAX_MANIFEST_BYTES + 1) }),
            )
            .route("/bad", get(|| async { "<html>error</html>" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let data = fetch_manifest(&client, &format!("{origin}/latest/download/latest.json"))
            .await
            .unwrap();
        assert_eq!(data, fixture("1.0.9"));
        assert_eq!(hits.load(Ordering::Relaxed), 1);
        for (path, reason) in [
            ("missing", "latest.json"),
            ("denied", "403"),
            ("large", "过大"),
            ("bad", "格式无效"),
        ] {
            assert!(
                fetch_manifest(&client, &format!("{origin}/{path}"))
                    .await
                    .unwrap_err()
                    .contains(reason)
            );
        }
        server.abort();
    }

    // 只用临时密钥签过的固定样本。测试中没有私钥，不访问 GitHub 或调用安装入口。
    #[tokio::test]
    async fn restored_update_downloads_and_verifies_without_plugin_check() {
        use axum::{Router, routing::get};
        use tauri::test::{mock_builder, mock_context, noop_assets};
        const KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDM1Qzc3ODQ4RDRDOTRFMzAKUldRd1RzblVTSGpITlc5MGVxOTUrVXNTQm5ib09lWG8xUVcycFRncFUxenJxK1dIdUFhdzN1VWoK";
        const SIG: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVRd1RzblVTSGpITlRLbTBrN1dZVkE3ZTBocVBOWCtiSE5HUzM3M1YrMGZjV0VuK1hhazgzc2RQY3p3VFZsWG9lbzRqZmd0cEVKUDIvd09reEdvQTNqOGdpYWJuTVZEaFE0PQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4MDIyNDc5CWZpbGU6cGF5bG9hZAl2ZXJzaW9uOjIuMC4wCkYyUVlXRUtGNVZZS3ZaUSs2VG84aFMrREt4KzVRSUladUo5MTdFRkhmc3JWTXNLa1dLSVhpMW9JdTMrM1YxT1VzSnRRcTVzUWkvZ1lXdFgxM05RcUNnPT0K";
        const PAYLOAD: &str = "PortShunt updater fixture";

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .route("/package", get(|| async { PAYLOAD }))
            .route("/damaged", get(|| async { "bad" }));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let mut context = mock_context(noop_assets());
        context.config_mut().plugins.0.insert(
            "updater".into(),
            json!({
                "pubkey": KEY, "requireSignedVersion":true,
                "endpoints":["https://example.invalid/latest.json"]
            }),
        );
        let app = mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context)
            .unwrap();
        let updater = app
            .updater_builder()
            .target("test")
            .no_proxy()
            .build()
            .unwrap();
        // 直接 restore_update 是实际应用的顺序。若先调用插件的 check，测试会漏掉
        // 首次下载尚未初始化 TLS 的故障。这里仅在测试内使用回环地址。
        let restore = |path: &str, version: &str| {
            updater
                .restore_update(json!({
                    "version": version,
                    "platforms": {"test": {"signature":SIG,"url":format!("{origin}/{path}")}}
                }))
                .unwrap()
                .unwrap()
        };
        let mut update = restore("package", "2.0.0");
        let bytes = download_verified(&mut update).await.unwrap();
        assert_eq!(bytes, PAYLOAD.as_bytes());
        assert_eq!(update.timeout, Some(UPDATE_TIMEOUT));
        for (path, version, message) in [
            ("damaged", "2.0.0", "签名验证失败"),
            ("package", "2.0.1", "版本不符"),
            ("missing", "2.0.0", "404"),
        ] {
            let error = download_verified(&mut restore(path, version))
                .await
                .unwrap_err();
            assert!(error.contains(message), "{error}");
        }
        server.abort();
    }

    // 仅显式运行。模拟从旧版首次升级，使用正式清单、真实网络和应用公钥，
    // 但不启动主窗口、不读取用户配置、不执行安装，也不会触碰当前系统代理。
    #[tokio::test]
    #[ignore = "下载当前平台的正式更新包"]
    async fn live_update_from_previous_release() {
        use tauri::test::{mock_builder, mock_context, noop_assets};
        let config: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let mut context = mock_context(noop_assets());
        context
            .config_mut()
            .plugins
            .0
            .insert("updater".into(), config["plugins"]["updater"].clone());
        context.package_info_mut().version = Version::new(1, 0, 9);
        let app = mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context)
            .unwrap();
        let info = check_update(app.handle()).await.unwrap();
        assert!(info.update_available);
        let mut update = app
            .updater_builder()
            .target(info.target)
            .build()
            .unwrap()
            .restore_update(info.manifest)
            .unwrap()
            .unwrap();
        assert_eq!(update.version, info.latest_version);
        assert!(official_asset(
            &update.target,
            &update.version,
            &update.download_url
        ));
        let bytes = download_verified(&mut update).await.unwrap();
        assert!(!bytes.is_empty());
        println!(
            "已验签 {} {}，{} 字节",
            update.target,
            update.version,
            bytes.len()
        );
    }
}
