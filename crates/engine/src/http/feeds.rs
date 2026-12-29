//! Explicit playlist discovery; normal submissions remain single-item jobs.
use super::*;
use crate::{download, source};
use rusqlite::Connection;
use std::{process::Command, sync::atomic::Ordering};
use url::Url;

const PAGE: usize = 30;
const SERIES_LIMIT: usize = 500;

// Some collections append at the end, unlike a newest-first video feed.
fn window(url: &Url) -> usize {
    if url.path().contains("/playlist")
        || url.path().contains("/collection")
        || url.path().contains("/series")
        || url.path().starts_with("/video/BV")
        || url
            .query_pairs()
            .any(|(k, _)| matches!(k.as_ref(), "list" | "sid" | "season_id" | "series_id"))
    {
        SERIES_LIMIT
    } else {
        PAGE
    }
}
const INTERVAL: i64 = 1800;
static PROBES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

pub(super) fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/playlist", post(preview))
        .route("/api/playlist/all", post(all))
        .route("/api/subscriptions", get(list).post(subscribe))
        .route("/api/subscriptions/{id}/remove", post(remove))
}

pub(crate) fn setup(db: &Connection) -> rusqlite::Result<()> {
    if !db
        .prepare("SELECT 1 FROM pragma_table_info('jobs') WHERE name='source_key'")?
        .exists([])?
    {
        db.execute_batch("ALTER TABLE jobs ADD COLUMN source_key TEXT")?;
    }
    db.execute_batch("CREATE INDEX IF NOT EXISTS jobs_source ON jobs(source_key,folder,kind);
        CREATE TABLE IF NOT EXISTS feeds(
          id TEXT PRIMARY KEY, device TEXT NOT NULL, url TEXT NOT NULL, folder TEXT COLLATE NOCASE NOT NULL,
          kind TEXT NOT NULL, due INTEGER NOT NULL, failed INTEGER NOT NULL DEFAULT 0,
          UNIQUE(device,url,folder,kind));
        CREATE TABLE IF NOT EXISTS feed_seen(feed TEXT, source TEXT, PRIMARY KEY(feed,source));
        CREATE TRIGGER IF NOT EXISTS feeds_removed AFTER DELETE ON feeds BEGIN
          DELETE FROM feed_seen WHERE feed=old.id; END;
        CREATE TRIGGER IF NOT EXISTS feeds_moved AFTER UPDATE OF name ON folders BEGIN
          UPDATE feeds SET folder=new.name WHERE folder=old.name; END;
        CREATE TRIGGER IF NOT EXISTS feeds_folder_removed AFTER DELETE ON folders BEGIN
          DELETE FROM feeds WHERE folder=old.name; END;")?;
    let tx = db.unchecked_transaction()?;
    let mut stmt = tx.prepare("SELECT id,url FROM jobs WHERE source_key IS NULL AND url<>''")?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    for (id, raw) in rows {
        let key = net::parse_url(&raw)
            .map(|url| source::identity(&url))
            .unwrap_or_default();
        tx.execute("UPDATE jobs SET source_key=? WHERE id=?", params![key, id])?;
    }
    tx.commit()
}

/// Already queued, running or downloaded to this folder in this mode.
pub(super) fn known(db: &Connection, url: &Url, folder: &str, kind: &str) -> bool {
    db.query_row(
        "SELECT 1 FROM jobs WHERE source_key=?1 AND folder=?2 COLLATE NOCASE AND kind=?3
        AND status IN ('queued','running','saving','done')",
        params![source::identity(url), folder, kind],
        |_| Ok(()),
    )
    .is_ok()
}

// Called inside the same transaction as the deduplication check.
pub(super) fn enqueue(
    db: &Connection,
    url: &Url,
    folder: &str,
    kind: &str,
    name: Option<&str>,
) -> rusqlite::Result<bool> {
    let key = source::identity(url);
    Ok(db.execute(
        "INSERT INTO jobs(id,url,title,host,status,folder,name,kind,source_key)
        SELECT ?1,?2,?3,?4,'queued',?5,?6,?7,?8 WHERE NOT EXISTS
        (SELECT 1 FROM jobs WHERE source_key=?8 AND folder=?5 AND kind=?7
        AND status IN ('queued','running','saving','done'))",
        params![
            devices::token(16),
            url.as_str(),
            name.map(String::from)
                .unwrap_or_else(|| net::provisional_title(url)),
            url.host_str().unwrap_or(""),
            folder,
            name,
            kind,
            key
        ],
    )? == 1)
}

#[derive(serde::Serialize)]
struct Entry {
    title: String,
    url: String,
}

fn discover(engine: &Engine, url: &Url, page: usize, limit: usize) -> Option<(Vec<Entry>, bool)> {
    let program = engine.tools.ytdlp()?;
    if download::tool_version(&program).is_some_and(|v| download::ytdlp_below_min(&v))
        || !net::public_host(url)
    {
        return None;
    }
    let proxy = crate::proxy::Proxy::start()?;
    let mut cmd = Command::new(program);
    crate::proxy::scrub_proxy_env(&mut cmd);
    let range = format!("{}:{}", page * PAGE + 1, page * PAGE + limit + 1);
    let session = crate::login::session(engine.tools.logins.as_deref(), url.as_str());
    if let Some(session) = &session {
        cmd.arg("--cookies").arg(session.path());
    }
    cmd.env("PATH", &engine.tools.path).args([
        "--ignore-config",
        "--proxy",
        &proxy.url(),
        "--socket-timeout",
        "8",
        "--retries",
        "1",
        "--simulate",
        "--flat-playlist",
        "--yes-playlist",
        "--playlist-items",
        &range,
        "--print",
        "%(.{title,url,webpage_url,playlist_id,playlist_index,live_status,_type})j",
        "--",
        url.as_str(),
    ]);
    let bytes = crate::media::run_for(&mut cmd, Duration::from_secs(40))?;
    let mut entries = Vec::new();
    let mut more = false;
    for line in bytes.split(|b| *b == b'\n') {
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        // Use source positions so filtering a live item does not hide the
        // next page or consume the first entry from it.
        if v["playlist_index"]
            .as_u64()
            .is_some_and(|i| i > (page * PAGE + limit) as u64)
            || entries.len() == limit
        {
            more = true;
            break;
        }
        if (v["playlist_id"].is_null() && v["playlist_index"].is_null())
            || matches!(v["live_status"].as_str(), Some("is_live" | "is_upcoming"))
        {
            continue;
        }
        if v["_type"] == "playlist" {
            continue;
        }
        let Some(link) = v["webpage_url"].as_str().or_else(|| v["url"].as_str()) else {
            continue;
        };
        let Ok(item) = net::parse_url(link) else {
            continue;
        };
        if &item == url || source::requires_picker(&item) {
            continue;
        }
        entries.push(Entry {
            title: v["title"]
                .as_str()
                .map(|s| s.chars().take(160).collect())
                .unwrap_or_else(|| net::provisional_title(&item)),
            url: item.into(),
        });
    }
    Some((entries, more))
}

fn feed_url(payload: &Value) -> Option<Url> {
    let mut links = source::links(payload["url"].as_str()?, false).ok()?;
    if links.len() != 1 {
        return None;
    }
    let mut url = links.pop()?;
    let host = url.host_str()?;
    let pieces = url.path().trim_matches('/').split('/').count();
    if matches!(host, "twitch.tv" | "www.twitch.tv") && pieces == 1 {
        url.set_path(&format!("{}/videos", url.path().trim_end_matches('/')));
    } else if matches!(host, "www.youtube.com" | "youtube.com" | "m.youtube.com") {
        if let Some((_, list)) = url
            .query_pairs()
            .find(|(k, _)| k == "list")
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
        {
            url.set_path("/playlist");
            url.set_query(None);
            url.query_pairs_mut().append_pair("list", &list);
        } else if url.path().starts_with("/@") && pieces == 1
            || url.path().starts_with("/channel/") && pieces == 2
        {
            url.set_path(&format!("{}/videos", url.path().trim_end_matches('/')));
        }
    }
    Some(url)
}

async fn inspect(
    engine: Shared,
    url: Url,
    page: usize,
    limit: usize,
) -> Result<(Vec<Entry>, bool), Response> {
    let _permit = PROBES
        .try_acquire()
        .map_err(|_| error(StatusCode::TOO_MANY_REQUESTS, "too_many"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = _permit;
        discover(&engine, &url, page, limit)
    })
    .await
    .ok()
    .flatten()
    .ok_or_else(|| error(StatusCode::BAD_GATEWAY, "playlist_failed"))
}

async fn preview(State(e): State<Shared>, Payload(p): Payload) -> Response {
    let Some(url) = feed_url(&p) else {
        return error(StatusCode::BAD_REQUEST, "invalid");
    };
    let page = p["page"].as_u64().unwrap_or(0);
    if page > 999 {
        return error(StatusCode::BAD_REQUEST, "invalid");
    }
    let (entries, more) = match inspect(e, url, page as usize, PAGE).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    Json(json!({"entries":entries,"more":more})).into_response()
}

async fn all(State(e): State<Shared>, Payload(p): Payload) -> Response {
    let (Some(url), Some(folder), Ok(kind)) =
        (feed_url(&p), p["folder"].as_str(), requested_kind(&p))
    else {
        return error(StatusCode::BAD_REQUEST, "invalid");
    };
    let entries = match inspect(e.clone(), url, 0, SERIES_LIMIT).await {
        Ok((_, true)) => return error(StatusCode::BAD_REQUEST, "series_limit"),
        Ok((v, _)) if v.is_empty() => return error(StatusCode::BAD_REQUEST, "playlist_empty"),
        Ok((v, _)) => v,
        Err(r) => return r,
    };
    if !e.layout.disk_ready() {
        return error(StatusCode::CONFLICT, "disk");
    }
    let mut db = e.db.lock().unwrap();
    let Ok(tx) = db.transaction() else {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "connection");
    };
    let Ok(registered) = tx.query_row("SELECT name FROM folders WHERE name=?", [folder], |r| {
        r.get::<_, String>(0)
    }) else {
        return error(StatusCode::BAD_REQUEST, "invalid_folder");
    };
    let mut added = 0;
    for item in &entries {
        let Ok(address) = net::parse_url(&item.url) else {
            return error(StatusCode::BAD_REQUEST, "invalid");
        };
        match enqueue(&tx, &address, &registered, kind, None) {
            Ok(true) => added += 1,
            Ok(false) => (),
            Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "connection"),
        }
    }
    if tx.commit().is_err() {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "connection");
    }
    Json(json!({"added":added,"skipped":entries.len()-added,"kind":kind})).into_response()
}

