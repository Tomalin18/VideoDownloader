//! Cutting time ranges out of a finished video, in place.
//!
//! The result is encoded next to the library (`<library>/Web/.trim`) and checked
//! before one rename replaces the original, so a failure, a cancel or a crash
//! leaves the original untouched. Bookmarks and resume points move with the cut.

use crate::manage::{real, Outcome};
use crate::media::Media;
use crate::{Engine, MIN_FREE};
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const MAX_CUTS: usize = 50;
/// Shortest video a cut may leave behind, in seconds.
const MIN_LEFT: f64 = 1.0;
/// How far the length the viewer saw may be from the file's.
const SEEN_TOLERANCE: f64 = 2.0;

/// Disk space left alone besides the new file; tests must not depend on the machine's.
const SPARE: u64 = if cfg!(test) { 0 } else { MIN_FREE };

pub(crate) type Range = (f64, f64);
type Key = (String, usize);

#[derive(Default)]
pub(crate) struct Store {
    tasks: HashMap<Key, Task>,
    queue: VecDeque<Key>,
}

struct Task {
    status: &'static str,
    percent: u64,
    error: Option<&'static str>,
    cuts: Vec<Range>,
    cancel: Arc<AtomicBool>,
}

impl Task {
    fn active(&self) -> bool {
        matches!(self.status, "queued" | "running")
    }
}

