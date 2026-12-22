//! Runs yt-dlp (and the optional browser-detection fallback) for one URL.
//!
//! Output lines are passed to the caller unchanged; the engine parses
//! `VIDEO_PROGRESS` lines, `已下載：<path>` results and error lines.

use crate::diagnostics::Diagnostics;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const NAME_SUFFIX: &str = "[%(extractor_key).30s-%(id).32s].%(ext)s";

/// External tools. yt-dlp and ffmpeg are required; the Playwright detector is optional.
#[derive(Debug, Clone)]
pub struct Tools {
    /// `VIDEO_YTDLP` override; otherwise yt-dlp is looked up on `path` each run,
    /// so a copy installed while the engine runs is picked up.
    pub ytdlp: Option<PathBuf>,
    pub python: PathBuf,
    pub detector: Option<PathBuf>,
    pub path: OsString,
}

pub(crate) fn search(path: &OsString, name: &str) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) { vec![format!("{name}.exe"), name.into()] } else { vec![name.into()] };
    std::env::split_paths(path).flat_map(|dir| names.iter().map(move |n| dir.join(n))).find(|p| p.is_file())
}

impl Tools {
    /// `VIDEO_YTDLP`, `VIDEO_BROWSER_PYTHON` and `VIDEO_DETECTOR` override discovery.
    /// The managed tools folder under `state` is searched first.
    pub fn detect(detector: Option<PathBuf>, state: Option<&Path>) -> Self {
        let mut dirs: Vec<PathBuf> = state.map(crate::tools::dir).into_iter().collect();
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
        let venv = home.map(|home| home.join(".venvs/download-video/bin"));
        dirs.extend(venv.clone());
        if !cfg!(windows) {
            dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        }
        dirs.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
        let path = std::env::join_paths(dirs).unwrap_or_default();
        let ytdlp = std::env::var_os("VIDEO_YTDLP").map(PathBuf::from);
        let python = std::env::var_os("VIDEO_BROWSER_PYTHON").map(PathBuf::from)
            .or_else(|| venv.map(|v| v.join("python")).filter(|p| p.is_file()))
            .or_else(|| search(&path, if cfg!(windows) { "python" } else { "python3" }))
            .unwrap_or_else(|| PathBuf::from("python3"));
        let detector = std::env::var_os("VIDEO_DETECTOR").map(PathBuf::from).or(detector).filter(|p| p.is_file());
        Self { ytdlp, python, detector, path }
    }

    /// Locates a helper program (e.g. ffmpeg) on the tool search path.
    pub fn find(&self, name: &str) -> Option<PathBuf> {
        search(&self.path, name)
    }

    pub fn ytdlp(&self) -> Option<PathBuf> {
        self.ytdlp.clone().filter(|p| p.is_file()).or_else(|| search(&self.path, "yt-dlp"))
    }

    fn missing(&self) -> Option<&'static str> {
        if self.ytdlp().is_none() {
            return Some("yt-dlp");
        }
        ["ffmpeg", "ffprobe"].into_iter().find(|tool| search(&self.path, tool).is_none())
    }
}

/// Lets another thread stop the running download (and any fallback step).
#[derive(Default)]
pub struct Control {
    pid: Mutex<Option<u32>>,
    canceled: AtomicBool,
}

impl Control {
    /// Asks the current step to stop (SIGINT keeps partial fragments for retry),
    /// then force-stops it if still running after four seconds.
    pub fn cancel(&self) {
        self.canceled.store(true, Ordering::SeqCst);
        let Some(pid) = *self.pid.lock().unwrap() else {
            return;
        };
        signal(pid, false);
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            if *self.pid.lock().unwrap() != Some(pid) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if *self.pid.lock().unwrap() == Some(pid) {
            signal(pid, true);
        }
    }

    pub fn canceled(&self) -> bool {
        self.canceled.load(Ordering::SeqCst)
    }
}

#[cfg(unix)]
fn signal(pid: u32, kill: bool) {
    // Each step runs in its own process group so ffmpeg children stop too.
    unsafe {
        libc::kill(-(pid as libc::pid_t), if kill { libc::SIGKILL } else { libc::SIGINT });
    }
}

#[cfg(windows)]
fn signal(pid: u32, _kill: bool) {
    let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).output();
}

