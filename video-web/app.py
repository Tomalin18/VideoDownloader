import ipaddress
import json
import os
from pathlib import Path
import re
import shutil
import signal
import socket
import sqlite3
import subprocess
import threading
from urllib.parse import unquote, urlsplit
from uuid import uuid4

from flask import Flask, abort, jsonify, render_template, request, send_file
from waitress import serve
from file_ops import copy_exclusive, same_contents

BASE = Path(__file__).resolve().parent
DISK = Path(os.environ.get("VIDEO_VOLUME", "/Volumes/TomaSSD"))
VIDEOS = DISK / "Videos"
ROOT = VIDEOS / "Web"
DOWNLOADER = Path(os.environ.get("VIDEO_DOWNLOADER", BASE.parent / "download-video.sh"))
STATE = Path(os.environ.get("VIDEO_STATE", Path.home() / "Library/Application Support/VideoDownloader"))
BIND = os.environ.get("VIDEO_BIND", "127.0.0.1")
PORT = int(os.environ.get("VIDEO_PORT", "8765"))
PEERS = set(os.environ.get("VIDEO_PEERS", "127.0.0.1").split(",")) | {BIND}
HOSTS = os.environ.get("VIDEO_HOSTS", f"{BIND},{'localhost' if BIND == '127.0.0.1' else BIND}").split(",")
WORKERS = 6
VIDEO_TYPES = {
    ".mp4": "video/mp4", ".m4v": "video/mp4", ".webm": "video/webm",
    ".mov": "video/quicktime", ".ogv": "video/ogg",
}

app = Flask(__name__)
app.config.update(MAX_CONTENT_LENGTH=65536, TRUSTED_HOSTS=HOSTS)
locale = json.loads((BASE / "zh-TW.json").read_text(encoding="utf-8"))
CATEGORIES = tuple(locale["categories"].values())
UNFILED = f'{locale["categories"]["video"]}/{locale["unfiled"]}'
lock = threading.RLock()
processes = {}
active = set()
progress = {}
stopping = threading.Event()
STATE.mkdir(mode=0o700, parents=True, exist_ok=True)
library_path = STATE / "library.json"
library = json.loads(library_path.read_text(encoding="utf-8")) if library_path.is_file() else {}
database = sqlite3.connect(STATE / "downloads.sqlite3", check_same_thread=False)
database.row_factory = sqlite3.Row
with database:
    database.execute("""
        CREATE TABLE IF NOT EXISTS jobs (
            id TEXT PRIMARY KEY, url TEXT NOT NULL, title TEXT NOT NULL, host TEXT NOT NULL,
            status TEXT NOT NULL, error TEXT, files TEXT NOT NULL DEFAULT '[]'
        )
    """)
    if "folder" not in {column["name"] for column in database.execute("PRAGMA table_info(jobs)")}:
        database.execute("ALTER TABLE jobs ADD COLUMN folder TEXT")
    database.execute("CREATE TABLE IF NOT EXISTS folders (name TEXT PRIMARY KEY COLLATE NOCASE)")
    database.execute("INSERT OR IGNORE INTO folders(name) VALUES(?)", (UNFILED,))
    for entry in library.values():
        database.execute("INSERT OR IGNORE INTO folders(name) VALUES(?)", (entry.get("folder", UNFILED),))
    database.execute("UPDATE jobs SET status='failed', error='interrupted' WHERE status='running'")
    database.execute("UPDATE jobs SET status='canceled' WHERE status='canceling'")
    database.execute("UPDATE jobs SET status='queued' WHERE status='saving'")


def disk_ready():
    return DISK.is_mount() and os.access(DISK, os.W_OK) and ROOT.resolve().is_relative_to(DISK.resolve())


