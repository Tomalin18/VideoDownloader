// One independent inbox per paired device. Chunks may arrive in any order.
mod meeting;

use super::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, Write},
    path::Path,
    process::{Command, Stdio},
    sync::{atomic::Ordering, Mutex},
};

const BLOCK: u64 = 720 * 1024;
pub(crate) struct Store {
    root: PathBuf,
    db: Mutex<rusqlite::Connection>,
}
impl Store {
    pub(crate) fn open(state: &Path) -> rusqlite::Result<Self> {
        let db = rusqlite::Connection::open(state.join("transfers.sqlite3"))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS uploads(
          id TEXT PRIMARY KEY, device TEXT, name TEXT, mode TEXT, size INTEGER, hash TEXT,
          received INTEGER DEFAULT 0, status TEXT DEFAULT 'uploading', reason TEXT);
          CREATE TABLE IF NOT EXISTS blocks(id TEXT, n INTEGER, PRIMARY KEY(id,n));
          UPDATE uploads SET status='queued' WHERE status IN ('checking','transcribing','summarizing');")?;
        Ok(Self {
            root: state.join("Inbox"),
            db: Mutex::new(db),
        })
    }
}
pub(super) fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/transfers", get(list).post(upload))
        .route("/api/transfers/{id}/wait", get(wait))
        .route("/api/transfers/{id}", get(detail).post(action))
}
type Reply = Result<Json<Value>, StatusCode>;
const IO: StatusCode = StatusCode::INTERNAL_SERVER_ERROR;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const CONFLICT: StatusCode = StatusCode::CONFLICT;
#[derive(Deserialize)]
struct Block {
    id: String,
    name: String,
    mode: String,
    size: u64,
    hash: String,
    n: u64,
    data: String,
}

