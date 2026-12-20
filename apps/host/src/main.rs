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
use video_core::config::{self, HostConfig};
use video_core::devices::{DeviceStore, Listing, Role};
use video_engine::supervisor::{Status, Supervisor};
use video_core::{tailscale, Error};

type CommandResult<T> = Result<T, Error>;

struct Host {
    state: PathBuf,
    config: Mutex<HostConfig>,
    engine: Supervisor,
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
        Ok(next)
    }

    fn store(&self) -> CommandResult<DeviceStore> {
        DeviceStore::open(&self.state)
    }

    fn public_url(&self) -> CommandResult<String> {
        self.config().public_url.ok_or_else(|| Error::new("public_url_invalid"))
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
}

#[tauri::command]
async fn host_state(host: State<'_, Host>) -> CommandResult<HostState> {
    Ok(HostState { config: host.config(), engine: host.engine.status(), tailscale: tailscale::state() })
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
        app.state::<Host>().engine.shutdown();
        app.exit(0);
    });
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let status = MenuItem::with_id(app, "status", label("engine.starting"), false, None::<&str>)?;
    let autostart = CheckMenuItem::with_id(
        app, "autostart", label("tray.autostart"), true,
        app.autolaunch().is_enabled().unwrap_or(false), None::<&str>,
    )?;
    let menu = Menu::with_items(app, &[
        &status,
        &PredefinedMenuItem::separator(app)?,
        &MenuItem::with_id(app, "open_web", label("tray.open_web"), true, None::<&str>)?,
        &MenuItem::with_id(app, "pair", label("tray.pair"), true, None::<&str>)?,
        &MenuItem::with_id(app, "devices", label("tray.devices"), true, None::<&str>)?,
        &MenuItem::with_id(app, "setup", label("tray.setup"), true, None::<&str>)?,
        &PredefinedMenuItem::separator(app)?,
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

fn main() {
    let state = config::state_dir();
    let _ = config::ensure_state_dir(&state);
    let saved = config::load(&state);

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            let _ = show_window(app, "setup");
        }))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, None))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            host_state, choose_library, enable_remote, create_invitation, device_listing,
            invitation_approved, decide_request, revoke_device, open_window, open_external, copy_text
        ])
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            // Optional browser-detection fallback shipped beside the app (or in this repository).
            let detector = [
                app.path().resource_dir().ok().map(|dir| dir.join("detect-video.py")),
                Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../detect-video.py")),
            ]
            .into_iter()
            .flatten()
            .find(|path| path.is_file());
            let engine = Supervisor::start(state.clone(), saved.clone(), detector);
            app.manage(Host { state, config: Mutex::new(saved.clone()), engine });
            build_tray(app.handle())?;
            if !saved.is_complete() {
                let _ = show_window(app.handle(), "setup");
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to start host app");

    app.run(|app, event| match event {
        // Closing every window keeps the app in the menu bar / tray.
        RunEvent::ExitRequested { code: None, api, .. } => api.prevent_exit(),
        RunEvent::Exit => app.state::<Host>().engine.shutdown(),
        _ => {}
    });
}