def safe_folder(name):
    if not isinstance(name, str):
        raise ValueError
    category, separator, title = name.partition("/")
    if separator and category not in CATEGORIES:
        raise ValueError
    if not separator:
        title = category
    if (not title or title.startswith(".") or title.casefold() in {"web", *CATEGORIES}
            or len(title.encode("utf-8")) > 120 or re.search(r'[/\\:\x00-\x1f\x7f]', title)):
        raise ValueError
    parent = VIDEOS / category if separator else VIDEOS
    candidate = parent / title
    if parent.is_symlink() or candidate.is_symlink() or candidate.resolve().parent != parent.resolve():
        raise ValueError
    return candidate


@app.before_request
def restrict_access():
    if request.remote_addr not in PEERS:
        abort(403)
    if request.method == "POST" and (
        not request.is_json or request.headers.get("Origin", "") != request.host_url.rstrip("/")
    ):
        abort(403)


@app.after_request
def set_headers(response):
    response.headers["Cache-Control"] = "no-store"
    response.headers["X-Content-Type-Options"] = "nosniff"
    response.headers["Referrer-Policy"] = "no-referrer"
    response.headers["Content-Security-Policy"] = "default-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'"
    return response


@app.errorhandler(400)
@app.errorhandler(403)
@app.errorhandler(404)
@app.errorhandler(413)
def api_error(error):
    return jsonify(error={400: "invalid", 403: "forbidden", 404: "missing", 413: "too_many"}[error.code]), error.code


def parse_url(url):
    if len(url) > 2048 or re.search(r"[\s\x00-\x1f\x7f]", url):
        raise ValueError
    address = urlsplit(url)
    if address.scheme not in ("https", "http") or not address.hostname or address.username or address.password:
        raise ValueError
    if address.port not in (None, 80, 443):
        raise ValueError
    if "." not in address.hostname or address.hostname.endswith((".local", ".home.arpa")):
        raise ValueError
    return address


def public_host(address):
    port = address.port or (443 if address.scheme == "https" else 80)
    endpoints = socket.getaddrinfo(address.hostname, port, type=socket.SOCK_STREAM)
    return bool(endpoints) and all(ipaddress.ip_address(endpoint[4][0]).is_global for endpoint in endpoints)


@app.get("/")
def index():
    return render_template("index.html", t=locale)


@app.get("/api/labels")
def labels():
    return jsonify(locale)


def playable(files):
    return [Path(name).suffix.lower() in VIDEO_TYPES for name in files]


@app.get("/api/jobs")
def list_jobs():
    with lock:
        rows = database.execute("SELECT id,title,host,status,error,files,folder FROM jobs WHERE status != 'removing' ORDER BY rowid DESC").fetchall()
        folders = [row["name"] for row in database.execute("SELECT name FROM folders ORDER BY name COLLATE NOCASE")]
        jobs = []
        for row in rows:
            files = json.loads(row["files"])
            folder = row["folder"] or UNFILED
            asset = f"{folder}/{files[0]}" if row["folder"] and len(files) == 1 else None
            jobs.append({**dict(row), "files": files, "folder": folder, "asset": asset,
                         "playable": playable(files), "progress": progress.get(row["id"])})
    mounted = disk_ready()
    if mounted:
        for key, entry in library.items():
            source = archived_file(entry)
            if source:
                jobs.append({"id": key, "title": entry["title"], "host": "", "status": "done",
                             "error": None, "progress": None, "files": [source.name], "playable": [True],
                             "folder": entry.get("folder", UNFILED), "asset": entry["file"]})
    return jsonify(jobs=jobs, folders=folders, disk=mounted)


