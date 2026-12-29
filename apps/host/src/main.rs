//! Host app for macOS and Windows: lives in the menu bar / system tray, runs the
//! download engine, sets up remote access and confirms phone pairing.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::Serialize;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as _};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use video_core::config::{self, HostConfig, RelayConfig};
use video_core::devices::{DeviceStore, Listing, Role};
use video_engine::supervisor::{Status, Supervisor};
use video_core::{tailscale, Error};
use video_relay::client::{self as relay, Status as RelayStatus};

/// Connection service used by default; set at build time or overridden by
/// `VIDEO_RELAY_URL` (and `VIDEO_RELAY_ACCESS`) at runtime.
fn relay_server() -> Option<(String, Option<String>)> {
    let server = std::env::var("VIDEO_RELAY_URL").ok()
        .or_else(|| option_env!("VIDEO_RELAY_URL").map(str::to_string))
        .filter(|url| video_relay::frame::relay_domain(url).is_some())?;
    let access = std::env::var("VIDEO_RELAY_ACCESS").ok().or_else(|| option_env!("VIDEO_RELAY_ACCESS").map(str::to_string));
    Some((server.trim_end_matches('/').to_string(), access.filter(|a| !a.is_empty())))
}

type CommandResult<T> = Result<T, Error>;

/// Update channel, enabled when a release build provides both values
/// (see docs/RELEASE.md). Development builds never update themselves.
const UPDATER: Option<(&str, &str)> = match (option_env!("VIDEO_UPDATER_PUBKEY"), option_env!("VIDEO_UPDATER_ENDPOINT")) {
    (Some(key), Some(endpoint)) => Some((key, endpoint)),
    _ => None,
};

fn updater(app: &AppHandle) -> CommandResult<Option<tauri_plugin_updater::Updater>> {
    use tauri_plugin_updater::UpdaterExt;
    let Some((key, endpoint)) = UPDATER else { return Ok(None) };
    let endpoint = endpoint.parse().map_err(|e| Error::with("update_failed", e))?;
    app.updater_builder().pubkey(key).endpoints(vec![endpoint])
        .and_then(|builder| builder.build())
        .map(Some)
        .map_err(|e| Error::with("update_failed", e))
}

/// Checks for a signed update; installs it and restarts when found.
/// Downloads in progress are requeued by the normal shutdown path.
async fn update(app: AppHandle) -> CommandResult<bool> {
    let Some(updater) = updater(&app)? else { return Ok(false) };
    let Some(found) = updater.check().await.map_err(|e| Error::with("update_failed", e))? else {
        return Ok(false);
    };
    found.download_and_install(|_, _| {}, || {}).await.map_err(|e| Error::with("update_failed", e))?;
    let host = app.state::<Host>();
    host.tunnel.lock().unwrap().take();
    host.engine.shutdown();
    app.restart();
}

struct Host {
    state: PathBuf,
    config: Mutex<HostConfig>,
    engine: Supervisor,
    /// Tunnel to the connection service and the settings it was started with.
    tunnel: Mutex<Option<(RelayConfig, u16, relay::Handle)>>,
}

impl Host {
    fn config(&self) -> HostConfig {
        self.config.lock().unwrap().clone()
    }

    /// Saves settings and restarts the engine so they take effect.
    fn update(&self, change: impl FnOnce(&mut HostConfig)) -> CommandResult<HostConfig> {
        let mut config = self.config.lock().unwrap();
        let mut next = config.clone();
        change(&mut next);
        config::save(&self.state, &next)?;
        *config = next.clone();
        self.engine.reconfigure(next.clone());
        drop(config);
        self.sync_tunnel();
        Ok(next)
    }

    /// Starts, restarts or stops the tunnel to match the saved settings.
    fn sync_tunnel(&self) {
        let config = self.config();
        let wanted = config.relay.clone().zip(config.port);
        let mut tunnel = self.tunnel.lock().unwrap();
        let current = tunnel.as_ref().map(|(relay, port, _)| (relay.clone(), *port));
        if current == wanted {
            return;
        }
        *tunnel = None;
        if let Some((settings, port)) = wanted {
            let handle = relay::spawn(relay::Config {
                server: settings.server.clone(),
                secret: settings.secret.clone(),
                access: settings.access.clone(),
                license: settings.license.clone(),
                local_port: port,
                window: None,
            });
            *tunnel = Some((settings, port, handle));
        }
    }

