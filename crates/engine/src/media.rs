//! Media helpers built on ffmpeg/ffprobe: thumbnails and playback variants.
//!
//! - `compat`: H.264/AAC MP4 for files phones cannot play (WebM, MKV, VP9, AV1…)
//! - `compact`: 720p ~2.5 Mbps MP4 for high-bitrate sources, for mobile data
//!
//! Everything is cached under `<state>/media`, keyed by path, size and mtime,
//! so moving or replacing a file never serves a stale result.

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// Above this, a smaller version is prepared for mobile data.
const COMPACT_BITRATE: u64 = 6_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Variant {
    Compat,
    Compact,
}

impl Variant {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "compat" => Some(Self::Compat),
            "compact" => Some(Self::Compact),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Compat => "compat",
            Self::Compact => "compact",
        }
    }

    fn arguments(self) -> Vec<&'static str> {
        let common = ["-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-movflags", "+faststart", "-c:a", "aac"];
        let mut args: Vec<&'static str> = match self {
            Self::Compat => vec!["-vf", "scale='min(1920,iw)':-2", "-crf", "21", "-b:a", "160k"],
            Self::Compact => vec!["-vf", "scale=-2:'min(720,ih)'", "-crf", "26", "-maxrate", "2500k", "-bufsize", "5000k", "-b:a", "128k"],
        };
        args.extend(common);
        args
    }
}

/// One chapter of a finished file, as stored and shown to clients.
#[derive(Debug, Clone, PartialEq)]
pub struct ChapterRow {
    pub start: f64,
    pub end: f64,
    /// Display title (empty for a skippable segment, so no third-party name shows).
    pub title: String,
    /// "chapter" for a native chapter; "skip" for a segment the user may skip.
    pub kind: &'static str,
}

/// Classifies a chapter title read from a downloaded file. A segment yt-dlp
/// marked as skippable arrives with its title prefixed `[SponsorBlock]`; it
/// becomes a `skip` chapter with the title cleared (the UI shows plain wording,
/// never a third-party name). Every other chapter keeps its title as `chapter`.
pub fn classify_chapter(title: &str) -> (&'static str, String) {
    if title.starts_with("[SponsorBlock]") {
        ("skip", String::new())
    } else {
        ("chapter", title.to_string())
    }
}

#[derive(Debug, Clone, Default)]
pub struct Probe {
    pub web_friendly: bool,
    /// A real video stream (not just attached cover art). Audio-only files are false.
    pub has_video: bool,
    pub has_audio: bool,
    pub track_drift: Option<f64>,
    pub bitrate: Option<u64>,
    pub height: Option<u64>,
    pub duration: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Media {
    ffmpeg: Option<PathBuf>,
    ffprobe: Option<PathBuf>,
    /// Tool search path, used when ffmpeg is installed after start.
    path: Option<std::ffi::OsString>,
    dir: PathBuf,
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str()?.parse().ok())
}

impl Probe {
    /// Some containers have no per-stream duration. Only assert damage
    /// when measured streams disagree or a reference duration is available.
    pub fn incomplete(&self, expected: Option<f64>, audio_only: bool) -> bool {
        let tolerance = (expected.or(self.duration).unwrap_or(0.0) * 0.02).clamp(3.0, 30.0);
        (!self.has_video && !self.has_audio) || (audio_only && !self.has_audio)
            || self.duration.zip(expected).is_some_and(|(actual, source)| actual + tolerance < source)
            || self.track_drift.is_some_and(|drift| drift > tolerance)
    }
}

impl Media {
    pub fn new(ffmpeg: Option<PathBuf>, ffprobe: Option<PathBuf>, state: &Path) -> Self {
        let dir = state.join("media");
        let _ = fs::create_dir_all(&dir);
        Self { ffmpeg, ffprobe, path: None, dir }
    }

    /// Finds ffmpeg/ffprobe on `path` at each use.
    pub fn searching(path: std::ffi::OsString, state: &Path) -> Self {
        let mut media = Self::new(None, None, state);
        media.path = Some(path);
        media
    }

    fn tool(&self, fixed: &Option<PathBuf>, name: &str) -> Option<PathBuf> {
        fixed.clone().or_else(|| crate::download::search(self.path.as_ref()?, name))
    }