@app.post("/api/folders")
def add_folder():
    payload = request.get_json()
    name = payload.get("name") if isinstance(payload, dict) else None
    category = payload.get("category", CATEGORIES[-1]) if isinstance(payload, dict) else None
    if not isinstance(name, str) or category not in CATEGORIES:
        return jsonify(error="invalid_folder"), 400
    folder = f"{category}/{name.strip()}"
    try:
        target = safe_folder(folder)
    except ValueError:
        return jsonify(error="invalid_folder"), 400
    if not disk_ready():
        return jsonify(error="disk"), 409
    with lock, database:
        if database.execute("SELECT 1 FROM folders WHERE name=?", (folder,)).fetchone():
            return jsonify(error="folder_exists"), 409
        try:
            target.mkdir(parents=True)
        except FileExistsError:
            return jsonify(error="folder_exists"), 409
        except OSError:
            return jsonify(error="folder_failed"), 409
        database.execute("INSERT INTO folders(name) VALUES(?)", (folder,))
    return jsonify(folder=folder), 201


@app.post("/api/jobs")
def add_jobs():
    payload = request.get_json()
    if not isinstance(payload, dict) or not isinstance(payload.get("urls"), str):
        abort(400)
    urls = list(dict.fromkeys(payload["urls"].split()))
    if not urls:
        abort(400)
    if len(urls) > 30:
        return jsonify(error="too_many"), 400
    try:
        parsed = [(url, parse_url(url)) for url in urls]
    except ValueError:
        abort(400)
    if not disk_ready():
        return jsonify(error="disk"), 409
    with lock, database:
        folder = payload.get("folder", UNFILED)
        if not isinstance(folder, str):
            return jsonify(error="invalid_folder"), 400
        registered = database.execute("SELECT name FROM folders WHERE name=?", (folder,)).fetchone()
        if not registered:
            return jsonify(error="invalid_folder"), 400
        folder = registered["name"]
        for url, address in parsed:
            title = unquote(address.path.rstrip("/").rsplit("/", 1)[-1]) or address.hostname
            database.execute("INSERT INTO jobs(id,url,title,host,status,folder) VALUES(?,?,?,?,?,?)",
                             (uuid4().hex, url, title[:140], address.hostname, "queued", folder))
    return jsonify(ok=True), 201


def interrupt(process, sig):
    try:
        os.killpg(process.pid, sig)
    except ProcessLookupError:
        pass


def finish_cancel(process):
    try:
        process.wait(timeout=4)
    except subprocess.TimeoutExpired:
        interrupt(process, signal.SIGKILL)


@app.post("/api/jobs/<job_id>/<action>")
def change_job(job_id, action):
    with lock, database:
        row = database.execute("SELECT status FROM jobs WHERE id=?", (job_id,)).fetchone()
        if not row:
            abort(404)
        status = row["status"]
        if action == "cancel" and status in ("running", "queued"):
            process = processes.get(job_id)
            database.execute("UPDATE jobs SET status=? WHERE id=?", ("canceling" if status == "running" else "canceled", job_id))
            if process:
                interrupt(process, signal.SIGINT)
                threading.Thread(target=finish_cancel, args=(process,), daemon=True).start()
        elif action == "remove" and status in ("running", "queued", "canceling", "canceled", "failed"):
            database.execute("UPDATE jobs SET status='removing' WHERE id=?", (job_id,))
            process = processes.get(job_id)
            if process and status == "running":
                interrupt(process, signal.SIGINT)
                threading.Thread(target=finish_cancel, args=(process,), daemon=True).start()
        elif action == "retry" and status in ("canceled", "failed"):
            if not disk_ready():
                return jsonify(error="disk"), 409
            progress.pop(job_id, None)
            database.execute("UPDATE jobs SET status='queued', error=NULL WHERE id=?", (job_id,))
        else:
            return jsonify(error="job_changed"), 409
    return jsonify(ok=True)


def archived_file(entry):
    directory = (DISK / "Videos").resolve()
    source = (directory / entry["file"]).resolve()
    if source.is_relative_to(directory) and source.is_file() and source.suffix.lower() in VIDEO_TYPES:
        return source
    return None


