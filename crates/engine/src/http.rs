//! HTTP API, pages and media streaming, with the same URLs and JSON as before
//! so the existing web frontend works unchanged.

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, FromRequest, Path as Params, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use base64::Engine as _;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use regex::Regex;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Map, Value};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use crate::media::Variant;
use crate::{files, net, Engine};
use video_core::devices::{self, Device, Role, COOKIE};

pub(crate) mod transfers;
pub(crate) mod feeds;

type Shared = Arc<Engine>;

const QUERY: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

#[derive(Clone)]
struct Context {
    device: Option<Device>,
    /// Origin this request arrived on (relay, Tailscale…), used for new invitations.
    origin: String,
    /// The device's own cookie value (for handing it to another address).
    token: Option<String>,
}

/// Device cookie. `Lax` so opening the library from another app or site keeps the
/// device signed in; cross-site POSTs are refused by the Origin check instead.
fn device_cookie(token: &str, expires_at: i64) -> Option<HeaderValue> {
    let age = (expires_at - devices::now()).max(0);
    HeaderValue::from_str(&format!("{COOKIE}={token}; Max-Age={age}; Secure; HttpOnly; SameSite=Lax; Path=/")).ok()
}

pub fn router(engine: Shared) -> Router {
    Router::new()
        .merge(transfers::routes())
        .merge(feeds::routes())
        .route("/", get(index))
        .route("/api/labels", get(labels))
        .route("/api/jobs", get(list_jobs).post(add_jobs))
        .route("/api/jobs/{job_id}", post(edit_job))
        .route("/api/jobs/{job_id}/{action}", post(change_job))
        .route("/api/diagnostics/{job_id}", get(job_diagnostics))
        .route("/api/folders", get(list_folders).post(add_folder))
        .route("/api/folders/{action}", post(change_folder))
        .route("/api/categories/{action}", post(change_category))
        .route("/files/{job_id}/{position}", get(download_file))
        .route("/watch/{job_id}/{position}", get(watch))
        .route("/stream/{job_id}/{position}", get(stream))
        .route("/pair", get(pair))
        .route("/api/pairing/claim", post(claim_device))
        .route("/api/pairing/status", post(pairing_status))
        .route("/devices", get(device_settings))
        .route("/api/devices", get(list_devices))
        .route("/api/pairing/invitations", post(invite_device))
        .route("/api/pairing/{invite_id}/{action}", post(decide_pairing))
        .route("/api/devices/{device_id}/revoke", post(revoke_device))
        .route("/static/{name}", get(static_file))
        .route("/manifest.webmanifest", get(manifest))
        .route("/thumb/{job_id}/{position}", get(thumbnail))
        .route("/api/progress", post(save_progress))
        .route("/api/settings", get(get_settings).post(set_settings))
        .route("/api/logins", get(list_logins).post(import_login))
        .route("/api/logins/remove", post(remove_login))
        .route("/api/chapters/{job_id}/{position}", get(list_chapters))
        .route("/api/bookmarks/{job_id}/{position}", get(list_bookmarks).post(add_bookmark))
        .route("/api/bookmark/{bookmark_id}/{action}", post(change_bookmark))
        .route("/api/trim/{job_id}/{position}", get(trim_status).post(start_trim))
        .route("/api/trim/{job_id}/{position}/cancel", post(cancel_trim))
        .route("/api/trims/{trim_id}/{action}", post(change_trim))
        .route("/api/origins", get(origins))
        .route("/api/connection", get(connection))
        .route("/api/lan", get(lan_descriptor))
        .route("/api/push", get(push_key).post(push_subscribe))
        .route("/api/push/unsubscribe", post(push_unsubscribe))
        .route("/sw.js", get(service_worker))
        .route("/handoff/start", get(handoff_start))
        .route("/handoff", get(handoff))
        .fallback(|| async { error(StatusCode::NOT_FOUND, "missing") })
        .layer(middleware::from_fn_with_state(engine.clone(), guard))
        .with_state(engine)
}

fn error(status: StatusCode, code: &str) -> Response {
    (status, Json(json!({ "error": code }))).into_response()
}

fn device_error(error: video_core::Error) -> Response {
    let status = match error.code.as_str() {
        "forbidden" => StatusCode::FORBIDDEN,
        "missing" => StatusCode::NOT_FOUND,
        "pairing_expired" => StatusCode::GONE,
        "invalid_device_name" => StatusCode::BAD_REQUEST,
        "device_store" | "state_unwritable" => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::CONFLICT,
    };
    self::error(status, &error.code)
}

fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.to_string())
}

fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        other => other,
    }
}

/// Access control applied to every request, then common security headers.
async fn guard(State(engine): State<Shared>, ConnectInfo(peer): ConnectInfo<SocketAddr>, mut request: Request, next: Next) -> Response {
    let mut response = match admit(&engine, canonical(peer.ip()), &mut request) {
        Ok(()) => next.run(request).await,
        Err(response) => response,
    };
    let headers = response.headers_mut();
    if !headers.contains_key(header::CACHE_CONTROL) {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    if let Ok(csp) = HeaderValue::from_str(&engine.csp) {
        headers.insert(header::CONTENT_SECURITY_POLICY, csp);
    }
    response
}

fn admit(engine: &Engine, peer: IpAddr, request: &mut Request) -> Result<(), Response> {
    let headers = request.headers();
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let name = net::host_name(&host).to_lowercase();
    if host.is_empty() || !engine.hosts.iter().any(|allowed| allowed.eq_ignore_ascii_case(&name)) {
        return Err(error(StatusCode::BAD_REQUEST, "invalid"));
    }
    // Only the local HTTPS proxy may declare the original scheme.
    let proxy = engine.trusted_proxy == Some(peer);
    let secure = proxy
        && headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.split(',').next().unwrap_or("").trim().eq_ignore_ascii_case("https"));
    let origin = format!("{}://{}", if secure { "https" } else { "http" }, host);
    let allowed = engine.networks.iter().any(|network| network.contains(peer));
    if !allowed && !(proxy && secure && engine.origins.contains(&origin)) {
        return Err(error(StatusCode::FORBIDDEN, "forbidden"));
    }
    if !secure {
        if let (Some(public), true) = (&engine.public_url, matches!(*request.method(), Method::GET | Method::HEAD)) {
            let target = format!("{public}{}", request.uri().path_and_query().map(|p| p.as_str()).unwrap_or("/"));
            return Err((StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, target)]).into_response());
        }
        return Err(error(StatusCode::UPGRADE_REQUIRED, "https_required"));
    }
    if request.method() == Method::POST {
        let json_body = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok())
            .map(|v| v.split(';').next().unwrap_or("").trim().to_lowercase())
            .is_some_and(|mime| mime == "application/json" || (mime.starts_with("application/") && mime.ends_with("+json")));
        let same_origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) == Some(origin.as_str());
        if !json_body || !same_origin {
            return Err(error(StatusCode::FORBIDDEN, "forbidden"));
        }
    }
    let token = cookie(headers, COOKIE);
    let device = engine.devices.lock().unwrap().authenticate(token.as_deref());
    let token = device.as_ref().and(token);
    let path = request.uri().path();
    // Rate-limit the unauthenticated pairing endpoints (defence-in-depth against
    // request floods and online guessing). The normal status poll (~every 1.5 s)
    // stays well under the limit; a flood from one address is capped. Keyed by the
    // client's canonical address and checked only after the cheap host/CSRF checks.
    if matches!(path, "/api/pairing/claim" | "/api/pairing/status")
        && !engine.pairing_limiter.lock().unwrap().allow(peer, Instant::now())
    {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "too_many"));
    }
    let public = matches!(path, "/pair" | "/handoff" | "/sw.js" | "/api/labels" | "/api/pairing/claim" | "/api/pairing/status" | "/manifest.webmanifest")
        || path.starts_with("/static/");
    if !public && device.is_none() {
        if path == "/" || path == "/devices" || path.starts_with("/watch/") {
            return Err((StatusCode::FOUND, [(header::LOCATION, "/pair")]).into_response());
        }
        return Err(error(StatusCode::UNAUTHORIZED, "pairing_required"));
    }
    request.extensions_mut().insert(Context { device, origin, token });
    Ok(())
}

/// JSON request body limited to 64 KB, like the original service.
struct Payload(Value);

impl<S: Send + Sync> FromRequest<S> for Payload {
    type Rejection = Response;

    async fn from_request(request: Request, _: &S) -> Result<Self, Response> {
        let bytes = axum::body::to_bytes(request.into_body(), 65536)
            .await
            .map_err(|_| error(StatusCode::PAYLOAD_TOO_LARGE, "too_many"))?;
        serde_json::from_slice(&bytes).map(Payload).map_err(|_| error(StatusCode::BAD_REQUEST, "invalid"))
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&#34;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Fills `{{ t.key }}` from the locale (escaped) and `{{ name }}` from `values`
/// (already-safe HTML).
fn render(engine: &Engine, template: &str, values: &[(&str, String)]) -> Response {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| Regex::new(r"\{\{ ([a-z_]+(?:\.[a-z_]+)?) \}\}").unwrap());
    let html = pattern.replace_all(template, |captures: &regex::Captures| {
        let key = &captures[1];
        match key.strip_prefix("t.") {
            Some(label) => escape(engine.locale[label].as_str().unwrap_or("")),
            None => values.iter().find(|(name, _)| *name == key).map(|(_, v)| v.clone()).unwrap_or_default(),
        }
    });
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], html.into_owned()).into_response()
}

fn owner(context: &Context) -> Result<&Device, Response> {
    context.device.as_ref().filter(|d| d.role == "owner").ok_or_else(|| error(StatusCode::FORBIDDEN, "forbidden"))
}

