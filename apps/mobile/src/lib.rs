//! Phone companion. The library itself is served by the host engine; this app
//! remembers which host the phone is paired with, scans the pairing QR code and
//! opens the host's pages full screen.

/// Marks requests from the app so the host's pages can offer "switch host".
const USER_AGENT_TOKEN: &str = "VideoDownloaderApp/1";

fn encode(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Start page address inside the app (custom scheme on iOS, http on Android).
fn local_page(query: &str) -> Option<tauri::Url> {
    let base = if cfg!(target_os = "android") { "http://tauri.localhost" } else { "tauri://localhost" };
    tauri::Url::parse(&format!("{base}/index.html?{query}")).ok()
}

/// Links into the app (the start page knows the host):
/// - `videodownloader://add?url=<video page>`: the host's add form with that page.
/// - `videodownloader://pair?link=<https://host/pair#…>`: pairing, from the host's page in a
///   phone browser (camera-app scans open the browser, not the app).
#[cfg_attr(not(mobile), allow(dead_code))]
fn open_link(window: &tauri::WebviewWindow, link: &tauri::Url) {
    if link.scheme() != "videodownloader" {
        return;
    }
    let (key, query) = match link.host_str() {
        Some("add") => ("url", "add"),
        Some("pair") => ("link", "link"),
        _ => return,
    };
    let Some((_, value)) = link.query_pairs().find(|(name, _)| name == key) else { return };
    // Pairing links are https only; the start page checks their exact form.
    let allowed = if query == "link" { value.starts_with("https://") } else { value.starts_with("https://") || value.starts_with("http://") };
    if !allowed {
        return;
    }
    if let Some(page) = local_page(&format!("{query}={}", encode(&value))) {
        let _ = window.navigate(page);
    }
}

/// `ShareBridge.swift` in the app target: shares a host and its device cookie with the
/// share extension. `main.mm` hands it over at launch (the Rust library is also linked on its own,
/// and release builds don't export Swift symbols, so neither linking nor `dlsym` works here).
#[cfg(target_os = "ios")]
static SHARE_REMEMBER: std::sync::OnceLock<extern "C" fn(*const std::os::raw::c_char)> = std::sync::OnceLock::new();

#[cfg(target_os = "ios")]
#[no_mangle]
pub extern "C" fn reelden_set_share_remember(remember: extern "C" fn(*const std::os::raw::c_char)) {
    let _ = SHARE_REMEMBER.set(remember);
}

/// Remembers each host page the app opens, so the share sheet can send to it directly.
fn remember_host(url: &tauri::Url) {
    if url.scheme() != "https" {
        return;
    }
    #[cfg(target_os = "ios")]
    if let (Some(remember), Ok(origin)) = (SHARE_REMEMBER.get(), std::ffi::CString::new(url.origin().ascii_serialization())) {
        // The Swift side copies the string before returning.
        remember(origin.as_ptr());
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_barcode_scanner::init()).plugin(tauri_plugin_deep_link::init());
    builder
        .setup(|app| {
            // Development builds can be handed a pairing link at launch (simulator tests):
            // `SIMCTL_CHILD_VIDEO_PAIR_LINK=<link> xcrun simctl launch …`
            let start = match std::env::var("VIDEO_PAIR_LINK") {
                Ok(link) if cfg!(debug_assertions) => format!("index.html?link={}", encode(&link)),
                _ => "index.html".to_string(),
            };
            let url = tauri::WebviewUrl::App(start.into());
            // Matches the dark pages so no light strip shows under the home indicator.
            let mut window = tauri::WebviewWindowBuilder::new(app, "main", url)
                .background_color(tauri::window::Color(9, 9, 11, 255))
                .on_navigation(|url| {
                    remember_host(url);
                    true
                });
            #[cfg(desktop)]
            {
                window = window.title("Reelden").inner_size(420.0, 820.0);
            }
            // Keep the platform's own user agent (sites check it) and append ours.
            let agent = if cfg!(target_os = "ios") {
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148"
            } else {
                "Mozilla/5.0 AppleWebKit/605.1.15 (KHTML, like Gecko)"
            };
            window = window.user_agent(&format!("{agent} {USER_AGENT_TOKEN}"));
            let window = window.build()?;
            #[cfg(mobile)]
            {
                use tauri_plugin_deep_link::DeepLinkExt;
                // videodownloader:// links (see open_link).
                let target = window.clone();
                app.deep_link().on_open_url(move |event| {
                    for url in event.urls() {
                        open_link(&target, &url);
                    }
                });
                if let Ok(Some(urls)) = app.deep_link().get_current() {
                    for url in urls {
                        open_link(&window, &url);
                    }
                }
            }
            let _ = &window;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("failed to start app");
}