def get_file(job_id, position):
    if not disk_ready():
        abort(404)
    entry = library.get(job_id)
    if entry:
        source = archived_file(entry)
        if source and position == 0:
            return source, entry["title"], entry.get("folder", UNFILED)
        abort(404)
    with lock:
        row = database.execute("SELECT title,files,folder FROM jobs WHERE id=? AND status='done'", (job_id,)).fetchone()
    if not row:
        abort(404)
    files = json.loads(row["files"])
    if position >= len(files):
        abort(404)
    try:
        directory = safe_folder(row["folder"]) if row["folder"] else ROOT / job_id
    except ValueError:
        abort(404)
    resolved = (directory / files[position]).resolve()
    if resolved.parent != directory.resolve() or not resolved.is_file():
        abort(404)
    return resolved, row["title"], row["folder"] or UNFILED


@app.get("/files/<job_id>/<int:position>")
def file(job_id, position):
    source, _, _ = get_file(job_id, position)
    return send_file(source, as_attachment=True, conditional=True)


@app.get("/watch/<job_id>/<int:position>")
def watch(job_id, position):
    source, title, folder = get_file(job_id, position)
    if source.suffix.lower() not in VIDEO_TYPES:
        abort(404)
    return render_template("watch.html", t=locale, title=title, job_id=job_id, position=position, folder=folder)


@app.get("/stream/<job_id>/<int:position>")
def stream(job_id, position):
    source, _, _ = get_file(job_id, position)
    media_type = VIDEO_TYPES.get(source.suffix.lower())
    if not media_type:
        abort(404)
    return send_file(source, mimetype=media_type, as_attachment=False, conditional=True)


def failure_reason(lines):
    output = "\n".join(lines).lower()
    if re.search(r"drm|加密媒體", output):
        return "protected"
    if re.search(r"http(?: error)? [45]\d\d|cloudflare|captcha|log.?in", output):
        return "unavailable"
    if re.search(r"unsupported url|no (?:video )?formats|未偵測到|unable to extract", output):
        return "unsupported"
    return "download_failed"


def read_progress(line):
    if not line.startswith("VIDEO_PROGRESS "):
        return None
    match = re.fullmatch(r"VIDEO_PROGRESS (\d+) (\d+|NA) (\d+|NA)", line.strip())
    if not match:
        return None
    downloaded, exact, estimate = (int(value) if value != "NA" else None for value in match.groups())
    total = exact or estimate
    return {
        "bytes": downloaded,
        "percent": min(99, int(downloaded * 100 / total)) if total else None,
        "estimated": bool(not exact and estimate),
    }


def publish_files(directory, names, folder, url):
    destination = safe_folder(folder)
    destination.mkdir(parents=True, exist_ok=True)
    episode = re.search(r"(?:^|[-_/])episode[-_](\d+)(?:/|$)", urlsplit(url).path, re.IGNORECASE)
    published = []
    for name in names:
        source = directory / name
        if source.is_symlink() or not source.is_file():
            raise ValueError
        stem = f"第 {int(episode[1])} 集" if episode and folder != UNFILED and len(names) == 1 else source.stem
        for attempt in range(100):
            suffix = "" if not attempt else f" [{directory.name[:8]}-{attempt}]"
            target = destination / f"{stem}{suffix}{source.suffix}"
            try:
                copy_exclusive(source, target)
            except FileExistsError:
                if not same_contents(source, target):
                    continue
            published.append(target.name)
            break
        else:
            raise FileExistsError
    return published