    fn ffmpeg(&self) -> Option<PathBuf> {
        self.tool(&self.ffmpeg, "ffmpeg")
    }

    fn ffprobe(&self) -> Option<PathBuf> {
        self.tool(&self.ffprobe, "ffprobe")
    }

    pub fn available(&self) -> bool {
        self.ffmpeg().is_some() && self.ffprobe().is_some()
    }

    /// Stable cache key for the current version of a file.
    pub fn key(path: &Path) -> Option<String> {
        let meta = fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos();
        let mut hasher = Sha256::new();
        hasher.update(path.to_string_lossy().as_bytes());
        hasher.update(meta.len().to_le_bytes());
        hasher.update(modified.to_le_bytes());
        Some(hex::encode(&hasher.finalize()[..12]))
    }

    pub fn variant_path(&self, path: &Path, variant: Variant) -> Option<PathBuf> {
        Some(self.dir.join(format!("{}.{}.mp4", Self::key(path)?, variant.name())))
    }

    /// Keeps the prepared versions and thumbnail of a file that was renamed or moved (`old` is its previous key).
    pub fn carry(&self, old: &str, path: &Path) {
        let Some(new) = Self::key(path) else { return };
        if new == old {
            return;
        }
        for suffix in Self::suffixes() {
            let _ = fs::rename(self.dir.join(format!("{old}.{suffix}")), self.dir.join(format!("{new}.{suffix}")));
        }
    }

    /// Removes the prepared versions and thumbnail of a file about to be deleted.
    pub fn forget(&self, path: &Path) {
        if let Some(key) = Self::key(path) {
            self.discard(&key);
        }
    }

    /// Removes everything prepared under a key whose file was replaced.
    pub fn discard(&self, key: &str) {
        for suffix in Self::suffixes() {
            let _ = fs::remove_file(self.dir.join(format!("{key}.{suffix}")));
        }
    }

    fn suffixes() -> Vec<String> {
        let mut suffixes = vec!["jpg".to_string()];
        suffixes.extend([Variant::Compat, Variant::Compact].map(|v| format!("{}.mp4", v.name())));
        suffixes
    }

    /// Variants already prepared for this file.
    pub fn ready(&self, path: &Path) -> Vec<Variant> {
        [Variant::Compat, Variant::Compact]
            .into_iter()
            .filter(|v| self.variant_path(path, *v).is_some_and(|p| p.is_file()))
            .collect()
    }

