//! Library management: renaming, moving and deleting finished videos, and renaming or deleting folders.

use crate::download::chosen_name;
use crate::files::valid_title;
use crate::media::Media;
use crate::{load_taxonomy, Engine};
use rusqlite::{params, Connection, OptionalExtension};
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) type Outcome = Result<(), &'static str>;

pub(crate) struct Finished {
    pub(crate) files: Vec<String>,
    pub(crate) directory: PathBuf,
    pub(crate) folder: Option<String>,
}

/// Statuses that may still write into a job's folder.
const WRITING: &str = "'running','saving','canceling'";

/// Whether a folder holds nothing but Finder metadata; if so, that metadata is removed.
fn only_clutter(directory: &Path, names: &[std::ffi::OsString]) -> bool {
    let clutter = |name: &std::ffi::OsString| name.to_str().is_some_and(|n| n == ".DS_Store" || n.starts_with("._"));
    if !names.iter().all(clutter) {
        return false;
    }
    for name in names {
        let _ = fs::remove_file(directory.join(name));
    }
    true
}

pub(crate) fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Capture cache keys before a directory moves, without following symlinks.
fn prepared_keys(root: &Path) -> Vec<(String, PathBuf)> {
    let mut keys = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        if crate::files::is_symlink(&directory) {
            continue;
        }
        for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                if let (Some(key), Ok(relative)) = (Media::key(&real(&entry.path())), entry.path().strip_prefix(root)) {
                    keys.push((key, relative.to_path_buf()));
                }
            }
        }
    }
    keys
}