async fn index(State(engine): State<Shared>, Extension(context): Extension<Context>) -> Response {
    let owner_link = if context.device.as_ref().is_some_and(|d| d.role == "owner") {
        format!(r#"<a class="btn small" href="/devices">{}</a>"#, escape(engine.locale["devices"].as_str().unwrap_or("")))
    } else {
        String::new()
    };
    let options: String = engine.layout.categories().iter().map(|c| format!("<option>{}</option>", escape(c))).collect();
    let mut response = render(&engine, include_str!("../web/templates/index.html"), &[("owner_link", owner_link), ("category_options", options)]);
    // Re-issue the cookie so devices paired before the SameSite change get the current attributes.
    if let (Some(token), Some(device)) = (&context.token, &context.device) {
        if let Some(value) = device_cookie(token, device.expires_at) {
            response.headers_mut().insert(header::SET_COOKIE, value);
        }
    }
    response
}

async fn labels(State(engine): State<Shared>) -> Response {
    Json(engine.locale.clone()).into_response()
}

/// LAN-first direct-access descriptor (PR-2c #49). Authenticated (not in the
/// `public` allowlist), so only a paired device learns the pin, service type,
/// port and the host's current private addresses — over the already-trusted
/// (remote) channel, no re-pairing (design points b, c). Absent when LAN is off.
async fn lan_descriptor(State(engine): State<Shared>) -> Response {
    match &engine.lan {
        Some(state) => {
            let addresses = video_core::lan::private_interfaces();
            Json(crate::lan::descriptor(&state.fingerprint, &state.name, state.port, &addresses)).into_response()
        }
        None => error(StatusCode::NOT_FOUND, "missing"),
    }
}

async fn list_jobs(State(engine): State<Shared>) -> Response {
    let mut jobs = Vec::new();
    let folders: Vec<String>;
    let mut watched: std::collections::HashMap<String, Map<String, Value>> = std::collections::HashMap::new();
    {
        let db = engine.db.lock().unwrap();
        let queue = engine.queue.lock().unwrap();
        let mut statement = db
            .prepare("SELECT id,title,host,status,error,files,folder,kind FROM jobs WHERE status != 'removing' ORDER BY rowid DESC")
            .unwrap();
        let rows = statement.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?, r.get::<_, String>(5)?, r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?))
        });
        for (id, title, host, status, error, files, folder, kind) in rows.into_iter().flatten().flatten() {
            let files: Vec<String> = serde_json::from_str(&files).unwrap_or_default();
            let asset = match (&folder, files.as_slice()) {
                (Some(folder), [only]) => Value::String(format!("{folder}/{only}")),
                _ => Value::Null,
            };
            // `reason` is the plain-language failure text; new clients show it
            // directly, older ones ignore it and keep mapping the `error` code.
            // `retry` is present only while a transient failure is being retried.
            let reason = error.as_deref().and_then(|code| engine.reason_text(code));
            jobs.push(json!({
                "id": id, "title": title, "host": host, "status": status, "error": error, "kind": kind,
                "reason": reason, "retry": queue.retry.get(&id).cloned(),
                "playable": files.iter().map(|f| files::playable(f)).collect::<Vec<_>>(),
                "files": files, "folder": folder.unwrap_or_else(|| engine.unfiled().to_string()),
                "asset": asset, "progress": queue.progress.get(&id).cloned(),
            }));
        }
        let mut statement = db.prepare("SELECT name FROM folders ORDER BY name COLLATE NOCASE").unwrap();
        folders = statement.query_map([], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default();
        // The shared "continue watching" position per file is the most recently
        // updated across every device (newest wins). SQLite returns the bare
        // columns from the row holding MAX(updated_at) for each group.
        let mut statement = db
            .prepare("SELECT job_id,position,seconds,duration,MAX(updated_at) FROM device_progress GROUP BY job_id,position")
            .unwrap();
        let rows = statement.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, f64>(2)?, r.get::<_, f64>(3)?, r.get::<_, i64>(4)?))
        });
        for (id, position, seconds, duration, updated) in rows.into_iter().flatten().flatten() {
            watched.entry(id).or_insert_with(Map::new).insert(
                position.to_string(),
                json!({ "seconds": seconds, "duration": duration, "updated_at": updated }),
            );
        }
    }
    let mounted = engine.layout.disk_ready();
    if mounted {
        for (key, entry) in &engine.library {
            if let Some(source) = engine.layout.archived_file(&entry.file) {
                jobs.push(json!({
                    "id": key, "title": entry.title, "host": "", "status": "done", "error": null, "progress": null,
                    "kind": "video",
                    "files": [source.file_name().and_then(|n| n.to_str()).unwrap_or("")], "playable": [true],
                    "folder": entry.folder.clone().unwrap_or_else(|| engine.unfiled().to_string()), "asset": entry.file,
                }));
            }
        }
    }
    // Playback state and prepared versions for finished files.
    for job in jobs.iter_mut().filter(|job| job["status"] == "done") {
        let id = job["id"].as_str().unwrap_or("").to_string();
        let count = job["files"].as_array().map_or(0, Vec::len);
        let mut variants = Vec::new();
        let mut playable = Vec::new();
        for position in 0..count {
            let ready = engine.locate(&id, position).map(|found| engine.media.ready(&found.path)).unwrap_or_default();
            let original = job["playable"][position].as_bool().unwrap_or(false);
            playable.push(original || ready.contains(&Variant::Compat));
            variants.push(ready);
        }
        job["playable"] = json!(playable);
        job["variants"] = json!(variants);
        job["watched"] = watched.remove(&id).map(Value::Object).unwrap_or(Value::Null);
    }
    let space = engine.space().map(|(free, total)| json!({
        "free": free, "total": total, "low": free < crate::LOW_FREE, "full": free < crate::MIN_FREE,
    }));
    Json(json!({
        "jobs": jobs, "folders": folders, "categories": engine.layout.categories(), "unfiled": engine.unfiled(),
        "disk": mounted, "space": space, "trims": engine.trim_list(),
    })).into_response()
}

/// Folder choices for quick-add clients such as the iPhone share sheet.
async fn list_folders(State(engine): State<Shared>) -> Response {
    let folders: Vec<String> = {
        let db = engine.db.lock().unwrap();
        let mut statement = db.prepare("SELECT name FROM folders ORDER BY name COLLATE NOCASE").unwrap();
        statement.query_map([], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
    };
    Json(json!({
        "folders": folders, "categories": engine.layout.categories(), "unfiled": engine.unfiled(),
        "disk": engine.layout.disk_ready(),
    })).into_response()
}

async fn add_folder(State(engine): State<Shared>, Payload(payload): Payload) -> Response {
    let Some(payload) = payload.as_object() else {
        return error(StatusCode::BAD_REQUEST, "invalid_folder");
    };
    let unfiled = engine.unfiled();
    let default = Value::String(unfiled.split_once('/').map(|(c, _)| c.to_string()).unwrap_or_default());
    let category = payload.get("category").unwrap_or(&default);
    let (Some(name), Some(category)) = (payload.get("name").and_then(Value::as_str), category.as_str()) else {
        return error(StatusCode::BAD_REQUEST, "invalid_folder");
    };
    // Older clients send a category. Nested creation sends the full parent path.
    let db = engine.db.lock().unwrap();
    if !crate::files::valid_title(name.trim()) {
        return error(StatusCode::BAD_REQUEST, "invalid_folder");
    }
    if !engine.layout.disk_ready() {
        return error(StatusCode::CONFLICT, "disk");
    }
    if category.contains('/') {
        let registered = db.query_row("SELECT name FROM folders WHERE name=?1", params![category], |r| r.get::<_, String>(0));
        if registered.as_deref().ok() != Some(category) || !engine.layout.safe_folder(category).is_some_and(|p| p.is_dir()) {
            return error(StatusCode::BAD_REQUEST, "invalid_folder");
        }
    } else if !engine.layout.categories().iter().any(|c| c == category) {
        return error(StatusCode::BAD_REQUEST, "invalid_folder");
    }
    let folder = format!("{category}/{}", name.trim());
    let Some(target) = engine.layout.safe_folder(&folder) else {
        return error(StatusCode::BAD_REQUEST, "invalid_folder");
    };
    let exists = db.query_row("SELECT 1 FROM folders WHERE name=?1", params![folder], |_| Ok(())).optional().ok().flatten().is_some();
    if exists {
        return error(StatusCode::CONFLICT, "folder_exists");
    }
    let created = target.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::create_dir(&target));
    match created {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return error(StatusCode::CONFLICT, "folder_exists"),
        Err(_) => return error(StatusCode::CONFLICT, "folder_failed"),
    }
    if db.execute("INSERT INTO folders(name) VALUES(?1)", params![folder]).is_err() {
        let _ = std::fs::remove_dir(&target);
        return error(StatusCode::CONFLICT, "folder_failed");
    }
    (StatusCode::CREATED, Json(json!({ "folder": folder }))).into_response()
}

/// Maps the optional `audio` flag to the stored job kind.
/// Absent, null or `false` means a normal video download; `true` means audio only;
/// any other type is a bad request.
fn requested_kind(payload: &Value) -> Result<&'static str, ()> {
    match payload.get("audio") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Ok("video"),
        Some(Value::Bool(true)) => Ok("audio"),
        Some(_) => Err(()),
    }
}

async fn add_jobs(State(engine): State<Shared>, Payload(payload): Payload) -> Response {
    let Some(text) = payload.get("urls").and_then(Value::as_str) else {
        return error(StatusCode::BAD_REQUEST, "invalid");
    };
    let Ok(kind) = requested_kind(&payload) else {
        return error(StatusCode::BAD_REQUEST, "invalid");
    };
    let parsed = match crate::source::links(text, true) {
        Ok(links) => links,
        Err(code) => return error(StatusCode::BAD_REQUEST, code),
    };
    let mut parsed = crate::source::expand_batch(parsed).await;
    if parsed.iter().any(crate::source::requires_picker) {
        return error(StatusCode::BAD_REQUEST, "playlist_required");
    }
    if !engine.layout.disk_ready() {
        return error(StatusCode::CONFLICT, "disk");
    }
    let unfiled = Value::String(engine.unfiled().to_string());
    let Some(folder) = payload.get("folder").unwrap_or(&unfiled).as_str() else {
        return error(StatusCode::BAD_REQUEST, "invalid_folder");
    };
    // Optional file name; only for a single link, since several videos can't share one name.
    let name = match payload.get("name") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => crate::download::chosen_name(text),
        Some(_) => return error(StatusCode::BAD_REQUEST, "invalid_name"),
    };
    if name.is_some() && parsed.len() > 1 {
        return error(StatusCode::BAD_REQUEST, "invalid_name");
    }
    // `check` is opt-in: apps released before it give up after a few seconds.
    let mut rejected = Vec::new();
    if payload.get("check") == Some(&Value::Bool(true)) {
        let fresh: Vec<_> = {
            let db = engine.db.lock().unwrap();
            if db.query_row("SELECT 1 FROM folders WHERE name=?1", params![folder], |_| Ok(())).is_err() {
                return error(StatusCode::BAD_REQUEST, "invalid_folder");
            }
            parsed.iter().filter(|url| !feeds::known(&db, url, folder, kind)).cloned().collect()
        };
        rejected = check_links(&engine, fresh, kind == "audio").await;
        parsed.retain(|url| !rejected.iter().any(|(bad, _, _)| bad == url));
    }
    let refused: Vec<Value> = rejected.iter().map(|(url, code, stage)| json!({ "url": url.as_str(), "error": code, "stage": stage })).collect();
    if let (true, Some((_, code, _))) = (parsed.is_empty(), rejected.first()) {
        return (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "error": code, "rejected": refused }))).into_response();
    }
    let mut db = engine.db.lock().unwrap();
    let registered: Option<String> = db.query_row("SELECT name FROM folders WHERE name=?1", params![folder], |r| r.get(0)).optional().ok().flatten();
    let Some(folder) = registered else {
        return error(StatusCode::BAD_REQUEST, "invalid_folder");
    };
    let Ok(tx) = db.transaction() else {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "invalid");
    };
    let mut added = 0;
    for address in &parsed {
        match feeds::enqueue(&tx, address, &folder, kind, name.as_deref()) {
            Ok(true) => added += 1,
            Ok(false) => (),
            Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "invalid"),
        }
    }
    if tx.commit().is_err() {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "invalid");
    }
    // Echo the created kind so clients can confirm an audio-only request was
    // honoured; older hosts omit it, which the client reads as "host too old".
    (StatusCode::CREATED, Json(json!({ "ok": true, "kind": kind, "added": added, "skipped": parsed.len() - added, "rejected": refused }))).into_response()
}

/// Report definite failures with the stage that refused the link.
async fn check_links(engine: &Shared, urls: Vec<url::Url>, audio: bool) -> Vec<(url::Url, &'static str, &'static str)> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    let mut tasks = tokio::task::JoinSet::new();
    for url in urls {
        let engine = engine.clone();
        tasks.spawn(async move {
            let permit = tokio::time::timeout_at(deadline, SLOTS.acquire()).await.ok()?.ok()?;
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let policy = Arc::new(crate::proxy::Policy::production());
                let mut stage = "extractor";
                crate::download::check_with_stage(&engine.tools, url.as_str(), audio, policy, left, &engine.stopping, &mut stage)
                    .map(|code| (url, code, stage))
            }).await.ok()?
        });
    }
    let mut rejected = Vec::new();
    while let Some(result) = tasks.join_next().await {
        rejected.extend(result.ok().flatten());
    }
    rejected
}

fn outcome(result: crate::manage::Outcome) -> Response {
    match result {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err("missing") => error(StatusCode::NOT_FOUND, "missing"),
        Err(code) if code.starts_with("invalid") => error(StatusCode::BAD_REQUEST, code),
        Err(code) => error(StatusCode::CONFLICT, code),
    }
}

/// Renames a finished video ({"name"}) and/or moves it to another folder ({"folder"}).
async fn edit_job(State(engine): State<Shared>, Params(job_id): Params<String>, Payload(payload): Payload) -> Response {
    let field = |key: &str| match payload.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(error(StatusCode::BAD_REQUEST, if key == "name" { "invalid_name" } else { "invalid_folder" })),
    };
    let (name, folder) = match (field("name"), field("folder")) {
        (Ok(name), Ok(folder)) => (name, folder),
        (Err(response), _) | (_, Err(response)) => return response,
    };
    if name.is_none() && folder.is_none() {
        return error(StatusCode::BAD_REQUEST, "invalid");
    }
    let engine = engine.clone();
    let result = tokio::task::spawn_blocking(move || {
        if let Some(folder) = folder {
            engine.move_job(&job_id, &folder)?;
        }
        if let Some(name) = name {
            engine.rename_job(&job_id, &name)?;
        }
        Ok(())
    }).await.unwrap_or(Err("job_changed"));
    outcome(result)
}

/// Renames ({"folder", "name"}) or deletes ({"folder"}) a folder.
async fn change_folder(State(engine): State<Shared>, Params(action): Params<String>, Payload(payload): Payload) -> Response {
    let Some(folder) = payload.get("folder").and_then(Value::as_str).map(str::to_string) else {
        return error(StatusCode::BAD_REQUEST, "invalid_folder");
    };
    let name = payload.get("name").and_then(Value::as_str).map(str::to_string);
    let engine = engine.clone();
    let result = match (action.as_str(), name) {
        ("rename", Some(name)) => tokio::task::spawn_blocking(move || engine.rename_folder(&folder, &name)).await,
        ("delete", _) => tokio::task::spawn_blocking(move || engine.delete_folder(&folder)).await,
        _ => return error(StatusCode::NOT_FOUND, "missing"),
    };
    outcome(result.unwrap_or(Err("job_changed")))
}