    fn relay_status(&self) -> Option<RelayStatus> {
        self.tunnel.lock().unwrap().as_ref().map(|(_, _, handle)| handle.status())
    }

    fn store(&self) -> CommandResult<DeviceStore> {
        DeviceStore::open(&self.state)
    }

    fn public_url(&self) -> CommandResult<String> {
        self.config().primary_origin().ok_or_else(|| Error::new("public_url_invalid"))
    }

    fn ensure_port(&self) -> CommandResult<u16> {
        if let Some(port) = self.config().port {
            return Ok(port);
        }
        let port = config::pick_port()?;
        self.update(|config| config.port = Some(port))?;
        Ok(port)
    }
}

fn labels() -> &'static Value {
    static LABELS: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    LABELS.get_or_init(|| serde_json::from_str(include_str!("../ui/zh-TW.json")).expect("valid locale"))
}

fn label(path: &str) -> String {
    path.split('.').fold(labels(), |node, key| &node[key]).as_str().unwrap_or(path).to_string()
}

#[derive(Serialize)]
struct HostState {
    config: HostConfig,
    engine: Status,
    tailscale: tailscale::State,
    /// A connection service is available for this build.
    relay_available: bool,
    relay: Option<RelayStatus>,
    /// Plan shown in setup (the code itself stays private).
    license: Option<video_relay::license::License>,
    /// yt-dlp / ffmpeg found (installed automatically by the engine when missing).
    tools: video_engine::tools::Status,
}

#[derive(Serialize)]
struct UpdateCheck {
    current: String,
    /// Newer version on the update channel, if any.
    latest: Option<String>,
    /// False for development builds, which never update themselves.
    enabled: bool,
}

/// "Check for updates" in setup: looks only; `install_update` applies it.
#[tauri::command]
async fn check_update(app: AppHandle) -> CommandResult<UpdateCheck> {
    let current = app.package_info().version.to_string();
    let Some(updater) = updater(&app)? else {
        return Ok(UpdateCheck { current, latest: None, enabled: false });
    };
    let found = updater.check().await.map_err(|e| Error::with("update_failed", e))?;
    Ok(UpdateCheck { current, latest: found.map(|update| update.version), enabled: true })
}

/// Installs the update and restarts the app (the window closes and reopens).
#[tauri::command]
async fn install_update(app: AppHandle) -> CommandResult<bool> {
    update(app).await
}

#[tauri::command]
async fn host_state(host: State<'_, Host>) -> CommandResult<HostState> {
    Ok(HostState {
        config: host.config().redacted(),
        engine: host.engine.status(),
        tailscale: tailscale::state(),
        relay_available: relay_server().is_some(),
        relay: host.relay_status(),
        license: host.config().relay.and_then(|r| r.license).and_then(|code| video_relay::license::peek(&code)),
        tools: {
            let path = video_engine::download::Tools::detect(None, Some(&host.state)).path;
            video_engine::tools::Manager::new(&host.state, path).status()
        },
    })
}

/// Registers this host on the connection service: no router, VPN or account setup.
#[tauri::command]
async fn enable_relay(host: State<'_, Host>) -> CommandResult<String> {
    let (server, access) = relay_server().ok_or_else(|| Error::new("relay_unavailable"))?;
    host.ensure_port()?;
    // Keep the existing key so paired phones keep the same address.
    let secret = host.config().relay.map(|r| r.secret).filter(|s| video_relay::frame::valid_secret(s))
        .unwrap_or_else(|| video_core::devices::token(32));
    let origin = video_relay::frame::public_origin(&server, &secret).ok_or_else(|| Error::new("relay_unavailable"))?;
    let license = host.config().relay.and_then(|r| r.license);
    let settings = RelayConfig { server, secret, access, origin: origin.clone(), license };
    host.update(|config| config.relay = Some(settings))?;
    Ok(origin)
}

#[tauri::command]
async fn choose_library(app: AppHandle, host: State<'_, Host>) -> CommandResult<Option<String>> {
    let Some(folder) = app.dialog().file().set_title(label("setup.library")).blocking_pick_folder() else {
        return Ok(None);
    };
    let path = folder.into_path().map_err(|_| Error::new("library_unwritable"))?;
    let library = config::validate_library(&path)?;
    host.ensure_port()?;
    host.update(|config| config.library = Some(library.clone()))?;
    Ok(Some(library.display().to_string()))
}