    pub fn probe(&self, path: &Path) -> Option<Probe> {
        let ffprobe = self.ffprobe()?;
        let mut command = media_command(&ffprobe);
        command
            .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
            .arg(path);
        let stdout = run_for(&mut command, PROBE_LIMIT)?;
        let info: Value = serde_json::from_slice(&stdout).ok()?;
        let streams = info["streams"].as_array().cloned().unwrap_or_default();
        let video = streams.iter().find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1);
        let audio = streams.iter().find(|s| s["codec_type"] == "audio");
        let format = info["format"]["format_name"].as_str().unwrap_or("");
        let video_ok = video.is_some_and(|v| matches!(v["codec_name"].as_str(), Some("h264" | "hevc")));
        let audio_ok = audio.is_none_or(|a| matches!(a["codec_name"].as_str(), Some("aac" | "mp3" | "alac")));
        let container_ok = format.contains("mp4") || format.contains("mov");
        Some(Probe {
            web_friendly: container_ok && video_ok && audio_ok,
            has_video: video.is_some(),
            has_audio: audio.is_some(),
            track_drift: video.and_then(|v| number(&v["duration"]))
                .zip(audio.and_then(|a| number(&a["duration"]))).map(|(v,a)| (v-a).abs()),
            bitrate: number(&info["format"]["bit_rate"]).map(|b| b as u64),
            height: video.and_then(|v| v["height"].as_u64()),
            duration: number(&info["format"]["duration"]),
        })
    }

    /// Chapters read from a finished file (native chapters plus any segments a
    /// download marked as skippable). Empty when ffprobe is unavailable, the file
    /// has no chapters, or probing fails.
    pub fn chapters(&self, path: &Path) -> Vec<ChapterRow> {
        self.raw_chapters(path)
            .into_iter()
            .map(|(start, end, title)| {
                let (kind, title) = classify_chapter(&title);
                ChapterRow { start, end, title, kind }
            })
            .collect()
    }

    /// Chapters as (start, end, title exactly as stored in the file).
    fn raw_chapters(&self, path: &Path) -> Vec<(f64, f64, String)> {
        let Some(ffprobe) = self.ffprobe() else { return Vec::new() };
        let mut command = Command::new(ffprobe);
        command.args(["-v", "error", "-print_format", "json", "-show_chapters"]).arg(path);
        let Some(stdout) = run_for(&mut command, PROBE_LIMIT) else { return Vec::new() };
        let Ok(info) = serde_json::from_slice::<Value>(&stdout) else { return Vec::new() };
        info["chapters"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let start = number(&c["start_time"])?;
                let end = number(&c["end_time"])?;
                let title = c["tags"]["title"].as_str().unwrap_or("").to_string();
                (end > start).then_some((start, end, title))
            })
            .collect()
    }

    /// Whether an H.264 file switches encoder settings part-way, as streams with
    /// spliced-in ads do. The MP4 header describes only the first set; iPhone and
    /// iPad refuse such a file and may then fail every other video until restarted.
    /// Copies out just the parameter sets, so this costs one read of the file.
    /// Other codecs and failed checks count as not mixed.
    pub fn mixed_h264(&self, path: &Path, cancel: impl Fn() -> bool) -> bool {
        let Some(ffmpeg) = self.ffmpeg() else { return false };
        let mut command = media_command(&ffmpeg);
        command.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-protocol_whitelist", "file,pipe", "-i"]).arg(path)
            .args(["-map", "0:V:0", "-c", "copy", "-bsf:v", "filter_units=pass_types=7", "-f", "h264", "pipe:1"]);
        run_until(&mut command, Duration::from_secs(600), cancel).is_some_and(|stream| distinct_units(&stream) > 1)
    }

    /// Which variants this file should get.
    pub fn wanted(&self, probe: &Probe) -> Vec<Variant> {
        // Audio-only files have no video stream to transcode or shrink.
        if !probe.has_video {
            return Vec::new();
        }
        let mut wanted = Vec::new();
        if !probe.web_friendly {
            wanted.push(Variant::Compat);
        }
        if probe.bitrate.is_some_and(|b| b > COMPACT_BITRATE) || probe.height.is_some_and(|h| h > 1080) {
            wanted.push(Variant::Compact);
        }
        wanted
    }

    /// Transcodes into a temporary file and renames it into place when complete.
    pub fn transcode(&self, path: &Path, variant: Variant) -> bool {
        let (Some(ffmpeg), Some(target)) = (self.ffmpeg(), self.variant_path(path, variant)) else {
            return false;
        };
        let temporary = target.with_extension("part.mp4");
        let mut command = media_command(&ffmpeg);
        command.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i"]).arg(path)
            .args(["-map", "0:v:0", "-map", "0:a:0?", "-sn"]).args(variant.arguments()).arg(&temporary)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        lower_priority(&mut command);
        let ok = command.status().is_ok_and(|s| s.success()) && fs::rename(&temporary, &target).is_ok();
        if !ok {
            let _ = fs::remove_file(&temporary);
        }
        ok
    }

    /// Prepare an incompatible Instagram download inside its private job
    /// directory before the original file can be exposed to native players.
    pub fn prepare_mp4(&self, path: &Path, source: &Probe, cancel: impl Fn() -> bool) -> Option<String> {
        self.convert_mp4(path, source, &[], cancel)
    }

    /// Re-encodes a file found by [`Self::mixed_h264`] with one set of settings.
    /// A splice can stamp a single frame minutes ahead, which leaves players waiting
    /// for a picture: place such a frame right after the previous one. Keep every
    /// frame's own time, as ads and programme often differ in frame rate.
    pub fn unify_mp4(&self, path: &Path, source: &Probe, cancel: impl Fn() -> bool) -> Option<String> {
        self.convert_mp4(path, source, &[
            "-vf", "setpts='if(gt(PTS-PREV_INPTS,5/TB),PREV_OUTPTS+0.04/TB,PTS)',scale='min(1920,iw)':-2",
            "-fps_mode", "passthrough", "-enc_time_base:v", "1/90000",
        ], cancel)
    }

    /// `extra` comes after the shared arguments, so it overrides them.
    fn convert_mp4(&self, path: &Path, source: &Probe, extra: &[&str], cancel: impl Fn() -> bool) -> Option<String> {
        let target = path.with_extension("mp4");
        if target != path && target.exists() { return None; }
        let name = target.file_name()?.to_str()?.to_owned();
        let tmp = path.with_file_name(format!(".compat-{}.mp4", video_core::devices::token(8)));
        let mut command = media_command(&self.ffmpeg()?);
        command.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-n", "-protocol_whitelist", "file", "-i"])
            .arg(path).args(["-map", "0:V:0", "-map", "0:a:0?", "-sn"])
            .args(Variant::Compat.arguments()).args(extra).arg(&tmp);
        lower_priority(&mut command);
        let valid = run_until(&mut command, Duration::from_secs(3600), cancel).is_some()
            && self.probe(&tmp).is_some_and(|p| p.web_friendly && p.has_video
                && (!source.has_audio || p.has_audio) && !p.incomplete(source.duration, false));
        if valid && fs::rename(&tmp, &target).is_ok() { return Some(name); }
        let _ = fs::remove_file(tmp);
        None
    }

    /// Encodes `path` without `cuts` into `target` and checks the result, returning
    /// its length. Cuts land on exact frames, which needs a new encode. `progress`
    /// gets a percentage. Never touches `path`.
    pub(crate) fn cut(&self, path: &Path, target: &Path, cuts: &[crate::trim::Range], stop: impl Fn() -> bool,
                      progress: impl Fn(u64)) -> Result<f64, &'static str> {
        let (ffmpeg, ffprobe) = (self.ffmpeg().ok_or("trim_unavailable")?, self.ffprobe().ok_or("trim_unavailable")?);
        let source = self.probe(path).ok_or("trim_failed")?;
        let duration = source.duration.ok_or("trim_failed")?;
        let mut command = media_command(&ffprobe);
        command.args(["-v", "error", "-print_format", "json", "-show_streams"]).arg(path);
        let info: Value = run_for(&mut command, PROBE_LIMIT)
            .and_then(|out| serde_json::from_slice(&out).ok()).ok_or("trim_failed")?;
        let streams = info["streams"].as_array().cloned().unwrap_or_default();
        // Subtitles cannot follow the cut, and the original is replaced: refuse rather than lose them.
        if streams.iter().any(|s| s["codec_type"] == "subtitle") {
            return Err("trim_subtitles");
        }
        let video = streams.iter().find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1).ok_or("trim_failed")?;
        let audio = streams.iter().filter(|s| s["codec_type"] == "audio").count();

        let mut graph = String::new();
        let parts = crate::trim::kept(cuts, duration);
        let mut labels = String::new();
        for (i, (start, end)) in parts.iter().enumerate() {
            let range = end.map_or(format!("start={start:.3}"), |end| format!("start={start:.3}:end={end:.3}"));
            graph += &format!("[0:V:0]trim={range},setpts=PTS-STARTPTS[v{i}];");
            labels += &format!("[v{i}]");
            for a in 0..audio {
                graph += &format!("[0:a:{a}]atrim={range},asetpts=PTS-STARTPTS[a{i}_{a}];");
                labels += &format!("[a{i}_{a}]");
            }
        }
        let outputs: String = (0..audio).map(|a| format!("[a{a}]")).collect();
        // 10-bit (usually HDR) sources stay 10-bit; H.264 players expect 8.
        let deep = video["pix_fmt"].as_str().is_some_and(|f| f.contains("10") || f.contains("12"));
        let format = if deep { "yuv420p10le" } else { "yuv420p" };
        graph += &format!("{labels}concat=n={}:v=1:a={audio}[joined]{outputs};\
            [joined]fps={},scale=trunc(iw/2)*2:trunc(ih/2)*2,format={format}[v]", parts.len(), frame_rate(video));

        let chapters = target.with_extension("chapters");
        fs::write(&chapters, chapter_file(&self.raw_chapters(path), cuts)).map_err(|_| "trim_failed")?;
        let mut command = media_command(&ffmpeg);
        command.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-nostats", "-progress", "pipe:1", "-y",
                      "-protocol_whitelist", "file,pipe", "-i"]).arg(path)
            .args(["-f", "ffmetadata", "-i"]).arg(&chapters)
            .args(["-filter_complex", &graph, "-map", "[v]"]);
        for a in 0..audio {
            command.args(["-map", &format!("[a{a}]")]);
        }
        command.args(["-map_metadata", "0", "-map_chapters", "1"]);
        for (a, stream) in streams.iter().filter(|s| s["codec_type"] == "audio").enumerate() {
            if let Some(language) = stream["tags"]["language"].as_str() {
                command.args([format!("-metadata:s:a:{a}"), format!("language={language}")]);
            }
        }
        if deep {
            command.args(["-c:v", "libx265", "-preset", "fast", "-crf", "20", "-tag:v", "hvc1", "-x265-params", "log-level=error"]);
        } else {
            command.args(["-c:v", "libx264", "-preset", "fast", "-crf", "19"]);
        }
        for (flag, field) in [("-color_primaries", "color_primaries"), ("-color_trc", "color_transfer"),
                              ("-colorspace", "color_space"), ("-color_range", "color_range")] {
            if let Some(value) = video[field].as_str().filter(|v| *v != "unknown") {
                command.args([flag, value]);
            }
        }
        command.args(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"]).arg(target);
        lower_priority(&mut command);

        let expected = crate::trim::shifted(duration, cuts);
        let done = run_reporting(&mut command, stop, |seconds| progress((seconds / expected * 100.0).clamp(0.0, 99.0) as u64));
        if !done {
            return Err("trim_failed");
        }
        let made = self.probe(target).filter(|p| {
            p.web_friendly && p.has_video && p.has_audio == source.has_audio && !p.incomplete(Some(expected), false)
        });
        made.and_then(|p| p.duration).filter(|length| *length <= expected + 3.0).ok_or("trim_failed")
    }

    /// Cached JPEG poster frame, generated on first request.
    pub fn thumbnail(&self, path: &Path) -> Option<PathBuf> {
        let target = self.dir.join(format!("{}.jpg", Self::key(path)?));
        if target.is_file() {
            return Some(target);
        }
        let ffmpeg = self.ffmpeg()?;
        let duration = self.probe(path).and_then(|p| p.duration).unwrap_or(0.0);
        let at = (duration * 0.12).clamp(0.0, 60.0);
        let temporary = target.with_extension("part.jpg");
        for seek in [at, 0.0] {
            let mut command = media_command(&ffmpeg);
            command
                .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-ss", &format!("{seek:.2}"), "-i"])
                .arg(path)
                .args(["-frames:v", "1", "-vf", "scale=640:-2", "-q:v", "4"])
                .arg(&temporary);
            if run_for(&mut command, THUMBNAIL_LIMIT).is_some() && temporary.is_file() && fs::rename(&temporary, &target).is_ok() {
                return Some(target);
            }
        }
        let _ = fs::remove_file(&temporary);
        None
    }
}

