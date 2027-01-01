//! Reelden engine: download queue, library and authenticated streaming.
//!
//! Runs inside the host app (macOS/Windows) or as the standalone `video-engine`
//! service. Data files are compatible with the original Python engine.

pub mod diagnostics;
pub mod download;
pub mod safelist;
pub mod files;
mod http;
pub mod lan;
mod login;
mod manage;
pub mod media;
mod net;
pub mod proxy;
mod ratelimit;
pub mod retry;
mod sync;
mod source;
pub mod push;
pub mod supervisor;
pub mod tools;
mod trim;

use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use download::{Control, Tools};
use files::Layout;
use media::Media;
use video_core::devices::DeviceStore;

pub const WORKERS: usize = 6;
/// New downloads wait while the library disk has less free space than this.
pub const MIN_FREE: u64 = 2_000_000_000;
/// Below this the page warns that space is running low.
pub const LOW_FREE: u64 = 10_000_000_000;
pub const LOCALE: &str = include_str!("../web/zh-TW.json");

#[derive(Debug, Clone)]
pub struct Settings {
    /// Any folder used directly as the library (host app). Overrides `volume`.
    pub library: Option<PathBuf>,
    /// Mounted disk holding `Videos/` (original Mac mini layout).
    pub volume: PathBuf,
    pub state: PathBuf,
    pub bind: IpAddr,
    pub port: u16,
    /// Addresses or CIDR ranges allowed without the HTTPS proxy.
    pub peers: Vec<String>,
    /// Accepted Host names; defaults to the bind address and localhost.
    pub hosts: Option<Vec<String>>,
    /// Primary HTTPS origin (invitations, HTTP → HTTPS redirects).
    pub public_url: Option<String>,
    /// Further HTTPS origins that reach the same engine, e.g. the relay and Tailscale.
    pub extra_origins: Vec<String>,
    /// Loopback address of the HTTPS proxy (e.g. Tailscale Serve).
    pub trusted_proxy: Option<IpAddr>,
    pub detector: Option<PathBuf>,
    /// Serve the library directly over TLS on the home network (PR-2c #49).
    pub lan: bool,
    /// Port for the LAN HTTPS listener when `lan` is on.
    pub lan_port: u16,
}

impl Settings {
    /// Reads the same environment variables as the original Python service.
    pub fn from_env() -> Result<Self, String> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let bind: IpAddr = var("VIDEO_BIND").unwrap_or_else(|| "127.0.0.1".into()).parse().map_err(|_| "VIDEO_BIND")?;
        Ok(Self {
            library: var("VIDEO_LIBRARY").map(PathBuf::from),
            volume: PathBuf::from(var("VIDEO_VOLUME").unwrap_or_else(|| "/Volumes/TomaSSD".into())),
            state: video_core::config::state_dir(),
            bind,
            port: var("VIDEO_PORT").unwrap_or_else(|| "8765".into()).parse().map_err(|_| "VIDEO_PORT")?,
            peers: var("VIDEO_PEERS").unwrap_or_else(|| "127.0.0.1".into()).split(',').map(|p| p.trim().to_string()).collect(),
            hosts: var("VIDEO_HOSTS").map(|h| h.split(',').map(|p| p.trim().to_string()).collect()),
            public_url: var("VIDEO_PUBLIC_URL"),
            extra_origins: var("VIDEO_EXTRA_ORIGINS").map(|o| o.split(',').map(|p| p.trim().to_string()).collect())
                .unwrap_or_default(),
            trusted_proxy: var("VIDEO_TRUSTED_PROXY").map(|p| p.parse()).transpose().map_err(|_| "VIDEO_TRUSTED_PROXY")?,
            detector: var("VIDEO_DETECTOR").map(PathBuf::from),
            lan: var("VIDEO_LAN").is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true")),
            lan_port: var("VIDEO_LAN_PORT").unwrap_or_else(|| "8443".into()).parse().map_err(|_| "VIDEO_LAN_PORT")?,
        })
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct LibraryEntry {
    title: String,
    file: String,
    folder: Option<String>,
}

#[derive(Default)]
struct Queue {
    processes: HashMap<String, Arc<Control>>,
    active: HashSet<String>,
    progress: HashMap<String, Value>,
    /// Jobs currently retrying after a transient failure: job id → `{done, total}`,
    /// surfaced to clients as "重試中 done/total". Cleared when the job settles.
    retry: HashMap<String, Value>,
}

pub(crate) struct Engine {
    transfers: http::transfers::Store,
    layout: Layout,
    locale: Value,
    public_url: Option<String>,
    /// Every accepted HTTPS origin; the first is `public_url`.
    origins: Vec<String>,
    /// Content-Security-Policy; pages may probe this host's other addresses.
    csp: String,
    hosts: Vec<String>,
    networks: Vec<net::Network>,
    trusted_proxy: Option<IpAddr>,
    tools: Tools,
    managed: tools::Manager,
    /// Base backoff before each retry of a transiently-failed download. Defaults
    /// to [`retry::BASE_DELAYS`]; shrunk by tests so the retry path runs fast.
    retry_delays: Vec<Duration>,
    /// One lock guards the job table and in-memory queue state together.
    db: Mutex<Connection>,
    queue: Mutex<Queue>,
    devices: Mutex<DeviceStore>,
    library: Vec<(String, LibraryEntry)>,
    media: Media,
    /// Cuts waiting, running or settled since start.
    trims: Mutex<trim::Store>,
    /// Files whose playback variants have been handled since start.
    prepared: Mutex<HashSet<String>>,
    stopping: AtomicBool,
    /// Web Push identity of this host.
    vapid: Option<push::Vapid>,
    /// One-time links moving a paired device to another address: nonce → (cookie, expiry).
    handoffs: Mutex<HashMap<String, (String, i64)>>,
    /// Per-client rate limiting for the unauthenticated pairing endpoints.
    pairing_limiter: Mutex<ratelimit::Limiter>,
    /// LAN-first direct access (PR-2c #49); present when `settings.lan` is on.
    lan: Option<LanState>,
}

/// LAN-first direct-access metadata a paired device reads over the authenticated
/// channel to pin and reach the host on the home network (design points b, c).
pub(crate) struct LanState {
    /// Stable `.local` name advertised to devices and covered by the certificate.
    name: String,
    /// Port the LAN HTTPS listener binds on each private interface.
    port: u16,
    /// SHA-256 fingerprint of the LAN certificate a phone pins.
    fingerprint: String,
}

/// A stable `reelden-<id>.local` name for this host, generated once and reused so
/// a phone's pinned origin stays valid across restarts.
fn lan_name(dir: &Path) -> String {
    let path = dir.join("name");
    if let Ok(name) = std::fs::read_to_string(&path) {
        let name = name.trim();
        if !name.is_empty() {
            return name.to_string();
        }
    }
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos()).unwrap_or(0) ^ u128::from(std::process::id());
    let name = format!("reelden-{:08x}.local", seed as u32);
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(&path, &name);
    name
}

/// A finished file that can be streamed.
pub(crate) struct Located {
    pub path: PathBuf,
    pub title: String,
    pub folder: String,
}

/// Categories and default folder of libraries made before categories could be changed.
const LEGACY_CATEGORIES: [&str; 2] = ["アニメ", "ビデオ"];
const LEGACY_UNFILED: &str = "未分類";

/// Categories in the order they were added, and the default folder.
pub(crate) fn load_taxonomy(db: &Connection) -> rusqlite::Result<files::Taxonomy> {
    let mut statement = db.prepare("SELECT name FROM categories ORDER BY rowid")?;
    let categories = statement.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    let unfiled = db.query_row("SELECT value FROM meta WHERE key='unfiled'", [], |r| r.get(0)).optional()?.unwrap_or_default();
    Ok(files::Taxonomy { categories, unfiled })
}

fn engine_error(code: &str) -> String {
    code.to_string()
}

/// Whether a job's stored kind means an audio-only download. Only the exact
/// 'audio' value qualifies, so legacy or unknown values stay normal videos.
fn wants_audio(kind: &str) -> bool {
    kind == "audio"
}

/// Creates the `jobs` table and brings it up to the current columns, idempotently.
/// `kind` is 'video' for a normal download or 'audio' for an audio-only one;
/// existing rows (and any job added by an older client) default to 'video'.
pub(crate) fn migrate_jobs(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS jobs (
            id TEXT PRIMARY KEY, url TEXT NOT NULL, title TEXT NOT NULL, host TEXT NOT NULL,
            status TEXT NOT NULL, error TEXT, files TEXT NOT NULL DEFAULT '[]'
         );",
    )?;
    let has_folder: bool = db.prepare("SELECT 1 FROM pragma_table_info('jobs') WHERE name='folder'")?.exists([])?;
    if !has_folder {
        db.execute_batch("ALTER TABLE jobs ADD COLUMN folder TEXT")?;
    }
    // File name chosen when the download was added (otherwise the video title).
    let has_name: bool = db.prepare("SELECT 1 FROM pragma_table_info('jobs') WHERE name='name'")?.exists([])?;
    if !has_name {
        db.execute_batch("ALTER TABLE jobs ADD COLUMN name TEXT")?;
    }
    // Audio-only ('audio') versus full video ('video'); default keeps old data as video.
    let has_kind: bool = db.prepare("SELECT 1 FROM pragma_table_info('jobs') WHERE name='kind'")?.exists([])?;
    if !has_kind {
        db.execute_batch("ALTER TABLE jobs ADD COLUMN kind TEXT NOT NULL DEFAULT 'video'")?;
    }
    // Masked, size-capped diagnostic log kept for a failed job and shown on demand.
    // Nullable and ignored by older engines, so the table stays backward compatible.
    let has_diagnostics: bool = db.prepare("SELECT 1 FROM pragma_table_info('jobs') WHERE name='diagnostics'")?.exists([])?;
    if !has_diagnostics {
        db.execute_batch("ALTER TABLE jobs ADD COLUMN diagnostics TEXT")?;
    }
    // Old diagnostic logs were written by engines whose masking the current allow-list
    // supersedes; we cannot prove any of them safe line-by-line (a context-lost plaintext
    // fragment has no key to detect). So on the first open that reaches the current
    // diagnostics schema version, clear *every* existing log body at once — keeping the
    // row and its status/time metadata — and record the version so it never re-runs.
    purge_old_diagnostics(db)?;
    Ok(())
}

/// Text left in place of a cleared old diagnostic log.
const CLEARED_DIAGNOSTICS: &str = "〔舊診斷內容已清除〕";

/// The diagnostics format/privacy version. Bumping it triggers a one-time bulk clear of
/// every stored log on the next open (see [`purge_old_diagnostics`]).
const DIAGNOSTICS_SCHEMA_VERSION: i64 = 1;