async fn upload(
    State(e): State<Shared>,
    Extension(ctx): Extension<Context>,
    Json(b): Json<Block>,
) -> Reply {
    tokio::task::spawn_blocking(move || receive(&e.transfers, device_id(&ctx), b))
        .await
        .map_err(|_| IO)?
}
fn receive(store: &Store, device: String, b: Block) -> Reply {
    if !devices::is_hex(&b.id, 32)
        || b.name.is_empty()
        || b.name.len() > 240
        || b.name.starts_with('.')
        || b.name.contains(['/', '\\', ':'])
        || b.name.chars().any(char::is_control)
        || !matches!(b.mode.as_str(), "file" | "transcript" | "meeting")
        || b.size > 16 * 1024 * 1024 * 1024
        || !devices::is_hex(&b.hash, 64)
        || b.n >= b.size.div_ceil(BLOCK).max(1)
    {
        return Err(BAD);
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b.data)
        .map_err(|_| BAD)?;
    let offset = b.n * BLOCK;
    if bytes.len() as u64 != (b.size - offset).min(BLOCK) {
        return Err(BAD);
    }
    let dir = store.root.join(&b.id);
    let mut db = store.db.lock().unwrap();
    let tx = db.transaction().map_err(|_| IO)?;
    let key = params![b.id, device, b.name, b.mode, b.size, b.hash];
    tx.execute(
        "INSERT OR IGNORE INTO uploads(id,device,name,mode,size,hash) VALUES(?,?,?,?,?,?)",
        key,
    )
    .map_err(|_| IO)?;
    let status: String = tx.query_row(
        "SELECT status FROM uploads WHERE id=? AND device=? AND name=? AND mode=? AND size=? AND hash=?",
        key, |row| row.get(0),
    ).map_err(|_| CONFLICT)?;
    if status == "cancelled" {
        return Err(CONFLICT);
    }
    if status == "uploading"
        && tx
            .execute(
                "INSERT OR IGNORE INTO blocks VALUES(?,?)",
                params![b.id, b.n],
            )
            .map_err(|_| IO)?
            == 1
    {
        fs::create_dir_all(&dir).map_err(|_| IO)?;
        if fs2::available_space(&dir).unwrap_or(u64::MAX) < 256 * 1024 * 1024 {
            return Err(StatusCode::INSUFFICIENT_STORAGE);
        }
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(".part"))
            .map_err(|_| IO)?;
        f.seek(std::io::SeekFrom::Start(offset))
            .and_then(|_| f.write_all(&bytes))
            .and_then(|_| f.sync_data())
            .map_err(|_| IO)?;
        tx.execute(
            "UPDATE uploads SET received=received+?1,
             status=CASE WHEN received+?1=size THEN 'queued' ELSE 'uploading' END WHERE id=?2",
            params![bytes.len(), b.id],
        )
        .map_err(|_| IO)?;
    }
    tx.commit().map_err(|_| IO)?;
    Ok(Json(json!({"ok":true})))
}
async fn list(State(e): State<Shared>, Extension(ctx): Extension<Context>) -> Reply {
    let db = e.transfers.db.lock().unwrap();
    let mut q = db.prepare(
        "SELECT id,name,mode,size,received,status,reason FROM uploads WHERE device=? ORDER BY rowid DESC",
    ).map_err(|_| IO)?;
    let rows = q
        .query_map([device_id(&ctx)], |r| {
            Ok(json!({
                "id": r.get::<_,String>(0)?,
                "name": r.get::<_,String>(1)?,
                "mode": r.get::<_,String>(2)?,
                "size": r.get::<_,u64>(3)?,
                "received": r.get::<_,u64>(4)?,
                "status": r.get::<_,String>(5)?,
                "reason": r.get::<_,Option<String>>(6)?,
            }))
        })
        .map_err(|_| IO)?;
    Ok(Json(Value::Array(
        rows.collect::<Result<Vec<_>, _>>().map_err(|_| IO)?,
    )))
}
async fn detail(
    State(e): State<Shared>,
    Extension(ctx): Extension<Context>,
    Params(id): Params<String>,
) -> Reply {
    let (status, blocks) = {
        let db = e.transfers.db.lock().unwrap();
        let status: String = db
            .query_row(
                "SELECT status FROM uploads WHERE id=? AND device=?",
                params![id, device_id(&ctx)],
                |r| r.get(0),
            )
            .map_err(|_| StatusCode::NOT_FOUND)?;
        let mut q = db
            .prepare("SELECT n FROM blocks WHERE id=?")
            .map_err(|_| IO)?;
        let blocks = q
            .query_map([&id], |r| r.get::<_, u64>(0))
            .map_err(|_| IO)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| IO)?;
        (status, blocks)
    };
    let mut result = json!({"blocks":blocks,"status":status});
    if matches!(status.as_str(), "done" | "failed") {
        for name in ["transcript.txt", "transcript.srt", "minutes.md", "tasks.md", "prompts.txt"] {
            if let Ok(body) = tokio::fs::read_to_string(e.transfers.root.join(&id).join(name)).await
            {
                result[name] = json!(body)
            }
        }
    }
    Ok(Json(result))
}
async fn action(
    State(e): State<Shared>,
    Extension(ctx): Extension<Context>,
    Params(id): Params<String>,
    Payload(body): Payload,
) -> Reply {
    let db = e.transfers.db.lock().unwrap();
    let query = match body["action"].as_str() {
        Some("cancel") => {
            "UPDATE uploads SET status='cancelled',reason=NULL
            WHERE id=? AND device=? AND status NOT IN ('done','cancelled')"
        }
        Some("retry") => {
            "UPDATE uploads SET status='queued',reason=NULL
            WHERE id=? AND device=? AND status='failed' AND reason!='checksum'"
        }
        _ => return Err(BAD),
    };
    if db
        .execute(query, params![id, device_id(&ctx)])
        .map_err(|_| IO)?
        == 0
    {
        return Err(CONFLICT);
    }
    if body["action"] == "cancel" {
        let _ = fs::remove_file(e.transfers.root.join(id).join(".part"));
    }
    Ok(Json(json!({"ok":true})))
}