/// Adds ({"name"}), renames ({"category", "name"}) or deletes an empty ({"category"}) category.
async fn change_category(State(engine): State<Shared>, Params(action): Params<String>, Payload(payload): Payload) -> Response {
    let text = |key: &str| payload.get(key).and_then(Value::as_str).map(str::to_string);
    let engine = engine.clone();
    let result = match (action.as_str(), text("category"), text("name")) {
        ("add", _, Some(name)) => tokio::task::spawn_blocking(move || engine.add_category(&name)).await,
        ("rename", Some(category), Some(name)) => tokio::task::spawn_blocking(move || engine.rename_category(&category, &name)).await,
        ("delete", Some(category), _) => tokio::task::spawn_blocking(move || engine.delete_category(&category)).await,
        ("add" | "rename" | "delete", ..) => return error(StatusCode::BAD_REQUEST, "invalid_category"),
        _ => return error(StatusCode::NOT_FOUND, "missing"),
    };
    outcome(result.unwrap_or(Err("job_changed")))
}

async fn change_job(State(engine): State<Shared>, Params((job_id, action)): Params<(String, String)>) -> Response {
    if action == "delete" {
        let engine = engine.clone();
        return outcome(tokio::task::spawn_blocking(move || engine.delete_job(&job_id)).await.unwrap_or(Err("job_changed")));
    }
    let db = engine.db.lock().unwrap();
    let Some(status) = engine.status(&db, &job_id) else {
        return error(StatusCode::NOT_FOUND, "missing");
    };
    let mut queue = engine.queue.lock().unwrap();
    let control = queue.processes.get(&job_id).cloned();
    let stop = |control: Option<Arc<crate::download::Control>>| {
        if let Some(control) = control {
            std::thread::spawn(move || control.cancel());
        }
    };
    match (action.as_str(), status.as_str()) {
        ("cancel", "running" | "queued") => {
            let next = if status == "running" { "canceling" } else { "canceled" };
            let _ = db.execute("UPDATE jobs SET status=?1 WHERE id=?2", params![next, job_id]);
            stop(control);
        }
        ("remove", "running" | "queued" | "canceling" | "canceled" | "failed") => {
            let _ = db.execute("UPDATE jobs SET status='removing' WHERE id=?1", params![job_id]);
            if status == "running" {
                stop(control);
            }
        }
        ("retry", "canceled" | "failed") => {
            if !engine.layout.disk_ready() {
                return error(StatusCode::CONFLICT, "disk");
            }
            if db.query_row("SELECT EXISTS(SELECT 1 FROM jobs a JOIN jobs b
                ON a.source_key=b.source_key AND a.kind=b.kind AND a.folder=b.folder
                WHERE a.id=? AND b.status IN ('queued','running','saving','done'))",
                [&job_id], |r| r.get::<_,bool>(0)).unwrap_or(true) {
                return error(StatusCode::CONFLICT, "duplicate");
            }
            queue.progress.remove(&job_id);
            let _ = db.execute("UPDATE jobs SET status='queued', error=NULL WHERE id=?1", params![job_id]);
        }
        _ => return error(StatusCode::CONFLICT, "job_changed"),
    }
    Json(json!({ "ok": true })).into_response()
}

/// The masked, size-capped diagnostic log stored for a failed job, fetched on
/// demand for the "view diagnostics / copy" entry. Returns an empty log (not an
/// error) when a job has none, so clients can show a plain "no diagnostics" state.
async fn job_diagnostics(State(engine): State<Shared>, Params(job_id): Params<String>) -> Response {
    let (log, reason): (Option<String>, Option<String>) = {
        let db = engine.db.lock().unwrap();
        db.query_row("SELECT diagnostics, error FROM jobs WHERE id=?1", params![job_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .ok()
            .flatten()
            .unwrap_or((None, None))
    };
    let reason_text = reason.as_deref().and_then(|code| engine.reason_text(code));
    // The stored log is already masked when written; mask again on the way out so
    // a secret can never leak even if some future path stored one unmasked.
    let log = crate::diagnostics::mask(&log.unwrap_or_default());
    Json(json!({ "log": log, "error": reason, "reason": reason_text })).into_response()
}

/// Resolves a finished job's file (or a legacy library entry) inside the library.
fn get_file(engine: &Engine, job_id: &str, position: &str) -> Result<(PathBuf, String, String), Response> {
    let missing = || error(StatusCode::NOT_FOUND, "missing");
    let position: usize = position.parse().map_err(|_| missing())?;
    let found = engine.locate(job_id, position).ok_or_else(missing)?;
    Ok((found.path, found.title, found.folder))
}

fn device_id(context: &Context) -> String {
    context.device.as_ref().map(|d| d.id.clone()).unwrap_or_default()
}

async fn download_file(State(engine): State<Shared>, Extension(context): Extension<Context>,
                       Params((job_id, position)): Params<(String, String)>, headers: HeaderMap) -> Response {
    match get_file(&engine, &job_id, &position) {
        Ok((source, _, _)) => {
            let mime = files::media_type(&source).unwrap_or("application/octet-stream");
            media(engine, device_id(&context), source, mime, true, &headers).await
        }
        Err(response) => response,
    }
}

/// Natural order so "第 2 集" comes before "第 10 集".
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let split = |text: &str| -> Vec<(bool, String)> {
        let mut parts: Vec<(bool, String)> = Vec::new();
        for c in text.chars() {
            let digit = c.is_ascii_digit();
            match parts.last_mut() {
                Some((kind, part)) if *kind == digit => part.push(c),
                _ => parts.push((digit, c.to_string())),
            }
        }
        parts
    };
    let (left, right) = (split(&a.to_lowercase()), split(&b.to_lowercase()));
    for ((da, pa), (db, pb)) in left.iter().zip(right.iter()) {
        let order = if *da && *db {
            pa.trim_start_matches('0').len().cmp(&pb.trim_start_matches('0').len()).then_with(|| pa.trim_start_matches('0').cmp(pb.trim_start_matches('0')))
        } else {
            pa.cmp(pb)
        };
        if order != std::cmp::Ordering::Equal {
            return order;
        }
    }
    left.len().cmp(&right.len())
}

async fn watch(State(engine): State<Shared>, Params((job_id, position)): Params<(String, String)>) -> Response {
    let (source, title, folder) = match get_file(&engine, &job_id, &position) {
        Ok(found) => found,
        Err(response) => return response,
    };
    let position: usize = position.parse().unwrap_or(0);
    let ready = engine.media.ready(&source);
    let original = files::media_type(&source).is_some();
    if !original && !ready.contains(&Variant::Compat) {
        return error(StatusCode::NOT_FOUND, "missing");
    }
    let resume: f64 = {
        let db = engine.db.lock().unwrap();
        db.query_row(
            "SELECT seconds,duration FROM device_progress WHERE job_id=?1 AND position=?2 ORDER BY updated_at DESC LIMIT 1",
            params![job_id, position as i64],
            |r| Ok((r.get::<_, f64>(0)?, r.get::<_, f64>(1)?)),
        )
        .optional()
        .ok()
        .flatten()
        .filter(|(seconds, duration)| *duration <= 0.0 || seconds / duration < 0.95)
        .map_or(0.0, |(seconds, _)| seconds)
    };
    // Next episode in the same folder, in natural title order.
    let mut siblings: Vec<_> = engine.finished().into_iter().filter(|(_, _, _, f)| *f == folder).collect();
    siblings.sort_by(|a, b| natural(&a.2, &b.2).then(a.1.cmp(&b.1)));
    let next = siblings.iter().position(|(id, p, _, _)| *id == job_id && *p == position)
        .and_then(|index| siblings.get(index + 1))
        .map(|(id, p, t, _)| format!(r#"<a class="btn small primary" id="next-link" href="/watch/{}/{}">{} · {}</a>"#,
            escape(id), p, escape(engine.locale["next"].as_str().unwrap_or("")), escape(t)))
        .unwrap_or_default();
    let names: Vec<&str> = ready.iter().map(|v| match v { Variant::Compat => "compat", Variant::Compact => "compact" }).collect();
    render(&engine, include_str!("../web/templates/watch.html"), &[
        ("title", escape(&title)),
        ("folder", escape(&folder.replace('/', " / "))),
        ("back_url", escape(&format!("/?folder={}", utf8_percent_encode(&folder, QUERY)))),
        ("stream_url", escape(&format!("/stream/{job_id}/{position}"))),
        ("file_url", escape(&format!("/files/{job_id}/{position}"))),
        ("job_id", escape(&job_id)),
        ("position", position.to_string()),
        ("resume", format!("{resume:.1}")),
        ("variants", names.join(",")),
        ("original", if original { "1".into() } else { "0".into() }),
        ("kind", if files::audio_type(&source).is_some() { "audio".into() } else { "video".into() }),
        ("next_link", next),
    ])
}

#[derive(serde::Deserialize)]
struct StreamQuery {
    q: Option<String>,
}

async fn stream(State(engine): State<Shared>, Extension(context): Extension<Context>,
                Params((job_id, position)): Params<(String, String)>, Query(query): Query<StreamQuery>, headers: HeaderMap) -> Response {
    let source = match get_file(&engine, &job_id, &position) {
        Ok((source, _, _)) => source,
        Err(response) => return response,
    };
    if let Some(variant) = query.q.as_deref().and_then(Variant::parse) {
        if let Some(path) = engine.media.variant_path(&source, variant).filter(|p| p.is_file()) {
            return media(engine, device_id(&context), path, "video/mp4", false, &headers).await;
        }
        // Audio-only files never get transcoded variants, yet some clients (older
        // iPhone builds) always request one; the original is already phone-friendly,
        // so serve it instead of 404. Video keeps 404ing when its variant is absent.
        if let Some(mime) = files::audio_type(&source) {
            return media(engine, device_id(&context), source, mime, false, &headers).await;
        }
        return error(StatusCode::NOT_FOUND, "missing");
    }
    // Older clients infer playability from the MP4 extension alone. A cached
    // compatibility track means the actual codec needs conversion (e.g. VP9).
    // Keep explicit quality requests and /files original downloads unchanged.
    if query.q.is_none() && files::audio_type(&source).is_none() {
        if let Some(path) = engine.media.variant_path(&source, Variant::Compat).filter(|p| p.is_file()) {
            return media(engine, device_id(&context), path, "video/mp4", false, &headers).await;
        }
    }
    match files::media_type(&source) {
        Some(mime) => media(engine, device_id(&context), source, mime, false, &headers).await,
        None => error(StatusCode::NOT_FOUND, "missing"),
    }
}

async fn thumbnail(State(engine): State<Shared>, Params((job_id, position)): Params<(String, String)>) -> Response {
    let source = match get_file(&engine, &job_id, &position) {
        Ok((source, _, _)) => source,
        Err(response) => return response,
    };
    static SLOTS: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    let _slot = SLOTS.get_or_init(|| tokio::sync::Semaphore::new(2)).acquire().await;
    let worker = engine.clone();
    let path = tokio::task::spawn_blocking(move || worker.media.thumbnail(&source)).await.ok().flatten();
    match path.and_then(|path| std::fs::read(path).ok()) {
        Some(bytes) => ([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "private, max-age=86400")], bytes).into_response(),
        None => error(StatusCode::NOT_FOUND, "missing"),
    }
}

