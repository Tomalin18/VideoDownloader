//! Library management: renaming, moving and deleting finished videos, and renaming or deleting folders.

use crate::download::chosen_name;
use crate::media::Media;
use crate::Engine;
use rusqlite::{params, Connection, OptionalExtension};
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) type Outcome = Result<(), &'static str>;

struct Finished {
    files: Vec<String>,
    directory: PathBuf,
    folder: Option<String>,
}

/// Statuses that may still write into a job's folder.
const WRITING: &str = "'running','saving','canceling'";

fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

impl Engine {
    fn finished_job(&self, db: &Connection, job_id: &str) -> Result<Finished, &'static str> {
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
        let Some((category, _)) = folder.split_once('/') else { return Err("folder_locked") };
        if folder.eq_ignore_ascii_case(self.unfiled()) {
            return Err("folder_locked");
        }
        let busy = db
            .prepare(&format!("SELECT 1 FROM jobs WHERE folder=?1 AND status IN ({WRITING})"))
            .and_then(|mut statement| statement.exists(params![folder]))
            .unwrap_or(true);
        if busy {
            return Err("folder_busy");
        }
        Ok((category.to_string(), folder))
    }

    /// Renames a folder on disk and everywhere it is referenced.
    pub(crate) fn rename_folder(&self, folder: &str, name: &str) -> Outcome {
        let db = self.db.lock().unwrap();
        let (category, folder) = self.changeable(&db, folder)?;
        let renamed = format!("{category}/{}", name.trim());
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
        // Prepared versions are keyed by path, so note each file's key before the move.
        let mut keys: Vec<(String, String)> = Vec::new();
        if let Ok(entries) = fs::read_dir(&source) {
            for entry in entries.flatten() {
                if let (Some(key), Some(name)) = (Media::key(&real(&entry.path())), entry.file_name().to_str()) {
                    keys.push((key, name.to_string()));
                }
            }
        }
        if source.exists() {
            fs::rename(&source, &target).map_err(|_| "rename_failed")?;
        } else {
            fs::create_dir_all(&target).map_err(|_| "rename_failed")?;
        }
        for (key, name) in keys {
            self.media.carry(&key, &real(&target.join(name)));
        }
        let _ = db.execute("UPDATE folders SET name=?1 WHERE name=?2", params![renamed, folder]);
        let _ = db.execute("UPDATE jobs SET folder=?1 WHERE folder=?2", params![renamed, folder]);
        Ok(())
    }

    /// Deletes an empty folder.
    pub(crate) fn delete_folder(&self, folder: &str) -> Outcome {
        let db = self.db.lock().unwrap();
        let (_, folder) = self.changeable(&db, folder)?;
        let used = db
            .prepare("SELECT 1 FROM jobs WHERE folder=?1 AND status != 'removing'")
            .and_then(|mut statement| statement.exists(params![folder]))
            .unwrap_or(true);
        if used {
            return Err("folder_not_empty");
        }
        let directory = self.layout.safe_folder(&folder).ok_or("invalid_folder")?;
        if let Ok(entries) = fs::read_dir(&directory) {
            let names: Vec<_> = entries.flatten().map(|e| e.file_name()).collect();
            if names.iter().any(|name| name != ".DS_Store") {
                return Err("folder_not_empty");
            }
            let _ = fs::remove_file(directory.join(".DS_Store"));
            fs::remove_dir(&directory).map_err(|_| "delete_failed")?;
        }
        db.execute("DELETE FROM folders WHERE name=?1", params![folder]).map_err(|_| "delete_failed")?;
        Ok(())
    }
}