/// Runs one step, forwarding each output line; returns success and stdout lines.
/// The command and its exit code are recorded in `diag` for the job's diagnostic log.
fn step(tools: &Tools, program: &Path, args: &[OsString], control: &Control, merge: bool, diag: &mut Diagnostics, on_line: &mut dyn FnMut(&str)) -> (bool, Vec<String>) {
    if control.canceled() {
        return (false, Vec::new());
    }
    diag.command(program, args);
    let mut command = Command::new(program);
    command.args(args).env("PATH", &tools.path).env("PYTHONUNBUFFERED", "1")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            on_line(&format!("ERROR: {}: {error}", program.display()));
            // The OS error string is external free text; keep a fixed note, not its Display.
            diag.fixed("  無法啟動下載器");
            return (false, Vec::new());
        }
    };
    *control.pid.lock().unwrap() = Some(child.id());
    let (sender, receiver) = mpsc::channel::<(bool, String)>();
    let readers: Vec<_> = [
        (true, Box::new(child.stdout.take().unwrap()) as Box<dyn Read + Send>),
        (false, Box::new(child.stderr.take().unwrap()) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .map(|(is_stdout, stream)| {
        let sender = sender.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stream).split(b'\n').map_while(Result::ok) {
                let text = String::from_utf8_lossy(&line).trim_end_matches('\r').to_string();
                if sender.send((is_stdout, text)).is_err() {
                    break;
                }
            }
        })
    })
    .collect();
    drop(sender);
    let mut stdout = Vec::new();
    for (is_stdout, line) in receiver {
        if is_stdout && !merge {
            stdout.push(line);
        } else {
            on_line(&line);
        }
    }
    readers.into_iter().for_each(|reader| { let _ = reader.join(); });
    let status = child.wait();
    let success = status.as_ref().map(|s| s.success()).unwrap_or(false);
    diag.exit(success, status.ok().and_then(|s| s.code()));
    *control.pid.lock().unwrap() = None;
    (success && !control.canceled(), stdout)
}

/// A file name chosen when adding the download, made safe for every platform.
/// The returned text has no path separators or reserved characters; `None` keeps the video title.
pub fn chosen_name(text: &str) -> Option<String> {
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let cleaned: String = cleaned.trim_matches(|c: char| c == '.' || c == ' ').chars().take(80).collect();
    let cleaned = cleaned.trim_end().to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// yt-dlp output template that starts with `name` (or the video title).
fn named(name: Option<&str>, rest: &str) -> String {
    match name {
        // `%` starts a field in yt-dlp templates.
        Some(name) => format!("{} {rest}", name.replace('%', "%%")),
        None => format!("%(title).45s {rest}"),
    }
}

fn options(directory: &Path, template: &str) -> Vec<OsString> {
    [
        "--ignore-config", "--no-playlist", "--no-overwrites", "--abort-on-unavailable-fragments",
        "--newline", "--progress-delta", "1", "--no-simulate", "--progress",
        "--print", "after_move:已下載：%(filepath)s",
        "--progress-template",
        "download:VIDEO_PROGRESS %(progress.downloaded_bytes)s %(progress.total_bytes)s %(progress.total_bytes_estimate)s",
        "--output", template, "--paths",
    ]
    .into_iter()
    .map(OsString::from)
    .chain([directory.as_os_str().to_owned()])
    .collect()
}

/// yt-dlp format selection. Audio-only prefers the AAC-in-m4a stream (which
/// yt-dlp copies without re-encoding), then any audio-only stream, and finally
/// falls back to `best` so audio can still be extracted from muxed-only sources
/// (an mp4 carrying h264+aac with no separate audio format) rather than failing
/// with "Requested format is not available". `-x` extracts to m4a either way, so
/// every result plays in Safari and AVPlayer. Video mode adds nothing, keeping
/// yt-dlp's default behaviour unchanged.
fn format_flags(audio: bool) -> Vec<&'static str> {
    if audio {
        vec!["-f", "bestaudio[ext=m4a]/bestaudio/best", "-x", "--audio-format", "m4a", "--audio-quality", "0"]
    } else {
        Vec::new()
    }
}

fn needs_browser(lines: &[String]) -> bool {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| {
        Regex::new(r"^ERROR: .*([Uu]nsupported URL|No video formats found|No formats found|Unable to extract)").unwrap()
    });
    lines.iter().any(|line| pattern.is_match(line))
}