async fn save_progress(State(engine): State<Shared>, Extension(context): Extension<Context>, Payload(payload): Payload) -> Response {
    let (Some(id), Some(position), Some(seconds), Some(duration)) = (
        payload["id"].as_str(), payload["position"].as_u64(), payload["seconds"].as_f64(), payload["duration"].as_f64(),
    ) else {
        return error(StatusCode::BAD_REQUEST, "invalid");
    };
    if !(seconds.is_finite() && duration.is_finite() && seconds >= 0.0 && duration >= 0.0) || engine.locate(id, position as usize).is_none() {
        return error(StatusCode::BAD_REQUEST, "invalid");
    }
    let now = devices::now();
    // The position is stored per device. An offline client may upload the moment it
    // actually watched (its `updated_at`, in seconds); without one, use the server's
    // clock. The write is monotonic per device, so a late upload of an older session
    // never overwrites a newer position for that device.
    //
    // Clamp a client timestamp to the server clock (allowing a few seconds of benign
    // skew): a device whose clock is set far in the future would otherwise win forever
    // under newest-wins, permanently holding the household's resume point and freezing
    // that device's own progress. A couple of seconds of tolerance keeps slightly-ahead
    // clocks from being pinned behind the server's.
    const CLOCK_SKEW: i64 = 5;
    let device = device_id(&context);
    let requested = payload["updated_at"].as_i64().filter(|v| *v > 0).unwrap_or(now);
    // Cap at the server clock; keep timestamps within a few seconds ahead (benign skew).
    let updated_at = if requested > now + CLOCK_SKEW { now } else { requested };
    let db = engine.db.lock().unwrap();
    let _ = db.execute(
        "INSERT INTO device_progress(job_id,position,device_id,seconds,duration,updated_at) VALUES(?1,?2,?3,?4,?5,?6)
         ON CONFLICT(job_id,position,device_id) DO UPDATE SET
            seconds=excluded.seconds, duration=excluded.duration, updated_at=excluded.updated_at
         WHERE excluded.updated_at > device_progress.updated_at",
        params![id, position as i64, device, seconds, duration, updated_at],
    );
    // Playback quality samples (start-up time and stalls) for M5 measurements.
    if let Some(metrics) = payload.get("metrics").and_then(Value::as_object) {
        let network: Option<String> = metrics.get("network").and_then(Value::as_str).map(|n| n.chars().take(16).collect());
        let variant: Option<String> = metrics.get("variant").and_then(Value::as_str).and_then(Variant::parse).map(|v| format!("{v:?}").to_lowercase());
        let _ = db.execute(
            "INSERT INTO playback(job_id,position,variant,startup_ms,stalls,stall_ms,network,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![id, position as i64, variant, metrics.get("startup_ms").and_then(Value::as_i64),
                    metrics.get("stalls").and_then(Value::as_i64).unwrap_or(0), metrics.get("stall_ms").and_then(Value::as_i64).unwrap_or(0),
                    network, now],
        );
    }
    Json(json!({ "ok": true })).into_response()
}

/// Host-wide player settings readable by any paired device. Currently just
/// whether downloads label skippable in-video segments as chapters.
async fn get_settings(State(engine): State<Shared>) -> Response {
    Json(json!({ "sponsorblock": engine.sponsorblock_enabled() })).into_response()
}

/// Updates host-wide settings (owner only). Only `sponsorblock` (a boolean) is
/// accepted; it toggles whether new downloads mark skippable segments.
async fn set_settings(State(engine): State<Shared>, Extension(context): Extension<Context>, Payload(payload): Payload) -> Response {
    if let Err(response) = owner(&context) {
        return response;
    }
    let Some(enabled) = payload["sponsorblock"].as_bool() else {
        return error(StatusCode::BAD_REQUEST, "invalid");
    };
    let db = engine.db.lock().unwrap();
    let _ = db.execute(
        "INSERT INTO meta(key,value) VALUES('sponsorblock',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![if enabled { "1" } else { "0" }],
    );
    Json(json!({ "ok": true, "sponsorblock": enabled })).into_response()
}

/// Sites this computer has a sign-in for (owner only). Cookies are never returned.
async fn list_logins(State(engine): State<Shared>, Extension(context): Extension<Context>) -> Response {
    if let Err(response) = owner(&context) {
        return response;
    }
    logins(&engine, Ok(()))
}

fn login_dir(engine: &Engine) -> &std::path::Path {
    engine.tools.logins.as_deref().expect("the engine always has a state folder")
}

fn logins(engine: &Engine, changed: Result<(), &'static str>) -> Response {
    match changed {
        Ok(()) => Json(json!({ "sites": crate::login::sites(login_dir(engine)) })).into_response(),
        Err(code @ "state_unwritable") => error(StatusCode::INTERNAL_SERVER_ERROR, code),
        Err(code) => error(StatusCode::BAD_REQUEST, code),
    }
}

/// Imports a `cookies.txt` (owner only): `{"cookies": "<file text>"}`.
async fn import_login(State(engine): State<Shared>, Extension(context): Extension<Context>, request: Request) -> Response {
    if let Err(response) = owner(&context) {
        return response;
    }
    // JSON escapes tabs and line breaks, so the body is somewhat larger than the file.
    let Ok(body) = axum::body::to_bytes(request.into_body(), 2 * crate::login::MAX_BYTES).await else {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "login_file_sites");
    };
    let value: Value = serde_json::from_slice(&body).unwrap_or_default();
    let text = value["cookies"].as_str().unwrap_or("");
    if text.len() > crate::login::MAX_BYTES {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "login_file_sites");
    }
    let _one_at_a_time = LOGINS.lock().unwrap();
    logins(&engine, crate::login::import(login_dir(&engine), text))
}

async fn remove_login(State(engine): State<Shared>, Extension(context): Extension<Context>, Payload(payload): Payload) -> Response {
    if let Err(response) = owner(&context) {
        return response;
    }
    let _one_at_a_time = LOGINS.lock().unwrap();
    logins(&engine, crate::login::remove(login_dir(&engine), payload["site"].as_str().unwrap_or("")))
}

static LOGINS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Chapters of one finished file (native chapters and any skippable segments),
/// earliest first. `kind` is "chapter" or "skip"; a skip chapter has no title.
async fn list_chapters(State(engine): State<Shared>, Params((job_id, position)): Params<(String, String)>) -> Response {
    let Ok(position) = position.parse::<i64>() else {
        return error(StatusCode::BAD_REQUEST, "invalid");
    };
    let db = engine.db.lock().unwrap();
    let mut statement = db
        .prepare("SELECT start_seconds,end_seconds,title,kind FROM chapters WHERE job_id=?1 AND position=?2 ORDER BY start_seconds")
        .unwrap();
    let rows = statement.query_map(params![job_id, position], |r| {
        Ok(json!({ "start": r.get::<_, f64>(0)?, "end": r.get::<_, f64>(1)?,
                   "title": r.get::<_, String>(2)?, "kind": r.get::<_, String>(3)? }))
    });
    let chapters: Vec<Value> = rows.into_iter().flatten().flatten().collect();
    Json(json!({ "chapters": chapters })).into_response()
}

/// Longest note kept for a bookmark (Unicode scalar values); longer notes are
/// truncated. Bounds the row size so the SQLite file can't be grown by huge notes.
const MAX_NOTE: usize = 500;

/// Most bookmarks kept per file (one `(job_id, position)`). Bounds how much a
/// single video's bookmarks can grow the SQLite file; adding past this is refused.
const MAX_BOOKMARKS: i64 = 500;

/// Strips control characters from a bookmark note so stored labels stay a single
/// clean line: drops C0/C1 controls (including newlines and tabs) and caps the
/// result at [`MAX_NOTE`] scalar values.
fn clean_note(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).take(MAX_NOTE).collect()
}

/// One bookmark row as returned to clients.
fn bookmark_json(id: String, seconds: f64, note: String, updated_at: i64) -> Value {
    json!({ "id": id, "seconds": seconds, "note": note, "updated_at": updated_at })
}

/// Bookmarks of one finished file, earliest timestamp first. Listing does not
/// require the file to still exist (a just-removed file's bookmarks are cleared
/// by the library sync); it simply returns whatever rows are stored.
async fn list_bookmarks(State(engine): State<Shared>, Params((job_id, position)): Params<(String, String)>) -> Response {
    let Ok(position) = position.parse::<i64>() else {
        return error(StatusCode::BAD_REQUEST, "invalid");
    };
    let db = engine.db.lock().unwrap();
    let mut statement = db
        .prepare("SELECT id,seconds,note,updated_at FROM bookmarks WHERE job_id=?1 AND position=?2 ORDER BY seconds")
        .unwrap();
    let rows = statement.query_map(params![job_id, position], |r| {
        Ok(bookmark_json(r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
    });
    let bookmarks: Vec<Value> = rows.into_iter().flatten().flatten().collect();
    Json(json!({ "bookmarks": bookmarks })).into_response()
}

/// Adds a bookmark at `seconds` with an optional `note` to a finished file.
async fn add_bookmark(State(engine): State<Shared>, Params((job_id, position)): Params<(String, String)>, Payload(payload): Payload) -> Response {
    let (Ok(position), Some(seconds)) = (position.parse::<usize>(), payload["seconds"].as_f64()) else {
        return error(StatusCode::BAD_REQUEST, "invalid");
    };
    if !(seconds.is_finite() && seconds >= 0.0) || engine.locate(&job_id, position).is_none() {
        return error(StatusCode::BAD_REQUEST, "invalid");
    }
    let note: String = clean_note(payload["note"].as_str().unwrap_or(""));
    let id = devices::token(16);
    let now = devices::now();
    let db = engine.db.lock().unwrap();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM bookmarks WHERE job_id=?1 AND position=?2",
            params![job_id, position as i64],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if count >= MAX_BOOKMARKS {
        return error(StatusCode::CONFLICT, "too_many_bookmarks");
    }
    if db
        .execute(
            "INSERT INTO bookmarks(id,job_id,position,seconds,note,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?6)",
            params![id, job_id, position as i64, seconds, note, now],
        )
        .is_err()
    {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "state_unwritable");
    }
    Json(bookmark_json(id, seconds, note, now)).into_response()
}

/// Edits (`edit`: new `note` and/or `seconds`) or removes (`delete`) one bookmark
/// by its id. A bookmark that does not exist yields 404.
async fn change_bookmark(State(engine): State<Shared>, Params((bookmark_id, action)): Params<(String, String)>, Payload(payload): Payload) -> Response {
    let db = engine.db.lock().unwrap();
    let changed = match action.as_str() {
        "delete" => db.execute("DELETE FROM bookmarks WHERE id=?1", params![bookmark_id]).unwrap_or(0),
        "edit" => {
            let note: Option<String> = payload["note"].as_str().map(clean_note);
            let seconds = payload["seconds"].as_f64().filter(|s| s.is_finite() && *s >= 0.0);
            if note.is_none() && seconds.is_none() {
                return error(StatusCode::BAD_REQUEST, "invalid");
            }
            db.execute(
                "UPDATE bookmarks SET note=COALESCE(?2,note), seconds=COALESCE(?3,seconds), updated_at=?4 WHERE id=?1",
                params![bookmark_id, note, seconds, devices::now()],
            )
            .unwrap_or(0)
        }
        _ => return error(StatusCode::BAD_REQUEST, "invalid"),
    };
    if changed == 0 {
        return error(StatusCode::NOT_FOUND, "missing");
    }
    Json(json!({ "ok": true })).into_response()
}

/// Progress of the latest cut of a file.
async fn trim_status(State(engine): State<Shared>, Params((job_id, position)): Params<(String, usize)>) -> Response {
    Json(engine.trim_status(&job_id, position)).into_response()
}

/// Cuts time ranges out of a finished video, replacing it:
/// `{"cuts": [[start, end], …], "duration": length the viewer sees}`, in seconds.
/// `{"keep": [start, end], "name": …, "duration": …}` saves that range as a new video instead.
async fn start_trim(State(engine): State<Shared>, Params((job_id, position)): Params<(String, usize)>, Payload(payload): Payload) -> Response {
    let seen = payload["duration"].as_f64();
    if payload.get("keep").is_some() {
        let Ok(keep) = serde_json::from_value::<(f64, f64)>(payload["keep"].clone()) else {
            return error(StatusCode::BAD_REQUEST, "invalid_trim");
        };
        let name = payload["name"].as_str().unwrap_or("").to_string();
        return outcome(tokio::task::spawn_blocking(move || engine.start_clip(&job_id, position, keep, &name, seen)).await.unwrap_or(Err("trim_failed")));
    }
    let Ok(cuts) = serde_json::from_value::<Vec<(f64, f64)>>(payload["cuts"].clone()) else {
        return error(StatusCode::BAD_REQUEST, "invalid_trim");
    };
    outcome(tokio::task::spawn_blocking(move || engine.start_trim(&job_id, position, &cuts, seen)).await.unwrap_or(Err("trim_failed")))
}

async fn cancel_trim(State(engine): State<Shared>, Params((job_id, position)): Params<(String, usize)>) -> Response {
    outcome(engine.cancel_trim(&job_id, position))
}

/// Cancels a cut in the activity list or removes a settled one from it.
async fn change_trim(State(engine): State<Shared>, Params((trim_id, action)): Params<(String, String)>) -> Response {
    outcome(engine.change_trim(&trim_id, &action))
}

async fn manifest(State(engine): State<Shared>) -> Response {
    let name = engine.locale["app"].as_str().unwrap_or("Reelden");
    let body = json!({
        "name": name, "short_name": name, "start_url": "/", "scope": "/", "display": "standalone",
        "background_color": "#09090b", "theme_color": "#09090b", "lang": "zh-Hant",
        "icons": [
            { "src": "/static/icon-192.png", "sizes": "192x192", "type": "image/png" },
            { "src": "/static/icon-512.png", "sizes": "512x512", "type": "image/png", "purpose": "any maskable" }
        ],
        // Android / desktop share sheet: shared links land in the add form.
        "share_target": { "action": "/", "method": "GET", "enctype": "application/x-www-form-urlencoded", "params": { "title": "add_title", "text": "add_text", "url": "add" } }
    });
    ([(header::CONTENT_TYPE, "application/manifest+json")], body.to_string()).into_response()
}

/// Parses a single `bytes=` range; `Err(())` means unsatisfiable.
fn byte_range(value: &str, size: u64) -> Option<Result<(u64, u64), ()>> {
    let spec = value.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None;
    }
    let (start, end) = spec.split_once('-')?;
    let range = match (start.trim(), end.trim()) {
        ("", suffix) => {
            let length: u64 = suffix.parse().ok()?;
            if length == 0 || size == 0 { return Some(Err(())); }
            (size.saturating_sub(length), size - 1)
        }
        (start, end) => {
            let start: u64 = start.parse().ok()?;
            let end: u64 = if end.is_empty() { size.saturating_sub(1) } else { end.parse().ok()? };
            if start >= size || end < start { return Some(Err(())); }
            (start, end.min(size - 1))
        }
    };
    Some(Ok(range))
}