async fn subscribe(
    State(e): State<Shared>,
    Extension(ctx): Extension<Context>,
    Payload(p): Payload,
) -> Response {
    let (Some(device), Some(url), Some(folder), Ok(kind)) = (
        ctx.device,
        feed_url(&p),
        p["folder"].as_str(),
        requested_kind(&p),
    ) else {
        return error(StatusCode::BAD_REQUEST, "invalid");
    };
    let limit = window(&url);
    let entries = match inspect(e.clone(), url.clone(), 0, limit).await {
        Ok((_, true)) if limit == SERIES_LIMIT => {
            return error(StatusCode::BAD_REQUEST, "series_limit")
        }
        Err(r) => return r,
        Ok((v, _)) if v.is_empty() => return error(StatusCode::BAD_REQUEST, "playlist_empty"),
        Ok((v, _)) => v,
    };
    if !active(&e, &device.id) {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let mut db = e.db.lock().unwrap();
    let Ok(tx) = db.transaction() else {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "connection");
    };
    let id = devices::token(16);
    if tx
        .query_row("SELECT name FROM folders WHERE name=?", [folder], |r| {
            r.get::<_, String>(0)
        })
        .is_err()
    {
        return error(StatusCode::BAD_REQUEST, "invalid_folder");
    }
    if tx.execute(
        "INSERT INTO feeds(id,device,url,folder,kind,due)
        SELECT ?1,?2,?3,?4,?5,?6 WHERE (SELECT count(*) FROM feeds WHERE device=?2)<30",
        params![
            id,
            device.id,
            url.as_str(),
            folder,
            kind,
            devices::now() + INTERVAL
        ],
    ) != Ok(1)
    {
        return error(StatusCode::CONFLICT, "feed_exists");
    }
    if record(&tx, &id, &entries, None).is_err() || tx.commit().is_err() {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "connection");
    }
    Json(json!({"ok":true})).into_response()
}