/// Downloads `url` into `directory`. yt-dlp runs first; if it cannot find a
/// video before starting, the browser detector looks for the player's media URL.
/// `name` (from [`chosen_name`]) replaces the video title in the file name.
/// `audio` requests an audio-only download (m4a); see [`format_flags`].
pub fn download(tools: &Tools, url: &str, name: Option<&str>, directory: &Path, audio: bool, control: &Control, diag: &mut Diagnostics, on_line: &mut dyn FnMut(&str)) -> bool {
    if let Some(tool) = tools.missing() {
        on_line(&format!("ERROR: 缺少 {tool}"));
        diag.missing_tool(tool);
        return false;
    }
    let Some(ytdlp) = tools.ytdlp() else { return false };
    if std::fs::create_dir_all(directory).is_err() {
        return false;
    }
    let marker = std::env::temp_dir().join(format!("video-before-{}", video_core::devices::token(8)));
    let _ = std::fs::write(&marker, b"");
    let mut args = options(directory, &named(name, NAME_SUFFIX));
    args.extend(format_flags(audio).into_iter().map(OsString::from));
    args.extend(["--print-to-file", "before_dl:ready"].map(OsString::from));
    args.extend([marker.as_os_str().to_owned(), "--".into(), url.into()]);
    let mut seen = Vec::new();
    let (success, _) = step(tools, &ytdlp, &args, control, true, diag, &mut |line| {
        seen.push(line.to_string());
        on_line(line);
    });
    let started = std::fs::metadata(&marker).map(|m| m.len() > 0).unwrap_or(false);
    let _ = std::fs::remove_file(&marker);
    if success || started || !needs_browser(&seen) {
        return success;
    }
    let Some(detector) = tools.detector.clone() else {
        return false;
    };
    on_line("改用 Playwright 偵測影片來源。");
    let (found, stdout) = step(tools, &tools.python, &[detector.into_os_string(), url.into()], control, false, diag, on_line);
    let Some(media) = stdout.iter().rev().find(|line| !line.trim().is_empty()).filter(|_| found) else {
        return false;
    };
    // Different players often share manifest names such as index.m3u8.
    let digest = hex::encode(Sha256::digest(url.as_bytes()));
    let template = named(name, &format!("[browser-{}].%(ext)s", &digest[..16]));
    let mut args = options(directory, &template);
    args.extend(format_flags(audio).into_iter().map(OsString::from));
    args.extend(["--".into(), media.trim().into()]);
    step(tools, &ytdlp, &args, control, true, diag, on_line).0
}

/// First line of `<program> --version` (or ffmpeg's `-version`), for the log.
/// Best-effort and quick; a missing or slow tool simply yields `None`.
///
/// This must never be called while holding the DB or queue lock without the
/// bound below: a wedged yt-dlp (DNS hang on a `--version` self-update check,
/// a stuck binary) would otherwise freeze every other job. The query runs with
/// a hard 5s timeout — the child is killed if it overruns — its output is read
/// capped, and a successful answer is cached for the life of the process so a
/// repeated failure path cannot re-spawn a slow probe each time.
pub fn tool_version(program: &Path) -> Option<String> {
    static CACHE: OnceLock<Mutex<std::collections::HashMap<PathBuf, String>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Some(hit) = cache.lock().unwrap().get(program).cloned() {
        return Some(hit);
    }
    let version = tool_version_within(program, Duration::from_secs(5))?;
    cache.lock().unwrap().insert(program.to_path_buf(), version.clone());
    Some(version)
}