impl Engine {
    pub(crate) fn finished_job(&self, db: &Connection, job_id: &str) -> Result<Finished, &'static str> {
        if !self.layout.disk_ready() {
            return Err("disk");
        }
        let row: Option<(String, String, Option<String>)> = db
            .query_row("SELECT status,files,folder FROM jobs WHERE id=?1", params![job_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .ok()
            .flatten();
        let Some((status, files, folder)) = row else { return Err("missing") };
        if status != "done" {
            return Err("job_changed");
        }
        let directory = match &folder {
            Some(folder) => self.layout.safe_folder(folder).ok_or("missing")?,
            None => self.layout.root.join(job_id),
        };
        Ok(Finished { files: serde_json::from_str(&files).unwrap_or_default(), directory: real(&directory), folder })
    }

    /// Registered folder name (with its stored spelling), if any.
    fn registered(&self, db: &Connection, folder: &str) -> Option<String> {
        db.query_row("SELECT name FROM folders WHERE name=?1", params![folder], |r| r.get(0)).optional().ok().flatten()
    }

    /// Renames a finished video; a single-file download also renames the file on disk.
    pub(crate) fn rename_job(&self, job_id: &str, name: &str) -> Outcome {
        let name = chosen_name(name).ok_or("invalid_name")?;
        let db = self.db.lock().unwrap();
        let job = self.finished_job(&db, job_id)?;
        let mut files = job.files.clone();
        if let [only] = files.as_mut_slice() {
            let source = job.directory.join(&*only);
            let extension = source.extension().and_then(|e| e.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
            let renamed = format!("{name}{extension}");
            if renamed != *only {
                let target = job.directory.join(&renamed);
                // A case-only change points at the same file on case-insensitive disks.
                if target.exists() && renamed.to_lowercase() != only.to_lowercase() {
                    return Err("name_exists");
                }
                let key = Media::key(&real(&source));
                fs::rename(&source, &target).map_err(|_| "rename_failed")?;
                if let Some(key) = key {
                    self.media.carry(&key, &real(&target));
                }
                *only = renamed;
            }
        }
        db.execute(
            "UPDATE jobs SET title=?1, files=?2 WHERE id=?3",
            params![name, serde_json::to_string(&files).unwrap_or_default(), job_id],
        )
        .map_err(|_| "rename_failed")?;
        Ok(())
    }

    /// Moves a finished video into another registered folder.
    pub(crate) fn move_job(&self, job_id: &str, folder: &str) -> Outcome {
        let db = self.db.lock().unwrap();
        let job = self.finished_job(&db, job_id)?;
        let folder = self.registered(&db, folder).ok_or("invalid_folder")?;
        if job.folder.as_deref() == Some(folder.as_str()) {
            return Ok(());
        }
        let destination = self.layout.safe_folder(&folder).ok_or("invalid_folder")?;
        fs::create_dir_all(&destination).map_err(|_| "move_failed")?;
        let destination = real(&destination);
        if job.files.iter().any(|name| destination.join(name).exists()) {
            return Err("name_exists");
        }
        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
        for name in &job.files {
            let (source, target) = (job.directory.join(name), destination.join(name));
            let key = Media::key(&real(&source));
            if fs::rename(&source, &target).is_err() {
                for (source, target) in moved.into_iter().rev() {
                    let _ = fs::rename(&target, &source);
                }
                return Err("move_failed");
            }
            if let Some(key) = key {
                self.media.carry(&key, &real(&target));
            }
            moved.push((source, target));
        }
        db.execute("UPDATE jobs SET folder=?1 WHERE id=?2", params![folder, job_id]).map_err(|_| "move_failed")?;
        if job.folder.is_none() {
            let _ = fs::remove_dir(&job.directory);
        }
        Ok(())
    }

    /// Deletes a finished video's files, prepared versions and watch history.
    pub(crate) fn delete_job(&self, job_id: &str) -> Outcome {
        let db = self.db.lock().unwrap();
        let job = self.finished_job(&db, job_id)?;
        for name in &job.files {
            let path = job.directory.join(name);
            self.media.forget(&real(&path));
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err("delete_failed"),
            }
        }
        if job.folder.is_none() {
            let _ = fs::remove_dir(&job.directory);
        }
        let _ = db.execute("DELETE FROM progress WHERE job_id=?1", params![job_id]);
        let _ = db.execute("DELETE FROM playback WHERE job_id=?1", params![job_id]);
        db.execute("DELETE FROM jobs WHERE id=?1", params![job_id]).map_err(|_| "delete_failed")?;
        Ok(())
    }

    /// A folder that may be changed: registered, inside a category, not the default folder, and not being written to.
    fn changeable(&self, db: &Connection, folder: &str) -> Result<(String, String), &'static str> {
        if !self.layout.disk_ready() {
            return Err("disk");
        }
        let folder = self.registered(db, folder).ok_or("missing")?;
        let Some((parent, _)) = folder.rsplit_once('/') else { return Err("folder_locked") };
        if folder.eq_ignore_ascii_case(&self.unfiled()) {
            return Err("folder_locked");
        }
        let busy = db
            .prepare(&format!("SELECT 1 FROM jobs WHERE (folder=?1 OR instr(folder,?1 || '/')=1) AND status IN ({WRITING})"))
            .and_then(|mut statement| statement.exists(params![folder]))
            .unwrap_or(true);
        if busy {
            return Err("folder_busy");
        }
        Ok((parent.to_string(), folder))
    }