def run(job):
    job_id = job["id"]
    process = None
    directory = ROOT / job_id
    files, errors = [], []
    published = []
    folder = job["folder"] or UNFILED
    error = "download_failed"
    completed = False
    try:
        if not public_host(parse_url(job["url"])):
            error = "invalid"
            return
        with lock:
            status = database.execute("SELECT status FROM jobs WHERE id=?", (job_id,)).fetchone()["status"]
            if status != "running" or stopping.is_set():
                return
            if not disk_ready():
                error = "disk"
                return
            process = subprocess.Popen(
                [str(DOWNLOADER), "-o", str(directory), job["url"]],
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8",
                errors="replace", start_new_session=True, env={**os.environ, "VIDEO_PROGRESS": "1"},
            )
            processes[job_id] = process
        with process.stdout:
            for line in process.stdout:
                current = read_progress(line)
                if current is not None:
                    with lock:
                        progress[job_id] = current
                elif line.startswith("已下載："):
                    file_path = Path(line.removeprefix("已下載：").rstrip("\r\n"))
                    if file_path.resolve().parent == directory.resolve() and file_path.is_file():
                        files.append(file_path.name)
                elif "ERROR:" in line or "Playwright" in line or "加密媒體" in line:
                    errors.append(line[:500])
                    errors = errors[-12:]
        if process.wait() == 0 and files:
            with lock, database:
                status = database.execute("SELECT status FROM jobs WHERE id=?", (job_id,)).fetchone()["status"]
                if status != "running" or stopping.is_set():
                    return
                if not disk_ready():
                    error = "disk"
                    return
                database.execute("UPDATE jobs SET status='saving' WHERE id=?", (job_id,))
            published = publish_files(directory, files, folder, job["url"])
            completed = True
        else:
            error = failure_reason(errors)
    except (ValueError, OSError):
        pass
    finally:
        with lock, database:
            processes.pop(job_id, None)
            progress.pop(job_id, None)
            status = database.execute("SELECT status FROM jobs WHERE id=?", (job_id,)).fetchone()["status"]
            if completed:
                database.execute("UPDATE jobs SET status='done', title=?, files=?, folder=?, error=NULL WHERE id=?",
                                 (Path(published[0]).stem.rsplit(" [", 1)[0], json.dumps(published), folder, job_id))
            elif status in ("canceling", "canceled"):
                database.execute("UPDATE jobs SET status='canceled', error=NULL WHERE id=?", (job_id,))
            elif status == "removing":
                pass
            elif stopping.is_set():
                database.execute("UPDATE jobs SET status='queued', error=NULL WHERE id=?", (job_id,))
            else:
                database.execute("UPDATE jobs SET status='failed', error=? WHERE id=?", (error, job_id))
            active.discard(job_id)
        if completed:
            try:
                for name in files:
                    (directory / name).unlink(missing_ok=True)
                directory.rmdir()
            except OSError:
                pass


def worker():
    while not stopping.is_set():
        with lock, database:
            job = database.execute("SELECT id,url,folder FROM jobs WHERE status='queued' ORDER BY rowid LIMIT 1").fetchone()
            if job:
                database.execute("UPDATE jobs SET status='running' WHERE id=?", (job["id"],))
                active.add(job["id"])
        if job:
            run(job)
        else:
            stopping.wait(0.5)


def remove_jobs():
    while not stopping.is_set():
        with lock:
            pending = [row["id"] for row in database.execute("SELECT id FROM jobs WHERE status='removing'")
                       if row["id"] not in active and re.fullmatch(r"[0-9a-f]{32}", row["id"])]
        for job_id in pending:
            if not disk_ready():
                break
            try:
                shutil.rmtree(ROOT / job_id)
            except FileNotFoundError:
                pass
            except OSError:
                continue
            with lock, database:
                database.execute("DELETE FROM jobs WHERE id=? AND status='removing'", (job_id,))
        stopping.wait(0.4)


def stop_all(_signal, _frame):
    with lock:
        stopping.set()
        running = list(processes.values())
    for process in running:
        interrupt(process, signal.SIGINT)
    for process in running:
        finish_cancel(process)
    with lock, database:
        database.execute("UPDATE jobs SET status='queued', error=NULL WHERE status='running'")
    raise SystemExit


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, stop_all)
    threading.Thread(target=remove_jobs, daemon=True).start()
    for _ in range(WORKERS):
        threading.Thread(target=worker, daemon=True).start()
    serve(app, host=BIND, port=PORT, threads=8, clear_untrusted_proxy_headers=True)