fn record(
    db: &Connection,
    id: &str,
    entries: &[Entry],
    destination: Option<(&str, &str)>,
) -> rusqlite::Result<()> {
    for entry in entries {
        let Ok(url) = net::parse_url(&entry.url) else {
            continue;
        };
        if db.execute(
            "INSERT OR IGNORE INTO feed_seen(feed,source) VALUES(?,?)",
            params![id, source::identity(&url)],
        )? == 1
        {
            if let Some((folder, kind)) = destination {
                enqueue(db, &url, folder, kind, None)?;
            }
        }
    }
    Ok(())
}

async fn list(State(e): State<Shared>, Extension(ctx): Extension<Context>) -> Response {
    let Some(device) = ctx.device else {
        return error(StatusCode::FORBIDDEN, "forbidden");
    };
    let db = e.db.lock().unwrap();
    let rows = (|| -> rusqlite::Result<Vec<Value>> {
        let mut st = db.prepare(
            "SELECT id,url,folder,kind,failed FROM feeds WHERE device=? ORDER BY rowid DESC",
        )?;
        let result=st.query_map([device.id],|r|Ok(json!({"id":r.get::<_,String>(0)?,"url":r.get::<_,String>(1)?,
            "folder":r.get::<_,String>(2)?,"kind":r.get::<_,String>(3)?,"failed":r.get::<_,bool>(4)?})))?;
        result.collect()
    })();
    match rows {
        Ok(v) => Json(json!({"feeds":v})).into_response(),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "connection"),
    }
}

