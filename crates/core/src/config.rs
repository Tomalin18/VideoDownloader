use serde::{Deserialize, Serialize};
use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};

use crate::{Error, Result};

pub const DEFAULT_PORT: u16 = 8765;
const CONFIG_FILE: &str = "host.json";

/// Settings chosen in the host app. Nothing here is typed by the user by hand.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HostConfig {
    /// Folder that holds the video library (any folder or external disk).
    pub library: Option<PathBuf>,
    /// Local engine port, bound to 127.0.0.1 only.
    pub port: Option<u16>,
    /// HTTPS origin phones use, e.g. https://host.tailnet.ts.net:8443
    pub public_url: Option<String>,
}

impl HostConfig {
    pub fn is_complete(&self) -> bool {
        self.library.is_some() && self.public_url.is_some()
    }
}

/// Per-user state folder shared by the host app and the engine.
///
/// `VIDEO_STATE` overrides it. Debug builds use a separate folder so a development
/// host can never touch the queue of an installed service on the same machine.
pub fn state_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("VIDEO_STATE") {
        return PathBuf::from(path);
    }
    let base = dirs::data_dir().unwrap_or_else(std::env::temp_dir);
    base.join(if cfg!(debug_assertions) { "VideoDownloader-dev" } else { "VideoDownloader" })
}

pub fn ensure_state_dir(state: &Path) -> Result<()> {
    fs::create_dir_all(state).map_err(|e| Error::with("state_unwritable", e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(state, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

pub fn load(state: &Path) -> HostConfig {
    fs::read(state.join(CONFIG_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save(state: &Path, config: &HostConfig) -> Result<()> {
    ensure_state_dir(state)?;
    let bytes = serde_json::to_vec_pretty(config).map_err(|e| Error::with("config_invalid", e))?;
    let temporary = state.join(format!("{CONFIG_FILE}.tmp"));
    fs::write(&temporary, bytes).map_err(|e| Error::with("state_unwritable", e))?;
    fs::rename(&temporary, state.join(CONFIG_FILE)).map_err(|e| Error::with("state_unwritable", e))
}

/// Checks a library folder can be used; creates it when missing.
pub fn validate_library(path: &Path) -> Result<PathBuf> {
    fs::create_dir_all(path).map_err(|_| Error::new("library_unwritable"))?;
    let probe = path.join(".video-downloader-write-test");
    fs::write(&probe, b"ok").map_err(|_| Error::new("library_unwritable"))?;
    let _ = fs::remove_file(probe);
    path.canonicalize().map_err(|_| Error::new("library_unwritable"))
}

pub fn port_free(port: u16) -> bool {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok()
}

/// First free local port starting at the default, so a second install never collides.
pub fn pick_port() -> Result<u16> {
    (DEFAULT_PORT..DEFAULT_PORT + 50).find(|port| port_free(*port)).ok_or_else(|| Error::new("no_free_port"))
}