type Outcome<T = ()> = Result<T, &'static str>;
struct Job<'a> {
    e: &'a Engine,
    id: String,
    dir: PathBuf,
}
impl Job<'_> {
    fn active(&self) -> bool {
        !self.e.stopping.load(Ordering::SeqCst)
            && self
                .e
                .transfers
                .db
                .lock()
                .unwrap()
                .query_row(
                    "SELECT status!='cancelled' FROM uploads WHERE id=?",
                    [&self.id],
                    |r| r.get(0),
                )
                .unwrap_or(false)
    }
    fn stage(&self, status: &str, reason: Option<&str>) -> Outcome {
        if self.e.stopping.load(Ordering::SeqCst) {
            return Err("shutdown");
        }
        match self.e.transfers.db.lock().unwrap().execute(
            "UPDATE uploads SET status=?,reason=? WHERE id=? AND status!='cancelled'",
            params![status, reason, self.id],
        ) {
            Ok(1) => Ok(()),
            _ => Err("cancelled"),
        }
    }
    fn run(&self, program: &'static str, args: &[&str]) -> Outcome {
        let exe = crate::download::search(&self.e.tools.path, program).ok_or(program)?;
        let child = Command::new(exe)
            .args(args)
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| program)?;
        self.wait_for(child, program, 14400)
    }

    fn wait_for(&self, mut child: std::process::Child, program: &'static str, timeout: u64) -> Outcome {
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(s)) => return if s.success() { Ok(()) } else { Err(program) },
                Ok(None) if start.elapsed().as_secs() < timeout && self.active() => {
                    std::thread::sleep(Duration::from_millis(300))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(program);
                }
            }
        }
    }
    fn process(&self, name: &str, hash: &str, mode: &str) -> Outcome {
        self.stage("checking", None)?;
        let part = self.dir.join(".part");
        let original = self.dir.join("original").join(name);
        let mut f =
            File::open(if part.exists() { &part } else { &original }).map_err(|_| "disk")?;
        let mut digest = Sha256::new();
        let mut buf = vec![0; 1024 * 1024];
        loop {
            let n = f.read(&mut buf).map_err(|_| "disk")?;
            if n == 0 {
                break;
            }
            if !self.active() {
                return Err("cancelled");
            }
            digest.update(&buf[..n]);
        }
        drop(f);
        if hex::encode(digest.finalize()) != hash {
            return Err("checksum");
        }
        if part.exists() {
            fs::create_dir_all(self.dir.join("original")).map_err(|_| "disk")?;
            fs::rename(part, &original).map_err(|_| "disk")?;
        }
        if mode == "file" {
            return Ok(());
        }
        let transcript = self.dir.join("transcript.txt");
        if !transcript.exists() {
            self.stage("transcribing", None)?;
            let model = std::env::var_os("VIDEO_WHISPER_MODEL")
                .map(PathBuf::from)
                .unwrap_or_else(|| self.e.transfers.root.with_file_name("ggml-small.bin"));
            if !model.is_file() {
                return Err("model");
            }
            self.run(
                "ffmpeg",
                &[
                    "-nostdin",
                    "-y",
                    "-protocol_whitelist",
                    "file",
                    "-format_whitelist",
                    "mov,mp3,wav,flac,ogg,matroska,aac,aiff,caf",
                    "-i",
                    original.to_str().ok_or("disk")?,
                    "-vn",
                    "-ar",
                    "16000",
                    "-ac",
                    "1",
                    "-c:a",
                    "pcm_s16le",
                    ".audio.wav",
                ],
            )?;
            self.run(
                "whisper-cli",
                &[
                    "-m",
                    model.to_str().ok_or("model")?,
                    "-f",
                    ".audio.wav",
                    "-l",
                    "auto",
                    "-otxt",
                    "-osrt",
                    "-of",
                    ".text",
                ],
            )?;
            if fs::read_to_string(self.dir.join(".text.txt"))
                .map_err(|_| "disk")?
                .trim()
                .is_empty()
            {
                return Err("silent");
            }
            fs::rename(self.dir.join(".text.srt"), self.dir.join("transcript.srt"))
                .map_err(|_| "disk")?;
            fs::rename(self.dir.join(".text.txt"), &transcript).map_err(|_| "disk")?;
        }
        if mode == "meeting" {
            self.stage("summarizing", None)?;
            let text = fs::read_to_string(transcript).map_err(|_| "disk")?;
            self.summarize(&text)?;
        }
        Ok(())
    }
}
pub(crate) fn work(e: Shared) {
    while !e.stopping.load(Ordering::SeqCst) {
        let next = e.transfers.db.lock().unwrap().query_row(
            "SELECT id,name,hash,mode FROM uploads WHERE status='queued' ORDER BY rowid LIMIT 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        );
        let Ok((id, name, hash, mode)) = next else {
            std::thread::sleep(Duration::from_millis(750));
            continue;
        };
        let job = Job {
            e: &e,
            dir: e.transfers.root.join(&id),
            id,
        };
        let result = job.process(&name, &hash, &mode);
        for file in [
            ".audio.wav",
            ".request",
            ".schema",
            ".answer",
            ".text.txt",
            ".text.srt",
        ] {
            let _ = fs::remove_file(job.dir.join(file));
        }
        let _ = job.stage(if result.is_ok() { "done" } else { "failed" }, result.err());
    }
}

// Shorter than the relay's response-header timeout. Never download the transcript
// just to deliver a completion notification.
async fn wait(
    State(e): State<Shared>,
    Extension(ctx): Extension<Context>,
    Params(id): Params<String>,
) -> Reply {
    for attempt in 0..=15 {
        let status: String = e
            .transfers
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT status FROM uploads WHERE id=? AND device=?",
                params![id, device_id(&ctx)],
                |r| r.get(0),
            )
            .map_err(|_| StatusCode::NOT_FOUND)?;
        if matches!(status.as_str(), "done" | "failed" | "cancelled") || attempt == 15 {
            return Ok(Json(json!({"status":status})));
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Err(IO)
}