/// Sends a file with HTTP Range support. While sending, the device is checked
/// twice a second so revoking a device also stops streams already playing.
async fn media(engine: Shared, device: String, path: PathBuf, mime: &str, attachment: bool, headers: &HeaderMap) -> Response {
    let Ok(meta) = tokio::fs::metadata(&path).await else {
        return error(StatusCode::NOT_FOUND, "missing");
    };
    let size = meta.len();
    let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let etag = format!("\"{modified:x}-{size:x}\"");
    let if_range_ok = headers.get(header::IF_RANGE).and_then(|v| v.to_str().ok()).is_none_or(|v| v == etag);
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok()).filter(|_| if_range_ok).and_then(|v| byte_range(v, size));
    let (status, start, end) = match range {
        Some(Err(())) => {
            return (StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{size}"))]).into_response();
        }
        Some(Ok((start, end))) => (StatusCode::PARTIAL_CONTENT, start, end),
        None => (StatusCode::OK, 0, size.saturating_sub(1)),
    };
    let length = if size == 0 { 0 } else { end - start + 1 };
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("video").to_string();
    let (sender, receiver) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
    tokio::spawn(async move {
        let Ok(mut file) = tokio::fs::File::open(&path).await else { return };
        if file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
            return;
        }
        let mut remaining = length;
        let mut checked = Instant::now() - Duration::from_secs(1);
        let mut buffer = vec![0u8; 256 * 1024];
        while remaining > 0 {
            if checked.elapsed() >= Duration::from_millis(500) {
                if !engine.devices.lock().unwrap().active(&device) {
                    break;
                }
                checked = Instant::now();
            }
            let want = remaining.min(buffer.len() as u64) as usize;
            match file.read(&mut buffer[..want]).await {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    remaining -= read as u64;
                    if sender.send(Ok(Bytes::copy_from_slice(&buffer[..read]))).await.is_err() {
                        break;
                    }
                }
            }
        }
    });
    let mut response = Response::new(Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(receiver)));
    *response.status_mut() = status;
    let out = response.headers_mut();
    out.insert(header::CONTENT_TYPE, HeaderValue::from_str(mime).unwrap_or(HeaderValue::from_static("application/octet-stream")));
    out.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    out.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(value) = HeaderValue::from_str(&etag) {
        out.insert(header::ETAG, value);
    }
    if status == StatusCode::PARTIAL_CONTENT {
        out.insert(header::CONTENT_RANGE, HeaderValue::from_str(&format!("bytes {start}-{end}/{size}")).unwrap());
    }
    if attachment {
        let fallback: String = name.chars().map(|c| if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' { c } else { '_' }).collect();
        let value = format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{}", utf8_percent_encode(&name, QUERY));
        if let Ok(value) = HeaderValue::from_str(&value) {
            out.insert(header::CONTENT_DISPOSITION, value);
        }
    }
    response
}

async fn pair(State(engine): State<Shared>) -> Response {
    render(&engine, include_str!("../web/templates/pair.html"), &[])
}

fn pairing_fields<'a>(payload: &'a Value, keys: &[&str]) -> Result<&'a Map<String, Value>, Response> {
    let object = payload.as_object().ok_or_else(|| error(StatusCode::BAD_REQUEST, "invalid"))?;
    for key in keys {
        let length = if *key == "id" { 32 } else { 64 };
        if !object.get(*key).and_then(Value::as_str).is_some_and(|v| devices::is_hex(v, length)) {
            return Err(error(StatusCode::BAD_REQUEST, "invalid"));
        }
    }
    Ok(object)
}

fn pairing_response(result: devices::PairingStatus, claim: &str) -> Response {
    let mut response = Json(json!({ "status": result.status, "expires_at": result.expires_at })).into_response();
    if let Some(device) = result.device {
        if let Some(value) = device_cookie(claim, device.expires_at) {
            response.headers_mut().insert(header::SET_COOKIE, value);
        }
    }
    response
}

async fn claim_device(State(engine): State<Shared>, Payload(payload): Payload) -> Response {
    let fields = match pairing_fields(&payload, &["id", "token", "claim"]) {
        Ok(fields) => fields,
        Err(response) => return response,
    };
    let field = |key: &str| fields[key].as_str().unwrap_or("");
    let name = fields.get("name").and_then(Value::as_str);
    let result = engine.devices.lock().unwrap().claim(field("id"), field("token"), field("claim"), name);
    match result {
        Ok(status) => pairing_response(status, field("claim")),
        Err(e) => device_error(e),
    }
}

async fn pairing_status(State(engine): State<Shared>, Payload(payload): Payload) -> Response {
    let fields = match pairing_fields(&payload, &["id", "claim"]) {
        Ok(fields) => fields,
        Err(response) => return response,
    };
    let claim = fields["claim"].as_str().unwrap_or("");
    let result = engine.devices.lock().unwrap().status(fields["id"].as_str().unwrap_or(""), claim);
    match result {
        Ok(status) => pairing_response(status, claim),
        Err(e) => device_error(e),
    }
}

async fn device_settings(State(engine): State<Shared>, Extension(context): Extension<Context>) -> Response {
    match owner(&context) {
        Ok(_) => render(&engine, include_str!("../web/templates/devices.html"), &[]),
        Err(response) => response,
    }
}

async fn list_devices(State(engine): State<Shared>, Extension(context): Extension<Context>) -> Response {
    let owner = match owner(&context) {
        Ok(owner) => owner,
        Err(response) => return response,
    };
    let result = engine.devices.lock().unwrap().listing(Some(&owner.id));
    match result {
        Ok(listing) => Json(json!({ "devices": listing.devices, "invitations": listing.invitations, "current_id": owner.id })).into_response(),
        Err(e) => device_error(e),
    }
}

async fn invite_device(State(engine): State<Shared>, Extension(context): Extension<Context>) -> Response {
    let owner = match owner(&context) {
        Ok(owner) => owner,
        Err(response) => return response,
    };
    // Invite on the address the owner is using, falling back to the primary one.
    let origin = if engine.origins.contains(&context.origin) { Some(context.origin.clone()) } else { engine.public_url.clone() };
    let Some(origin) = origin else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "pairing_unconfigured");
    };
    let invitation = engine.devices.lock().unwrap().invite(&origin, Some(&owner.id), Role::Member);
    let invitation = match invitation {
        Ok(invitation) => invitation,
        Err(e) => return device_error(e),
    };
    let qr = video_core::qr_svg(&invitation.url).unwrap_or_default();
    let qr = format!("data:image/svg+xml;base64,{}", base64::engine::general_purpose::STANDARD.encode(qr));
    (StatusCode::CREATED, Json(json!({ "id": invitation.id, "expires_at": invitation.expires_at, "url": invitation.url, "qr": qr })))
        .into_response()
}

async fn decide_pairing(State(engine): State<Shared>, Extension(context): Extension<Context>,
                        Params((invite_id, action)): Params<(String, String)>) -> Response {
    let owner = match owner(&context) {
        Ok(owner) => owner,
        Err(response) => return response,
    };
    if action != "approve" && action != "cancel" {
        return error(StatusCode::NOT_FOUND, "missing");
    }
    let result = engine.devices.lock().unwrap().decide(Some(&owner.id), &invite_id, action == "approve");
    match result {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => device_error(e),
    }
}

async fn revoke_device(State(engine): State<Shared>, Extension(context): Extension<Context>,
                       Params(device_id): Params<String>) -> Response {
    let owner = match owner(&context) {
        Ok(owner) => owner,
        Err(response) => return response,
    };
    let result = engine.devices.lock().unwrap().revoke(Some(&owner.id), &device_id);
    match result {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => device_error(e),
    }
}

