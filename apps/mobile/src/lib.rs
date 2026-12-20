//! Phone companion. The library itself is served by the host engine; this app
//! remembers which host the phone is paired with, scans the pairing QR code and
//! opens the host's pages full screen.

/// Marks requests from the app so the host's pages can offer "switch host".
const USER_AGENT_TOKEN: &str = "VideoDownloaderApp/1";

fn encode(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_barcode_scanner::init());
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
                .background_color(tauri::window::Color(9, 9, 11, 255));
            #[cfg(desktop)]
            {
                window = window.title("VideoDownloader").inner_size(420.0, 820.0);
            }
            // Keep the platform's own user agent (sites check it) and append ours.
            let agent = if cfg!(target_os = "ios") {
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148"
            } else {
                "Mozilla/5.0 AppleWebKit/605.1.15 (KHTML, like Gecko)"
            };
            window = window.user_agent(&format!("{agent} {USER_AGENT_TOKEN}"));
            window.build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("failed to start app");
}