#[tauri::command]
async fn enable_remote(host: State<'_, Host>) -> CommandResult<String> {
    let port = host.ensure_port()?;
    let url = tailscale::enable(port)?;
    host.update(|config| config.public_url = Some(url.clone()))?;
    Ok(url)
}

/// Saves a Pro license code (pasted from the purchase page or an old computer).
#[tauri::command]
async fn set_license(host: State<'_, Host>, code: String) -> CommandResult<()> {
    let code = code.trim().to_string();
    if video_relay::license::peek(&code).is_none() {
        return Err(Error::new("license_invalid"));
    }
    let relay = host.config().relay.ok_or_else(|| Error::new("relay_unavailable"))?;
    // Ask the service for the current code: confirms it and renews an old one.
    let code = video_relay::client::refresh_license(&relay.server, &code).await.map_err(|code| Error::new(&code))?;
    host.update(|config| {
        if let Some(relay) = &mut config.relay {
            relay.license = Some(code.clone());
        }
    })?;
    Ok(())
}

/// Opens the Pro purchase page or subscription management on the connection service.
#[tauri::command]
fn open_billing(app: AppHandle, host: State<'_, Host>, page: String) -> CommandResult<()> {
    let server = host.config().relay.map(|r| r.server).or_else(|| relay_server().map(|(server, _)| server))
        .ok_or_else(|| Error::new("relay_unavailable"))?;
    let page = if page == "manage" { "manage" } else { "upgrade" };
    app.opener().open_url(format!("{server}/billing/{page}"), None::<&str>).map_err(|e| Error::with("unknown", e))
}

/// Renews the license twice a day so paid periods carry over without user action.
async fn renew_license(app: AppHandle) {
    loop {
        let relay = app.state::<Host>().config().relay;
        if let Some((server, code)) = relay.and_then(|r| Some((r.server, r.license?))) {
            if let Ok(fresh) = video_relay::client::refresh_license(&server, &code).await {
                if fresh != code {
                    let _ = app.state::<Host>().update(|config| {
                        if let Some(relay) = &mut config.relay {
                            relay.license = Some(fresh.clone());
                        }
                    });
                }
            }
        }
        tokio_sleep(Duration::from_secs(12 * 3600)).await;
    }
}

#[derive(Serialize)]
struct PairingCode {
    id: String,
    url: String,
    expires_at: i64,
    now: i64,
    qr: String,
}

#[tauri::command]
async fn create_invitation(host: State<'_, Host>) -> CommandResult<PairingCode> {
    let invitation = host.store()?.invite(&host.public_url()?, None, Role::Member)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    Ok(PairingCode { qr: video_core::qr_svg(&invitation.url)?, id: invitation.id, url: invitation.url, expires_at: invitation.expires_at, now })
}

#[tauri::command]
async fn device_listing(host: State<'_, Host>) -> CommandResult<Listing> {
    host.store()?.listing(None)
}

#[tauri::command]
async fn invitation_approved(host: State<'_, Host>, id: String) -> CommandResult<bool> {
    host.store()?.approved(&id)
}

#[tauri::command]
async fn decide_request(host: State<'_, Host>, id: String, approve: bool) -> CommandResult<()> {
    host.store()?.decide(None, &id, approve)
}

#[tauri::command]
async fn revoke_device(host: State<'_, Host>, id: String) -> CommandResult<()> {
    host.store()?.revoke(None, &id)
}

#[tauri::command]
fn open_window(app: AppHandle, kind: String) -> CommandResult<()> {
    if kind == "library" {
        return show_library(&app);
    }
    show_window(&app, &kind)
}

/// Only Tailscale download and approval pages may be opened from host windows.
#[tauri::command]
fn open_external(app: AppHandle, url: String) -> CommandResult<()> {
    let allowed = ["https://tailscale.com/", "https://login.tailscale.com/"];
    if !allowed.iter().any(|prefix| url.starts_with(prefix)) {
        return Err(Error::new("forbidden"));
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| Error::with("unknown", e))
}

#[tauri::command]
fn copy_text(text: String) -> CommandResult<()> {
    use std::io::Write;
    let mut child = if cfg!(windows) { std::process::Command::new("clip") } else { std::process::Command::new("pbcopy") }
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| Error::with("unknown", e))?;
    child.stdin.take().map(|mut stdin| stdin.write_all(text.as_bytes()));
    child.wait().map_err(|e| Error::with("unknown", e))?;
    Ok(())
}