async fn static_file(Params(name): Params<String>) -> Response {
    let (body, mime) = match name.as_str() {
        "app.css" => (include_str!("../web/static/app.css"), "text/css; charset=utf-8"),
        "app.js" => (include_str!("../web/static/app.js"), "text/javascript; charset=utf-8"),
        "device-api.js" => (include_str!("../web/static/device-api.js"), "text/javascript; charset=utf-8"),
        "devices.js" => (include_str!("../web/static/devices.js"), "text/javascript; charset=utf-8"),
        "pair.js" => (include_str!("../web/static/pair.js"), "text/javascript; charset=utf-8"),
        "watch.js" => (include_str!("../web/static/watch.js"), "text/javascript; charset=utf-8"),
        "icon-192.png" | "icon-512.png" | "apple-touch-icon.png" => {
            let bytes: &'static [u8] = match name.as_str() {
                "icon-192.png" => include_bytes!("../web/static/icon-192.png"),
                "icon-512.png" => include_bytes!("../web/static/icon-512.png"),
                _ => include_bytes!("../web/static/apple-touch-icon.png"),
            };
            return ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "public, max-age=604800")], bytes).into_response();
        }
        _ => return error(StatusCode::NOT_FOUND, "missing"),
    };
    ([(header::CONTENT_TYPE, mime)], body).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(byte_range("bytes=0-99", 1000), Some(Ok((0, 99))));
        assert_eq!(byte_range("bytes=900-", 1000), Some(Ok((900, 999))));
        assert_eq!(byte_range("bytes=-100", 1000), Some(Ok((900, 999))));
        assert_eq!(byte_range("bytes=990-2000", 1000), Some(Ok((990, 999))));
        assert_eq!(byte_range("bytes=1000-", 1000), Some(Err(())));
        assert_eq!(byte_range("bytes=0-1,5-6", 1000), None);
        assert_eq!(escape("<a\"&'>"), "&lt;a&#34;&amp;&#39;&gt;");
    }

    #[test]
    fn connection_via_classifies_each_path() {
        // Tailscale host name wins outright, so a forged relay stamp over the
        // tailnet cannot pass as the slow relay path.
        assert_eq!(connection_via("mac.tail1234.ts.net", true, false), "tailscale");
        assert_eq!(connection_via("mac.tail1234.ts.net", false, false), "tailscale");
        // Relay: stamped (already gated on the trusted loopback proxy by the caller).
        assert_eq!(connection_via("ab12cd34.relay.example.com", true, false), "relay");
        // Same-network direct address.
        assert_eq!(connection_via("192.168.1.50", false, true), "lan");
        // Reachable, but none of the above.
        assert_eq!(connection_via("example.com", false, false), "direct");
    }

    #[test]
    fn relay_stamp_trusted_only() {
        // Believed only from the trusted loopback proxy carrying "relay".
        assert!(relay_stamped(true, Some("relay")));
        // Forged by a non-loopback peer (trusted == false): ignored, even verbatim.
        assert!(!relay_stamped(false, Some("relay")));
        // Trusted proxy but not a relay stamp.
        assert!(!relay_stamped(true, Some("lan")));
        assert!(!relay_stamped(true, None));
        // End to end: a forged stamp from a non-trusted peer never classifies as
        // the relay path (falls through to lan/direct instead).
        assert_eq!(connection_via("192.168.1.9", relay_stamped(false, Some("relay")), true), "lan");
        assert_eq!(connection_via("example.com", relay_stamped(false, Some("relay")), false), "direct");
    }

    #[test]
    fn requested_kind_maps_audio_flag() {
        assert_eq!(requested_kind(&json!({ "audio": true })), Ok("audio"));
        assert_eq!(requested_kind(&json!({})), Ok("video"));
        assert_eq!(requested_kind(&json!({ "audio": false })), Ok("video"));
        assert_eq!(requested_kind(&json!({ "audio": null })), Ok("video"));
        assert_eq!(requested_kind(&json!({ "audio": "yes" })), Err(()));
    }

    /// POST /api/jobs echoes the created job's kind so clients can tell an
    /// audio-only request was honoured. An old host (before jobs.kind) ignores
    /// the `audio` flag and omits `kind`; a client that requested audio reads the
    /// missing/"video" kind as "host too old" instead of a silent video download.
    #[tokio::test]
    async fn add_jobs_echoes_audio_kind() {
        let (engine, _dirs) = fresh_engine();
        let folder = engine.unfiled();
        let response = add_jobs(
            State(engine.clone()),
            Payload(json!({ "urls": "https://example.com/v", "folder": folder, "audio": true })),
        ).await;
        assert_eq!(response.status(), StatusCode::CREATED);
        let body: Value = serde_json::from_slice(&body_bytes(response).await).unwrap();
        assert_eq!(body["ok"], json!(true));
        assert_eq!(body["kind"], json!("audio"));
        // The echoed kind must match what was actually persisted for the queued job.
        assert_eq!(stored_kind(&engine), "audio");
    }

    /// A plain download echoes kind "video", keeping the old `{"ok":true}` fields.
    #[tokio::test]
    async fn add_jobs_echoes_video_kind_by_default() {
        let (engine, _dirs) = fresh_engine();
        let folder = engine.unfiled();
        let response = add_jobs(
            State(engine.clone()),
            Payload(json!({ "urls": "https://example.com/v", "folder": folder })),
        ).await;
        assert_eq!(response.status(), StatusCode::CREATED);
        let body: Value = serde_json::from_slice(&body_bytes(response).await).unwrap();
        assert_eq!(body["ok"], json!(true));
        assert_eq!(body["kind"], json!("video"));
        assert_eq!(stored_kind(&engine), "video");
    }

    /// A failed job exposes a plain-language `reason` in the list, and its
    /// diagnostic log is fetchable (and masked) from the diagnostics endpoint.
    #[tokio::test]
    async fn failed_job_carries_reason_and_diagnostics() {
        let (engine, _dirs) = fresh_engine();
        let id = devices::token(16);
        engine.db.lock().unwrap().execute(
            "INSERT INTO jobs(id,url,title,host,status,error,diagnostics) VALUES(?1,'u','t','h','failed','temporary',?2)",
            params![id, "任務記錄 /Users/secretname/x https://cdn/v?id=abc&sig=TOKENVALUE"],
        ).unwrap();

        let body = body_bytes(list_jobs(State(engine.clone())).await).await;
        let value: Value = serde_json::from_slice(&body).unwrap();
        let job = value["jobs"].as_array().unwrap().iter().find(|j| j["id"] == id.as_str()).unwrap();
        assert_eq!(job["error"], "temporary", "the raw code stays for older clients");
        assert_eq!(job["reason"], "網站暫時拒絕連線，請稍後重試。", "new clients get plain-language text");
        assert!(job["retry"].is_null(), "a settled job is not marked as retrying");

        let body = body_bytes(job_diagnostics(State(engine), Params(id.clone())).await).await;
        let value: Value = serde_json::from_slice(&body).unwrap();
        let log = value["log"].as_str().unwrap();
        assert!(log.contains("/Users/<user>/"), "home user name is masked in the log: {log}");
        assert!(!log.contains("secretname"), "home user name is masked: {log}");
        assert!(!log.contains("TOKENVALUE"), "the sig token is masked: {log}");
        assert_eq!(value["reason"], "網站暫時拒絕連線，請稍後重試。");
    }

    /// The `kind` persisted for the single queued job (helper for the add tests).
    fn stored_kind(engine: &Shared) -> String {
        engine.db.lock().unwrap()
            .query_row("SELECT kind FROM jobs", [], |r| r.get(0)).unwrap()
    }

    /// Removes the throwaway dirs when the test ends (unlinking still-open files
    /// is fine on the unix test hosts; best-effort elsewhere).
    struct TempDirs {
        state: PathBuf,
        library: PathBuf,
    }

    impl Drop for TempDirs {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.state);
            let _ = std::fs::remove_dir_all(&self.library);
        }
    }

    /// Builds an engine over throwaway state/library dirs with no jobs. The
    /// returned [`TempDirs`] cleans the dirs up when it is dropped.
    fn fresh_engine() -> (Shared, TempDirs) {
        let tag = devices::token(8);
        let state = std::env::temp_dir().join(format!("reelden-http-state-{tag}"));
        let library = std::env::temp_dir().join(format!("reelden-http-lib-{tag}"));
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&library).unwrap();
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
        let engine: Shared = Arc::new(Engine::open(&settings).unwrap());
        (engine, TempDirs { state, library })
    }

    /// The public pairing endpoints are rate-limited, a normal poll is admitted,
    /// and other endpoints are unaffected. Exercises `admit` directly (the layer
    /// where the limiter runs) over a trusted-loopback forwarded-https POST.
    #[test]
    fn pairing_endpoints_are_rate_limited() {
        let tag = devices::token(8);
        let state = std::env::temp_dir().join(format!("reelden-rl-state-{tag}"));
        let library = std::env::temp_dir().join(format!("reelden-rl-lib-{tag}"));
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&library).unwrap();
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
            trusted_proxy: Some("127.0.0.1".parse().unwrap()),
            detector: None,
            lan: false,
            lan_port: 8443,
        };
        let engine: Shared = Arc::new(Engine::open(&settings).unwrap());
        let _dirs = TempDirs { state, library };
        let peer: IpAddr = "127.0.0.1".parse().unwrap();
        // A same-origin forwarded-https POST, the shape a real pairing request takes.
        let build = |path: &str| {
            Request::builder()
                .method(Method::POST)
                .uri(path)
                .header(header::HOST, "127.0.0.1")
                .header("x-forwarded-proto", "https")
                .header(header::ORIGIN, "https://127.0.0.1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::empty())
                .unwrap()
        };

        // A normal pairing poll is admitted.
        assert!(admit(&engine, peer, &mut build("/api/pairing/status")).is_ok(), "a normal pairing poll is admitted");

        // A flood from one client is eventually refused with 429.
        let mut refused = false;
        for _ in 0..(crate::ratelimit::PAIRING_CAPACITY as usize + 50) {
            if let Err(response) = admit(&engine, peer, &mut build("/api/pairing/status")) {
                assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
                refused = true;
                break;
            }
        }
        assert!(refused, "a pairing flood from one client must be refused with 429");

        // A non-pairing public endpoint is unaffected by the pairing limiter.
        assert!(admit(&engine, peer, &mut build("/api/labels")).is_ok(), "other endpoints are not pairing-rate-limited");
    }

    #[test]
    fn lan_listener_host_and_origin_are_admitted_via_the_loopback_proxy() {
        // Enabling LAN (PR-2c #49) must add the `.local` name and its origin to the
        // allowlists and trust the loopback TLS-terminating reverse proxy, so a
        // request it forwards (loopback peer, `x-forwarded-proto: https`) is
        // admitted exactly like one through Tailscale Serve — without weakening the
        // Host/Origin CSRF checks.
        let tag = devices::token(8);
        let state = std::env::temp_dir().join(format!("reelden-lan-admit-state-{tag}"));
        let library = std::env::temp_dir().join(format!("reelden-lan-admit-lib-{tag}"));
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&library).unwrap();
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
            trusted_proxy: None, // LAN must supply the loopback trust itself.
            detector: None,
            lan: true,
            lan_port: 8443,
        };
        let engine: Shared = Arc::new(Engine::open(&settings).unwrap());
        let _dirs = TempDirs { state, library };
        let lan = engine.lan.as_ref().expect("lan enabled");
        let authority = format!("{}:{}", lan.name, lan.port);
        let origin = format!("https://{authority}");
        let proxy: IpAddr = "127.0.0.1".parse().unwrap();

        // A GET the proxy forwards for the LAN name is admitted.
        let mut get = Request::builder()
            .uri("/api/labels")
            .header(header::HOST, &authority)
            .header("x-forwarded-proto", "https")
            .body(Body::empty())
            .unwrap();
        assert!(admit(&engine, proxy, &mut get).is_ok(), "a GET forwarded for the LAN name is admitted");

        // A same-origin JSON POST passes the Host/Origin CSRF checks; a mismatched
        // Origin is refused. A public pairing endpoint keeps this focused on the
        // LAN allowlisting rather than device auth.
        let post = |org: &str| {
            Request::builder()
                .method(Method::POST)
                .uri("/api/pairing/status")
                .header(header::HOST, &authority)
                .header("x-forwarded-proto", "https")
                .header(header::ORIGIN, org)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::empty())
                .unwrap()
        };
        assert!(admit(&engine, proxy, &mut post(&origin)).is_ok(), "a same-origin LAN POST is admitted");
        let forged = admit(&engine, proxy, &mut post("https://evil.example")).unwrap_err();
        assert_eq!(forged.status(), StatusCode::FORBIDDEN, "a cross-origin LAN POST is refused");

        // An unknown Host is rejected even over the LAN proxy path.
        let mut bad_host = Request::builder()
            .uri("/api/labels")
            .header(header::HOST, "192.0.2.1:8443")
            .header("x-forwarded-proto", "https")
            .body(Body::empty())
            .unwrap();
        assert_eq!(admit(&engine, proxy, &mut bad_host).unwrap_err().status(), StatusCode::BAD_REQUEST);

        // The same request from a non-loopback peer is not "secure" and is refused,
        // so a forged x-forwarded-proto off the LAN cannot impersonate the proxy.
        let outsider: IpAddr = "203.0.113.5".parse().unwrap();
        let mut forged_proto = Request::builder()
            .uri("/api/labels")
            .header(header::HOST, &authority)
            .header("x-forwarded-proto", "https")
            .body(Body::empty())
            .unwrap();
        assert!(admit(&engine, outsider, &mut forged_proto).is_err(), "a forged proto from off-box is refused");
    }

    /// Builds an engine over throwaway state/library dirs and plants one finished
    /// job whose single file is `name` (written with `bytes`), returning the job id.
    /// The file only needs the right extension: streaming checks the type by name.
    /// The returned [`TempDirs`] cleans the dirs up when it is dropped.
    fn engine_with_file(name: &str, kind: &str, bytes: &[u8]) -> (Shared, String, TempDirs) {
        let (engine, dirs) = fresh_engine();
        let folder = engine.unfiled();
        let dir = engine.layout.safe_folder(&folder).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), bytes).unwrap();
        let id = devices::token(16);
        engine.db.lock().unwrap().execute(
            "INSERT INTO jobs(id,url,title,host,status,folder,files,kind) VALUES(?1,'',?2,'','done',?3,?4,?5)",
            params![id, name, folder, format!("[{:?}]", name), kind],
        ).unwrap();
        (engine, id, dirs)
    }

    fn context() -> Extension<Context> {
        Extension(Context { device: None, origin: "https://127.0.0.1".into(), token: None })
    }

    /// Registers an active device in the engine's device store and returns a
    /// Context carrying it, so `media()`'s per-stream device check passes and the
    /// body actually streams (an absent/unknown device breaks the stream at once,
    /// leaving the body empty, which is why byte assertions need a real device).
    fn context_with_device(state: &std::path::Path) -> Extension<Context> {
        let now = devices::now();
        let id = devices::token(16);
        let conn = rusqlite::Connection::open(state.join("devices.sqlite3")).unwrap();
        conn.execute(
            "INSERT INTO devices(id,name,role,token_hash,created_at,expires_at) VALUES(?1,'test','owner',?2,?3,?4)",
            params![id, devices::token(16), now, now + 100_000],
        ).unwrap();
        let device = Device { id, name: "test".into(), role: "owner".into(), created_at: None, expires_at: now + 100_000 };
        Extension(Context { device: Some(device), origin: "https://127.0.0.1".into(), token: None })
    }

    async fn body_bytes(response: Response) -> Vec<u8> {
        axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap().to_vec()
    }

    /// P1-b: audio has no transcoded variants, so a `?q=compat` request must serve
    /// the original m4a (correct bytes, correct mime) rather than 404.
    #[tokio::test]
    async fn audio_quality_request_serves_the_original() {
        let (engine, id, dirs) = engine_with_file("song.m4a", "audio", b"fake-m4a-bytes");
        let response = stream(
            State(engine), context_with_device(&dirs.state), Params((id, "0".into())),
            Query(StreamQuery { q: Some("compat".into()) }), HeaderMap::new(),
        ).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers().get(header::CONTENT_TYPE).unwrap(), "audio/mp4");
        assert_eq!(body_bytes(response).await, b"fake-m4a-bytes".to_vec());
    }

    /// Audio streaming honours byte ranges (206 + Content-Range + the ranged bytes).
    #[tokio::test]
    async fn audio_stream_supports_range() {
        let (engine, id, dirs) = engine_with_file("song.m4a", "audio", b"0123456789");
        let mut headers = HeaderMap::new();
        headers.insert(header::RANGE, HeaderValue::from_static("bytes=0-3"));
        let response = stream(
            State(engine), context_with_device(&dirs.state), Params((id, "0".into())),
            Query(StreamQuery { q: None }), headers,
        ).await;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers().get(header::CONTENT_TYPE).unwrap(), "audio/mp4");
        assert_eq!(response.headers().get(header::CONTENT_RANGE).unwrap(), "bytes 0-3/10");
        assert_eq!(body_bytes(response).await, b"0123".to_vec());
    }

    /// The audio fallback stays scoped to audio: a video whose compat copy is not
    /// prepared still 404s on `?q=compat` (the client should check variants).
    #[tokio::test]
    async fn video_quality_request_without_variant_still_404s() {
        let (engine, id, _dirs) = engine_with_file("clip.webm", "video", b"fake-webm-bytes");
        let response = stream(
            State(engine), context(), Params((id, "0".into())),
            Query(StreamQuery { q: Some("compat".into()) }), HeaderMap::new(),
        ).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    /// mp3 and aac stream with their own MIME type and bytes, not octet-stream.
    #[tokio::test]
    async fn audio_mime_types_for_mp3_and_aac() {
        for (name, mime) in [("song.mp3", "audio/mpeg"), ("song.aac", "audio/aac")] {
            let (engine, id, dirs) = engine_with_file(name, "audio", b"xyz");
            let response = stream(
                State(engine), context_with_device(&dirs.state), Params((id, "0".into())),
                Query(StreamQuery { q: None }), HeaderMap::new(),
            ).await;
            assert_eq!(response.status(), StatusCode::OK, "{name}");
            assert_eq!(response.headers().get(header::CONTENT_TYPE).unwrap(), mime, "{name}");
            assert_eq!(body_bytes(response).await, b"xyz".to_vec(), "{name}");
        }
    }

    /// A quality request combined with a Range still serves a ranged slice of the
    /// original audio (206 + Content-Range), i.e. the fallback composes with ranges.
    #[tokio::test]
    async fn audio_quality_request_honours_range() {
        let (engine, id, dirs) = engine_with_file("song.m4a", "audio", b"0123456789");
        let mut headers = HeaderMap::new();
        headers.insert(header::RANGE, HeaderValue::from_static("bytes=2-5"));
        let response = stream(
            State(engine), context_with_device(&dirs.state), Params((id, "0".into())),
            Query(StreamQuery { q: Some("compat".into()) }), headers,
        ).await;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers().get(header::CONTENT_RANGE).unwrap(), "bytes 2-5/10");
        assert_eq!(response.headers().get(header::CONTENT_TYPE).unwrap(), "audio/mp4");
        assert_eq!(body_bytes(response).await, b"2345".to_vec());
    }

    /// `q` is only ever matched against the compat/compact whitelist (Variant::parse);
    /// a path-like value cannot select a file. For audio it falls through to the
    /// original and never reaches another path.
    #[tokio::test]
    async fn audio_quality_injection_is_ignored() {
        let (engine, id, dirs) = engine_with_file("song.m4a", "audio", b"fake-m4a-bytes");
        for q in ["compat/..", "../../etc/passwd", "compat/../../secret", "%2e%2e"] {
            let response = stream(
                State(engine.clone()), context_with_device(&dirs.state), Params((id.clone(), "0".into())),
                Query(StreamQuery { q: Some(q.into()) }), HeaderMap::new(),
            ).await;
            assert_eq!(response.status(), StatusCode::OK, "{q}");
            assert_eq!(response.headers().get(header::CONTENT_TYPE).unwrap(), "audio/mp4", "{q}");
            assert_eq!(body_bytes(response).await, b"fake-m4a-bytes".to_vec(), "{q}");
        }
    }

    /// The effective "continue watching" position for a file, from list_jobs.
    async fn watched_seconds(engine: &Shared, id: &str) -> Option<f64> {
        let body = body_bytes(list_jobs(State(engine.clone())).await).await;
        let value: Value = serde_json::from_slice(&body).unwrap();
        let job = value["jobs"].as_array()?.iter().find(|j| j["id"] == id)?.clone();
        job["watched"]["0"]["seconds"].as_f64()
    }

    /// A later write with an older timestamp must not overwrite a newer position
    /// for the same device (offline late-upload protection).
    #[tokio::test]
    async fn newer_wins_and_stale_is_ignored() {
        let (engine, id, dirs) = engine_with_file("clip.mp4", "video", b"fake");
        let ctx = context_with_device(&dirs.state);
        save_progress(State(engine.clone()), ctx.clone(),
            Payload(json!({ "id": id, "position": 0, "seconds": 600.0, "duration": 1000.0, "updated_at": 100 }))).await;
        save_progress(State(engine.clone()), ctx,
            Payload(json!({ "id": id, "position": 0, "seconds": 10.0, "duration": 1000.0, "updated_at": 50 }))).await;
        assert_eq!(watched_seconds(&engine, &id).await, Some(600.0), "the stale (older) update is ignored");
    }

    /// A save without a client timestamp is stored with the server clock and still
    /// behaves monotonically (compatible with older clients that omit updated_at).
    #[tokio::test]
    async fn missing_updated_at_uses_server_now() {
        let (engine, id, dirs) = engine_with_file("clip.mp4", "video", b"fake");
        save_progress(State(engine.clone()), context_with_device(&dirs.state),
            Payload(json!({ "id": id, "position": 0, "seconds": 42.0, "duration": 100.0 }))).await;
        assert_eq!(watched_seconds(&engine, &id).await, Some(42.0));
        let updated: i64 = engine.db.lock().unwrap()
            .query_row("SELECT updated_at FROM device_progress WHERE job_id=?1", params![id], |r| r.get(0)).unwrap();
        assert!(updated > 0, "a missing updated_at falls back to the server clock");
    }

    /// Two devices keep their own positions; the shared resume point is the most
    /// recently updated one.
    #[tokio::test]
    async fn two_devices_effective_is_newest() {
        let (engine, id, dirs) = engine_with_file("clip.mp4", "video", b"fake");
        save_progress(State(engine.clone()), context_with_device(&dirs.state),
            Payload(json!({ "id": id, "position": 0, "seconds": 100.0, "duration": 1000.0, "updated_at": 100 }))).await;
        save_progress(State(engine.clone()), context_with_device(&dirs.state),
            Payload(json!({ "id": id, "position": 0, "seconds": 200.0, "duration": 1000.0, "updated_at": 200 }))).await;
        let count: i64 = engine.db.lock().unwrap()
            .query_row("SELECT count(*) FROM device_progress WHERE job_id=?1", params![id], |r| r.get(0)).unwrap();
        assert_eq!(count, 2, "each device stores its own row");
        assert_eq!(watched_seconds(&engine, &id).await, Some(200.0), "newest across devices wins");
    }

    /// A device whose clock is set far in the future must not win forever: its
    /// timestamp is clamped to the server clock, so a normal device updating a
    /// moment later takes over (its own progress is not frozen out for a day).
    #[tokio::test]
    async fn future_timestamp_is_clamped_and_cannot_dominate() {
        let (engine, id, dirs) = engine_with_file("clip.mp4", "video", b"fake");
        let now = devices::now();
        // A device a full day ahead posts its position.
        save_progress(State(engine.clone()), context_with_device(&dirs.state),
            Payload(json!({ "id": id, "position": 0, "seconds": 500.0, "duration": 1000.0, "updated_at": now + 86_400 }))).await;
        let stored: i64 = engine.db.lock().unwrap()
            .query_row("SELECT updated_at FROM device_progress WHERE job_id=?1", params![id], |r| r.get(0)).unwrap();
        assert!(stored <= now + 5, "a far-future client timestamp must be clamped to the server clock (got {stored}, now {now})");
        // A different device updating a second later therefore wins the shared resume.
        // Counted from the stored time: a slow machine may have stored it past `now`.
        save_progress(State(engine.clone()), context_with_device(&dirs.state),
            Payload(json!({ "id": id, "position": 0, "seconds": 600.0, "duration": 1000.0, "updated_at": stored + 1 }))).await;
        assert_eq!(watched_seconds(&engine, &id).await, Some(600.0), "a later normal update beats the clamped future one");
    }

    /// The sponsorblock setting defaults off, round-trips through the API, and
    /// is reflected by the engine's own reader.
    #[tokio::test]
    async fn settings_roundtrip() {
        let (engine, dirs) = fresh_engine();
        let read = body_bytes(get_settings(State(engine.clone())).await).await;
        let value: Value = serde_json::from_slice(&read).unwrap();
        assert_eq!(value["sponsorblock"], json!(false), "default is off");

        let set = set_settings(State(engine.clone()), context_with_device(&dirs.state),
            Payload(json!({ "sponsorblock": true }))).await;
        assert_eq!(set.status(), StatusCode::OK);
        assert!(engine.sponsorblock_enabled(), "engine sees the setting after the write");
        let read = body_bytes(get_settings(State(engine)).await).await;
        let value: Value = serde_json::from_slice(&read).unwrap();
        assert_eq!(value["sponsorblock"], json!(true));
    }

    /// Only an owner device may change host settings.
    #[tokio::test]
    async fn set_settings_requires_owner() {
        let (engine, _dirs) = fresh_engine();
        let response = set_settings(State(engine.clone()), context(),
            Payload(json!({ "sponsorblock": true }))).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert!(!engine.sponsorblock_enabled(), "a non-owner request changes nothing");
    }

    /// Chapters come back earliest-first; a skip chapter keeps its empty title.
    #[tokio::test]
    async fn list_chapters_sorted() {
        let (engine, id, _dirs) = engine_with_file("clip.mp4", "video", b"fake");
        {
            let db = engine.db.lock().unwrap();
            for (idx, start, end, title, kind) in [(1_i64, 10.0, 20.0, "", "skip"), (0, 0.0, 10.0, "Intro", "chapter")] {
                db.execute("INSERT INTO chapters(job_id,position,idx,start_seconds,end_seconds,title,kind) VALUES(?1,0,?2,?3,?4,?5,?6)",
                    params![id, idx, start, end, title, kind]).unwrap();
            }
        }
        let body = body_bytes(list_chapters(State(engine), Params((id, "0".into()))).await).await;
        let value: Value = serde_json::from_slice(&body).unwrap();
        let chapters = value["chapters"].as_array().unwrap();
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[0]["start"], json!(0.0));
        assert_eq!(chapters[0]["kind"], json!("chapter"));
        assert_eq!(chapters[1]["kind"], json!("skip"));
        assert_eq!(chapters[1]["title"], json!(""));
    }

    /// A bookmark added to a finished file comes back from the list endpoint with
    /// the same seconds and note.
    #[tokio::test]
    async fn add_then_list_bookmark_round_trips() {
        let (engine, id, _dirs) = engine_with_file("clip.mp4", "video", b"fake");
        let response = add_bookmark(
            State(engine.clone()), Params((id.clone(), "0".into())),
            Payload(json!({ "seconds": 12.5, "note": "開場" })),
        ).await;
        assert_eq!(response.status(), StatusCode::OK);
        let created: Value = serde_json::from_slice(&body_bytes(response).await).unwrap();
        assert_eq!(created["seconds"], json!(12.5));
        assert_eq!(created["note"], json!("開場"));
        assert!(created["id"].as_str().is_some_and(|s| !s.is_empty()));

        let list = body_bytes(list_bookmarks(State(engine), Params((id, "0".into()))).await).await;
        let value: Value = serde_json::from_slice(&list).unwrap();
        let marks = value["bookmarks"].as_array().unwrap();
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0]["seconds"], json!(12.5));
        assert_eq!(marks[0]["note"], json!("開場"));
    }

    /// Bookmarks list earliest-first regardless of insertion order.
    #[tokio::test]
    async fn bookmarks_list_sorted_by_seconds() {
        let (engine, id, _dirs) = engine_with_file("clip.mp4", "video", b"fake");
        for s in [30.0, 5.0, 17.0] {
            add_bookmark(State(engine.clone()), Params((id.clone(), "0".into())),
                Payload(json!({ "seconds": s, "note": "" }))).await;
        }
        let list = body_bytes(list_bookmarks(State(engine), Params((id, "0".into()))).await).await;
        let value: Value = serde_json::from_slice(&list).unwrap();
        let seconds: Vec<f64> = value["bookmarks"].as_array().unwrap().iter().map(|b| b["seconds"].as_f64().unwrap()).collect();
        assert_eq!(seconds, vec![5.0, 17.0, 30.0]);
    }

    /// A bookmark on a non-existent video is refused, leaving no orphan row.
    #[tokio::test]
    async fn add_bookmark_rejects_unknown_video() {
        let (engine, _dirs) = fresh_engine();
        let response = add_bookmark(
            State(engine.clone()), Params(("no-such-job".into(), "0".into())),
            Payload(json!({ "seconds": 1.0, "note": "x" })),
        ).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let count: i64 = engine.db.lock().unwrap().query_row("SELECT count(*) FROM bookmarks", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 0);
    }

    /// Non-finite or negative seconds are refused; an over-long note is truncated.
    #[tokio::test]
    async fn add_bookmark_rejects_bad_seconds_and_caps_note() {
        let (engine, id, _dirs) = engine_with_file("clip.mp4", "video", b"fake");
        for bad in [json!(-1.0), json!("nope"), Value::Null] {
            let response = add_bookmark(State(engine.clone()), Params((id.clone(), "0".into())),
                Payload(json!({ "seconds": bad, "note": "" }))).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "seconds {bad:?} must be refused");
        }
        let long: String = std::iter::repeat('あ').take(MAX_NOTE + 50).collect();
        add_bookmark(State(engine.clone()), Params((id.clone(), "0".into())),
            Payload(json!({ "seconds": 1.0, "note": long }))).await;
        let stored: String = engine.db.lock().unwrap()
            .query_row("SELECT note FROM bookmarks", [], |r| r.get(0)).unwrap();
        assert_eq!(stored.chars().count(), MAX_NOTE, "note is truncated to the cap");
    }

    /// Editing changes the note and/or seconds; deleting removes the row; an
    /// unknown bookmark id yields 404 for both.
    #[tokio::test]
    async fn edit_and_delete_bookmark() {
        let (engine, id, _dirs) = engine_with_file("clip.mp4", "video", b"fake");
        let created: Value = serde_json::from_slice(&body_bytes(add_bookmark(
            State(engine.clone()), Params((id.clone(), "0".into())),
            Payload(json!({ "seconds": 3.0, "note": "a" })),
        ).await).await).unwrap();
        let bid = created["id"].as_str().unwrap().to_string();

        let edit = change_bookmark(State(engine.clone()), Params((bid.clone(), "edit".into())),
            Payload(json!({ "note": "b", "seconds": 9.0 }))).await;
        assert_eq!(edit.status(), StatusCode::OK);
        let (note, secs): (String, f64) = engine.db.lock().unwrap()
            .query_row("SELECT note,seconds FROM bookmarks WHERE id=?1", params![bid], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((note.as_str(), secs), ("b", 9.0));

        let miss = change_bookmark(State(engine.clone()), Params(("nope".into(), "edit".into())),
            Payload(json!({ "note": "x" }))).await;
        assert_eq!(miss.status(), StatusCode::NOT_FOUND);

        let del = change_bookmark(State(engine.clone()), Params((bid, "delete".into())), Payload(json!({}))).await;
        assert_eq!(del.status(), StatusCode::OK);
        let count: i64 = engine.db.lock().unwrap().query_row("SELECT count(*) FROM bookmarks", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 0);

        let del_miss = change_bookmark(State(engine), Params(("nope".into(), "delete".into())), Payload(json!({}))).await;
        assert_eq!(del_miss.status(), StatusCode::NOT_FOUND);
    }

    /// Control characters in a note (newlines, tabs, NUL, C1) are stripped on both
    /// add and edit so a stored label stays a single clean line.
    #[tokio::test]
    async fn bookmark_note_strips_control_characters() {
        let (engine, id, _dirs) = engine_with_file("clip.mp4", "video", b"fake");
        let created: Value = serde_json::from_slice(&body_bytes(add_bookmark(
            State(engine.clone()), Params((id.clone(), "0".into())),
            Payload(json!({ "seconds": 1.0, "note": "a\nb\tc\u{0}d\u{85}e" })),
        ).await).await).unwrap();
        assert_eq!(created["note"].as_str(), Some("abcde"), "controls stripped on add");
        let bid = created["id"].as_str().unwrap().to_string();

        change_bookmark(State(engine.clone()), Params((bid.clone(), "edit".into())),
            Payload(json!({ "note": "x\r\ny" }))).await;
        let stored: String = engine.db.lock().unwrap()
            .query_row("SELECT note FROM bookmarks WHERE id=?1", params![bid], |r| r.get(0)).unwrap();
        assert_eq!(stored, "xy", "controls stripped on edit");
    }

    /// A file can hold at most [`MAX_BOOKMARKS`]; adding past the cap is refused
    /// with 409 and stores no extra row, so one video can't grow the DB unbounded.
    #[tokio::test]
    async fn add_bookmark_enforces_per_file_cap() {
        let (engine, id, _dirs) = engine_with_file("clip.mp4", "video", b"fake");
        {
            let db = engine.db.lock().unwrap();
            for i in 0..MAX_BOOKMARKS {
                db.execute(
                    "INSERT INTO bookmarks(id,job_id,position,seconds,note,created_at,updated_at) VALUES(?1,?2,0,?3,'',0,0)",
                    params![format!("b{i}"), id, i as f64],
                ).unwrap();
            }
        }
        let response = add_bookmark(State(engine.clone()), Params((id.clone(), "0".into())),
            Payload(json!({ "seconds": 1.0, "note": "over" }))).await;
        assert_eq!(response.status(), StatusCode::CONFLICT, "adding past the cap is refused");
        let count: i64 = engine.db.lock().unwrap()
            .query_row("SELECT count(*) FROM bookmarks", [], |r| r.get(0)).unwrap();
        assert_eq!(count, MAX_BOOKMARKS, "no extra row is stored");
    }
}