/// Number of different NAL units in an Annex B stream.
fn distinct_units(stream: &[u8]) -> usize {
    let mut units = std::collections::HashSet::new();
    let (mut start, mut at) = (None, 0);
    let mut add = |unit: &[u8]| {
        // Zeros before a start code are padding; a unit never ends in zero.
        if let Some(end) = unit.iter().rposition(|b| *b != 0) {
            units.insert(unit[..=end].to_vec());
        }
    };
    while at + 3 <= stream.len() {
        if stream[at..at + 3] == [0, 0, 1] {
            if let Some(start) = start { add(&stream[start..at]); }
            at += 3;
            start = Some(at);
        } else {
            at += 1;
        }
    }
    if let Some(start) = start { add(&stream[start..]); }
    units.len()
}

/// ffprobe/ffmpeg can block forever opening a file, e.g. while macOS waits for
/// the user to allow access to an external drive; never let that wedge a worker.
const PROBE_LIMIT: Duration = Duration::from_secs(30);
/// Longest a cut may go without encoding anything; skipping a long cut and the
/// final faststart pass over a big file both look idle.
const STALL_LIMIT: Duration = Duration::from_secs(1800);
const THUMBNAIL_LIMIT: Duration = Duration::from_secs(60);

/// Builds a `Command` for a media tool (ffmpeg/ffprobe) with proxy environment
/// variables scrubbed. These tools are given only local file paths and never need
/// a proxy, so stripping any inherited `http(s)_proxy`/`no_proxy`/`all_proxy` keeps
/// a crafted input from being routed anywhere — the same egress discipline the
/// download pipeline applies to yt-dlp (see [`crate::proxy::scrub_proxy_env`]).
fn media_command(program: &Path) -> Command {
    let mut command = Command::new(program);
    crate::proxy::scrub_proxy_env(&mut command);
    command
}