/// Removes the login item left by builds named "VideoDownloader"; true if one existed.
fn legacy_login_item() -> bool {
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        let plist = PathBuf::from(home).join("Library/LaunchAgents/VideoDownloader.plist");
        return plist.is_file() && std::fs::remove_file(plist).is_ok();
    }
    false
}

/// Passed by the login item so a start at login stays quietly in the menu bar.
const HIDDEN_FLAG: &str = "--hidden";

fn show_window(app: &AppHandle, kind: &str) -> CommandResult<()> {
    let (width, height) = match kind {
        "setup" => (560.0, 640.0),
        "pair" => (420.0, 620.0),
        "devices" => (480.0, 520.0),
        _ => return Err(Error::new("missing")),
    };
    if let Some(window) = app.get_webview_window(kind) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return Ok(());
    }
    let window = WebviewWindowBuilder::new(app, kind, WebviewUrl::App(format!("{kind}.html").into()))
        .title(label(&format!("windows.{kind}")))
        .inner_size(width, height)
        .resizable(false)
        .center()
        .build()
        .map_err(|e| Error::with("unknown", e))?;
    let _ = window.set_focus();
    Ok(())
}

/// The native Mac library app shipped inside this bundle (Contents/Helpers), when it can run
/// here (macOS 14+). Debug builds may point REELDEN_LIBRARY_APP at a local build.
#[cfg(target_os = "macos")]
fn native_library() -> Option<PathBuf> {
    let bundled = std::env::current_exe().ok()?.parent()?.parent()?.join("Helpers/Reelden Library.app");
    let local = cfg!(debug_assertions).then(|| std::env::var_os("REELDEN_LIBRARY_APP").map(PathBuf::from)).flatten();
    let app = local.into_iter().chain([bundled]).find(|path| path.is_dir())?;
    let version = std::process::Command::new("sw_vers").arg("-productVersion").output().ok()?;
    let major: u32 = String::from_utf8_lossy(&version.stdout).split('.').next()?.trim().parse().ok()?;
    (major >= 14).then_some(app)
}

/// The library in its own window, signed in as this computer: the native Mac app when
/// available, otherwise the host's web app in a window. Without a remote address yet,
/// setup comes first.
fn show_library(app: &AppHandle) -> CommandResult<()> {
    let host = app.state::<Host>();
    let (Ok(origin), true) = (host.public_url(), host.config().library.is_some()) else {
        return show_window(app, "setup");
    };
    #[cfg(target_os = "macos")]
    if let Some(native) = native_library() {
        // The app ignores the invitation when it is already signed in to this computer.
        let invitation = host.store()?.invite(&origin, None, Role::Owner)?;
        let link = tauri::Url::parse_with_params(
            "reelden-library://signin",
            &[("link", invitation.url.as_str()), ("name", label("library.device_name").as_str())],
        )
        .map_err(|e| Error::with("unknown", e))?;
        let opened = std::process::Command::new("open").arg("-a").arg(&native).arg(link.as_str()).status();
        if opened.is_ok_and(|status| status.success()) {
            return Ok(());
        }
    }
    if let Some(window) = app.get_webview_window("library") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return Ok(());
    }
    // Used only if this window isn't signed in yet: the pairing page claims it as an
    // owner device named after this computer (crates/engine/web/static/pair.js).
    let invitation = host.store()?.invite(&origin, None, Role::Owner)?;
    let sign_in = serde_json::json!({ "invite": invitation.url, "name": label("library.device_name") });
    let script = format!(
        "if (location.origin === {origin}) window.__REELDEN_HOST__ = Object.freeze({sign_in});",
        origin = Value::String(origin.clone()),
    );
    let start = format!("{origin}/").parse().map_err(|e| Error::with("public_url_invalid", e))?;
    let opener = app.clone();
    let home = origin.clone();
    let window = WebviewWindowBuilder::new(app, "library", WebviewUrl::External(start))
        .title(label("windows.library"))
        .inner_size(1120.0, 780.0)
        .min_inner_size(720.0, 520.0)
        .initialization_script(&script)
        // Other sites open in the browser, never inside the signed-in window.
        .on_navigation(move |url| {
            let inside = url.origin().ascii_serialization() == home;
            if !inside && matches!(url.scheme(), "http" | "https") {
                let _ = opener.opener().open_url(url.as_str(), None::<&str>);
            }
            inside
        })
        .build()
        .map_err(|e| Error::with("unknown", e))?;
    // A Dock icon and app switcher entry while the library is open; menu bar only otherwise.
    #[cfg(target_os = "macos")]
    {
        let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
        let handle = app.clone();
        window.on_window_event(move |event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                let _ = handle.set_activation_policy(tauri::ActivationPolicy::Accessory);
            }
        });
    }
    let _ = window.set_focus();
    Ok(())
}