/// Sorted, merged cuts inside `0..duration`; `None` when a range is malformed or
/// too little of the video would be left.
pub(crate) fn normalize(cuts: &[Range], duration: f64) -> Option<Vec<Range>> {
    if cuts.is_empty() || cuts.len() > MAX_CUTS || !duration.is_finite() {
        return None;
    }
    let mut sorted = Vec::new();
    for &(start, end) in cuts {
        if !(start.is_finite() && end.is_finite() && start >= 0.0 && start < end && start < duration) {
            return None;
        }
        sorted.push((start, end.min(duration)));
    }
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<Range> = Vec::new();
    for (start, end) in sorted {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    (shifted(duration, &merged) >= MIN_LEFT).then_some(merged)
}

/// Where a moment of the original lands once `cuts` are gone; a moment inside a
/// cut lands where the cut was.
pub(crate) fn shifted(at: f64, cuts: &[Range]) -> f64 {
    at - cuts.iter().map(|(start, end)| (at.min(*end) - start).max(0.0)).sum::<f64>()
}

/// The parts to keep; the last one is open-ended when it runs to the end.
pub(crate) fn kept(cuts: &[Range], duration: f64) -> Vec<(f64, Option<f64>)> {
    let mut parts = Vec::new();
    let mut from = 0.0;
    for &(start, end) in cuts {
        if start > from {
            parts.push((from, Some(start)));
        }
        from = end;
    }
    if from < duration {
        parts.push((from, None));
    }
    parts
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// Name of the result: MP4-family files keep theirs, others become MP4.
fn result_name(name: &str) -> String {
    let path = Path::new(name);
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    if matches!(extension.as_str(), "mp4" | "m4v" | "mov") {
        return name.to_string();
    }
    format!("{}.mp4", path.file_stem().and_then(|s| s.to_str()).unwrap_or(name))
}

impl Engine {
    /// Known obstacles, checked when asked and again before the long encode.
    fn can_trim(&self, source: &Path) -> Outcome {
        let size = stamp(source).ok_or("missing")?.0;
        if self.space().is_some_and(|(free, _)| free < size + SPARE) {
            return Err("trim_space");
        }
        let name = source.file_name().and_then(|n| n.to_str()).ok_or("trim_failed")?;
        let renamed = result_name(name);
        if renamed != name && source.with_file_name(renamed).exists() {
            return Err("name_exists");
        }
        Ok(())
    }

    /// Checks a request and queues it. `seen` is the length the viewer's player shows.
    pub(crate) fn start_trim(&self, job_id: &str, position: usize, cuts: &[Range], seen: Option<f64>) -> Outcome {
        let found = self.locate(job_id, position).ok_or("missing")?;
        if !self.media.available() {
            return Err("trim_unavailable");
        }
        let probe = self.media.probe(&found.path).ok_or("trim_failed")?;
        let duration = probe.duration.filter(|_| probe.has_video).ok_or("invalid_trim")?;
        // The viewer may still be looking at the video as it was before another cut.
        if seen.is_some_and(|seen| (seen - duration).abs() > SEEN_TOLERANCE) {
            return Err("trim_changed");
        }
        let cuts = normalize(cuts, duration).ok_or("invalid_trim")?;
        self.can_trim(&found.path)?;
        let key = (job_id.to_string(), position);
        let mut store = self.trims.lock().unwrap();
        if store.tasks.get(&key).is_some_and(Task::active) {
            return Err("trim_busy");
        }
        store.tasks.insert(key.clone(), Task { status: "queued", percent: 0, error: None, cuts, cancel: Arc::default() });
        store.queue.push_back(key);
        Ok(())
    }

    pub(crate) fn cancel_trim(&self, job_id: &str, position: usize) -> Outcome {
        let mut store = self.trims.lock().unwrap();
        let key = (job_id.to_string(), position);
        let task = store.tasks.get_mut(&key).filter(|t| t.active()).ok_or("job_changed")?;
        task.cancel.store(true, Ordering::SeqCst);
        if task.status == "queued" {
            task.status = "canceled";
            store.queue.retain(|k| *k != key);
        }
        Ok(())
    }

    /// Progress of the latest cut of a file; `idle` when there was none since start.
    pub(crate) fn trim_status(&self, job_id: &str, position: usize) -> Value {
        match self.trims.lock().unwrap().tasks.get(&(job_id.to_string(), position)) {
            Some(t) => json!({ "status": t.status, "percent": t.percent, "error": t.error, "cuts": t.cuts }),
            None => json!({ "status": "idle", "percent": 0, "error": null, "cuts": [] }),
        }
    }

    fn trim_workspace(&self) -> PathBuf {
        self.layout.root.join(".trim")
    }

    pub(crate) fn trimmer(self: &Arc<Self>) {
        let mut swept = false;
        while !self.stopping.load(Ordering::SeqCst) {
            // Unfinished results of an unclean stop; originals are never kept here.
            if !swept && self.layout.disk_ready() {
                let _ = fs::remove_dir_all(self.trim_workspace());
                swept = true;
            }
            if !self.trim_next() {
                std::thread::sleep(Duration::from_millis(300));
            }
        }
    }

    /// Runs the next queued cut; false when there was nothing to do.
    fn trim_next(&self) -> bool {
        let (key, cuts, cancel) = {
            let mut store = self.trims.lock().unwrap();
            let Some(key) = store.queue.pop_front() else { return false };
            let Some(task) = store.tasks.get_mut(&key) else { return true };
            task.status = "running";
            let (cuts, cancel) = (task.cuts.clone(), task.cancel.clone());
            (key, cuts, cancel)
        };
        let result = self.trim(&key, &cuts, &cancel);
        let _ = fs::remove_dir_all(self.trim_workspace());
        if let Some(task) = self.trims.lock().unwrap().tasks.get_mut(&key) {
            (task.status, task.error) = match result {
                Ok(()) => ("done", None),
                Err(_) if cancel.load(Ordering::SeqCst) => ("canceled", None),
                Err(code) => ("failed", Some(code)),
            };
        }
        true
    }

    fn trim(&self, key: &Key, cuts: &[Range], cancel: &AtomicBool) -> Outcome {
        let (job_id, position) = (key.0.as_str(), key.1);
        let source = self.locate(job_id, position).ok_or("missing")?.path;
        let before = stamp(&source).ok_or("missing")?;
        self.can_trim(&source)?;
        let workspace = self.trim_workspace();
        fs::create_dir_all(&workspace).map_err(|_| "trim_failed")?;
        let name = source.file_name().and_then(|n| n.to_str()).ok_or("trim_failed")?;
        let result = workspace.join("result").with_extension(Path::new(&result_name(name)).extension().unwrap_or_default());
        let stop = || cancel.load(Ordering::SeqCst) || self.stopping.load(Ordering::SeqCst);
        let duration = self.media.cut(&source, &result, cuts, stop, |percent| {
            if let Some(task) = self.trims.lock().unwrap().tasks.get_mut(key) {
                task.percent = percent;
            }
        })?;
        let target = self.replace_trimmed(job_id, position, before, &result, cuts, duration, cancel)?;
        self.scan_chapters(job_id, position, &target);
        Ok(())
    }

    /// Puts a checked result in place of the original, which may have been renamed
    /// or moved meanwhile, and moves everything stored by time along with it.
    #[allow(clippy::too_many_arguments)]
    fn replace_trimmed(&self, job_id: &str, position: usize, before: (u64, SystemTime), result: &Path,
                       cuts: &[Range], duration: f64, cancel: &AtomicBool) -> Result<PathBuf, &'static str> {
        let db = self.db.lock().unwrap();
        let job = self.finished_job(&db, job_id)?;
        let mut files = job.files;
        let name = files.get(position).cloned().ok_or("missing")?;
        let source = real(&job.directory.join(&name));
        if stamp(&source) != Some(before) {
            return Err("trim_changed");
        }
        let renamed = result_name(&name);
        let target = if renamed == name { source.clone() } else { source.with_file_name(&renamed) };
        if target != source && target.exists() {
            return Err("name_exists");
        }
        let save = || -> rusqlite::Result<rusqlite::Transaction> {
            let tx = db.unchecked_transaction()?;
            let at = position as i64;
            let marks = tx.prepare("SELECT id,seconds FROM bookmarks WHERE job_id=?1 AND position=?2")?
                .query_map(params![job_id, at], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, seconds) in marks {
                tx.execute("UPDATE bookmarks SET seconds=?2 WHERE id=?1", params![id, shifted(seconds, cuts)])?;
            }
            let watched = tx.prepare("SELECT device_id,seconds FROM device_progress WHERE job_id=?1 AND position=?2")?
                .query_map(params![job_id, at], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (device, seconds) in watched {
                tx.execute(
                    "UPDATE device_progress SET seconds=?4, duration=?5 WHERE job_id=?1 AND position=?2 AND device_id=?3",
                    params![job_id, at, device, shifted(seconds, cuts).min(duration), duration],
                )?;
            }
            // Chapters are read again from the new file.
            tx.execute("DELETE FROM chapters WHERE job_id=?1 AND position=?2", params![job_id, at])?;
            tx.execute("DELETE FROM chapter_scans WHERE job_id=?1 AND position=?2", params![job_id, at])?;
            files[position] = renamed;
            tx.execute("UPDATE jobs SET files=?2 WHERE id=?1", params![job_id, serde_json::to_string(&files).unwrap_or_default()])?;
            Ok(tx)
        };
        let tx = save().map_err(|_| "trim_failed")?;
        // Last chance to stop; from here the original is replaced.
        if cancel.load(Ordering::SeqCst) {
            return Err("trim_failed");
        }
        let prepared = Media::key(&source);
        fs::rename(result, &target).map_err(|_| "trim_failed")?;
        if tx.commit().is_err() && target != source {
            // The job still names the original, which is still there.
            let _ = fs::remove_file(&target);
            return Err("trim_failed");
        }
        if target != source {
            let _ = fs::remove_file(&source);
        }
        if let Some(key) = prepared {
            self.media.discard(&key);
        }
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn cuts_are_checked_merged_and_mapped() {
        assert_eq!(normalize(&[(50.0, 60.0), (10.0, 20.0), (15.0, 25.0)], 100.0), Some(vec![(10.0, 25.0), (50.0, 60.0)]));
        assert_eq!(normalize(&[(90.0, 130.0)], 100.0), Some(vec![(90.0, 100.0)]), "an end past the video means its end");
        for bad in [vec![], vec![(5.0, 5.0)], vec![(-1.0, 5.0)], vec![(100.0, 110.0)], vec![(0.0, 99.5)], vec![(f64::NAN, 5.0)]] {
            assert_eq!(normalize(&bad, 100.0), None, "{bad:?}");
        }
        let cuts = [(10.0, 25.0), (50.0, 60.0)];
        for (at, expected) in [(5.0, 5.0), (12.0, 10.0), (25.0, 10.0), (55.0, 35.0), (100.0, 75.0)] {
            assert_eq!(shifted(at, &cuts), expected);
        }
        assert_eq!(kept(&cuts, 100.0), vec![(0.0, Some(10.0)), (25.0, Some(50.0)), (60.0, None)]);
        assert_eq!(kept(&[(0.0, 10.0), (90.0, 100.0)], 100.0), vec![(10.0, Some(90.0))]);
    }

    struct Fixture {
        engine: Engine,
        base: PathBuf,
        folder: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    const JOB: &str = "00000000000000000000000000000001";

    /// A library holding one video: 2 s red, 2 s green, 2 s blue, with sound.
    fn fixture(name: &str, encode: &[&str]) -> Option<Fixture> {
        let ffmpeg = crate::download::Tools::detect(None, None).find("ffmpeg")?;
        let base = std::env::temp_dir().join(format!("reelden-trim-{}", video_core::devices::token(8)));
        let (state, library) = (base.join("state"), base.join("library"));
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&library).unwrap();
        let engine = Engine::open(&crate::Settings {
            library: Some(library.clone()), volume: library, state, bind: "127.0.0.1".parse().unwrap(), port: 0,
            peers: vec!["127.0.0.1".into()], hosts: None, public_url: None, extra_origins: Vec::new(),
            trusted_proxy: None, detector: None, lan: false, lan_port: 8443,
        }).unwrap();
        let folder = engine.layout.safe_folder(&engine.unfiled()).unwrap();
        fs::create_dir_all(&folder).unwrap();
        let chapters = base.join("chapters");
        fs::write(&chapters, ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1\nSTART=0\nEND=2\ntitle=a=b\n\
            [CHAPTER]\nTIMEBASE=1/1\nSTART=2\nEND=4\ntitle=green\n[CHAPTER]\nTIMEBASE=1/1\nSTART=4\nEND=6\ntitle=blue\n").unwrap();
        let mut command = Command::new(ffmpeg);
        command.args(["-v", "error"]);
        for color in ["red", "green", "blue"] {
            command.args(["-f", "lavfi", "-i", &format!("color={color}:s=160x90:r=60:d=2")]);
        }
        let made = command.args(["-f", "lavfi", "-i", "sine=d=6", "-i"]).arg(&chapters)
            .args(["-filter_complex", "[0][1][2]concat=n=3[v]", "-map", "[v]", "-map", "3:a", "-map_chapters", "4"])
            .args(encode).arg(folder.join(name)).status().unwrap();
        assert!(made.success());
        let db = engine.db.lock().unwrap();
        db.execute("INSERT INTO jobs(id,url,title,host,status,folder,files) VALUES(?1,'','t','','done',?2,?3)",
            params![JOB, engine.unfiled(), json!([name]).to_string()]).unwrap();
        db.execute("INSERT INTO bookmarks VALUES('m',?1,0,5.0,'',0,0)", params![JOB]).unwrap();
        db.execute("INSERT INTO device_progress VALUES(?1,0,'d',3.0,6.0,7)", params![JOB]).unwrap();
        drop(db);
        Some(Fixture { engine, base, folder })
    }

    fn probe(path: &Path, args: &[&str]) -> String {
        let ffprobe = crate::download::Tools::detect(None, None).find("ffprobe").unwrap();
        let out = Command::new(ffprobe).args(["-v", "error", "-of", "csv=p=0"]).args(args).arg(path).output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().trim_end_matches(',').to_string()
    }

    /// Average (r, g, b) of the frame at `at`.
    fn color(path: &Path, at: &str) -> Vec<u8> {
        let ffmpeg = crate::download::Tools::detect(None, None).find("ffmpeg").unwrap();
        Command::new(ffmpeg).args(["-v", "error", "-ss", at, "-i"]).arg(path)
            .args(["-frames:v", "1", "-vf", "scale=1:1", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"]).output().unwrap().stdout
    }

    fn check(fixture: &Fixture, name: &str) {
        let engine = &fixture.engine;
        assert_eq!(engine.start_trim(JOB, 0, &[(2.0, 4.0)], Some(6.0)), Ok(()));
        assert_eq!(engine.start_trim(JOB, 0, &[(2.0, 4.0)], Some(6.0)), Err("trim_busy"));
        assert!(engine.trim_next());
        assert_eq!(engine.trim_status(JOB, 0)["status"], "done", "{}", engine.trim_status(JOB, 0));

        let names: Vec<_> = fs::read_dir(&fixture.folder).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, [name], "only the result is left");
        let path = engine.locate(JOB, 0).unwrap().path;
        assert_eq!(path.file_name().unwrap(), name);
        assert_eq!(probe(&path, &["-count_frames", "-select_streams", "v:0", "-show_entries", "stream=nb_read_frames"]), "240");
        let length: f64 = probe(&path, &["-show_entries", "format=duration"]).parse().unwrap();
        assert!((length - 4.0).abs() < 0.1, "{length}");
        let (before, after) = (color(&path, "1.95"), color(&path, "2.0"));
        assert!(before[0] > 150 && before[2] < 90, "red up to the cut: {before:?}");
        assert!(after[2] > 150 && after[0] < 90, "blue right after it: {after:?}");

        let db = engine.db.lock().unwrap();
        let mark: f64 = db.query_row("SELECT seconds FROM bookmarks", [], |r| r.get(0)).unwrap();
        assert_eq!(mark, 3.0);
        let (seconds, duration): (f64, f64) =
            db.query_row("SELECT seconds,duration FROM device_progress", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert!(seconds == 2.0 && (duration - 4.0).abs() < 0.1);
        let chapters: Vec<(f64, f64, String)> = db.prepare("SELECT start_seconds,end_seconds,title FROM chapters ORDER BY idx").unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().flatten().collect();
        assert_eq!(chapters.len(), 2, "{chapters:?}");
        assert_eq!((chapters[0].2.as_str(), chapters[1].2.as_str()), ("a=b", "blue"));
        assert!((chapters[1].0 - 2.0).abs() < 0.05);
        assert!(!engine.trim_workspace().exists());
    }

    #[test]
    fn mp4_is_cut_in_place() {
        let Some(f) = fixture("clip.mp4", &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"]) else { return };
        check(&f, "clip.mp4");
        // A viewer that still shows the uncut video must not cut by its old times.
        assert_eq!(f.engine.start_trim(JOB, 0, &[(1.0, 2.0)], Some(7.0)), Err("trim_changed"));
    }

    #[test]
    fn webm_becomes_mp4() {
        let Some(f) = fixture("clip.webm", &["-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-c:a", "libopus"]) else { return };
        check(&f, "clip.mp4");
    }

    #[test]
    fn ten_bit_stays_ten_bit() {
        let Some(f) = fixture("clip.mp4", &["-c:v", "libx265", "-x265-params", "log-level=error", "-pix_fmt", "yuv420p10le", "-tag:v", "hvc1", "-c:a", "aac"]) else { return };
        check(&f, "clip.mp4");
        let path = f.engine.locate(JOB, 0).unwrap().path;
        assert_eq!(probe(&path, &["-select_streams", "v:0", "-show_entries", "stream=pix_fmt"]), "yuv420p10le");
    }

    #[test]
    fn original_survives_cancel_collision_and_change() {
        let Some(f) = fixture("clip.webm", &["-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-c:a", "libopus"]) else { return };
        let (engine, path) = (&f.engine, f.folder.join("clip.webm"));
        let original = fs::read(&path).unwrap();
        engine.start_trim(JOB, 0, &[(2.0, 4.0)], None).unwrap();
        // As if canceled while it was already running.
        engine.trims.lock().unwrap().tasks.values().for_each(|t| t.cancel.store(true, Ordering::SeqCst));
        engine.trim_next();
        assert_eq!(engine.trim_status(JOB, 0)["status"], "canceled");

        engine.start_trim(JOB, 0, &[(2.0, 4.0)], None).unwrap();
        fs::write(f.folder.join("clip.mp4"), b"someone else").unwrap();
        engine.trim_next();
        assert_eq!(engine.trim_status(JOB, 0)["error"], "name_exists");
        assert_eq!(engine.start_trim(JOB, 0, &[(2.0, 4.0)], None), Err("name_exists"));
        assert_eq!(fs::read(f.folder.join("clip.mp4")).unwrap(), b"someone else");
        assert_eq!(fs::read(&path).unwrap(), original);
        let before = (original.len() as u64 + 1, SystemTime::now());
        assert_eq!(engine.replace_trimmed(JOB, 0, before, &path, &[(2.0, 4.0)], 4.0, &AtomicBool::new(false)), Err("trim_changed"));
        let mark: f64 = engine.db.lock().unwrap().query_row("SELECT seconds FROM bookmarks", [], |r| r.get(0)).unwrap();
        assert_eq!(mark, 5.0, "nothing stored moved");
    }
}