/// Runs `<program> --version` under a single hard deadline and returns its first
/// output line, or `None` on spawn failure, a non-zero exit, empty output, or
/// timeout.
///
/// The whole operation is bounded, with three failure modes handled explicitly:
/// - **stdout is drained concurrently** into a 64 KiB-capped buffer (reading on
///   past the cap, discarding the overflow) so a tool that prints more than a pipe
///   buffer can hold still runs to completion instead of blocking on a full pipe
///   and being mistaken for stuck;
/// - the child is spawned in **its own process group**, and on timeout the whole
///   group is killed — so a `--version` that forks a grandchild holding stdout open
///   (while the direct child has already exited) cannot keep the pipe, and the read
///   cannot outlive the deadline;
/// - the drained output is collected with a timed receive, so even a wedged reader
///   thread never blocks the caller past the deadline.
fn tool_version_within(program: &Path, timeout: Duration) -> Option<String> {
    const CAP: usize = 64 * 1024;
    let arg = if program.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.contains("ffmpeg") || n.contains("ffprobe")) {
        "-version"
    } else {
        "--version"
    };
    let mut command = Command::new(program);
    command.arg(arg).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // New process group led by the child, so the whole tree can be killed at once.
        command.process_group(0);
    }
    let mut child = command.spawn().ok()?;
    let pid = child.id();
    let stdout = child.stdout.take();

    // Drain stdout on a dedicated thread, bounded but always reading to EOF so the
    // pipe can never fill and wedge the child; hand the bytes back over a channel.
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut out) = stdout {
            let mut chunk = [0u8; 4096];
            loop {
                match out.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(k) => {
                        if buf.len() < CAP {
                            let room = CAP - buf.len();
                            buf.extend_from_slice(&chunk[..k.min(room)]);
                        }
                    }
                }
            }
        }
        let _ = tx.send(buf);
    });

    // Wait for exit or the deadline.
    let deadline = Instant::now() + timeout;
    let mut status = None;
    loop {
        match child.try_wait() {
            Ok(Some(s)) => {
                status = Some(s);
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => break,
        }
    }
    if status.is_none() {
        let _ = child.kill();
    }
    // Kill the whole group so any lingering writer (the child or a grandchild still
    // holding stdout) is gone and the drain thread reaches EOF promptly, then reap.
    kill_process_group(pid);
    let _ = child.wait();

    // Collect the drained bytes within the remaining budget (the group kill makes
    // EOF prompt); never block the caller past the deadline.
    let remaining = deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(500));
    let buf = rx.recv_timeout(remaining).unwrap_or_default();

    // Only a clean, timely exit is trusted — a non-zero or timed-out probe is `None`
    // (and so is never cached by the caller).
    if !status?.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&buf);
    text.lines().next().map(|line| line.trim().to_string()).filter(|s| !s.is_empty())
}