/// Every address of this host, primary first (the phone app picks the fastest).
async fn origins(State(engine): State<Shared>, Extension(context): Extension<Context>) -> Response {
    Json(json!({ "origins": engine.origins, "current": context.origin })).into_response()
}

/// Header the relay client stamps on requests it forwards to the engine, so the
/// engine can tell a request arrived over the relay. Kept in sync with
/// `crates/relay/src/frame.rs` `VIA_HEADER`.
const VIA_HEADER: &str = "x-reelden-via";

/// Which path a request reached the engine over, as the host sees it:
/// `relay` (our relay, the slow path), `tailscale` (reached over the tailnet;
/// the phone decides direct-vs-relayed from round-trip time, which the host can't
/// see for this flow), `lan` (same network, fastest) or `direct` (some other
/// reachable address). A phone-supplied relay stamp is ignored: a Tailscale host
/// name wins, and the stamp is trusted only from the loopback proxy (and the
/// relay strips any the phone sent), so a phone cannot force a false `relay`.
fn connection_via(host_name: &str, relay: bool, in_lan: bool) -> &'static str {
    if host_name.ends_with(".ts.net") {
        "tailscale"
    } else if relay {
        "relay"
    } else if in_lan {
        "lan"
    } else {
        "direct"
    }
}

/// Whether to believe a request's relay stamp: only from the trusted loopback
/// proxy. A stamp from any other peer is a forgery and must be ignored, so the
/// `trusted` gate here is load-bearing, not cosmetic.
fn relay_stamped(trusted: bool, via: Option<&str>) -> bool {
    trusted && via == Some("relay")
}