    /// Renames a folder on disk and everywhere it is referenced.
    pub(crate) fn rename_folder(&self, folder: &str, name: &str) -> Outcome {
        let db = self.db.lock().unwrap();
        let (parent, folder) = self.changeable(&db, folder)?;
        if !valid_title(name.trim()) {
            return Err("invalid_folder");
        }
        let renamed = format!("{parent}/{}", name.trim());
        let target = self.layout.safe_folder(&renamed).ok_or("invalid_folder")?;
        if renamed == folder {
            return Ok(());
        }
        if !renamed.eq_ignore_ascii_case(&folder) && self.registered(&db, &renamed).is_some() {
            return Err("folder_exists");
        }
        let source = self.layout.safe_folder(&folder).ok_or("invalid_folder")?;
        if !renamed.eq_ignore_ascii_case(&folder) && target.exists() {
            return Err("folder_exists");
        }
        let keys = prepared_keys(&source);
        let tx = db.unchecked_transaction().map_err(|_| "rename_failed")?;
        // Match complete path components, including literal % and _ in titles.
        tx.execute(
            "UPDATE folders SET name=?2 || substr(name,length(?1)+1) WHERE name=?1 OR instr(name,?1 || '/')=1",
            params![folder, renamed],
        ).map_err(|_| "rename_failed")?;
        tx.execute(
            "UPDATE jobs SET folder=?2 || substr(folder,length(?1)+1) WHERE folder=?1 OR instr(folder,?1 || '/')=1",
            params![folder, renamed],
        ).map_err(|_| "rename_failed")?;
        let existed = source.exists();
        if existed {
            fs::rename(&source, &target).map_err(|_| "rename_failed")?;
        } else {
            fs::create_dir_all(&target).map_err(|_| "rename_failed")?;
        }
        if tx.commit().is_err() {
            if existed {
                let _ = fs::rename(&target, &source);
            } else {
                let _ = fs::remove_dir(&target);
            }
            return Err("rename_failed");
        }
        for (key, relative) in keys {
            self.media.carry(&key, &real(&target.join(relative)));
        }
        Ok(())
    }

    /// Deletes an empty folder.
    pub(crate) fn delete_folder(&self, folder: &str) -> Outcome {
        let db = self.db.lock().unwrap();
        let (_, folder) = self.changeable(&db, folder)?;
        let used = db
            .prepare("SELECT 1 FROM jobs WHERE (folder=?1 OR instr(folder,?1 || '/')=1) AND status != 'removing'
                      UNION ALL SELECT 1 FROM folders WHERE instr(name,?1 || '/')=1")
            .and_then(|mut statement| statement.exists(params![folder]))
            .unwrap_or(true);
        if used {
            return Err("folder_not_empty");
        }
        let directory = self.layout.safe_folder(&folder).ok_or("invalid_folder")?;
        if let Ok(entries) = fs::read_dir(&directory) {
            let names: Vec<_> = entries.flatten().map(|e| e.file_name()).collect();
            if !only_clutter(&directory, &names) {
                return Err("folder_not_empty");
            }
            fs::remove_dir(&directory).map_err(|_| "delete_failed")?;
        }
        db.execute("DELETE FROM folders WHERE name=?1", params![folder]).map_err(|_| "delete_failed")?;
        Ok(())
    }

    fn reload_taxonomy(&self, db: &Connection) {
        if let Ok(taxonomy) = load_taxonomy(db) {
            self.layout.set_taxonomy(taxonomy);
        }
    }

    /// Stored spelling of a category.
    fn category(&self, category: &str) -> Option<String> {
        self.layout.categories().into_iter().find(|c| c.to_lowercase() == category.to_lowercase())
    }

    /// Only first-level folder titles conflict with category names in legacy links.
    pub(crate) fn folder_titled(&self, db: &Connection, name: &str) -> bool {
        let lowered = name.to_lowercase();
        db.prepare("SELECT name FROM folders")
            .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>())
            .unwrap_or_default()
            .iter()
            .any(|folder| folder.split_once('/').is_some_and(|(_, title)| title.to_lowercase() == lowered))
    }

    /// Adds a category and its folder on disk.
    pub(crate) fn add_category(&self, name: &str) -> Outcome {
        let name = name.trim();
        if !valid_title(name) {
            return Err("invalid_category");
        }
        if !self.layout.disk_ready() {
            return Err("disk");
        }
        let db = self.db.lock().unwrap();
        if self.category(name).is_some() || self.folder_titled(&db, name) {
            return Err("category_exists");
        }
        let path = self.layout.videos.join(name);
        if path.exists() && !path.is_dir() {
            return Err("category_exists");
        }
        fs::create_dir_all(&path).map_err(|_| "folder_failed")?;
        db.execute("INSERT OR IGNORE INTO categories(name) VALUES(?1)", params![name]).map_err(|_| "folder_failed")?;
        self.reload_taxonomy(&db);
        Ok(())
    }