/// One-time, version-gated bulk clear of pre-existing diagnostic logs. On the first open
/// below the current version, every non-null `diagnostics` body is replaced with
/// [`CLEARED_DIAGNOSTICS`] (row and metadata kept), then `PRAGMA user_version` is set so
/// the clear never runs again — logs the current engine writes afterwards are untouched.
/// Idempotent by construction (the version gate). This removes the value from the logical
/// row; it does not claim to overwrite freed SQLite pages or the WAL.
///
/// The clear and the version bump run in **one transaction**: a crash between them cannot
/// leave the version advanced while plaintext rows survive (which would make the clear
/// never run again).
///
/// Upgrades are assumed to be **single-direction**: `user_version` only moves forward.
/// Running an *older* engine (one that predates a given version, and so writes that
/// version's plaintext) against a DB already stamped at or above it is unsupported — the
/// gate would skip the clear and that engine's logs would not be scrubbed. We do not guard
/// against downgrade-then-upgrade here; the privacy contract holds only for forward use of
/// the current or newer engine. (The render-time mask remains as a backstop regardless.)
fn purge_old_diagnostics(db: &Connection) -> rusqlite::Result<()> {
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version >= DIAGNOSTICS_SCHEMA_VERSION {
        return Ok(());
    }
    db.execute_batch("BEGIN IMMEDIATE")?;
    let result = (|| {
        db.execute(
            "UPDATE jobs SET diagnostics=?1 WHERE diagnostics IS NOT NULL",
            params![CLEARED_DIAGNOSTICS],
        )?;
        db.execute_batch(&format!("PRAGMA user_version = {DIAGNOSTICS_SCHEMA_VERSION}"))
    })();
    match result {
        Ok(()) => db.execute_batch("COMMIT"),
        Err(e) => {
            let _ = db.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

/// How many failed jobs' diagnostic logs to keep. Each log is capped at
/// [`diagnostics::MAX_LOG`] (64 KiB); this bounds the *number* of logs so the
/// SQLite file can't grow without limit when many downloads fail over time.
const DIAGNOSTICS_KEEP: i64 = 50;

/// Clears the `diagnostics` of all but the `keep` most recent failed jobs (by
/// rowid — effectively insertion order, the same recency the job list is sorted
/// by). The job rows and their status/error stay; only the heavy log text is
/// dropped from older failures.
fn prune_diagnostics(db: &Connection, keep: i64) {
    let _ = db.execute(
        "UPDATE jobs SET diagnostics=NULL WHERE diagnostics IS NOT NULL AND rowid NOT IN \
         (SELECT rowid FROM jobs WHERE diagnostics IS NOT NULL ORDER BY rowid DESC LIMIT ?1)",
        params![keep],
    );
}

impl Engine {
    fn open(settings: &Settings) -> Result<Self, String> {
        let locale: Value = serde_json::from_str(LOCALE).map_err(|_| engine_error("locale"))?;
        let layout = Layout::new(settings.library.clone(), settings.volume.clone(), Vec::new(), String::new());
        let public_url = settings.public_url.as_deref().map(video_core::devices::public_origin).transpose()
            .map_err(|_| engine_error("public_url_invalid"))?;
        if settings.trusted_proxy.is_some_and(|ip| !ip.is_loopback()) {
            return Err(engine_error("trusted_proxy_not_loopback"));
        }
        let bind = settings.bind.to_string();
        let mut hosts = settings.hosts.clone().unwrap_or_else(|| {
            vec![bind.clone(), if settings.bind.is_loopback() { "localhost".into() } else { bind.clone() }]
        });
        let mut origins: Vec<String> = public_url.iter().cloned().collect();
        for extra in &settings.extra_origins {
            let origin = video_core::devices::public_origin(extra).map_err(|_| engine_error("public_url_invalid"))?;
            if !origins.contains(&origin) {
                origins.push(origin);
            }
        }
        for origin in &origins {
            hosts.push(net::host_name(origin.trim_start_matches("https://")).to_string());
        }
        let mut networks: Vec<net::Network> = settings.peers.iter().filter_map(|p| net::Network::parse(p)).collect();
        networks.extend(net::Network::parse(&bind));

        video_core::config::ensure_state_dir(&settings.state).map_err(|e| e.code)?;
        let devices = DeviceStore::open(&settings.state).map_err(|e| e.code)?;
        // LAN-first direct TLS (PR-2c #49): a host-local self-signed identity and
        // the private addresses a paired phone reaches it on. Enabling it adds the
        // LAN name/addresses to the Host and Origin allowlists and trusts the
        // loopback reverse proxy that terminates LAN TLS — it never weakens the
        // `admit` checks, which still require a device token and a matching Origin.
        let mut trusted_proxy = settings.trusted_proxy;
        let lan = if settings.lan {
            let dir = settings.state.join("lan");
            let name = lan_name(&dir);
            let addresses = video_core::lan::private_interfaces();
            let identity = lan::load_or_generate(&dir, &addresses, &name).map_err(|_| engine_error("lan_identity"))?;
            let port = settings.lan_port;
            hosts.push(name.clone());
            origins.push(format!("https://{name}:{port}"));
            for ip in &addresses {
                hosts.push(ip.to_string());
                origins.push(format!("https://{}", lan::authority(*ip, port)));
            }
            if trusted_proxy.is_none() {
                trusted_proxy = Some(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
            }
            Some(LanState { name, port, fingerprint: identity.fingerprint })
        } else {
            None
        };
        let library: Vec<(String, LibraryEntry)> = std::fs::read(settings.state.join("library.json")).ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Map<String, Value>>(&bytes).ok())
            .map(|map| map.into_iter().filter_map(|(k, v)| serde_json::from_value(v).ok().map(|e| (k, e))).collect())
            .unwrap_or_default();
        let db = Connection::open(settings.state.join("downloads.sqlite3")).map_err(|_| engine_error("state_unwritable"))?;
        db.busy_timeout(Duration::from_secs(10)).map_err(|_| engine_error("state_unwritable"))?;
        let setup = || -> rusqlite::Result<()> {
            migrate_jobs(&db)?;
            let existing: bool = db.prepare("SELECT 1 FROM sqlite_master WHERE name='folders'")?.exists([])?;
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS folders (name TEXT PRIMARY KEY COLLATE NOCASE);
                 CREATE TABLE IF NOT EXISTS categories (name TEXT PRIMARY KEY COLLATE NOCASE);
                 CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
            )?;
            http::feeds::setup(&db)?;
            let unfiled: Option<String> = db.query_row("SELECT value FROM meta WHERE key='unfiled'", [], |r| r.get(0)).optional()?;
            if unfiled.is_none() {
                // Libraries from before custom categories keep their original ones.
                let legacy = existing || layout.videos.join(LEGACY_CATEGORIES[1]).is_dir();
                let names: Vec<String> = if legacy {
                    LEGACY_CATEGORIES.iter().map(|c| c.to_string()).collect()
                } else {
                    ["anime", "video"].iter().filter_map(|key| locale["categories"][key].as_str().map(str::to_string)).collect()
                };
                for name in &names {
                    db.execute("INSERT OR IGNORE INTO categories(name) VALUES(?1)", params![name])?;
                }
                let folder = if legacy { LEGACY_UNFILED.to_string() } else { locale["unfiled"].as_str().unwrap_or("").to_string() };
                let unfiled = format!("{}/{folder}", names.last().map(String::as_str).unwrap_or(""));
                db.execute("INSERT INTO meta(key,value) VALUES('unfiled',?1)", params![unfiled])?;
            }
            // Where each file was left off, shared by all devices ("continue watching").
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS progress (
                    job_id TEXT NOT NULL, position INTEGER NOT NULL, seconds REAL NOT NULL,
                    duration REAL NOT NULL, updated_at INTEGER NOT NULL, PRIMARY KEY(job_id, position)
                 );
                 CREATE TABLE IF NOT EXISTS push (
                    endpoint TEXT PRIMARY KEY, device_id TEXT NOT NULL, p256dh TEXT NOT NULL,
                    auth TEXT NOT NULL, created_at INTEGER NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS playback (
                    job_id TEXT NOT NULL, position INTEGER NOT NULL, variant TEXT, startup_ms INTEGER,
                    stalls INTEGER NOT NULL, stall_ms INTEGER NOT NULL, network TEXT, created_at INTEGER NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS device_progress (
                    job_id TEXT NOT NULL, position INTEGER NOT NULL, device_id TEXT NOT NULL,
                    seconds REAL NOT NULL, duration REAL NOT NULL, updated_at INTEGER NOT NULL,
                    PRIMARY KEY(job_id, position, device_id)
                 );
                 CREATE TABLE IF NOT EXISTS chapters (
                    job_id TEXT NOT NULL, position INTEGER NOT NULL, idx INTEGER NOT NULL,
                    start_seconds REAL NOT NULL, end_seconds REAL NOT NULL,
                    title TEXT NOT NULL DEFAULT '', kind TEXT NOT NULL,
                    PRIMARY KEY(job_id, position, idx)
                 );
                 CREATE TABLE IF NOT EXISTS chapter_scans (
                    job_id TEXT NOT NULL, position INTEGER NOT NULL, scanned_at INTEGER NOT NULL,
                    PRIMARY KEY(job_id, position)
                 );
                 CREATE TABLE IF NOT EXISTS bookmarks (
                    id TEXT PRIMARY KEY, job_id TEXT NOT NULL, position INTEGER NOT NULL,
                    seconds REAL NOT NULL, note TEXT NOT NULL DEFAULT '',
                    created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
                 );",
            )?;
            // One-time copy of the shared "continue watching" positions into the new
            // per-device table (as a legacy device id of ""), so existing resume points
            // survive the switch to per-device progress. Guarded by a meta marker so it
            // runs once; deliberately NOT tied to PRAGMA user_version (that is owned by
            // the diagnostics purge), keeping the two migrations independent.
            let migrated: bool = db.prepare("SELECT 1 FROM meta WHERE key='progress_migrated'")?.exists([])?;
            if !migrated {
                db.execute(
                    "INSERT OR IGNORE INTO device_progress(job_id,position,device_id,seconds,duration,updated_at) \
                     SELECT job_id,position,'',seconds,duration,updated_at FROM progress",
                    [],
                )?;
                db.execute("INSERT OR IGNORE INTO meta(key,value) VALUES('progress_migrated','1')", [])?;
            }
            let taxonomy = load_taxonomy(&db)?;
            let unfiled = taxonomy.unfiled.clone();
            layout.set_taxonomy(taxonomy);
            db.execute("INSERT OR IGNORE INTO folders(name) VALUES(?1)", params![unfiled])?;
            for (_, entry) in &library {
                db.execute("INSERT OR IGNORE INTO folders(name) VALUES(?1)", params![entry.folder.as_deref().unwrap_or(&unfiled)])?;
            }
            // Recover from an unclean stop.
            db.execute_batch(
                "UPDATE jobs SET status='failed', error='interrupted' WHERE status='running';
                 UPDATE jobs SET status='canceled' WHERE status='canceling';
                 UPDATE jobs SET status='queued' WHERE status='saving';",
            )
        };
        setup().map_err(|_| engine_error("state_unwritable"))?;
        let library = adopt_library(&db, &settings.state, library);
        login::clean(&settings.state);
        let tools = Tools::detect(settings.detector.clone(), Some(&settings.state));
        let media = Media::searching(tools.path.clone(), &settings.state);
        let managed = tools::Manager::new(&settings.state, tools.path.clone());
        Ok(Self {
            transfers: http::transfers::Store::open(&settings.state).map_err(|_| engine_error("state_unwritable"))?,
            media,
            trims: Mutex::default(),
            prepared: Mutex::new(HashSet::new()),
            layout,
            locale,
            public_url,
            csp: format!("default-src 'self'; connect-src 'self' {}; frame-ancestors 'none'; form-action 'self'; \
                base-uri 'none'; img-src 'self' data:; object-src 'none'", origins.join(" ")),
            origins,
            hosts,
            networks,
            trusted_proxy,
            tools,
            managed,
            retry_delays: retry::BASE_DELAYS.to_vec(),
            db: Mutex::new(db),
            queue: Mutex::new(Queue::default()),
            devices: Mutex::new(devices),
            library,
            stopping: AtomicBool::new(false),
            handoffs: Mutex::new(HashMap::new()),
            pairing_limiter: Mutex::new(ratelimit::Limiter::pairing()),
            vapid: push::Vapid::open(&settings.state),
            lan,
        })
    }

    fn unfiled(&self) -> String {
        self.layout.unfiled()
    }

    /// Whether the owner has turned on labelling known in-video segments as
    /// skippable chapters (stored in `meta`; off by default). Read before each
    /// download to decide whether the fixed marking flags are passed to yt-dlp.
    pub(crate) fn sponsorblock_enabled(&self) -> bool {
        self.db
            .lock()
            .unwrap()
            .query_row("SELECT value FROM meta WHERE key='sponsorblock'", [], |r| r.get::<_, String>(0))
            .optional()
            .ok()
            .flatten()
            .as_deref()
            == Some("1")
    }

    /// Plain-language failure text for a stored error code, from the bundled
    /// locale. Clients prefer this; older clients fall back to the raw `error`
    /// code, and this returns `None` for a code the locale does not cover.
    pub(crate) fn reason_text(&self, code: &str) -> Option<String> {
        self.locale.get(code).and_then(Value::as_str).map(str::to_string)
    }

    /// Finds a finished file (or a legacy library entry) inside the library.
    fn locate(&self, job_id: &str, position: usize) -> Option<Located> {
        if !self.layout.disk_ready() {
            return None;
        }
        if let Some((_, entry)) = self.library.iter().find(|(key, _)| key == job_id) {
            let path = self.layout.archived_file(&entry.file).filter(|_| position == 0)?;
            let folder = entry.folder.clone().unwrap_or_else(|| self.unfiled().to_string());
            return Some(Located { path, title: entry.title.clone(), folder });
        }
        let (title, files, folder): (String, String, Option<String>) = {
            let db = self.db.lock().unwrap();
            db.query_row("SELECT title,files,folder FROM jobs WHERE id=?1 AND status='done'", params![job_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()
            .ok()
            .flatten()?
        };
        let files: Vec<String> = serde_json::from_str(&files).unwrap_or_default();
        let name = files.get(position)?;
        let directory = match &folder {
            Some(folder) => self.layout.safe_folder(folder)?,
            None => self.layout.root.join(job_id),
        };
        let directory = directory.canonicalize().ok()?;
        let path = directory.join(name).canonicalize().ok()?;
        (path.parent() == Some(directory.as_path()) && path.is_file())
            .then(|| Located { path, title, folder: folder.unwrap_or_else(|| self.unfiled().to_string()) })
    }

    /// Every finished file as (job id, position, title, folder), newest first.
    fn finished(&self) -> Vec<(String, usize, String, String)> {
        let mut items = Vec::new();
        {
            let db = self.db.lock().unwrap();
            let mut statement = db.prepare("SELECT id,title,files,folder FROM jobs WHERE status='done' ORDER BY rowid DESC").unwrap();
            let rows = statement.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<String>>(3)?))
            });
            for (id, title, files, folder) in rows.into_iter().flatten().flatten() {
                let count = serde_json::from_str::<Vec<String>>(&files).map(|f| f.len()).unwrap_or(0);
                let folder = folder.unwrap_or_else(|| self.unfiled().to_string());
                items.extend((0..count).map(|position| (id.clone(), position, title.clone(), folder.clone())));
            }
        }
        for (key, entry) in &self.library {
            items.push((key.clone(), 0, entry.title.clone(), entry.folder.clone().unwrap_or_else(|| self.unfiled().to_string())));
        }
        items
    }

    /// Prepares phone-friendly and data-saving versions, one file at a time.
    fn transcoder(self: &Arc<Self>) {
        while !self.stopping.load(Ordering::SeqCst) {
            if self.media.available() {
                for (job_id, position, _, _) in self.finished() {
                    if self.stopping.load(Ordering::SeqCst) {
                        break;
                    }
                    let Some(found) = self.locate(&job_id, position) else { continue };
                    let Some(key) = Media::key(&found.path) else { continue };
                    if self.prepared.lock().unwrap().contains(&key) {
                        continue;
                    }
                    if let Some(probe) = self.media.probe(&found.path) {
                        let ready = self.media.ready(&found.path);
                        for variant in self.media.wanted(&probe) {
                            if self.stopping.load(Ordering::SeqCst) {
                                break;
                            }
                            if !ready.contains(&variant) {
                                self.media.transcode(&found.path, variant);
                            }
                        }
                    }
                    if !self.stopping.load(Ordering::SeqCst) {
                        self.scan_chapters(&job_id, position, &found.path);
                        self.prepared.lock().unwrap().insert(key);
                    }
                }
            }
            for _ in 0..50 {
                if self.stopping.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    /// Reads a finished file's chapters once and stores them. The scan is gated by
    /// a per-file row in `chapter_scans` (written even when a file has no chapters),
    /// so it runs at most once per file and never blocks the loop by re-probing.
    /// ffprobe runs without the database lock held.
    fn scan_chapters(&self, job_id: &str, position: usize, path: &Path) {
        {
            let db = self.db.lock().unwrap();
            let done = db
                .prepare("SELECT 1 FROM chapter_scans WHERE job_id=?1 AND position=?2")
                .and_then(|mut s| s.exists(params![job_id, position as i64]))
                .unwrap_or(false);
            if done {
                return;
            }
        }
        let chapters = self.media.chapters(path);
        let db = self.db.lock().unwrap();
        let _ = (|| -> rusqlite::Result<()> {
            db.execute_batch("BEGIN IMMEDIATE")?;
            for (idx, c) in chapters.iter().enumerate() {
                db.execute(
                    "INSERT OR REPLACE INTO chapters(job_id,position,idx,start_seconds,end_seconds,title,kind) \
                     VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    params![job_id, position as i64, idx as i64, c.start, c.end, c.title, c.kind],
                )?;
            }
            db.execute(
                "INSERT OR REPLACE INTO chapter_scans(job_id,position,scanned_at) VALUES(?1,?2,?3)",
                params![job_id, position as i64, video_core::devices::now()],
            )?;
            db.execute_batch("COMMIT")
        })()
        .map_err(|e| {
            let _ = db.execute_batch("ROLLBACK");
            e
        });
    }

    fn status(&self, db: &Connection, job_id: &str) -> Option<String> {
        db.query_row("SELECT status FROM jobs WHERE id=?1", params![job_id], |r| r.get(0)).optional().ok().flatten()
    }

    /// Free/total bytes of the library disk.
    fn space(&self) -> Option<(u64, u64)> {
        files::space(&self.layout.root)
    }

    fn worker(self: &Arc<Self>) {
        while !self.stopping.load(Ordering::SeqCst) {
            // Keep jobs queued instead of failing them when the disk is nearly full.
            if self.space().is_some_and(|(free, _)| free < MIN_FREE) {
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
            let job = {
                let db = self.db.lock().unwrap();
                let job: Option<(String, String, Option<String>, Option<String>, String)> = db
                    .query_row("SELECT id,url,folder,name,kind FROM jobs WHERE status='queued' ORDER BY rowid LIMIT 1", [], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                    })
                    .optional()
                    .ok()
                    .flatten();
                if let Some((id, ..)) = &job {
                    let _ = db.execute("UPDATE jobs SET status='running' WHERE id=?1", params![id]);
                    self.queue.lock().unwrap().active.insert(id.clone());
                }
                job
            };
            match job {
                Some((id, url, folder, name, kind)) => self.run(&id, &url, folder, name, wants_audio(&kind)),
                None => std::thread::sleep(Duration::from_millis(500)),
            }
        }
    }

    fn run(self: &Arc<Self>, job_id: &str, url: &str, folder: Option<String>, name: Option<String>, audio: bool) {
        let directory = self.layout.root.join(job_id);
        let folder = folder.unwrap_or_else(|| self.unfiled().to_string());
        let mut reason = "download_failed";
        let mut published: Option<Vec<String>> = None;
        let mut final_files: Vec<String> = Vec::new();
        let total_retries = self.retry_delays.len();
        let mut diag = diagnostics::Diagnostics::new();
        diag.header(job_id, audio);
        'attempt: {
            if !net::parse_url(url).is_ok_and(|address| net::public_host(&address)) {
                reason = "invalid";
                break 'attempt;
            }
            let control = Arc::new(Control::default());
            {
                let db = self.db.lock().unwrap();
                if self.status(&db, job_id).as_deref() != Some("running") || self.stopping.load(Ordering::SeqCst) {
                    break 'attempt;
                }
                if !self.layout.disk_ready() {
                    reason = "disk";
                    break 'attempt;
                }
                self.queue.lock().unwrap().processes.insert(job_id.to_string(), control.clone());
            }
            let resolved_dir = files::resolve(&directory);

            // One download attempt. The directory is reused across retries so
            // yt-dlp resumes its partial fragments; files are recollected each
            // time, so a retry never publishes or counts a file twice.
            let attempt = |n: u32| -> retry::Step<&'static str> {
                {
                    let db = self.db.lock().unwrap();
                    if self.status(&db, job_id).as_deref() != Some("running") || self.stopping.load(Ordering::SeqCst) {
                        return retry::Step::Fatal("interrupted");
                    }
                    if !self.layout.disk_ready() {
                        reason = "disk";
                        return retry::Step::Fatal("disk");
                    }
                }
                // A fresh attempt is actively downloading again: drop the retry badge
                // and the previous attempt's progress, so the UI doesn't keep showing a
                // stale percentage until this attempt reports its own first progress.
                {
                    let mut queue = self.queue.lock().unwrap();
                    queue.retry.remove(job_id);
                    queue.progress.remove(job_id);
                }
                diag.blank();
                diag.attempt(n, total_retries as u32 + 1);
                // Two separate buffers, with different lifetimes and audiences:
                //
                // * `classify_buf` holds the RAW error text, in memory only, bounded, and
                //   is **never stored**. Classification/retry run on it, so a bare
                //   "timed out" (which has no allow-listed canonical form and is therefore
                //   not stored) still decides a retry correctly.
                // * `stored` holds only `SafeMessage`s — canonical, secret-free strings
                //   built from fixed text and validated codes (see `safelist::safe_line`).
                //   This is the only thing that reaches the database, so a credential in a
                //   variable slot cannot be persisted.
                //
                // An error-shaped line with no canonical form is counted as `withheld`.
                let mut classify_buf = diagnostics::ErrorLog::new(12);
                let mut stored = diagnostics::MessageLog::new();
                let mut withheld: usize = 0;
                let mut files: Vec<String> = Vec::new();
                let mut duration = None;
                let sponsorblock = self.sponsorblock_enabled();
                let proxy_policy = std::sync::Arc::new(proxy::Policy::production());
                let success = download::download(&self.tools, url, name.as_deref(), &directory, audio, sponsorblock, proxy_policy, &control, &mut diag, &mut |line| {
                    if let Some(raw) = line.strip_prefix("SOURCE_DURATION ") {
                        duration = raw.parse::<f64>().ok().filter(|d| d.is_finite() && *d > 0.0);
                    } else if let Some(current) = read_progress(line) {
                        self.queue.lock().unwrap().progress.insert(job_id.to_string(), current);
                    } else if let Some(path) = line.strip_prefix("已下載：") {
                        let path = Path::new(path);
                        if files::resolve(path).parent() == Some(resolved_dir.as_path()) && path.is_file() {
                            files.extend(path.file_name().and_then(|n| n.to_str()).map(str::to_string));
                        }
                    } else {
                        let is_error = line.contains("Playwright")
                            || line.contains("加密媒體")
                            || line.starts_with("瀏覽器無法開啟")
                            || line.to_ascii_lowercase().contains("error:");
                        let safe = safelist::safe_line(line);
                        if is_error || safe.is_some() || diagnostics::retryable_hint(line) {
                            // Raw, in-memory, bounded — for classification only, never stored.
                            classify_buf.push(line.chars().take(500).collect());
                        }
                        if let Some(msg) = safe {
                            stored.push(&msg);
                        } else if is_error {
                            // An error-shaped line we cannot canonicalise: count only.
                            withheld += 1;
                        }
                    }
                });
                if success && !files.is_empty() {
                    let expected = if files.len() == 1 { duration } else { None };
                    for file in &mut files {
                        let probe = self.media.probe(&directory.join(&*file));
                        // Instagram may supply separate DASH tracks, including audio
                        // served as MP4. Never publish an unverified video result.
                        let require_video = !audio && source::instagram(url);
                        let damaged = probe.as_ref().is_some_and(|p| p.incomplete(expected, audio))
                            || (require_video && !probe.as_ref().is_some_and(|p| p.has_video && p.height.unwrap_or(0) > 0));
                        if damaged {
                            reason = "incomplete_media";
                            diag.fixed("  影音長度不符");
                            // Never reuse a known truncated output as a completed download.
                            let _ = std::fs::remove_file(directory.join(&*file));
                            return retry::Step::Retry(reason);
                        }
                        let stop = || control.canceled() || self.stopping.load(Ordering::SeqCst);
                        // Spliced streams look fine in the header but break iPhone playback.
                        // Keep the original if it cannot be unified; it still plays elsewhere.
                        if let Some(original) = probe.as_ref().filter(|p| !audio && p.has_video && p.web_friendly) {
                            let path = directory.join(&*file);
                            if self.media.mixed_h264(&path, stop) {
                                diag.fixed("  Stage: compatible MP4");
                                if let Some(converted) = self.media.unify_mp4(&path, original, stop) {
                                    if converted != *file { let _ = std::fs::remove_file(&path); }
                                    *file = converted;
                                }
                            }
                        }
                        if let Some(original) = probe.filter(|p| require_video && !p.web_friendly) {
                            diag.fixed("  Stage: compatible MP4");
                            let Some(converted) = self.media.prepare_mp4(&directory.join(&*file), &original,
                                || control.canceled() || self.stopping.load(Ordering::SeqCst)) else {
                                reason = "incomplete_media";
                                return retry::Step::Fatal(reason);
                            };
                            *file = converted;
                        }
                    }
                    final_files = files;
                    return retry::Step::Done;
                }
                let failure = diagnostics::classify(&classify_buf.lines());
                reason = failure.code;
                diag.classification(failure.code, failure.retryable);
                diag.messages(&stored);
                // Lines not kept: error-shaped lines with no canonical form, plus
                // recognised messages dropped by the bounded store (a flood of identical
                // lines). Both are "not saved", counted together.
                diag.withheld(withheld + stored.dropped());
                if failure.retryable {
                    // Keep the badge visible through the backoff and the next attempt.
                    self.queue.lock().unwrap().retry.insert(job_id.to_string(), json!({ "done": n, "total": total_retries }));
                    retry::Step::Retry(failure.code)
                } else {
                    retry::Step::Fatal(failure.code)
                }
            };

            // Interruptible backoff: a cancel or shutdown ends the wait at once.
            let sleep = |dur: Duration| -> bool {
                let deadline = std::time::Instant::now() + dur;
                while std::time::Instant::now() < deadline {
                    if control.canceled() || self.stopping.load(Ordering::SeqCst) {
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                true
            };
            let delays: Vec<Duration> = (1..=total_retries as u32).map(|n| retry::schedule(n, &self.retry_delays)).collect();
            let outcome = retry::run(&delays, sleep, attempt);
            self.queue.lock().unwrap().retry.remove(job_id);
            if outcome.failure.is_some() {
                break 'attempt;
            }
            {
                let db = self.db.lock().unwrap();
                if self.status(&db, job_id).as_deref() != Some("running") || self.stopping.load(Ordering::SeqCst) {
                    break 'attempt;
                }
                if !self.layout.disk_ready() {
                    reason = "disk";
                    break 'attempt;
                }
                let _ = db.execute("UPDATE jobs SET status='saving' WHERE id=?1", params![job_id]);
            }
            published = files::publish_files(&self.layout, &directory, &final_files, &folder, url).ok();
        }
        // Probe tool versions for the failure header *before* taking the locks.
        // tool_version is bounded (5s) and cached, but running it under the DB and
        // queue locks still means a slow --version would stall every other job; off
        // the lock it cannot. Only a non-published job can fail, so skip the probe
        // on a successful download.
        let version_entries: Vec<(&'static str, String)> = if published.is_none() {
            let mut entries = Vec::new();
            if let Some(path) = self.tools.ytdlp() {
                if let Some(v) = download::tool_version(&path) {
                    entries.push(("yt-dlp：", v));
                }
            }
            if let Some((_, v)) = self.tools.find("ffmpeg").and_then(|p| download::tool_version(&p).map(|v| (p, v))) {
                entries.push(("ffmpeg：", v));
            }
            entries
        } else {
            Vec::new()
        };
        let notice: Option<bool>;
        {
            let db = self.db.lock().unwrap();
            let mut queue = self.queue.lock().unwrap();
            queue.processes.remove(job_id);
            queue.progress.remove(job_id);
            queue.retry.remove(job_id);
            let status = self.status(&db, job_id).unwrap_or_default();
            notice = if published.is_some() {
                Some(true)
            } else if matches!(status.as_str(), "canceling" | "canceled" | "removing") || self.stopping.load(Ordering::SeqCst) {
                None
            } else {
                Some(false)
            };
            let _ = if let Some(names) = &published {
                let title = Path::new(&names[0]).file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let title = title.rsplit_once(" [").map_or(title, |(head, _)| head);
                db.execute(
                    "UPDATE jobs SET status='done', title=?1, files=?2, folder=?3, error=NULL, diagnostics=NULL WHERE id=?4",
                    params![title, serde_json::to_string(names).unwrap_or_default(), folder, job_id],
                )
            } else if status == "canceling" || status == "canceled" {
                db.execute("UPDATE jobs SET status='canceled', error=NULL, diagnostics=NULL WHERE id=?1", params![job_id])
            } else if status == "removing" {
                Ok(0)
            } else if self.stopping.load(Ordering::SeqCst) {
                db.execute("UPDATE jobs SET status='queued', error=NULL WHERE id=?1", params![job_id])
            } else {
                // Record the diagnostic log with the failure, with the tool
                // versions probed off-lock above on top (each reduced to its numeric
                // grammar by `diag.versions`).
                if !version_entries.is_empty() {
                    diag.versions(&version_entries);
                }
                let wrote = db.execute(
                    "UPDATE jobs SET status='failed', error=?1, diagnostics=?2 WHERE id=?3",
                    params![reason, diag.render(), job_id],
                );
                // Bound the number of stored logs so repeated failures over time
                // don't grow the database without limit.
                prune_diagnostics(&db, DIAGNOSTICS_KEEP);
                wrote
            };
            queue.active.remove(job_id);
        }
        if let Some(done) = notice {
            let engine = self.clone();
            let job_id = job_id.to_string();
            let _ = std::thread::Builder::new().name("video-push".into()).spawn(move || engine.notify(&job_id, done));
        }
        if published.is_some() {
            // The published files are already in the library. Clear the whole
            // per-job temp dir, not just the published names: earlier attempts can
            // leave a `.part` or a differently-named fragment behind, and removing
            // only the final files would strand them under the library root. A
            // failure is logged, not silently swallowed.
            match std::fs::remove_dir_all(&directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                // Mask the message: the temp path carries the home-directory user
                // name, and the I/O error can echo a path too.
                Err(error) => eprintln!(
                    "warning: {}",
                    diagnostics::mask(&format!("無法清除工作目錄 {}：{error}", directory.display()))
                ),
            }
        }
    }

    /// Tells every subscribed device that a download finished or failed.
    fn notify(&self, job_id: &str, done: bool) {
        let Some(vapid) = &self.vapid else { return };
        let (title, subscriptions) = {
            let db = self.db.lock().unwrap();
            let title: String = db.query_row("SELECT COALESCE(title, url) FROM jobs WHERE id=?1", params![job_id], |r| r.get(0))
                .unwrap_or_default();
            let mut statement = match db.prepare("SELECT endpoint, device_id, p256dh, auth FROM push") {
                Ok(statement) => statement,
                Err(_) => return,
            };
            let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))
                .map(|rows| rows.flatten().collect::<Vec<_>>()).unwrap_or_default();
            (title, rows)
        };
        let key = if done { "push_done" } else { "push_failed" };
        let payload = serde_json::json!({
            "title": self.locale[key].as_str().unwrap_or(""),
            "body": title,
            "url": if done { format!("/watch/{job_id}/0") } else { "/".to_string() },
            "tag": job_id,
        }).to_string();
        let subject = self.public_url.clone().unwrap_or_else(|| "https://localhost".into());
        for (endpoint, device, p256dh, auth) in subscriptions {
            let active = self.devices.lock().unwrap().active(&device);
            let gone = !active || matches!(push::send(vapid, &subject, &endpoint, &p256dh, &auth, payload.as_bytes(), video_core::devices::now()),
                push::Sent::Gone);
            if gone {
                let _ = self.db.lock().unwrap().execute("DELETE FROM push WHERE endpoint=?1", params![endpoint]);
            }
        }
    }

    /// Deletes temporary folders of removed jobs once their download has stopped.
    fn remover(self: &Arc<Self>) {
        while !self.stopping.load(Ordering::SeqCst) {
            let pending: Vec<String> = {
                let db = self.db.lock().unwrap();
                let active = self.queue.lock().unwrap().active.clone();
                let mut statement = db.prepare("SELECT id FROM jobs WHERE status='removing'").unwrap();
                let rows = statement.query_map([], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect::<Vec<_>>());
                rows.unwrap_or_default().into_iter()
                    .filter(|id| !active.contains(id) && video_core::devices::is_hex(id, 32))
                    .collect()
            };
            for job_id in pending {
                if !self.layout.disk_ready() {
                    break;
                }
                match std::fs::remove_dir_all(self.layout.root.join(&job_id)) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => continue,
                }
                let db = self.db.lock().unwrap();
                let _ = db.execute("DELETE FROM jobs WHERE id=?1 AND status='removing'", params![job_id]);
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    }

    /// Stops downloads (keeping fragments) and puts them back in the queue.
    fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        let running: Vec<Arc<Control>> = self.queue.lock().unwrap().processes.values().cloned().collect();
        let stoppers: Vec<_> = running.into_iter().map(|control| std::thread::spawn(move || control.cancel())).collect();
        stoppers.into_iter().for_each(|s| { let _ = s.join(); });
        let db = self.db.lock().unwrap();
        let _ = db.execute("UPDATE jobs SET status='queued', error=NULL WHERE status='running'", []);
    }
}

/// Moves entries of the old library list into the job table so they can be renamed, moved and deleted
/// like any download. Entries that don't sit directly in their folder stay read-only.
fn adopt_library(db: &Connection, state: &Path, library: Vec<(String, LibraryEntry)>) -> Vec<(String, LibraryEntry)> {
    if library.is_empty() {
        return library;
    }
    let mut kept = Vec::new();
    let mut adopted = 0;
    for (index, (key, entry)) in library.into_iter().enumerate() {
        let name = entry.file.rsplit('/').next().unwrap_or("").to_string();
        let direct = entry.folder.as_ref().is_some_and(|folder| entry.file == format!("{folder}/{name}"));
        // Negative row ids keep these listed after every real download, as before.
        let inserted = direct && db.execute(
            "INSERT OR IGNORE INTO jobs(rowid,id,url,title,host,status,files,folder) VALUES(?1,?2,'',?3,'','done',?4,?5)",
            params![-(index as i64) - 1, key, entry.title, serde_json::to_string(&[&name]).unwrap_or_default(), entry.folder],
        ).is_ok();
        if inserted {
            adopted += 1;
        } else {
            kept.push((key, entry));
        }
    }
    if adopted > 0 {
        let path = state.join("library.json");
        let _ = std::fs::copy(&path, state.join("library.json.adopted"));
        let remaining: serde_json::Map<String, Value> = kept.iter()
            .filter_map(|(key, entry)| serde_json::to_value(entry).ok().map(|v| (key.clone(), v)))
            .collect();
        if let Ok(bytes) = serde_json::to_vec_pretty(&remaining) {
            let _ = std::fs::write(&path, bytes);
        }
    }
    kept
}

fn read_progress(line: &str) -> Option<Value> {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| {
        Regex::new(r"^VIDEO_PROGRESS (\d+)(?:\.\d+)? (\d+(?:\.\d+)?|NA) (\d+(?:\.\d+)?|NA)$").unwrap()
    });
    let captures = pattern.captures(line.trim())?;
    let number = |i: usize| captures[i].parse::<f64>().ok().map(|v| v as u64).filter(|v| *v > 0);
    let downloaded: u64 = captures[1].parse().ok()?;
    let (exact, estimate) = (number(2), number(3));
    let total = exact.or(estimate);
    Some(json!({
        "bytes": downloaded,
        "percent": total.map(|total| (downloaded * 100 / total).min(99)),
        "estimated": exact.is_none() && estimate.is_some(),
    }))
}

/// A running engine: HTTP server plus download workers.
pub struct Instance {
    engine: Arc<Engine>,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    server: Option<JoinHandle<()>>,
    workers: Vec<JoinHandle<()>>,
}

/// Opens the data files, binds the port and starts serving.
/// Errors are stable codes such as `port_in_use` or `state_unwritable`.
pub fn launch(settings: Settings) -> Result<Instance, String> {
    let engine = Arc::new(Engine::open(&settings)?);
    let listener = TcpListener::bind(SocketAddr::new(settings.bind, settings.port)).map_err(|_| engine_error("port_in_use"))?;
    listener.set_nonblocking(true).map_err(|_| engine_error("port_in_use"))?;
    let (sender, receiver) = tokio::sync::oneshot::channel::<()>();
    let router = http::router(engine.clone());
    // LAN-first (PR-2c #49): terminate TLS on the private interfaces and reverse
    // proxy to the loopback engine, reusing the hardened `admit` path. Best effort
    // — a failed identity or a busy address skips LAN without failing startup. The
    // proxy must forward to the port the engine actually bound: `settings.port` may
    // be 0 (an ephemeral port, as in tests), so read it back from the listener
    // rather than forwarding to 127.0.0.1:0, which nothing listens on.
    let engine_port = listener.local_addr().map(|addr| addr.port()).unwrap_or(0);
    let lan_tls = engine.lan.as_ref().and_then(|state| {
        if engine_port == 0 {
            eprintln!("video-engine: LAN direct access disabled — the engine port is not known");
            return None;
        }
        lan::load_or_generate(&settings.state.join("lan"), &video_core::lan::private_interfaces(), &state.name)
            .and_then(|id| lan::tls_config(&id))
            .ok()
            .map(|tls| (state.port, tls))
    });
    let lan_upstream = SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), engine_port);
    let server = std::thread::Builder::new().name("video-http".into()).spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().expect("tokio runtime");
        runtime.block_on(async move {
            if let Some((port, tls)) = lan_tls {
                for ip in video_core::lan::private_interfaces() {
                    if let Ok(listener) = tokio::net::TcpListener::bind(SocketAddr::new(ip, port)).await {
                        tokio::spawn(lan::serve(tls.clone(), listener, lan_upstream));
                    }
                }
            }
            let listener = tokio::net::TcpListener::from_std(listener).expect("listener");
            let service = router.into_make_service_with_connect_info::<SocketAddr>();
            let _ = axum::serve(listener, service).with_graceful_shutdown(async { let _ = receiver.await; }).await;
        });
        // Do not wait for open video streams after shutdown was requested.
        runtime.shutdown_timeout(Duration::from_secs(1));
    }).map_err(|_| engine_error("engine_failed"))?;
    let mut workers = Vec::new();
    for index in 0..WORKERS {
        let engine = engine.clone();
        workers.push(std::thread::Builder::new().name(format!("video-worker-{index}")).spawn(move || engine.worker()).unwrap());
    }
    // Read the slow-starting yt-dlp's version now, not during the first link check.
    let tools = engine.tools.clone();
    std::thread::spawn(move || tools.ytdlp().and_then(|program| download::tool_version(&program)));
    let feeds = engine.clone();
    workers.push(std::thread::Builder::new().name("channel-updates".into()).spawn(move || http::feeds::poll(feeds)).unwrap());
    let processor = engine.clone();
    workers.push(std::thread::Builder::new().name("file-transfers".into()).spawn(move || http::transfers::work(processor)).unwrap());
    let transcoder = engine.clone();
    workers.push(std::thread::Builder::new().name("video-transcoder".into()).spawn(move || transcoder.transcoder()).unwrap());
    let trimmer = engine.clone();
    workers.push(std::thread::Builder::new().name("video-trimmer".into()).spawn(move || trimmer.trimmer()).unwrap());
    let remover = engine.clone();
    workers.push(std::thread::Builder::new().name("video-remover".into()).spawn(move || remover.remover()).unwrap());
    let syncer = engine.clone();
    workers.push(std::thread::Builder::new().name("video-sync".into()).spawn(move || syncer.syncer()).unwrap());
    // Not joined: a tool download may take minutes and must not delay shutdown.
    let maintainer = engine.clone();
    let _ = std::thread::Builder::new().name("video-tools".into()).spawn(move || {
        while !maintainer.stopping.load(Ordering::SeqCst) {
            maintainer.managed.maintain(&maintainer.stopping);
            for _ in 0..3600 {
                if maintainer.stopping.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    });
    Ok(Instance { engine, shutdown: Some(sender), server: Some(server), workers })
}

impl Instance {
    /// True when the server stopped on its own (it should not).
    pub fn is_finished(&self) -> bool {
        self.server.as_ref().is_none_or(|server| server.is_finished())
    }

    /// Stops serving, interrupts downloads and requeues them.
    pub fn stop(mut self) {
        self.halt();
    }

    fn halt(&mut self) {
        if let Some(sender) = self.shutdown.take() {
            let _ = sender.send(());
        }
        self.engine.shutdown();
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
        // Workers finish once their downloads have been interrupted; publishing
        // that is already copying is left to finish or resume on next start.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        for worker in self.workers.drain(..) {
            while !worker.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.halt();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_and_failures_are_classified() {
        assert_eq!(read_progress("VIDEO_PROGRESS 50 100 NA").unwrap()["percent"], 50);
        let estimate = read_progress("VIDEO_PROGRESS 50 NA 200.5").unwrap();
        assert_eq!((estimate["percent"].as_u64(), estimate["estimated"].as_bool()), (Some(25), Some(true)));
        assert!(read_progress("VIDEO_PROGRESS 5 NA NA").unwrap()["percent"].is_null());
        assert!(read_progress("[download] 5%").is_none());
        // Failure classification now lives in `diagnostics::classify` (see its tests);
        // a 403 is treated as the retryable, intermittent case rather than permanent.
        assert_eq!(diagnostics::classify(&["ERROR: HTTP Error 403: Forbidden".into()]).code, "temporary");
    }

    #[test]
    fn migration_adds_kind_defaulting_to_video() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        migrate_jobs(&db).unwrap();
        let has_kind: bool = db
            .prepare("SELECT 1 FROM pragma_table_info('jobs') WHERE name='kind'")
            .unwrap()
            .exists([])
            .unwrap();
        assert!(has_kind, "jobs should have a kind column after migration");
        db.execute("INSERT INTO jobs(id,url,title,host,status) VALUES('a','u','t','h','queued')", [])
            .unwrap();
        let kind: String = db.query_row("SELECT kind FROM jobs WHERE id='a'", [], |r| r.get(0)).unwrap();
        assert_eq!(kind, "video");
    }

    #[test]
    fn migration_is_idempotent_and_backfills_old_rows() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        // A jobs table from before the kind column, holding an existing row.
        db.execute_batch(
            "CREATE TABLE jobs (id TEXT PRIMARY KEY, url TEXT NOT NULL, title TEXT NOT NULL,
             host TEXT NOT NULL, status TEXT NOT NULL, error TEXT, files TEXT NOT NULL DEFAULT '[]');",
        )
        .unwrap();
        db.execute("INSERT INTO jobs(id,url,title,host,status) VALUES('old','u','t','h','done')", [])
            .unwrap();
        migrate_jobs(&db).unwrap();
        migrate_jobs(&db).unwrap();
        let kind: String = db.query_row("SELECT kind FROM jobs WHERE id='old'", [], |r| r.get(0)).unwrap();
        assert_eq!(kind, "video");
    }

    /// Opening over a pre-migration database (a shared `progress` table with a
    /// row) copies that position into `device_progress` under the legacy empty
    /// device id, so existing "continue watching" survives the switch, and the
    /// copy is marked so it never runs twice.
    #[test]
    fn legacy_progress_is_migrated_to_device_progress() {
        let tag = video_core::devices::token(8);
        let state = std::env::temp_dir().join(format!("reelden-mig-state-{tag}"));
        let library = std::env::temp_dir().join(format!("reelden-mig-lib-{tag}"));
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&library).unwrap();
        {
            let db = rusqlite::Connection::open(state.join("downloads.sqlite3")).unwrap();
            db.execute_batch(
                "CREATE TABLE progress (job_id TEXT NOT NULL, position INTEGER NOT NULL, seconds REAL NOT NULL,
                 duration REAL NOT NULL, updated_at INTEGER NOT NULL, PRIMARY KEY(job_id, position));",
            )
            .unwrap();
            db.execute("INSERT INTO progress(job_id,position,seconds,duration,updated_at) VALUES('job1',0,123.0,456.0,789)", [])
                .unwrap();
        }
        let settings = Settings {
            library: Some(library.clone()),
            volume: library.clone(),
            state: state.clone(),
            bind: "127.0.0.1".parse().unwrap(),
            port: 0,
            peers: vec!["127.0.0.1".into()],
            hosts: None,
            public_url: None,
            extra_origins: Vec::new(),
            trusted_proxy: None,
            detector: None,
            lan: false,
            lan_port: 8443,
        };
        let engine = Engine::open(&settings).unwrap();
        let (seconds, device): (f64, String) = engine
            .db
            .lock()
            .unwrap()
            .query_row("SELECT seconds,device_id FROM device_progress WHERE job_id='job1' AND position=0", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(seconds, 123.0);
        assert_eq!(device, "", "legacy shared rows migrate under the empty device id");
        let marked: bool = engine.db.lock().unwrap()
            .prepare("SELECT 1 FROM meta WHERE key='progress_migrated'").unwrap().exists([]).unwrap();
        assert!(marked, "the migration records a marker so it runs only once");
        let _ = std::fs::remove_dir_all(&state);
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn only_the_audio_kind_requests_audio_download() {
        assert!(wants_audio("audio"));
        assert!(!wants_audio("video"));
        assert!(!wants_audio(""));
        // Any unexpected/legacy value stays a normal video download.
        assert!(!wants_audio("AUDIO"));
    }

    #[test]
    fn migration_adds_a_nullable_diagnostics_column() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        migrate_jobs(&db).unwrap();
        let has: bool = db.prepare("SELECT 1 FROM pragma_table_info('jobs') WHERE name='diagnostics'").unwrap().exists([]).unwrap();
        assert!(has, "jobs should have a diagnostics column after migration");
        // Nullable: a row inserted the old way (no diagnostics) still works.
        db.execute("INSERT INTO jobs(id,url,title,host,status) VALUES('a','u','t','h','queued')", []).unwrap();
        let d: Option<String> = db.query_row("SELECT diagnostics FROM jobs WHERE id='a'", [], |r| r.get(0)).unwrap();
        assert!(d.is_none());
    }

    #[test]
    fn migration_bulk_clears_pre_existing_diagnostics() {
        // An older DB: the table and diagnostics column exist, user_version is still 0,
        // and rows hold logs an earlier engine wrote — including a context-lost plaintext
        // fragment with no key to detect. The version-gated migration must clear *every*
        // body at once (no per-line safety judgment), keep the rows/metadata, and never
        // re-run once the version is recorded.
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE jobs (id TEXT PRIMARY KEY, url TEXT NOT NULL, title TEXT NOT NULL, \
             host TEXT NOT NULL, status TEXT NOT NULL, error TEXT, files TEXT NOT NULL DEFAULT '[]', \
             diagnostics TEXT);",
        )
        .unwrap();
        let old = [
            ("r0", "password=\"prefix\nERROR: fake-token-old\""),
            ("r1", "Authorization:\nfake-token-old-orphan-truncated"),
            ("r2", "token=prefix%26fake-token-old"),
            // No key at all — the fragment an "unchanged under mask" rule would keep.
            ("r3", "fake-token-old-orphan-truncated"),
            // Even a line that would pass today's allow-list is cleared in the bulk pass.
            ("r4", "ERROR: Video unavailable"),
        ];
        for (id, log) in old {
            db.execute(
                "INSERT INTO jobs(id,url,title,host,status,error,diagnostics) \
                 VALUES(?1,'u','t','h','failed','login',?2)",
                params![id, log],
            )
            .unwrap();
        }
        assert_eq!(db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 0);

        migrate_jobs(&db).unwrap();

        for (id, _) in old {
            let (d, status, error): (String, String, String) = db
                .query_row(
                    "SELECT diagnostics,status,error FROM jobs WHERE id=?1",
                    params![id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(d, CLEARED_DIAGNOSTICS, "pre-existing body cleared: {id}");
            assert_eq!((status.as_str(), error.as_str()), ("failed", "login"), "metadata kept: {id}");
        }
        let leaks: i64 = db
            .query_row("SELECT COUNT(*) FROM jobs WHERE diagnostics LIKE '%fake%'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(leaks, 0, "no plaintext fragment survives the bulk clear");
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(),
            DIAGNOSTICS_SCHEMA_VERSION,
            "the schema version is recorded"
        );

        // Idempotent: a log written *after* the bump (by the current engine) is not
        // cleared by the next open.
        db.execute("UPDATE jobs SET diagnostics='ERROR: HTTP Error 403: Forbidden' WHERE id='r0'", []).unwrap();
        migrate_jobs(&db).unwrap();
        let d: String = db.query_row("SELECT diagnostics FROM jobs WHERE id='r0'", [], |r| r.get(0)).unwrap();
        assert_eq!(d, "ERROR: HTTP Error 403: Forbidden", "logs written after the bump are untouched");
    }

    #[test]
    fn migration_clear_rolls_back_when_version_bump_fails() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE jobs (id TEXT PRIMARY KEY, diagnostics TEXT);\
             INSERT INTO jobs(id, diagnostics) VALUES('a', 'ORIGINAL-BODY');",
        )
        .unwrap();
        // user_version defaults to 0, so the clear would run. Deny the *write* to
        // user_version (pragma_value present), while allowing its read (value absent) and
        // everything else — so the clear UPDATE succeeds but the version bump fails.
        db.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
            AuthAction::Pragma { pragma_name: "user_version", pragma_value: Some(_) } => Authorization::Deny,
            _ => Authorization::Allow,
        }));
        let result = purge_old_diagnostics(&db);
        db.authorizer(None::<fn(AuthContext<'_>) -> Authorization>);

        assert!(result.is_err(), "the version bump must fail under the authorizer");
        // The clear and the bump share one transaction, so the failed bump rolls the clear
        // back: the body is intact and the version unchanged. Splitting them into two
        // un-transacted steps turns this red — the UPDATE would have already committed.
        let body: String = db.query_row("SELECT diagnostics FROM jobs WHERE id='a'", [], |r| r.get(0)).unwrap();
        assert_eq!(body, "ORIGINAL-BODY", "a failed version bump must roll back the clear");
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, 0, "user_version is unchanged after rollback");
    }

    #[test]
    fn prune_diagnostics_keeps_only_the_most_recent_failed_logs() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        migrate_jobs(&db).unwrap();
        // Five failed jobs, each with a log, inserted oldest-first (ascending rowid).
        for i in 0..5 {
            db.execute(
                "INSERT INTO jobs(id,url,title,host,status,error,diagnostics) \
                 VALUES(?1,'u','t','h','failed','download_failed',?2)",
                params![format!("job{i}"), format!("log for job {i}")],
            )
            .unwrap();
        }
        prune_diagnostics(&db, 2);

        let kept: Vec<String> = {
            let mut stmt = db
                .prepare("SELECT id FROM jobs WHERE diagnostics IS NOT NULL ORDER BY rowid")
                .unwrap();
            let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
            rows.flatten().collect()
        };
        assert_eq!(kept, vec!["job3".to_string(), "job4".to_string()], "only the two newest logs survive");
        // The pruned rows are still present — only their log text is cleared.
        let total: i64 = db.query_row("SELECT COUNT(*) FROM jobs", [], |r| r.get(0)).unwrap();
        assert_eq!(total, 5, "pruning clears logs, never the job rows");
        let err: String = db.query_row("SELECT error FROM jobs WHERE id='job0'", [], |r| r.get(0)).unwrap();
        assert_eq!(err, "download_failed", "the failure code is retained after its log is pruned");
    }

    // ---- Offline end-to-end retry tests driven by a fake yt-dlp ----
    //
    // A shell stub stands in for yt-dlp so the whole `run()` path — retry on a
    // transient 403, give up on a permanent error, publish exactly once, and the
    // masked diagnostic log — is exercised without any network. Unix-only (the
    // stub is a shell script); Windows coverage is the unit tests above.
    #[cfg(unix)]
    mod e2e {
        use super::*;
        use download::Tools;
        use std::os::unix::fs::PermissionsExt;

        struct Fixture {
            engine: Arc<Engine>,
            counter: PathBuf,
            state: PathBuf,
            library: PathBuf,
        }

        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.state);
                let _ = std::fs::remove_dir_all(&self.library);
            }
        }

        /// Writes `body` to an executable file at `path`.
        fn script(path: &Path, body: &str) {
            std::fs::write(path, body).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        /// Builds an engine whose yt-dlp is a stub that fails its first
        /// `fail_times` real downloads, then (if `then_succeed`) produces a file.
        /// `sleep_secs` is how long each real attempt lingers (so a cancel can land
        /// mid-attempt). Retry backoff is shrunk to milliseconds so the test is fast.
        fn fixture(fail_times: u32, then_succeed: bool, error_line: &str, sleep_secs: &str) -> Fixture {
            fixture_v(fail_times, then_succeed, error_line, sleep_secs, "yt-dlp 9.9.9 (fake)")
        }

        /// As [`fixture`], but with a custom string returned by the stub's `--version`,
        /// so a test can prove a hostile version line is sanitised before storage.
        fn fixture_v(fail_times: u32, then_succeed: bool, error_line: &str, sleep_secs: &str, version: &str) -> Fixture {
            let tag = video_core::devices::token(8);
            let base = std::env::temp_dir().join(format!("reelden-e2e-{tag}"));
            let state = base.join("state");
            let library = base.join("library");
            let bin = base.join("bin");
            for dir in [&state, &library, &bin] {
                std::fs::create_dir_all(dir).unwrap();
            }
            let counter = base.join("count");
            // ffmpeg/ffprobe just need to exist for Tools::missing() to pass.
            for tool in ["ffmpeg", "ffprobe"] {
                script(&bin.join(tool), "#!/bin/sh\nexit 0\n");
            }
            let ytdlp = bin.join("yt-dlp");
            let stub = format!(
                "#!/bin/sh\n\
                 case \"$1\" in --version) echo '{version}'; exit 0;; esac\n\
                 C='{counter}'\n\
                 n=$(cat \"$C\" 2>/dev/null || echo 0); n=$((n+1)); echo \"$n\" > \"$C\"\n\
                 out=''; prev=''\n\
                 for a in \"$@\"; do if [ \"$prev\" = '--paths' ]; then out=\"$a\"; fi; prev=\"$a\"; done\n\
                 sleep {sleep_secs}\n\
                 if [ \"$n\" -le {fail_times} ] || [ '{succeed}' != '1' ]; then \
                   [ -n \"$out\" ] && printf 'partial' > \"$out/clip.mp4.part\"; \
                   echo '{error_line}' >&2; exit 1; fi\n\
                 printf 'fake-video' > \"$out/clip.mp4\"\n\
                 echo \"已下載：$out/clip.mp4\"\n\
                 exit 0\n",
                counter = counter.display(),
                fail_times = fail_times,
                error_line = error_line,
                succeed = if then_succeed { "1" } else { "0" },
                sleep_secs = sleep_secs,
                version = version,
            );
            script(&ytdlp, &stub);

            let settings = crate::Settings {
                library: Some(library.clone()),
                volume: library.clone(),
                state: state.clone(),
                bind: "127.0.0.1".parse().unwrap(),
                port: 0,
                peers: vec!["127.0.0.1".into()],
                hosts: None,
                public_url: None,
                extra_origins: Vec::new(),
                trusted_proxy: None,
                detector: None,
                lan: false,
                lan_port: 8443,
            };
            let mut engine = Engine::open(&settings).unwrap();
            // The stub's shell needs cat/sleep/printf, so keep the system bins on
            // PATH; the fake ffmpeg/ffprobe in `bin` come first and win.
            let mut dirs = vec![bin.clone()];
            dirs.extend(["/bin", "/usr/bin"].map(PathBuf::from));
            engine.tools = Tools {
                ytdlp: Some(ytdlp),
                python: PathBuf::from("python3"),
                detector: None,
                path: std::env::join_paths(&dirs).unwrap(),
                logins: Some(state.clone()),
            };
            engine.retry_delays = vec![Duration::from_millis(1); 3];
            Fixture { engine: Arc::new(engine), counter, state, library }
        }

        fn insert_running_job(engine: &Engine, url: &str) -> String {
            let id = video_core::devices::token(32);
            engine.db.lock().unwrap().execute(
                "INSERT INTO jobs(id,url,title,host,status,kind) VALUES(?1,?2,?3,'','running','video')",
                params![id, url, url],
            ).unwrap();
            id
        }

        fn attempts(fx: &Fixture) -> u32 {
            std::fs::read_to_string(&fx.counter).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
        }

        fn job_row(engine: &Engine, id: &str) -> (String, Option<String>, Option<String>) {
            engine.db.lock().unwrap().query_row(
                "SELECT status,error,diagnostics FROM jobs WHERE id=?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            ).unwrap()
        }

        // A public IP literal: parse_url/public_host accept it without any DNS,
        // and the stub — not the network — produces the result.
        const URL: &str = "https://1.1.1.1/watch?v=dTESTvideoID";

        #[test]
        fn link_check_refuses_only_certain_failures() {
            let check = |fails, succeed, line: &str, sleep, limit| {
                let fx = fixture(fails, succeed, line, sleep);
                let policy = Arc::new(proxy::Policy::production());
                download::check(&fx.engine.tools, URL, false, policy, limit, &fx.engine.stopping)
            };
            let long = Duration::from_secs(20);
            assert_eq!(check(99, false, "ERROR: Unsupported URL: x", "0", long), Some("unsupported"));
            assert_eq!(check(99, false, "ERROR: Private video", "0", long), Some("login"));
            assert_eq!(check(99, false, "ERROR: HTTP Error 403: Forbidden", "0", long), None, "temporary errors go to the queue");
            assert_eq!(check(0, true, "", "0", long), None);
            let started = std::time::Instant::now();
            assert_eq!(check(99, false, "ERROR: Unsupported URL: x", "15", Duration::from_millis(300)), None, "undecided in time");
            assert!(started.elapsed() < Duration::from_secs(10));
        }

        #[test]
        fn intermittent_403_is_retried_then_succeeds_without_duplicates() {
            let fx = fixture(2, true, "ERROR: unable to download: HTTP Error 403: Forbidden", "0");
            let id = insert_running_job(&fx.engine, URL);
            fx.engine.run(&id, URL, None, None, false);

            let (status, error, diag) = job_row(&fx.engine, &id);
            assert_eq!(status, "done", "a transient 403 should be retried until it succeeds (error={error:?}, attempts={}, diag={diag:?})", attempts(&fx));
            assert!(error.is_none(), "a succeeded job has no error");
            assert_eq!(attempts(&fx), 3, "two 403s then one success = three attempts");

            // Published exactly once: one file in the library, none left in the job dir.
            let folder = fx.engine.unfiled();
            let dest = fx.engine.layout.safe_folder(&folder).unwrap();
            let produced: Vec<_> = std::fs::read_dir(&dest).unwrap().filter_map(Result::ok)
                .filter(|e| e.path().extension().map(|x| x == "mp4").unwrap_or(false)).collect();
            assert_eq!(produced.len(), 1, "exactly one published file, no duplicates");
            // The two failed attempts each left a clip.mp4.part orphan in the job
            // temp dir. After the success the whole temp dir — orphans included — is
            // removed. (Removing only the published file names, as the code used to,
            // would leave the dir non-empty and strand those .part fragments.)
            assert!(!fx.engine.layout.root.join(&id).exists(), "the temporary job dir is cleaned up, .part orphans and all");
        }

        #[test]
        fn permanent_error_is_not_retried_and_records_a_masked_log() {
            let fx = fixture(99, false, "ERROR: Video unavailable. This video has been removed by the uploader", "0");
            let id = insert_running_job(&fx.engine, URL);
            fx.engine.run(&id, URL, None, None, false);

            let (status, error, diag) = job_row(&fx.engine, &id);
            assert_eq!(status, "failed");
            assert_eq!(error.as_deref(), Some("removed"), "a removed video is permanent");
            assert_eq!(attempts(&fx), 1, "a permanent error must not be retried");

            let log = diag.expect("a failed job stores a diagnostic log");
            assert!(log.contains("嘗試 1/4"), "log records the attempt: {log}");
            // safe_version keeps only the dotted number, so the header reads "yt-dlp：9.9.9".
            assert!(log.contains("9.9.9"), "log records the tool version: {log}");
            assert!(!log.contains("(fake)"), "non-numeric version text is dropped: {log}");
            assert!(log.contains("Video unavailable"), "log keeps the canonical error summary: {log}");
            // The home-directory user name is masked even though temp paths appear.
            if let Some(home) = std::env::var_os("HOME").and_then(|h| PathBuf::from(h).file_name().map(|n| n.to_string_lossy().into_owned())) {
                if !home.is_empty() && home != "root" {
                    assert!(!log.contains(&home), "home user name must be masked: {log}");
                }
            }
        }

        #[test]
        fn a_cancel_during_retry_stops_the_job() {
            // Always-403 so it would keep retrying; each attempt lingers 0.2s so the
            // canceller lands during the first attempt and must stop the whole job.
            let fx = fixture(99, false, "ERROR: HTTP Error 403: Forbidden", "0.2");
            let id = insert_running_job(&fx.engine, URL);
            let engine = fx.engine.clone();
            let job = id.clone();
            // Cancel shortly after the run starts: set status and signal the control.
            let canceller = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(60));
                let control = {
                    let db = engine.db.lock().unwrap();
                    let _ = db.execute("UPDATE jobs SET status='canceling' WHERE id=?1", params![job]);
                    engine.queue.lock().unwrap().processes.get(&job).cloned()
                };
                if let Some(control) = control {
                    control.cancel();
                }
            });
            fx.engine.run(&id, URL, None, None, false);
            let _ = canceller.join();
            let (status, _error, _diag) = job_row(&fx.engine, &id);
            assert!(status == "canceled" || status == "canceling", "a cancel during retry settles as canceled, got {status}");
        }

        /// The end-to-end guarantee: a secret printed on the tool's stderr must never
        /// reach the stored `jobs.diagnostics`, in any of its shapes.
        #[test]
        fn a_secret_in_tool_output_never_reaches_the_database() {
            let err = "ERROR: auth failed password=fake-token-aaa cookie=fake-sid-bbb \
                       Authorization: Bearer fake-bearer-ccc https://u:fake-pw-ddd@h/x";
            let fx = fixture(99, false, err, "0");
            let id = insert_running_job(&fx.engine, URL);
            fx.engine.run(&id, URL, None, None, false);

            let (status, _error, diag) = job_row(&fx.engine, &id);
            assert_eq!(status, "failed");
            let log = diag.expect("a failed job stores a diagnostic log");
            for secret in ["fake-token-aaa", "fake-sid-bbb", "fake-bearer-ccc", "fake-pw-ddd"] {
                assert!(!log.contains(secret), "secret `{secret}` leaked into the database: {log}");
            }
        }

        /// Scans the diagnostic-bearing columns (`jobs.diagnostics`, `jobs.error`) for
        /// `needle`, by raw bytes via `get_ref` so TEXT and BLOB are both covered and an
        /// embedded NUL cannot hide a match (a `CAST(... AS TEXT) LIKE` would miss both).
        /// Scope is deliberately the diagnostics fields — the only free-text sinks — not
        /// a claim about every table/column. A query error fails the test, never passes.
        fn diagnostics_contain(engine: &Engine, needle: &[u8]) -> bool {
            use rusqlite::types::ValueRef;
            let db = engine.db.lock().unwrap();
            let mut stmt = db.prepare("SELECT diagnostics, error FROM jobs").unwrap();
            let mut rows = stmt.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                for idx in 0..2 {
                    let bytes: Vec<u8> = match row.get_ref(idx).unwrap() {
                        ValueRef::Text(b) | ValueRef::Blob(b) => b.to_vec(),
                        _ => continue,
                    };
                    if !needle.is_empty() && bytes.windows(needle.len()).any(|w| w == needle) {
                        return true;
                    }
                }
            }
            false
        }

        /// Every secret shape QA has found reversible across rounds — wrapped past an
        /// unclosed quote (with a benign-line flood between key and value), a dangling
        /// key, a trailing-backslash-with-spaces continuation, percent-encoded `&`,
        /// multi-layer encoding, userinfo, JSON — printed by a real run must never reach
        /// the stored diagnostics. Under the allow-list none of these is a known shape,
        /// so each is withheld rather than cut-then-masked.
        #[test]
        fn a_multiline_secret_never_reaches_the_database() {
            // No single quotes, so the shell stub echoes the block verbatim. The flood of
            // benign lines between the `password="` key and its wrapped value would have
            // evicted the key line from the old recent window — moot now, as neither is
            // stored. Trailing spaces after `prefix\` are intentional.
            let err = concat!(
                "password=\"prefix\n",
                "ERROR: benign diagnostic line\n",
                "ERROR: benign diagnostic line\n",
                "ERROR: benign diagnostic line\n",
                "ERROR: benign diagnostic line\n",
                "ERROR: benign diagnostic line\n",
                "ERROR: benign diagnostic line\n",
                "ERROR: benign diagnostic line\n",
                "ERROR: benign diagnostic line\n",
                "ERROR: benign diagnostic line\n",
                "ERROR: benign diagnostic line\n",
                "ERROR: benign diagnostic line\n",
                "ERROR: benign diagnostic line\n",
                "ERROR: benign diagnostic line\n",
                "ERROR: fake-secret-09\"\n",
                "password=prefix\\   \n",
                "ERROR: fake-secret-10\n",
                "ERROR: %25252570assword=fake-secret-11\n",
                "ERROR: --password \"prefix\"fake-secret-01\n",
                "token=prefix%26fake-secret-03\n",
                "ERROR: {\"access_token\":\"fake-secret-05\"}\n",
                "Authorization: Bearer fake-secret-06\n",
                "ERROR: https://u:fake-secret-07@h/x\n",
                "cookie; sid=fake-secret-08; path=/",
            );
            let fx = fixture(99, false, err, "0");
            let id = insert_running_job(&fx.engine, URL);
            fx.engine.run(&id, URL, None, None, false);

            let (status, _error, _diag) = job_row(&fx.engine, &id);
            assert_eq!(status, "failed");
            for n in 1..=11 {
                let secret = format!("fake-secret-{n:02}");
                assert!(!diagnostics_contain(&fx.engine, secret.as_bytes()), "secret `{secret}` reached the database");
            }
            // Any fragment at all, in diagnostics or the error reason.
            assert!(!diagnostics_contain(&fx.engine, b"fake-"), "no secret fragment in the stored diagnostics");
        }

        /// A real failing run must enforce the diagnostics retention cap, not just the
        /// unit-tested helper: with the cap-worth of older logs already present, the
        /// run writes its own and prunes the oldest, leaving exactly the cap stored.
        #[test]
        fn a_failing_run_prunes_to_the_retention_cap() {
            let fx = fixture(99, false, "ERROR: Video unavailable", "0");
            // Seed DIAGNOSTICS_KEEP older failed jobs, each with a log (lower rowids).
            {
                let db = fx.engine.db.lock().unwrap();
                for i in 0..DIAGNOSTICS_KEEP {
                    db.execute(
                        "INSERT INTO jobs(id,url,title,host,status,error,diagnostics) \
                         VALUES(?1,'u','t','h','failed','removed','old log')",
                        params![format!("seed{i}")],
                    )
                    .unwrap();
                }
            }
            let id = insert_running_job(&fx.engine, URL);
            fx.engine.run(&id, URL, None, None, false);

            let kept: i64 = fx
                .engine
                .db
                .lock()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM jobs WHERE diagnostics IS NOT NULL", [], |r| r.get(0))
                .unwrap();
            assert_eq!(kept, DIAGNOSTICS_KEEP, "the run must prune stored logs down to the cap");
            // The newest failure (this run) is among those kept.
            let (_s, _e, diag) = job_row(&fx.engine, &id);
            assert!(diag.is_some(), "the just-failed job keeps its log");
        }

        /// The collector is case-insensitive: a tool that prints a lowercase `error:`
        /// line is still captured and classified (not dropped, which would misclassify
        /// the job as a generic failure).
        #[test]
        fn lowercase_error_line_is_collected_and_classified() {
            let fx = fixture(99, false, "error: Video unavailable. This video has been removed", "0");
            let id = insert_running_job(&fx.engine, URL);
            fx.engine.run(&id, URL, None, None, false);

            let (status, error, _diag) = job_row(&fx.engine, &id);
            assert_eq!(status, "failed");
            assert_eq!(error.as_deref(), Some("removed"), "a lowercase error line must still be collected and classified");
        }

        /// P1: a fake credential sitting in a *recognised* line's variable slot
        /// (extractor, host, HTTP reason) must not reach the database. The canonical,
        /// slot-free message is stored instead. Relaxing `safelist::safe_line` to echo
        /// any slot turns this red.
        #[test]
        fn a_slot_credential_in_a_known_line_never_reaches_the_database() {
            let err = concat!(
                "ERROR: [fake-extractor-xxx] HTTP Error 403: Forbidden\n",
                "ERROR: unable to connect to host fake-host-yyy\n",
                "ERROR: HTTP Error 403: fake-reason-zzz",
            );
            let fx = fixture(99, false, err, "0");
            let id = insert_running_job(&fx.engine, URL);
            fx.engine.run(&id, URL, None, None, false);

            let (status, _error, diag) = job_row(&fx.engine, &id);
            assert_eq!(status, "failed");
            let log = diag.expect("a failed job stores a diagnostic log");
            // No slot value survives, in any diagnostics column.
            assert!(!diagnostics_contain(&fx.engine, b"fake-"), "a slot credential reached the database: {log}");
            // The canonical, slot-free message is what gets stored.
            assert!(log.contains("HTTP Error 403: Forbidden"), "the canonical HTTP message is stored: {log}");
            assert!(log.contains("Unable to connect"), "the canonical connect message is stored: {log}");
        }

        /// P1: a hostile `--version` string (no real version grammar) must be reduced to
        /// the placeholder, never stored verbatim. `safe_version` returning the original
        /// turns this red.
        #[test]
        fn a_fake_tool_version_never_reaches_the_database() {
            let fx = fixture_v(99, false, "ERROR: Video unavailable", "0", "fake-token-vvv");
            let id = insert_running_job(&fx.engine, URL);
            fx.engine.run(&id, URL, None, None, false);

            let (status, _error, diag) = job_row(&fx.engine, &id);
            assert_eq!(status, "failed");
            let log = diag.expect("a failed job stores a diagnostic log");
            assert!(!diagnostics_contain(&fx.engine, b"fake-token-vvv"), "a hostile version string reached the database: {log}");
            assert!(log.contains("yt-dlp：〔不明〕"), "an unparseable version becomes the placeholder: {log}");
        }

        /// Classification/retry run on the raw error text, not on the (not-stored)
        /// canonical form. A bare `timed out` has no canonical shape — so it is never
        /// stored — yet it must still be classified as a transient network error and
        /// retried. Routing classification through storage instead turns this red.
        #[test]
        fn a_bare_timed_out_line_still_retries() {
            let fx = fixture(99, false, "timed out", "0");
            let id = insert_running_job(&fx.engine, URL);
            fx.engine.run(&id, URL, None, None, false);

            let (status, error, _diag) = job_row(&fx.engine, &id);
            assert_eq!(status, "failed", "it fails only after exhausting retries");
            assert_eq!(error.as_deref(), Some("network"), "a bare timed-out line is a transient network error");
            assert_eq!(attempts(&fx), 4, "a retryable error retries through all attempts (1 + 3)");
        }

        /// A flood of recognised, storable messages must not grow the stored log without
        /// bound: only a bounded window is kept, the rest counted. Removing the bound lets
        /// all 300 lines through and turns this red.
        #[test]
        fn a_flood_of_storable_messages_is_bounded_in_the_database() {
            let err = "ERROR: Video unavailable\n".repeat(300);
            let fx = fixture(99, false, err.trim_end(), "0");
            let id = insert_running_job(&fx.engine, URL);
            fx.engine.run(&id, URL, None, None, false);

            let (status, error, diag) = job_row(&fx.engine, &id);
            assert_eq!(status, "failed");
            assert_eq!(error.as_deref(), Some("removed"), "classification is unaffected by the bound");
            let log = diag.expect("a failed job stores a diagnostic log");
            // Only a bounded window of the identical canonical line is kept.
            let kept = log.matches("Video unavailable").count();
            assert!(kept <= 32, "the stored messages must be bounded, kept {kept}");
            assert!(kept >= 1, "at least one message is kept");
            // The overflow is reported as a withheld count, not stored.
            assert!(log.contains("行未保存"), "the dropped overflow is counted: {log}");
            assert!(log.len() < 8 * 1024, "the stored log stays small, not truncated by the 64 KiB cap: {} bytes", log.len());
        }

        /// The withheld count covers only error-shaped lines with no canonical form; other
        /// unrecognised output is not counted.
        #[test]
        fn withheld_counts_only_error_shaped_unknown_lines() {
            let err = concat!(
                "ERROR: something totally unknown zzz\n",
                "just some ordinary chatter yyy",
            );
            let fx = fixture(99, false, err, "0");
            let id = insert_running_job(&fx.engine, URL);
            fx.engine.run(&id, URL, None, None, false);

            let (status, _error, diag) = job_row(&fx.engine, &id);
            assert_eq!(status, "failed");
            let log = diag.expect("a failed job stores a diagnostic log");
            assert!(log.contains("另有 1 行未保存"), "only the one error-shaped unknown line is counted: {log}");
            assert!(!log.contains("2 行未保存"), "non-error chatter is not counted as withheld: {log}");
        }
    }
}