/// Tells a paired phone how it reached this host, so it can show the connection
/// and drop to the 720p copy on the slow paths. Latency is measured by the phone
/// (timing this request), not reported here.
async fn connection(State(engine): State<Shared>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Response {
    let peer = canonical(peer.ip());
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    let name = net::host_name(host).to_lowercase();
    let trusted = engine.trusted_proxy == Some(peer);
    let relay = relay_stamped(trusted, headers.get(VIA_HEADER).and_then(|v| v.to_str().ok()));
    let in_lan = engine.networks.iter().any(|network| network.contains(peer));
    Json(json!({ "via": connection_via(&name, relay, in_lan) })).into_response()
}

#[derive(serde::Deserialize)]
struct HandoffStart {
    to: String,
}

/// Sends a paired device to another address of this host with a one-time link,
/// so it does not need to pair again there.
async fn handoff_start(State(engine): State<Shared>, Extension(context): Extension<Context>,
                       Query(query): Query<HandoffStart>) -> Response {
    let (Some(token), true) = (context.token.clone(), engine.origins.contains(&query.to)) else {
        return (StatusCode::FOUND, [(header::LOCATION, "/".to_string())]).into_response();
    };
    let nonce = devices::token(32);
    {
        let mut handoffs = engine.handoffs.lock().unwrap();
        let now = devices::now();
        handoffs.retain(|_, (_, expires)| *expires > now);
        handoffs.insert(nonce.clone(), (token, now + 60));
    }
    (StatusCode::FOUND, [(header::LOCATION, format!("{}/handoff?n={nonce}", query.to))]).into_response()
}

#[derive(serde::Deserialize)]
struct HandoffQuery {
    n: String,
}

async fn handoff(State(engine): State<Shared>, Query(query): Query<HandoffQuery>) -> Response {
    let found = engine.handoffs.lock().unwrap().remove(&query.n).filter(|(_, expires)| *expires > devices::now());
    let device = found.as_ref().and_then(|(token, _)| engine.devices.lock().unwrap().authenticate(Some(token)));
    let (Some((token, _)), Some(device)) = (found, device) else {
        return (StatusCode::FOUND, [(header::LOCATION, "/pair")]).into_response();
    };
    let mut response = (StatusCode::FOUND, [(header::LOCATION, "/")]).into_response();
    if let Some(value) = device_cookie(&token, device.expires_at) {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
    response
}

/// Service worker: shows notifications and opens the finished video when tapped.
async fn service_worker() -> Response {
    ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("../web/static/sw.js")).into_response()
}

async fn push_key(State(engine): State<Shared>, Extension(context): Extension<Context>) -> Response {
    let Some(vapid) = &engine.vapid else { return error(StatusCode::SERVICE_UNAVAILABLE, "push_unavailable") };
    let device = context.device.map(|d| d.id).unwrap_or_default();
    let subscribed: Vec<String> = engine.db.lock().unwrap()
        .prepare("SELECT endpoint FROM push WHERE device_id=?1")
        .and_then(|mut s| s.query_map(rusqlite::params![device], |r| r.get(0)).map(|rows| rows.flatten().collect()))
        .unwrap_or_default();
    Json(json!({ "key": vapid.public_key(), "endpoints": subscribed })).into_response()
}

async fn push_subscribe(State(engine): State<Shared>, Extension(context): Extension<Context>, Payload(body): Payload) -> Response {
    let endpoint = body["endpoint"].as_str().unwrap_or("");
    let p256dh = body["keys"]["p256dh"].as_str().unwrap_or("");
    let auth = body["keys"]["auth"].as_str().unwrap_or("");
    let short = |v: &str, max: usize| !v.is_empty() && v.len() <= max && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_=".contains(&b));
    if !crate::push::valid_endpoint(endpoint) || endpoint.len() > 1024 || !short(p256dh, 128) || !short(auth, 64) {
        return error(StatusCode::BAD_REQUEST, "invalid");
    }
    let Some(device) = context.device else { return error(StatusCode::UNAUTHORIZED, "pairing_required") };
    let saved = engine.db.lock().unwrap().execute(
        "INSERT INTO push(endpoint, device_id, p256dh, auth, created_at) VALUES(?1,?2,?3,?4,?5)
         ON CONFLICT(endpoint) DO UPDATE SET device_id=excluded.device_id, p256dh=excluded.p256dh, auth=excluded.auth",
        rusqlite::params![endpoint, device.id, p256dh, auth, devices::now()],
    );
    match saved {
        Ok(_) => (StatusCode::CREATED, Json(json!({ "ok": true }))).into_response(),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "state_unwritable"),
    }
}

async fn push_unsubscribe(State(engine): State<Shared>, Extension(context): Extension<Context>, Payload(body): Payload) -> Response {
    let device = context.device.map(|d| d.id).unwrap_or_default();
    let _ = engine.db.lock().unwrap().execute("DELETE FROM push WHERE endpoint=?1 AND device_id=?2",
        rusqlite::params![body["endpoint"].as_str().unwrap_or(""), device]);
    Json(json!({ "ok": true })).into_response()
}