    /// Renames a category on disk and in every folder, video and setting that names it.
    pub(crate) fn rename_category(&self, category: &str, name: &str) -> Outcome {
        let name = name.trim();
        if !valid_title(name) {
            return Err("invalid_category");
        }
        if !self.layout.disk_ready() {
            return Err("disk");
        }
        let db = self.db.lock().unwrap();
        let category = self.category(category).ok_or("missing")?;
        if name == category {
            return Ok(());
        }
        let same = name.to_lowercase() == category.to_lowercase();
        if !same && (self.category(name).is_some() || self.folder_titled(&db, name)) {
            return Err("category_exists");
        }
        let (source, target) = (self.layout.videos.join(&category), self.layout.videos.join(name));
        if !same && target.exists() {
            return Err("category_exists");
        }
        let prefix = format!("{category}/");
        let busy = db
            .prepare(&format!("SELECT 1 FROM jobs WHERE substr(folder,1,?2)=?1 AND status IN ({WRITING})"))
            .and_then(|mut statement| statement.exists(params![prefix, prefix.chars().count()]))
            .unwrap_or(true);
        if busy {
            return Err("folder_busy");
        }
        let keys = prepared_keys(&source);
        if source.exists() {
            fs::rename(&source, &target).map_err(|_| "rename_failed")?;
        } else {
            fs::create_dir_all(&target).map_err(|_| "rename_failed")?;
        }
        for (key, relative) in keys {
            self.media.carry(&key, &real(&target.join(relative)));
        }
        let length = prefix.chars().count();
        let renamed = format!("{name}/");
        let _ = db.execute("UPDATE categories SET name=?1 WHERE name=?2", params![name, category]);
        let _ = db.execute(
            "UPDATE folders SET name=?1 || substr(name,?3+1) WHERE substr(name,1,?3)=?2",
            params![renamed, prefix, length],
        );
        let _ = db.execute(
            "UPDATE jobs SET folder=?1 || substr(folder,?3+1) WHERE substr(folder,1,?3)=?2",
            params![renamed, prefix, length],
        );
        let _ = db.execute(
            "UPDATE meta SET value=?1 || substr(value,?3+1) WHERE key='unfiled' AND substr(value,1,?3)=?2",
            params![renamed, prefix, length],
        );
        self.reload_taxonomy(&db);
        Ok(())
    }

    /// Deletes a category that has no folders; the one holding the default folder stays.
    pub(crate) fn delete_category(&self, category: &str) -> Outcome {
        if !self.layout.disk_ready() {
            return Err("disk");
        }
        let db = self.db.lock().unwrap();
        let category = self.category(category).ok_or("missing")?;
        if self.unfiled().split_once('/').is_some_and(|(c, _)| c == category) {
            return Err("category_locked");
        }
        let prefix = format!("{category}/");
        let used = db
            .prepare("SELECT 1 FROM jobs WHERE substr(folder,1,?2)=?1 AND status != 'removing'")
            .and_then(|mut statement| statement.exists(params![prefix, prefix.chars().count()]))
            .unwrap_or(true);
        if used {
            return Err("category_not_empty");
        }
        let directory = self.layout.videos.join(&category);
        if let Ok(entries) = fs::read_dir(&directory) {
            let names: Vec<_> = entries.flatten().map(|e| e.file_name()).collect();
            if !only_clutter(&directory, &names) {
                return Err("category_not_empty");
            }
            fs::remove_dir(&directory).map_err(|_| "delete_failed")?;
        }
        let _ = db.execute("DELETE FROM folders WHERE substr(name,1,?2)=?1", params![prefix, prefix.chars().count()]);
        db.execute("DELETE FROM categories WHERE name=?1", params![category]).map_err(|_| "delete_failed")?;
        self.reload_taxonomy(&db);
        Ok(())
    }
}
