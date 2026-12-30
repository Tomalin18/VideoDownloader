//! Keeps the library in step with its folder on disk: categories, folders and videos
//! added in Finder appear, and ones removed there disappear.

use crate::files::{hidden_entry, valid_title};
use crate::{load_taxonomy, Engine};
use rusqlite::{params, Connection};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use unicode_normalization::UnicodeNormalization;
use video_core::devices;

/// File types picked up from the library folder.
const VIDEO_EXTENSIONS: [&str; 14] =
    ["mp4", "m4v", "webm", "mov", "ogv", "mkv", "avi", "wmv", "flv", "ts", "m2ts", "mpg", "mpeg", "3gp"];

const INTERVAL: Duration = Duration::from_secs(10);

/// What one pass saw on disk.
#[derive(Default)]
struct Snapshot {
    /// Category directory names.
    categories: Vec<String>,
    /// `category/folder` → video files in it with their sizes.
    folders: Vec<(String, String, Vec<(String, u64)>)>,
}

/// Changes seen once and waiting for a second pass to confirm them.
#[derive(Default)]
pub(crate) struct Pending {
    /// New files with the size seen last time; a file is added once its size stops changing.
    sizes: HashMap<PathBuf, u64>,
    /// Things missing from disk last time (categories, folders and job ids).
    missing: HashSet<String>,
}

/// Case- and Unicode-form-insensitive key for comparing names from disk with stored ones.
fn key(text: &str) -> String {
    text.nfc().collect::<String>().to_lowercase()
}

fn visible_entries(path: &Path) -> Vec<fs::DirEntry> {
    let Ok(entries) = fs::read_dir(path) else { return Vec::new() };
    entries.flatten().filter(|e| e.file_name().to_str().is_some_and(|n| !hidden_entry(n))).collect()
}

fn is_video(name: &str) -> bool {
    Path::new(name).extension().and_then(|e| e.to_str()).is_some_and(|e| VIDEO_EXTENSIONS.contains(&e.to_lowercase().as_str()))
}

/// Job kind for a file found on disk: `video` for video containers, `audio` for
/// the directly-playable audio containers (m4a/mp3/aac), or `None` for anything
/// else. Audio has no transcode path, so only playable audio types are adopted.
fn import_kind(name: &str) -> Option<&'static str> {
    if is_video(name) {
        Some("video")
    } else if crate::files::audio_type(Path::new(name)).is_some() {
        Some("audio")
    } else {
        None
    }
}

