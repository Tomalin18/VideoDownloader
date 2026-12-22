//! Platform-neutral host logic shared by the macOS and Windows host apps
//! (and later the mobile client): configuration, device authorization,
//! and remote-access detection.

pub mod config;
pub mod devices;
pub mod lan;
pub mod tailscale;

use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Error codes are stable identifiers; user-facing text lives in the locale files.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Error {
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Error {
    pub fn new(code: &str) -> Self {
        Self { code: code.into(), detail: None }
    }
    pub fn with(code: &str, detail: impl ToString) -> Self {
        Self { code: code.into(), detail: Some(detail.to_string()) }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.detail {
            Some(detail) => write!(f, "{}: {}", self.code, detail),
            None => f.write_str(&self.code),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// Runs a helper command, killing it after `limit` so a prompt can never hang the app.
pub(crate) fn run_with_timeout(command: &mut Command, limit: Duration) -> std::io::Result<Output> {
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let started = Instant::now();
    while child.try_wait()?.is_none() {
        if started.elapsed() > limit {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    child.wait_with_output()
}

/// Renders a QR code as an SVG string for pairing links.
pub fn qr_svg(text: &str) -> Result<String> {
    let code = qrcode::QrCode::new(text.as_bytes()).map_err(|e| Error::with("qr_failed", e))?;
    Ok(code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(240, 240)
        .quiet_zone(true)
        .build())
}