async fn remove(
    State(e): State<Shared>,
    Extension(ctx): Extension<Context>,
    Params(id): Params<String>,
) -> Response {
    let Some(device) = ctx.device else {
        return error(StatusCode::FORBIDDEN, "forbidden");
    };
    if e.db.lock().unwrap().execute(
        "DELETE FROM feeds WHERE id=? AND device=?",
        params![id, device.id],
    ) == Ok(1)
    {
        Json(json!({"ok":true})).into_response()
    } else {
        error(StatusCode::NOT_FOUND, "missing")
    }
}

fn active(e: &Engine, id: &str) -> bool {
    e.devices.lock().unwrap().active(id)
}

fn tick(e: &Engine) -> rusqlite::Result<bool> {
    let now = devices::now();
    let next =
        e.db.lock()
            .unwrap()
            .query_row(
                "SELECT id,device,url FROM feeds WHERE due<=? ORDER BY due LIMIT 1",
                [now],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
    let Some((id, device, raw)) = next else {
        return Ok(false);
    };
    let items = if active(e, &device) {
        net::parse_url(&raw).ok().and_then(|url| {
            let limit = window(&url);
            let (v, more) = discover(e, &url, 0, limit)?;
            if limit == SERIES_LIMIT && more {
                return None;
            }
            Some(v)
        })
    } else {
        None
    };
    if e.stopping.load(Ordering::SeqCst) {
        return Ok(false);
    }
    let valid = active(e, &device);
    let mut db = e.db.lock().unwrap();
    let tx = db.transaction()?;
    // Re-read after the network call: the user could have renamed the folder
    // or unsubscribed while yt-dlp was running.
    let dest = tx
        .query_row(
            "SELECT folder,kind FROM feeds WHERE id=? AND device=?",
            params![id, device],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    if let Some((folder, kind)) = dest {
        let failed = items.as_ref().is_none_or(Vec::is_empty) || !valid;
        if let Some(entries) = items.filter(|_| valid) {
            record(&tx, &id, &entries, Some((&folder, &kind)))?;
        }
        tx.execute(
            "UPDATE feeds SET due=?,failed=? WHERE id=?",
            params![devices::now() + INTERVAL, failed, id],
        )?;
    }
    tx.commit()?;
    Ok(true)
}

pub(crate) fn poll(e: Shared) {
    while !e.stopping.load(Ordering::SeqCst) {
        let busy = e.layout.disk_ready() && tick(&e).unwrap_or(false);
        for _ in 0..if busy { 2 } else { 15 } {
            if e.stopping.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}