impl Engine {
    pub(crate) fn syncer(self: &Arc<Self>) {
        let mut pending = Pending::default();
        while !self.stopping.load(Ordering::SeqCst) {
            self.sync_library(&mut pending);
            let mut waited = Duration::ZERO;
            while waited < INTERVAL && !self.stopping.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(200));
                waited += Duration::from_millis(200);
            }
        }
    }

    /// Reads the library folder without holding the database lock.
    fn snapshot(&self) -> Snapshot {
        let mut snapshot = Snapshot::default();
        for entry in visible_entries(&self.layout.videos) {
            let Some(category) = entry.file_name().to_str().map(str::to_string) else { continue };
            if !entry.file_type().is_ok_and(|t| t.is_dir()) || !valid_title(&category) {
                continue;
            }
            let mut pending = vec![(entry.path(), String::new())];
            while let Some((directory, relative)) = pending.pop() {
                if crate::files::is_symlink(&directory) {
                    continue;
                }
                let mut videos = Vec::new();
                for child in visible_entries(&directory) {
                    let Some(name) = child.file_name().to_str().map(str::to_owned) else { continue };
                    let Ok(kind) = child.file_type() else { continue };
                    if kind.is_dir() && valid_title(&name) {
                        let path = if relative.is_empty() { name } else { format!("{relative}/{name}") };
                        pending.push((child.path(), path));
                    } else if kind.is_file() && !relative.is_empty() && import_kind(&name).is_some() {
                        if let Ok(metadata) = child.metadata() {
                            videos.push((name, metadata.len()));
                        }
                    }
                }
                if !relative.is_empty() {
                    snapshot.folders.push((category.clone(), relative, videos));
                }
            }
            snapshot.categories.push(category);
        }
        snapshot
    }

    /// One pass: adds what appeared on disk and drops what is gone for two passes in a row.
    pub(crate) fn sync_library(&self, pending: &mut Pending) {
        if !self.layout.disk_ready() {
            return;
        }
        {
            let db = self.db.lock().unwrap();
            let created: bool = db.prepare("SELECT 1 FROM meta WHERE key='created'").and_then(|mut s| s.exists([])).unwrap_or(true);
            if !created {
                for category in self.layout.categories() {
                    let _ = fs::create_dir_all(self.layout.videos.join(category));
                }
                let _ = db.execute("INSERT OR IGNORE INTO meta(key,value) VALUES('created','1')", []);
            }
        }
        if let Some(unfiled) = self.layout.safe_folder(&self.unfiled()) {
            let _ = fs::create_dir_all(unfiled);
        }
        let snapshot = self.snapshot();
        let db = self.db.lock().unwrap();
        if !self.layout.disk_ready() {
            return;
        }
        let missing = std::mem::take(&mut pending.missing);
        let confirmed = |item: &str, now: &mut HashSet<String>| {
            now.insert(item.to_string());
            missing.contains(item)
        };
        let mut now_missing = HashSet::new();

        // Categories.
        let stored = self.layout.categories();
        let on_disk: HashMap<String, &String> = snapshot.categories.iter().map(|c| (key(c), c)).collect();
        let unfiled = self.unfiled();
        let unfiled_category = unfiled.split_once('/').map(|(c, _)| c.to_string()).unwrap_or_default();
        let mut changed = false;
        for category in &stored {
            if !on_disk.contains_key(&key(category)) && key(category) != key(&unfiled_category)
                && confirmed(&format!("category:{}", key(category)), &mut now_missing)
            {
                let _ = db.execute("DELETE FROM categories WHERE name=?1", params![category]);
                changed = true;
            }
        }
        let known: HashSet<String> = stored.iter().map(|c| key(c)).collect();
        for category in &snapshot.categories {
            if !known.contains(&key(category)) && !self.folder_titled(&db, category) {
                let _ = db.execute("INSERT OR IGNORE INTO categories(name) VALUES(?1)", params![category]);
                changed = true;
            }
        }
        if changed {
            if let Ok(taxonomy) = load_taxonomy(&db) {
                self.layout.set_taxonomy(taxonomy);
            }
        }
        // Stored spelling of each category, by key.
        let spelling: HashMap<String, String> = self.layout.categories().into_iter().map(|c| (key(&c), c)).collect();

        // Folders.
        let registered: Vec<String> = db
            .prepare("SELECT name FROM folders")
            .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
            .unwrap_or_default();
        let registered_keys: HashSet<String> = registered.iter().map(|f| key(f)).collect();
        let disk_folders: HashSet<String> = snapshot.folders.iter().map(|(c, f, _)| key(&format!("{c}/{f}"))).collect();
        for folder in &registered {
            let folder_key = key(folder);
            if disk_folders.contains(&folder_key) || folder_key == key(&unfiled) {
                continue;
            }
            // Downloads still waiting for this folder recreate it instead.
            if self.waiting_for(&db, folder) {
                if let Some(path) = self.layout.safe_folder(folder) {
                    let _ = fs::create_dir_all(path);
                }
                continue;
            }
            if confirmed(&format!("folder:{folder_key}"), &mut now_missing) {
                let _ = db.execute("DELETE FROM folders WHERE name=?1", params![folder]);
            }
        }
        let mut folder_names: HashMap<String, String> = registered.iter().map(|f| (key(f), f.clone())).collect();
        for (category, folder, _) in &snapshot.folders {
            let Some(category) = spelling.get(&key(category)) else { continue };
            let name = if let Some((parent, leaf)) = folder.rsplit_once('/') {
                let Some(parent) = folder_names.get(&key(&format!("{category}/{parent}"))) else { continue };
                format!("{parent}/{leaf}")
            } else {
                format!("{category}/{folder}")
            };
            if registered_keys.contains(&key(&name)) || !self.layout.safe_folder(&name).is_some_and(|p| p.is_dir()) {
                continue;
            }
            if db.execute("INSERT OR IGNORE INTO folders(name) VALUES(?1)", params![name]).is_ok() {
                folder_names.insert(key(&name), name);
            }
        }

        // Videos.
        let mut known_files: HashSet<String> = HashSet::new();
        let mut writing: HashSet<String> = HashSet::new();
        let mut finished: Vec<(String, String, Vec<String>)> = Vec::new();
        if let Ok(mut statement) = db.prepare("SELECT id,status,folder,files FROM jobs WHERE folder IS NOT NULL") {
            let rows = statement.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
            });
            for (id, status, folder, files) in rows.into_iter().flatten().flatten() {
                let files: Vec<String> = serde_json::from_str(&files).unwrap_or_default();
                for name in &files {
                    known_files.insert(key(&format!("{folder}/{name}")));
                }
                if matches!(status.as_str(), "running" | "saving" | "canceling") {
                    writing.insert(key(&folder));
                } else if status == "done" {
                    finished.push((id, folder, files));
                }
            }
        }
        for (_, entry) in &self.library {
            known_files.insert(key(&entry.file));
        }
        for (id, folder, files) in finished {
            let Some(directory) = self.layout.safe_folder(&folder) else { continue };
            let gone = !files.is_empty() && files.iter().all(|name| !directory.join(name).exists());
            if gone && confirmed(&format!("job:{id}"), &mut now_missing) {
                let _ = db.execute("DELETE FROM progress WHERE job_id=?1", params![id]);
                let _ = db.execute("DELETE FROM device_progress WHERE job_id=?1", params![id]);
                let _ = db.execute("DELETE FROM playback WHERE job_id=?1", params![id]);
                let _ = db.execute("DELETE FROM chapters WHERE job_id=?1", params![id]);
                let _ = db.execute("DELETE FROM chapter_scans WHERE job_id=?1", params![id]);
                let _ = db.execute("DELETE FROM bookmarks WHERE job_id=?1", params![id]);
                let _ = db.execute("DELETE FROM jobs WHERE id=?1", params![id]);
            }
        }
        let mut sizes = HashMap::new();
        for (category, folder, videos) in &snapshot.folders {
            let folder_key = key(&format!("{category}/{folder}"));
            let Some(folder) = folder_names.get(&folder_key) else { continue };
            if writing.contains(&folder_key) {
                continue;
            }
            let Some(directory) = self.layout.safe_folder(folder) else { continue };
            let mut fresh: Vec<&(String, u64)> = videos
                .iter()
                .filter(|(name, _)| !known_files.contains(&key(&format!("{folder}/{name}"))))
                .collect();
            fresh.sort_by_key(|(name, _)| name.to_lowercase());
            for (name, size) in fresh {
                let path = directory.join(name);
                if pending.sizes.get(&path) != Some(size) {
                    sizes.insert(path, *size);
                    continue;
                }
                if !fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == *size) {
                    continue;
                }
                let title = Path::new(name).file_stem().and_then(|s| s.to_str()).unwrap_or(name).to_string();
                let kind = import_kind(name).unwrap_or("video");
                let _ = db.execute(
                    "INSERT INTO jobs(id,url,title,host,status,folder,files,kind) VALUES(?1,'',?2,'','done',?3,?4,?5)",
                    params![devices::token(16), title, folder, serde_json::to_string(&[name]).unwrap_or_default(), kind],
                );
            }
        }
        pending.sizes = sizes;
        pending.missing = now_missing;
    }

    /// Whether downloads that have not finished yet are headed for `folder`.
    fn waiting_for(&self, db: &Connection, folder: &str) -> bool {
        db.prepare("SELECT 1 FROM jobs WHERE (folder=?1 OR instr(folder,?1 || '/')=1) AND status NOT IN ('done','failed','canceled','removing')")
            .and_then(|mut s| s.exists(params![folder]))
            .unwrap_or(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::OptionalExtension;

    #[test]
    fn decomposed_kana_match_composed() {
        assert_eq!(key("ビデオ"), key("ヒ\u{3099}テ\u{3099}オ"));
        assert_eq!(key("パン"), key("ハ\u{309A}ン"));
        assert_eq!(key("がっこう"), key("か\u{3099}っこう"));
        assert_eq!(key("ず"), key("す\u{3099}"));
        assert_ne!(key("ハ\u{3099}"), key("パ"));
        assert_eq!(key("Anime"), key("anime"));
        assert_eq!(key("Cafe\u{301}"), key("Café"));
    }

    #[test]
    fn import_kind_classifies_by_extension() {
        assert_eq!(import_kind("clip.mp4"), Some("video"));
        assert_eq!(import_kind("movie.MKV"), Some("video"), "case-insensitive video");
        assert_eq!(import_kind("song.m4a"), Some("audio"));
        assert_eq!(import_kind("track.MP3"), Some("audio"), "case-insensitive audio");
        assert_eq!(import_kind("sound.aac"), Some("audio"));
        assert_eq!(import_kind("cover.jpg"), None, "non-media is not adopted");
        assert_eq!(import_kind("flac-not-supported.flac"), None, "only playable audio is adopted");
        assert_eq!(import_kind("noext"), None);
    }

    /// Removes the throwaway dirs when the test ends.
    struct TempDirs {
        state: PathBuf,
        library: PathBuf,
    }

    impl Drop for TempDirs {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.state);
            let _ = fs::remove_dir_all(&self.library);
        }
    }

    fn test_engine() -> (Arc<Engine>, TempDirs) {
        let tag = devices::token(8);
        let state = std::env::temp_dir().join(format!("reelden-sync-state-{tag}"));
        let library = std::env::temp_dir().join(format!("reelden-sync-lib-{tag}"));
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&library).unwrap();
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
        (Arc::new(Engine::open(&settings).unwrap()), TempDirs { state, library })
    }

    /// An audio file dropped into the library by hand is imported as an audio job,
    /// so it plays as audio and is not queued for a (pointless) video transcode.
    #[test]
    fn manually_added_audio_is_imported_with_audio_kind() {
        let (engine, _dirs) = test_engine();
        let mut pending = Pending::default();
        // First pass creates the category and default folder directories.
        engine.sync_library(&mut pending);
        let folder = engine.unfiled();
        let dir = engine.layout.safe_folder(&folder).unwrap();
        assert!(dir.is_dir(), "the default folder should be created on disk");
        fs::write(dir.join("song.mp3"), b"not-a-real-mp3-but-has-the-extension").unwrap();
        // A file is adopted once its size holds steady across two passes.
        engine.sync_library(&mut pending);
        engine.sync_library(&mut pending);
        let kind: Option<String> = engine.db.lock().unwrap()
            .query_row("SELECT kind FROM jobs WHERE files LIKE '%song.mp3%'", [], |r| r.get(0))
            .optional()
            .unwrap();
        assert_eq!(kind.as_deref(), Some("audio"), "a hand-added mp3 must be stored as an audio job");
    }

    /// A file is adopted only after its size is stable for a pass, and exactly
    /// once — later passes must not create duplicate jobs for the same file.
    #[test]
    fn audio_import_requires_a_stable_size_and_happens_once() {
        let (engine, _dirs) = test_engine();
        let mut pending = Pending::default();
        engine.sync_library(&mut pending); // create the folders on disk
        let dir = engine.layout.safe_folder(&engine.unfiled()).unwrap();
        fs::write(dir.join("track.mp3"), b"some-audio-bytes").unwrap();
        let count = || {
            engine.db.lock().unwrap()
                .query_row("SELECT count(*) FROM jobs WHERE files LIKE '%track.mp3%'", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        engine.sync_library(&mut pending); // first sight: size recorded, not imported yet
        assert_eq!(count(), 0, "a freshly seen file is not imported until its size holds steady");
        engine.sync_library(&mut pending); // size steady: imported
        assert_eq!(count(), 1);
        engine.sync_library(&mut pending);
        engine.sync_library(&mut pending);
        assert_eq!(count(), 1, "an already-imported file is not adopted a second time");
    }

    /// When a finished file disappears, its per-device progress rows are cleared.
    #[test]
    fn removing_job_clears_device_progress() {
        let (engine, _dirs) = test_engine();
        let mut pending = Pending::default();
        engine.sync_library(&mut pending);
        let dir = engine.layout.safe_folder(&engine.unfiled()).unwrap();
        fs::write(dir.join("clip.mp4"), b"some-video-bytes").unwrap();
        engine.sync_library(&mut pending);
        engine.sync_library(&mut pending);
        let id: String = engine.db.lock().unwrap()
            .query_row("SELECT id FROM jobs WHERE files LIKE '%clip.mp4%'", [], |r| r.get(0)).unwrap();
        engine.db.lock().unwrap().execute(
            "INSERT INTO device_progress(job_id,position,device_id,seconds,duration,updated_at) VALUES(?1,0,'dev',1.0,2.0,3)",
            params![id],
        ).unwrap();
        fs::remove_file(dir.join("clip.mp4")).unwrap();
        engine.sync_library(&mut pending);
        engine.sync_library(&mut pending);
        let count: i64 = engine.db.lock().unwrap()
            .query_row("SELECT count(*) FROM device_progress WHERE job_id=?1", params![id], |r| r.get(0)).unwrap();
        assert_eq!(count, 0, "device progress of a removed video must be cleared");
    }

    /// When a finished file disappears, its chapters and scan marker are cleared.
    #[test]
    fn removing_job_clears_chapters() {
        let (engine, _dirs) = test_engine();
        let mut pending = Pending::default();
        engine.sync_library(&mut pending);
        let dir = engine.layout.safe_folder(&engine.unfiled()).unwrap();
        fs::write(dir.join("clip.mp4"), b"some-video-bytes").unwrap();
        engine.sync_library(&mut pending);
        engine.sync_library(&mut pending);
        let id: String = engine.db.lock().unwrap()
            .query_row("SELECT id FROM jobs WHERE files LIKE '%clip.mp4%'", [], |r| r.get(0)).unwrap();
        {
            let db = engine.db.lock().unwrap();
            db.execute("INSERT INTO chapters(job_id,position,idx,start_seconds,end_seconds,title,kind) VALUES(?1,0,0,0.0,5.0,'Intro','chapter')", params![id]).unwrap();
            db.execute("INSERT INTO chapter_scans(job_id,position,scanned_at) VALUES(?1,0,0)", params![id]).unwrap();
        }
        fs::remove_file(dir.join("clip.mp4")).unwrap();
        engine.sync_library(&mut pending);
        engine.sync_library(&mut pending);
        let db = engine.db.lock().unwrap();
        let chapters: i64 = db.query_row("SELECT count(*) FROM chapters WHERE job_id=?1", params![id], |r| r.get(0)).unwrap();
        let scans: i64 = db.query_row("SELECT count(*) FROM chapter_scans WHERE job_id=?1", params![id], |r| r.get(0)).unwrap();
        assert_eq!((chapters, scans), (0, 0), "chapters and scan marker must be cleared");
    }

    /// When a finished file disappears from disk, its job is removed and its
    /// bookmarks go with it (no orphan rows left behind).
    #[test]
    fn removing_job_clears_bookmarks() {
        let (engine, _dirs) = test_engine();
        let mut pending = Pending::default();
        engine.sync_library(&mut pending); // create folders
        let dir = engine.layout.safe_folder(&engine.unfiled()).unwrap();
        fs::write(dir.join("clip.mp4"), b"some-video-bytes").unwrap();
        engine.sync_library(&mut pending); // size seen
        engine.sync_library(&mut pending); // adopted
        let id: String = engine.db.lock().unwrap()
            .query_row("SELECT id FROM jobs WHERE files LIKE '%clip.mp4%'", [], |r| r.get(0)).unwrap();
        engine.db.lock().unwrap().execute(
            "INSERT INTO bookmarks(id,job_id,position,seconds,note,created_at,updated_at) VALUES(?1,?2,0,1.0,'n',0,0)",
            params![devices::token(16), id],
        ).unwrap();
        fs::remove_file(dir.join("clip.mp4")).unwrap();
        engine.sync_library(&mut pending); // seen missing once
        engine.sync_library(&mut pending); // confirmed gone, removed
        let count: i64 = engine.db.lock().unwrap()
            .query_row("SELECT count(*) FROM bookmarks WHERE job_id=?1", params![id], |r| r.get(0)).unwrap();
        assert_eq!(count, 0, "bookmarks of a removed video must be cleared");
    }

    /// A zero-length file is adopted the same way a zero-length video would be
    /// (its size is trivially stable). This asserts only the record and its kind,
    /// not that an empty file can actually play.
    #[test]
    fn zero_length_audio_is_adopted_like_any_file() {
        let (engine, _dirs) = test_engine();
        let mut pending = Pending::default();
        engine.sync_library(&mut pending);
        let dir = engine.layout.safe_folder(&engine.unfiled()).unwrap();
        fs::write(dir.join("empty.m4a"), b"").unwrap();
        engine.sync_library(&mut pending);
        engine.sync_library(&mut pending);
        let kind: Option<String> = engine.db.lock().unwrap()
            .query_row("SELECT kind FROM jobs WHERE files LIKE '%empty.m4a%'", [], |r| r.get(0))
            .optional()
            .unwrap();
        assert_eq!(kind.as_deref(), Some("audio"), "a zero-length m4a is adopted as an audio job, like any file");
    }
}