/// Runs to completion within `limit`, returning stdout on success; killed otherwise.
pub(crate) fn run_for(command: &mut Command, limit: Duration) -> Option<Vec<u8>> {
    run_until(command, limit, || false)
}

fn run_until(command: &mut Command, limit: Duration, cancel: impl Fn() -> bool) -> Option<Vec<u8>> {
    use std::io::Read;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        stdout.take(8 * 1024 * 1024 + 1).read_to_end(&mut buffer).ok()?;
        (buffer.len() <= 8 * 1024 * 1024).then_some(buffer)
    });
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if !cancel() && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let output = reader.join().ok()??;
    status.filter(|s| s.success()).map(|_| output)
}

/// Frame rate as ffmpeg takes it. Cut parts lose theirs, and the encoder would guess.
fn frame_rate(video: &Value) -> String {
    for field in ["avg_frame_rate", "r_frame_rate"] {
        let Some(text) = video[field].as_str() else { continue };
        let Some((Ok(n), Ok(d))) = text.split_once('/').map(|(n, d)| (n.parse::<f64>(), d.parse::<f64>())) else { continue };
        if d > 0.0 && (1.0..=240.0).contains(&(n / d)) {
            return text.to_string();
        }
    }
    "30".into()
}

/// The chapters left after `cuts`, in ffmpeg's metadata format.
fn chapter_file(chapters: &[(f64, f64, String)], cuts: &[crate::trim::Range]) -> String {
    let mut text = String::from(";FFMETADATA1\n");
    for (start, end, title) in chapters {
        let (start, end) = (crate::trim::shifted(*start, cuts), crate::trim::shifted(*end, cuts));
        if end - start < 0.5 {
            continue;
        }
        let mut escaped = String::new();
        for c in title.chars() {
            if matches!(c, '=' | ';' | '#' | '\\' | '\n') {
                escaped.push('\\');
            }
            escaped.push(c);
        }
        text += &format!("[CHAPTER]\nTIMEBASE=1/1000\nSTART={:.0}\nEND={:.0}\ntitle={escaped}\n", start * 1000.0, end * 1000.0);
    }
    text
}