/// Opens the main window: the library once set up, otherwise setup.
fn show_main(app: &AppHandle) {
    let _ = show_library(app);
}

/// Lets this computer's browser in as an owner device and opens the library.
fn open_library_web(app: &AppHandle) -> CommandResult<()> {
    let host = app.state::<Host>();
    let Ok(origin) = host.public_url() else {
        return show_window(app, "setup");
    };
    let invitation = host.store()?.invite(&origin, None, Role::Owner)?;
    app.opener().open_url(invitation.url, None::<&str>).map_err(|e| Error::with("unknown", e))
}

fn quit(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let host = app.state::<Host>();
        host.tunnel.lock().unwrap().take();
        host.engine.shutdown();
        app.exit(0);
    });
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let status = MenuItem::with_id(app, "status", label("engine.starting"), false, None::<&str>)?;
    let autostart = CheckMenuItem::with_id(
        app, "autostart", label("tray.autostart"), true,
        app.autolaunch().is_enabled().unwrap_or(false), None::<&str>,
    )?;
    let lan = CheckMenuItem::with_id(app, "lan", label("tray.lan"), true,
        app.state::<Host>().config().lan, None::<&str>)?;
    let models = MenuItem::with_id(app, "models", label("tray.models"), true, None::<&str>)?;
    let menu = Menu::with_items(app, &[
        &status,
        &PredefinedMenuItem::separator(app)?,
        &MenuItem::with_id(app, "library", label("tray.library"), true, None::<&str>)?,
        &MenuItem::with_id(app, "inbox", label("tray.inbox"), true, None::<&str>)?,
        &MenuItem::with_id(app, "open_web", label("tray.open_web"), true, None::<&str>)?,
        &MenuItem::with_id(app, "pair", label("tray.pair"), true, None::<&str>)?,
        &MenuItem::with_id(app, "devices", label("tray.devices"), true, None::<&str>)?,
        &MenuItem::with_id(app, "setup", label("tray.setup"), true, None::<&str>)?,
        &PredefinedMenuItem::separator(app)?,
        &models,
        &lan,
        &autostart,
        &MenuItem::with_id(app, "restart", label("tray.restart"), true, None::<&str>)?,
        &MenuItem::with_id(app, "quit", label("tray.quit"), true, None::<&str>)?,
    ])?;
    let toggle = autostart.clone();
    TrayIconBuilder::with_id("main")
        .icon(tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?)
        .icon_as_template(true)
        .tooltip(label("app"))
        .menu(&menu)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "library" => show_main(app),
            "inbox" => {
                let inbox = app.state::<Host>().state.join("Inbox");
                if std::fs::create_dir_all(&inbox).is_ok() {
                    let _ = app.opener().open_path(inbox.to_string_lossy(), None::<&str>);
                }
            }
            "lan" => {
                let host = app.state::<Host>();
                let enabled = !host.config().lan;
                let _ = host.update(|config| config.lan = enabled);
                let _ = lan.set_checked(host.config().lan);
            }
            "models" => {
                let app = app.clone();
                let item = models.clone();
                let _ = item.set_enabled(false);
                let _ = item.set_text(label("tray.installing"));
                std::thread::spawn(move || {
                    let message = video_engine::tools::meeting_models(&app.state::<Host>().state)
                        .err().unwrap_or("tray.ready");
                    let _ = item.set_text(label("tray.models"));
                    let _ = item.set_enabled(true);
                    app.dialog().message(label(message)).show(|_| {});
                });
            }
            "open_web" => { let _ = open_library_web(app); }
            "pair" | "devices" | "setup" => { let _ = show_window(app, event.id().as_ref()); }
            "restart" => app.state::<Host>().engine.restart(),
            "autostart" => {
                let launcher = app.autolaunch();
                let enabled = launcher.is_enabled().unwrap_or(false);
                let _ = if enabled { launcher.disable() } else { launcher.enable() };
                let _ = toggle.set_checked(launcher.is_enabled().unwrap_or(false));
            }
            "quit" => quit(app),
            _ => {}
        })
        .build(app)?;
    // Keep the status line current without the user opening a window.
    let handle = app.clone();
    std::thread::spawn(move || loop {
        let state = serde_json::to_value(handle.state::<Host>().engine.status()).unwrap_or(Value::Null);
        let name = state["state"].as_str().unwrap_or("stopped");
        let text = labels()["tray"]["status"].as_str().unwrap_or("{status}").replace("{status}", &label(&format!("engine.{name}")));
        let _ = status.set_text(text);
        std::thread::sleep(Duration::from_secs(2));
    });
    Ok(())
}