/// Kills the process group led by `pid` (SIGKILL). On non-unix this is a no-op;
/// the direct child is handled by [`std::process::Child::kill`] on the caller side.
#[cfg(unix)]
fn kill_process_group(pid: u32) {
    // Safety: killpg is a simple signal syscall; a stale pgid merely yields ESRCH.
    unsafe {
        libc::killpg(pid as libc::pid_t, libc::SIGKILL);
    }
}
#[cfg(not(unix))]
fn kill_process_group(_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_only_selects_and_extracts_m4a() {
        let audio = format_flags(true);
        assert!(audio.contains(&"-x"), "audio mode must extract audio");
        assert!(audio.windows(2).any(|w| w == ["--audio-format", "m4a"]), "audio mode must standardise on m4a");
        assert!(
            audio.windows(2).any(|w| w == ["-f", "bestaudio[ext=m4a]/bestaudio/best"]),
            "audio mode prefers the copyable m4a stream but must fall back to `best` so audio can be \
             extracted from muxed-only sources (mp4 h264+aac) that expose no audio-only format"
        );
        assert!(
            audio.windows(2).any(|w| w == ["--audio-quality", "0"]),
            "audio extraction pins the highest quality (0)"
        );
        assert!(format_flags(false).is_empty(), "video mode adds no format/extract flags");
    }

    /// Offline end-to-end check: a muxed-only source (video+audio in one mp4, no
    /// separate audio-only format) must still yield an extracted `.m4a`. The old
    /// `bestaudio[ext=m4a]/bestaudio` selector fails such sources with "Requested
    /// format is not available"; the `/best` fallback fixes it. Gated on local
    /// ffmpeg/ffprobe/yt-dlp; served over loopback so no network is used.
    #[test]
    fn audio_is_extracted_from_a_muxed_only_source() {
        use std::io::Write;
        use std::net::TcpListener;

        let tools = Tools::detect(None, None);
        if tools.missing().is_some() {
            eprintln!("skipping: ffmpeg/ffprobe/yt-dlp not installed");
            return;
        }
        let Some(ffmpeg) = tools.find("ffmpeg") else {
            eprintln!("skipping: ffmpeg not found");
            return;
        };

        let dir = std::env::temp_dir().join(format!("reelden-muxed-{}", video_core::devices::token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        // A tiny clip carrying both a video and an audio track in one file, so the
        // only way to get audio is to extract it from the muxed `best` format.
        let muxed = dir.join("muxed.mp4");
        let made = Command::new(&ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=160x120:rate=15:duration=1",
                   "-f", "lavfi", "-i", "sine=frequency=440:duration=1",
                   "-c:v", "libx264", "-c:a", "aac", "-shortest"])
            .arg(&muxed)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(made && muxed.is_file(), "ffmpeg should produce a muxed test clip");
        let bytes = std::fs::read(&muxed).unwrap();

        // Minimal loopback HTTP/1.0 server: yt-dlp's generic extractor treats a
        // direct video/mp4 response as a single muxed format.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut head = [0u8; 2048];
                let _ = stream.read(&mut head);
                let is_head = head.starts_with(b"HEAD");
                let header = format!(
                    "HTTP/1.0 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nAccept-Ranges: none\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                if stream.write_all(header.as_bytes()).is_ok() && !is_head {
                    let _ = stream.write_all(&bytes);
                }
            }
        });

        let url = format!("http://127.0.0.1:{port}/muxed.mp4");
        let out = dir.join("out");
        let control = Control::default();
        let mut diag = Diagnostics::new();
        let ok = download(&tools, &url, Some("clip"), &out, true, &control, &mut diag, &mut |_| {});
        assert!(ok, "audio-only download of a muxed source should succeed");
        let produced: Vec<_> = std::fs::read_dir(&out)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            produced.iter().any(|name| name.ends_with(".m4a")),
            "expected an extracted .m4a, found {produced:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    fn version_script(name: &str, body: &str) -> (PathBuf, PathBuf) {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("reelden-ver-{}-{name}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let script = dir.join(name);
        let mut f = std::fs::File::create(&script).unwrap();
        write!(f, "{body}").unwrap();
        f.set_permissions(std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, script)
    }

    /// A tool whose `--version` never returns must not hang the caller: the probe
    /// is killed at the deadline and reports `None` promptly. This is the guarantee
    /// that keeps a wedged yt-dlp from freezing the DB/queue lock.
    #[test]
    #[cfg(unix)]
    fn tool_version_times_out_on_a_stuck_tool() {
        let (dir, script) = version_script("stuck", "#!/bin/sh\nsleep 30\n");
        let started = Instant::now();
        let got = tool_version_within(&script, Duration::from_millis(200));
        let elapsed = started.elapsed();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got, None, "a stuck --version yields no version string");
        assert!(elapsed < Duration::from_secs(3), "must return near the 200ms deadline; took {elapsed:?}");
    }

    /// The direct process prints a line and exits, but a backgrounded grandchild
    /// keeps stdout open. The probe must return the line at once (killing the group),
    /// never block until the grandchild dies.
    #[test]
    #[cfg(unix)]
    fn tool_version_does_not_block_on_a_grandchild_holding_stdout() {
        let (dir, script) = version_script("grandchild", "#!/bin/sh\nsleep 30 &\necho 'yt-dlp 1.2.3'\nexit 0\n");
        let started = Instant::now();
        let got = tool_version_within(&script, Duration::from_secs(5));
        let elapsed = started.elapsed();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got.as_deref(), Some("yt-dlp 1.2.3"), "the printed version is returned");
        assert!(elapsed < Duration::from_secs(3), "must not wait for the grandchild; took {elapsed:?}");
    }

    /// A tool that prints far more than a pipe buffer then exits cleanly must not be
    /// mistaken for stuck: concurrent draining keeps the pipe from filling.
    #[test]
    #[cfg(unix)]
    fn tool_version_handles_output_larger_than_the_pipe() {
        // 128 KiB is twice a typical 64 KiB pipe buffer, so without the concurrent
        // drain the writer would block once the pipe filled and the child could
        // never exit — exactly the "mistaken for stuck" condition under test. The
        // deadline is deliberately generous because this test checks *correctness*
        // (a clean exit still yields the first line), not latency: the child cannot
        // exit until its output is consumed, so a tight deadline made it flaky on
        // CPU-starved CI runners where the drain thread is scheduled late. The
        // latency/deadline path is covered by `tool_version_times_out_on_a_stuck_tool`.
        let (dir, script) = version_script(
            "chatty",
            "#!/bin/sh\necho 'yt-dlp 9.9.9'\nhead -c 131072 /dev/zero | tr '\\0' x\nexit 0\n",
        );
        let started = Instant::now();
        let got = tool_version_within(&script, Duration::from_secs(20));
        let elapsed = started.elapsed();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got.as_deref(), Some("yt-dlp 9.9.9"), "a chatty-but-finishing tool still reports its version");
        assert!(elapsed < Duration::from_secs(15), "draining returns well before the deadline; took {elapsed:?}");
    }

    /// A non-zero exit is not trusted: its output must be discarded (and so never
    /// cached), even if it printed something version-looking.
    #[test]
    #[cfg(unix)]
    fn tool_version_rejects_a_nonzero_exit() {
        let (dir, script) = version_script("failing", "#!/bin/sh\necho 'fake 1.0'\nexit 1\n");
        let got = tool_version_within(&script, Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got, None, "a tool that exits non-zero yields no version");
    }
}