/// Runs ffmpeg with `-progress pipe:1`, reporting encoded seconds. Long videos take
/// as long as they need; only a stall, `stop` or an error ends it early.
fn run_reporting(command: &mut Command, stop: impl Fn() -> bool, report: impl Fn(f64)) -> bool {
    use std::io::BufRead;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let Ok(mut child) = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return false };
    let Some(stdout) = child.stdout.take() else { return false };
    let (sender, lines) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(seconds) = line.strip_prefix("out_time_us=").and_then(|v| v.parse::<f64>().ok()) {
                let _ = sender.send(seconds / 1e6);
            }
        }
    });
    let (mut furthest, mut moved) = (0.0, Instant::now());
    let ok = loop {
        while let Ok(seconds) = lines.try_recv() {
            if seconds > furthest {
                (furthest, moved) = (seconds, Instant::now());
                report(seconds);
            }
        }
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if !stop() && moved.elapsed() < STALL_LIMIT => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let _ = reader.join();
    ok
}

#[cfg(unix)]
fn lower_priority(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // Keep streaming smooth while a variant is being prepared.
    unsafe {
        command.pre_exec(|| {
            libc::setpriority(libc::PRIO_PROCESS, 0, 15);
            Ok(())
        });
    }
}

#[cfg(not(unix))]
fn lower_priority(_: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every media tool the engine spawns (probe, transcode, thumbnail all build
    /// their `Command` through `media_command`) must have the inherited proxy
    /// variables scrubbed, so a crafted input cannot be routed through a proxy.
    /// `env_remove` records each key as a `(key, None)` entry in the command's env;
    /// dropping the scrub in `media_command` leaves them unset and turns this red.
    /// Compared case-insensitively: on Windows env keys are case-insensitive, so the
    /// listed lower/upper pairs collapse to one removal entry (one case kept) — the
    /// scrub still covers both, which this must not mistake for a miss.
    #[test]
    fn media_commands_scrub_proxy_env() {
        let command = media_command(Path::new("/does/not/matter"));
        let removed: std::collections::HashSet<String> = command
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(key, _)| key.to_string_lossy().to_ascii_lowercase())
            .collect();
        for key in crate::proxy::PROXY_ENV_VARS {
            assert!(removed.contains(&key.to_ascii_lowercase()),
                "media command must scrub {key}; scrubbed: {removed:?}");
        }
    }

    /// Needs ffmpeg/ffprobe on PATH (Homebrew); skipped otherwise.
    #[test]
    fn webm_gets_a_phone_friendly_copy_and_a_thumbnail() {
        let tools = crate::download::Tools::detect(None, None);
        let (Some(ffmpeg), Some(ffprobe)) = (tools.find("ffmpeg"), tools.find("ffprobe")) else {
            eprintln!("ffmpeg not found; skipping");
            return;
        };
        let dir = std::env::temp_dir().join(format!("video-media-{}", video_core::devices::token(6)));
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("clip.webm");
        let made = Command::new(&ffmpeg)
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=24:duration=2", "-c:v", "libvpx-vp9", "-b:v", "200k"])
            .arg(&source)
            .status()
            .unwrap();
        assert!(made.success());
        let media = Media::new(Some(ffmpeg), Some(ffprobe), &dir);
        let probe = media.probe(&source).unwrap();
        assert!(!probe.web_friendly);
        assert_eq!(media.wanted(&probe), vec![Variant::Compat]);
        assert!(media.transcode(&source, Variant::Compat));
        assert_eq!(media.ready(&source), vec![Variant::Compat]);
        let copy = media.variant_path(&source, Variant::Compat).unwrap();
        assert!(media.probe(&copy).unwrap().web_friendly);
        let thumb = media.thumbnail(&source).unwrap();
        assert!(fs::metadata(thumb).unwrap().len() > 500);
        let _ = fs::remove_dir_all(dir);
    }

    /// Needs ffmpeg/ffprobe on PATH (Homebrew); skipped otherwise.
    #[test]
    fn spliced_h264_settings_are_detected_and_unified() {
        let tools = crate::download::Tools::detect(None, None);
        let (Some(ffmpeg), Some(ffprobe)) = (tools.find("ffmpeg"), tools.find("ffprobe")) else {
            eprintln!("ffmpeg not found; skipping");
            return;
        };
        let dir = std::env::temp_dir().join(format!("video-spliced-{}", video_core::devices::token(6)));
        fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str], input: &Path, output: &Path| {
            let made = Command::new(&ffmpeg).args(["-v", "error", "-i"]).arg(input).args(args).arg(output).output().unwrap();
            assert!(made.status.success(), "{args:?}: {} {}", made.status, String::from_utf8_lossy(&made.stderr));
        };
        let mut joined = Vec::new();
        for profile in ["main", "high"] {
            let part = dir.join(format!("{profile}.ts"));
            let made = Command::new(&ffmpeg)
                .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=24:duration=2",
                       "-c:v", "libx264", "-pix_fmt", "yuv420p", "-profile:v", profile])
                .arg(&part).output().unwrap();
            assert!(made.status.success(), "{} {}", made.status, String::from_utf8_lossy(&made.stderr));
            joined.extend(fs::read(&part).unwrap());
            run(&["-c", "copy"], &part, &dir.join(format!("{profile}.mp4")));
        }
        fs::write(dir.join("joined.ts"), joined).unwrap();
        let source = dir.join("joined.mp4");
        run(&["-c", "copy"], &dir.join("joined.ts"), &source);
        let media = Media::new(Some(ffmpeg), Some(ffprobe), &dir);
        assert!(!media.mixed_h264(&dir.join("main.mp4"), || false));
        assert!(media.mixed_h264(&source, || false));
        let probe = media.probe(&source).unwrap();
        assert!(probe.web_friendly, "the header alone looks playable");
        assert_eq!(media.unify_mp4(&source, &probe, || false).as_deref(), Some("joined.mp4"));
        assert!(!media.mixed_h264(&source, || false));
        let _ = fs::remove_dir_all(dir);
    }

    /// Needs ffmpeg/ffprobe on PATH (Homebrew); skipped otherwise.
    #[test]
    fn audio_only_file_needs_no_transcode() {
        let tools = crate::download::Tools::detect(None, None);
        let (Some(ffmpeg), Some(ffprobe)) = (tools.find("ffmpeg"), tools.find("ffprobe")) else {
            eprintln!("ffmpeg not found; skipping");
            return;
        };
        let dir = std::env::temp_dir().join(format!("video-media-{}", video_core::devices::token(6)));
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("clip.m4a");
        let made = Command::new(&ffmpeg)
            .args(["-v", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=1", "-c:a", "aac"])
            .arg(&source)
            .status()
            .unwrap();
        assert!(made.success());
        let media = Media::new(Some(ffmpeg), Some(ffprobe), &dir);
        let probe = media.probe(&source).unwrap();
        assert!(!probe.has_video, "audio-only file has no video stream");
        assert!(media.wanted(&probe).is_empty(), "audio-only file must not be queued for transcode");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn classify_chapter_splits_skippable_from_native() {
        assert_eq!(classify_chapter("Intro"), ("chapter", "Intro".to_string()));
        assert_eq!(classify_chapter(""), ("chapter", String::new()));
        // A marked segment is a skip chapter with no title (no third-party name shown).
        assert_eq!(classify_chapter("[SponsorBlock]: Sponsor"), ("skip", String::new()));
    }

    /// Needs ffmpeg/ffprobe on PATH (Homebrew); skipped otherwise. Embeds two
    /// chapters into a clip and reads them back, checking a skippable-segment
    /// title is cleared and classified as `skip`.
    #[test]
    fn ffprobe_reads_embedded_chapters() {
        let tools = crate::download::Tools::detect(None, None);
        let (Some(ffmpeg), Some(ffprobe)) = (tools.find("ffmpeg"), tools.find("ffprobe")) else {
            eprintln!("ffmpeg not found; skipping");
            return;
        };
        let dir = std::env::temp_dir().join(format!("video-chap-{}", video_core::devices::token(6)));
        fs::create_dir_all(&dir).unwrap();
        // A clip with a chapter metadata sidecar muxed in.
        let plain = dir.join("plain.mp4");
        Command::new(&ffmpeg)
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=size=160x120:rate=15:duration=4", "-c:v", "libx264"])
            .arg(&plain).status().unwrap();
        let meta = dir.join("chapters.txt");
        fs::write(&meta,
            ";FFMETADATA1\n\
             [CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=2000\ntitle=Intro\n\
             [CHAPTER]\nTIMEBASE=1/1000\nSTART=2000\nEND=4000\ntitle=[SponsorBlock]: Sponsor\n").unwrap();
        let source = dir.join("chaptered.mp4");
        let made = Command::new(&ffmpeg)
            .args(["-v", "error", "-i"]).arg(&plain).arg("-i").arg(&meta)
            .args(["-map_metadata", "1", "-map_chapters", "1", "-c", "copy"])
            .arg(&source).status().unwrap();
        assert!(made.success());
        let media = Media::new(Some(ffmpeg), Some(ffprobe), &dir);
        let chapters = media.chapters(&source);
        assert_eq!(chapters.len(), 2, "both chapters are read: {chapters:?}");
        assert_eq!(chapters[0].kind, "chapter");
        assert_eq!(chapters[0].title, "Intro");
        assert_eq!(chapters[1].kind, "skip");
        assert_eq!(chapters[1].title, "", "a skippable segment's title is cleared");
        let _ = fs::remove_dir_all(dir);
    }
}