async fn tokio_sleep(duration: Duration) {
    let _ = tauri::async_runtime::spawn_blocking(move || std::thread::sleep(duration)).await;
}

fn main() {
    let state = config::state_dir();
    let _ = config::ensure_state_dir(&state);
    let saved = config::load(&state);

    let mut builder = tauri::Builder::default();
    // A separate VIDEO_STATE is a separate host (tests, second library), so only
    // the default instance is kept single.
    if std::env::var_os("VIDEO_STATE").is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)));
    }
    if let Some((key, _)) = UPDATER {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().pubkey(key).build());
    }
    let app = builder
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec![HIDDEN_FLAG])))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            host_state, choose_library, enable_remote, enable_relay, set_license, open_billing, create_invitation, device_listing,
            invitation_approved, decide_request, revoke_device, open_window, open_external, copy_text,
            check_update, install_update
        ])
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            // Optional browser-detection fallback shipped beside the app (or in this repository).
            let bundled = app.path().resource_dir().ok().map(|dir| dir.join("detect-video.py"));
            let source = Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../detect-video.py"));
            let paths = if cfg!(debug_assertions) { [source, bundled] } else { [bundled, source] };
            let detector = paths.into_iter().flatten().find(|path| path.is_file());
            let engine = Supervisor::start(state.clone(), saved.clone(), detector);
            app.manage(Host { state, config: Mutex::new(saved.clone()), engine, tunnel: Mutex::new(None) });
            app.state::<Host>().sync_tunnel();
            // Installed copies start at login by default (PRD M1); once only, so turning it
            // off in the menu sticks. Test copies with their own VIDEO_STATE are left alone.
            let marker = app.state::<Host>().state.join(".autostart-default");
            let installed = !cfg!(debug_assertions) && std::env::var_os("VIDEO_STATE").is_none();
            if !installed {
                // Development and test copies never touch the installed app's login item.
            } else if !marker.exists() {
                let _ = app.autolaunch().enable();
                let _ = std::fs::write(&marker, b"");
            } else if legacy_login_item() {
                // The app was renamed; carry the login item over to the new name.
                let _ = app.autolaunch().enable();
            } else if app.autolaunch().is_enabled().unwrap_or(false) {
                // Rewrites login items made before HIDDEN_FLAG existed.
                let _ = app.autolaunch().enable();
            }
            build_tray(app.handle())?;
            // Opened by hand: show the window. Started at login: stay in the menu bar.
            let at_login = std::env::args().any(|arg| arg == HIDDEN_FLAG);
            if !saved.is_complete() {
                let _ = show_window(app.handle(), "setup");
            } else if !at_login {
                show_main(app.handle());
            }
            tauri::async_runtime::spawn(renew_license(app.handle().clone()));
            if UPDATER.is_some() {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    loop {
                        tokio_sleep(Duration::from_secs(60)).await;
                        let _ = update(handle.clone()).await;
                        tokio_sleep(Duration::from_secs(6 * 3600)).await;
                    }
                });
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to start host app");

    app.run(|app, event| match event {
        // Closing every window keeps the app in the menu bar / tray.
        RunEvent::ExitRequested { code: None, api, .. } => api.prevent_exit(),
        RunEvent::Exit => app.state::<Host>().engine.shutdown(),
        // Opening the app again (Finder, Launchpad, Dock) brings its window back.
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show_main(app),
        _ => {}
    });
}
