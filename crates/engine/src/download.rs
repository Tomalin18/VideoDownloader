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
use std::process::{ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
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
    /// Folder holding the owner's site sign-ins (see [`crate::login`]).
    pub logins: Option<PathBuf>,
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
        Self { ytdlp, python, detector, path, logins: state.map(Path::to_path_buf) }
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
    // Strip every inherited proxy environment variable before spawning any network
    // tool. yt-dlp is given --proxy explicitly, but a `no_proxy`/`NO_PROXY` in the
    // user's shell or launchd environment would make it ignore --proxy and connect
    // directly, defeating the SSRF filter; and http(s)_proxy/all_proxy could point a
    // child at some other proxy. This covers yt-dlp (and the ffmpeg it may spawn) and
    // the Playwright/detect-video.py detector, which all inherit this environment.
    crate::proxy::scrub_proxy_env(&mut command);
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
        "--ignore-config", "--no-playlist", "--playlist-end", "1", "--no-overwrites", "--abort-on-unavailable-fragments",
        // Force yt-dlp's native HLS/DASH downloader instead of FFmpegFD: ffmpeg is a
        // separate process that does not honour yt-dlp's --proxy, so an HLS/live
        // source fetched through FFmpegFD would bypass the SSRF filter. The native
        // downloader makes every segment request through --proxy like any other.
        "--hls-prefer-native",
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

/// Fixed flags that ask yt-dlp to label known in-video segments as chapters and
/// embed both those and any native chapters into the file (a container remux, not
/// a re-encode). The category list is a constant and never carries user input, so
/// the #44 invariant holds. Marking only — segments are never cut (`--sponsorblock
/// -remove` is never used). Only effective on sources that expose this data; a
/// no-op elsewhere. Added only when the owner has turned the feature on.
fn sponsorblock_flags() -> Vec<&'static str> {
    vec!["--embed-chapters", "--sponsorblock-mark", "sponsor,selfpromo,interaction"]
}

/// Minimum acceptable yt-dlp release (`YYYY.MM.DD`). Chosen to include the fixes
/// for the command-execution / arbitrary-write advisories the engine's hardening
/// guards against (the latest of which shipped 2026.06.09: `--exec` execution and
/// the aria2c external-downloader write, CVE-2026-50574; `--netrc-cmd` execution,
/// CVE-2026-26331, was fixed earlier). Managed installs auto-update daily and are
/// always well past this; the floor guards a user-pointed `VIDEO_YTDLP`.
pub const MIN_YTDLP: (u16, u16, u16) = (2026, 6, 9);

/// yt-dlp options that can execute commands or write arbitrary files. The engine
/// never passes any of them — the argv is built entirely from fixed flags plus
/// the download directory, the `--output` template and the URL — and the tests
/// assert that invariant. `--ignore-config` additionally blocks any such option a
/// config file might otherwise carry.
#[cfg(test)]
const DANGEROUS_FLAGS: &[&str] = &[
    "--exec", "--exec-before-download", "--netrc", "--netrc-cmd", "--netrc-location",
    "--downloader", "--external-downloader", "--downloader-args", "--external-downloader-args",
    "--postprocessor-args",
];

/// The `YYYY.MM.DD` release parsed from a `yt-dlp --version` line, if present.
fn ytdlp_version(line: &str) -> Option<(u16, u16, u16)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\b(\d{4})\.(\d{2})\.(\d{2})\b").unwrap());
    let c = re.captures(line)?;
    Some((c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?))
}

/// Whether a `yt-dlp --version` line parses to a release *older* than
/// [`MIN_YTDLP`]. A line with no recognisable version yields `false`: the gate
/// fails open, since real yt-dlp always prints a dated version and the engine
/// never passes the dangerous options regardless of the version.
pub fn ytdlp_below_min(line: &str) -> bool {
    ytdlp_version(line).is_some_and(|v| v < MIN_YTDLP)
}

/// Builds the yt-dlp argument vector for one download. User-influenced values
/// appear only in controlled positions and can never become a yt-dlp option:
/// `template` is the `--output` value (the chosen name is `%`-escaped by
/// [`named`], and has no path separators), and `url` is a positional argument
/// after the `--` separator. No dangerous option is ever added (see
/// [`DANGEROUS_FLAGS`]); `--print-to-file`/`before_dl` plus the ready marker are
/// included only for the first attempt (`before_marker`).
fn download_argv(directory: &Path, template: &str, audio: bool, sponsorblock: bool, before_marker: Option<&Path>, proxy: &str, url: &str) -> Vec<OsString> {
    let mut args = options(directory, template);
    // Route every yt-dlp request — including each redirect hop — through the local
    // filtering proxy, which address-checks every destination (see proxy.rs).
    args.extend(["--proxy", proxy].map(OsString::from));
    args.extend(format_flags(audio).into_iter().map(OsString::from));
    if !audio {
        args.extend(crate::source::video_flags(url).into_iter().map(OsString::from));
    }
    args.extend(["--print", "before_dl:SOURCE_DURATION %(duration)s"].map(OsString::from));
    if sponsorblock {
        args.extend(sponsorblock_flags().into_iter().map(OsString::from));
    }
    if let Some(marker) = before_marker {
        args.extend(["--print-to-file", "before_dl:ready"].map(OsString::from));
        args.push(marker.as_os_str().to_owned());
    }
    args.push("--".into());
    args.push(url.into());
    args
}

/// Adds the site's sign-in in front of the other options.
fn sign_in(args: &mut Vec<OsString>, session: Option<&crate::login::Session>) {
    if let Some(session) = session {
        args.splice(0..0, ["--cookies".into(), session.path().as_os_str().to_owned()]);
    }
}

// Route these page links straight to the player resolver.
fn player_origin(url: &str) -> Option<&'static str> {
    let parsed = crate::net::parse_url(url).ok()?;
    let host = parsed.host_str()?;
    ["123av.com",
     "123av.ai", "123av.ws", "javxx.com", "njavtv.com"].into_iter()
        .find(|site| host == *site || host.strip_suffix(site).is_some_and(|p| p.ends_with('.')))
}

fn detector_args(path: PathBuf, url: &str, proxy: &str, player: bool) -> Vec<OsString> {
    let mut args = vec![path.into_os_string(), url.into(), proxy.into()];
    if player { args.push("--mytube".into()); }
    args
}

// 123AV embeds a separate player. Accept only a bare public hostname
// observed by the detector, never a raw header or an arbitrary URL.
fn player_source<'a>(line: &'a str, site: Option<&'a str>) -> Option<(&'a str, Option<&'a str>)> {
    if matches!(site, Some("123av.com" | "123av.ai" | "123av.ws")) {
        let (media, host) = line.split_once('\t')?;
        if host.len() > 253 || !host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')) {
            return None;
        }
        let origin = crate::net::safe_media_url(&format!("https://{host}/"))?;
        if origin.host_str() != Some(host) { return None; }
        return Some((media, Some(host)));
    }
    Some((line.trim(), site))
}

fn player_headers(args: &mut Vec<OsString>, site: &str) {
    args.splice(0..0, ["--referer".into(), format!("https://{site}/").into(),
        "--concurrent-fragments".into(), "4".into()]);
}

fn needs_browser(line: &str) -> bool {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| {
        Regex::new(r"^ERROR: .*([Uu]nsupported URL|No video formats found|No formats found|Unable to extract)").unwrap()
    });
    pattern.is_match(line)
}

/// Downloads `url` into `directory`. yt-dlp runs first; if it cannot find a
/// video before starting, the browser detector looks for the player's media URL.
/// `name` (from [`chosen_name`]) replaces the video title in the file name.
/// `audio` requests an audio-only download (m4a); see [`format_flags`].
pub fn download(tools: &Tools, url: &str, name: Option<&str>, directory: &Path, audio: bool, sponsorblock: bool, proxy_policy: Arc<crate::proxy::Policy>, control: &Control, diag: &mut Diagnostics, on_line: &mut dyn FnMut(&str)) -> bool {
    if let Some(tool) = tools.missing() {
        on_line(&format!("ERROR: 缺少 {tool}"));
        diag.missing_tool(tool);
        return false;
    }
    let Some(ytdlp) = tools.ytdlp() else { return false };
    // Refuse an out-of-date yt-dlp, which may carry known command-execution /
    // arbitrary-write advisories. Managed installs auto-update daily; this guards a
    // user-pointed `VIDEO_YTDLP`. A probe that cannot read the version does not
    // block (the engine never passes the dangerous options in any case).
    if tool_version(&ytdlp).is_some_and(|v| ytdlp_below_min(&v)) {
        on_line("ERROR: yt-dlp 版本過舊，請更新後再試");
        diag.fixed("  yt-dlp 版本過舊");
        return false;
    }
    if std::fs::create_dir_all(directory).is_err() {
        return false;
    }
    // Start the filtering egress proxy and route yt-dlp through it. If it cannot
    // start, the download fails rather than connecting directly (no un-filtered
    // path); yt-dlp is always given `--proxy`, so it has no way around it.
    let Some(proxy) = crate::proxy::Proxy::start_with(proxy_policy) else {
        on_line("ERROR: 無法啟動安全下載代理");
        diag.fixed("  無法啟動安全下載代理");
        return false;
    };
    let proxy_url = proxy.url();
    let marker = std::env::temp_dir().join(format!("video-before-{}", video_core::devices::token(8)));
    let player = player_origin(url).filter(|_| tools.detector.is_some());
    if player.is_none() {
        let _ = std::fs::write(&marker, b"");
        let mut args = download_argv(directory, &named(name, NAME_SUFFIX), audio, sponsorblock, Some(&marker), &proxy_url, url);
        let session = crate::login::session(tools.logins.as_deref(), url);
        sign_in(&mut args, session.as_ref());
        let mut browser_needed = false;
        let (success, _) = step(tools, &ytdlp, &args, control, true, diag, &mut |line| {
            browser_needed |= needs_browser(line);
            on_line(line);
        });
        let started = std::fs::metadata(&marker).map(|m| m.len() > 0).unwrap_or(false);
        let _ = std::fs::remove_file(&marker);
        if success || started || !browser_needed {
            return success;
        }
    }
    let Some(detector) = tools.detector.clone() else {
        return false;
    };
    on_line("改用 Playwright 偵測影片來源。");
    let mut verification = false;
    let mut loaded = false;
    let (found, stdout) = step(tools, &tools.python, &detector_args(detector, url, &proxy_url, player.is_some()), control, false, diag, &mut |line| {
        match line {
            "PLAYER_STAGE verification" => verification = true,
            "PLAYER_STAGE player" => loaded = true,
            _ => on_line(line),
        }
    });
    if player.is_some() {
        diag.fixed("  Stage: page");
        if verification { diag.fixed("  Stage: verification"); }
        if loaded { diag.fixed("  Stage: player"); }
        if found { diag.fixed("  Stage: stream"); }
    }
    if !found { return false; }
    for media in stdout.iter().take(3) {
        let Some((media, referer)) = player_source(media, player) else { continue };
        if control.canceled() { return false; }
        if crate::net::safe_media_url(media).is_none() {
            diag.fixed("  偵測到的來源不是公開網址");
            continue;
        }
        let digest = hex::encode(Sha256::digest(format!("{url}\n{media}")));
        let template = named(name, &format!("[browser-{}].%(ext)s", &digest[..16]));
        let mut args = download_argv(directory, &template, audio, false, Some(&marker), &proxy_url, media);
        if let Some(host) = referer { player_headers(&mut args, host); }
        if !audio && crate::source::instagram(url) {
            args.splice(0..0, ["-f".into(), "bestvideo+bestaudio/best/bestvideo".into()]);
        }
        let ok = step(tools, &ytdlp, &args, control, true, diag, on_line).0;
        let started = marker.exists();
        let _ = std::fs::remove_file(&marker);
        // A partially downloaded stream must only resume from its own URL.
        if ok || started { return ok; }
    }
    false
}

/// Decides, before a job exists, whether `url` is certain to fail: yt-dlp resolves
/// it without downloading, then the browser detector looks where a download would.
/// Returns the failure code for a permanent refusal. `None` means "go ahead", which
/// includes everything inconclusive (temporary errors, missing tools, `limit` ran
/// out), so a slow or flaky check never blocks a video that might download.
pub fn check(tools: &Tools, url: &str, audio: bool, proxy_policy: Arc<crate::proxy::Policy>, limit: Duration, stopping: &AtomicBool) -> Option<&'static str> {
    check_with_stage(tools, url, audio, proxy_policy, limit, stopping, &mut "extractor")
}

pub(crate) fn check_with_stage(tools: &Tools, url: &str, audio: bool, proxy_policy: Arc<crate::proxy::Policy>,
    limit: Duration, stopping: &AtomicBool, stage: &mut &'static str) -> Option<&'static str> {
    let ytdlp = tools.ytdlp().filter(|_| tools.missing().is_none())?;
    if tool_version(&ytdlp).is_some_and(|v| ytdlp_below_min(&v)) {
        return None;
    }
    let proxy = crate::proxy::Proxy::start_with(proxy_policy)?;
    let proxy_url = proxy.url();
    let mut args: Vec<OsString> = [
        "--ignore-config", "--no-playlist", "--playlist-end", "1", "--simulate",
        "--socket-timeout", "8", "--retries", "1", "--extractor-retries", "1", "--proxy", &proxy_url,
    ].map(OsString::from).into();
    args.extend(format_flags(audio).into_iter().map(OsString::from));
    if !audio {
        args.extend(crate::source::video_flags(url).into_iter().map(OsString::from));
    }
    let player = player_origin(url).filter(|_| tools.detector.is_some());
    // Never pass page cookies to a playlist on another host.
    let session = if player.is_none() { crate::login::session(tools.logins.as_deref(), url) } else { None };
    if player.is_none() {
        args.extend(["--", url].map(OsString::from));
        sign_in(&mut args, session.as_ref());
    }

    let control = Control::default();
    let finished = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let deadline = Instant::now() + limit;
            while !finished.load(Ordering::SeqCst) {
                if Instant::now() >= deadline || stopping.load(Ordering::SeqCst) {
                    // Repeated until the step ends: it may start just after a cancel.
                    control.cancel();
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let mut diag = Diagnostics::new();
        let mut log = crate::diagnostics::ErrorLog::new(12);
        let mut browser_needed = player.is_some();
        let mut ok = player.is_none() && step(tools, &ytdlp, &args, &control, true, &mut diag, &mut |line| {
            browser_needed |= needs_browser(line);
            log.push(line.chars().take(500).collect());
        }).0;
        if let Some(detector) = tools.detector.clone().filter(|_| !ok && browser_needed) {
            *stage = "page";
            let (found, media) = step(tools, &tools.python, &detector_args(detector, url, &proxy_url, player.is_some()), &control, false, &mut diag,
                &mut |line| match line {
                    "PLAYER_STAGE verification" => *stage = "verification",
                    "瀏覽器遇到網站驗證頁面。" => {
                        *stage = "verification";
                        log.push(line.to_owned());
                    }
                    "PLAYER_STAGE player" => *stage = "player",
                    _ => log.push(line.chars().take(500).collect()),
                });
            ok = found && !media.is_empty();
            if let Some(site) = player.filter(|_| ok) {
                *stage = "stream";
                // A playlist in the player may still be unavailable to yt-dlp.
                // Probe the same candidates and headers as the real download.
                ok = media.iter().take(3).any(|link| {
                    if control.canceled() { return false; }
                    let Some((link, Some(host))) = player_source(link, Some(site)) else { return false };
                    if crate::net::safe_media_url(link).is_none() { return false; }
                    let mut args = args.clone();
                    player_headers(&mut args, host);
                    args.extend(["--", link].map(OsString::from));
                    let success = step(tools, &ytdlp, &args, &control, true, &mut diag,
                        &mut |line| log.push(line.chars().take(500).collect())).0;
                    success
                });
            }
        }
        finished.store(true, Ordering::SeqCst);
        if ok || control.canceled() { return None; }
        let failure = crate::diagnostics::classify(&log.lines());
        (!failure.retryable).then_some(failure.code)
    })
}

/// First line of `<program> --version` (or ffmpeg's `-version`), for the log.
/// Best-effort and quick; a missing or slow tool simply yields `None`.
///
/// This must never be called while holding the DB or queue lock without the
/// bound below: a wedged yt-dlp (DNS hang on a `--version` self-update check,
/// a stuck binary) would otherwise freeze every other job. The query runs with
/// a hard 15s timeout — the child is killed if it overruns — its output is read
/// capped, and a successful answer is cached until the file changes, so a repeated
/// path cannot re-spawn a slow probe each time. The bundled macOS yt-dlp unpacks
/// itself on every start and needs over 5s just to print its version.
pub fn tool_version(program: &Path) -> Option<String> {
    static CACHE: OnceLock<Mutex<std::collections::HashMap<(PathBuf, Option<std::time::SystemTime>), String>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    let key = (program.to_path_buf(), std::fs::metadata(program).and_then(|m| m.modified()).ok());
    if let Some(hit) = cache.lock().unwrap().get(&key).cloned() {
        return Some(hit);
    }
    let version = tool_version_within(program, Duration::from_secs(15))?;
    cache.lock().unwrap().insert(key, version.clone());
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
/// - stdout is drained on a thread whose own read is bounded by the deadline, and the
///   bytes are collected over a channel with a bounded receive — so even a writer that
///   escapes the process group (setsid/double-fork) and holds the pipe open can
///   neither block the caller past the deadline nor leak the drain thread forever.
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
    let deadline = Instant::now() + timeout;
    let mut child = command.spawn().ok()?;
    let pid = child.id();
    let stdout = child.stdout.take();

    // Drain stdout on a dedicated thread and hand the bytes back over a channel. The
    // read is itself bounded by the deadline (see `drain_until`): a writer that slips
    // out of the process group (setsid/double-fork) and holds the pipe open can
    // neither wedge this thread forever nor leak it — it stops at the deadline with
    // whatever it has read so far.
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let buf = match stdout {
            Some(out) => drain_until(out, deadline, CAP),
            None => Vec::new(),
        };
        let _ = tx.send(buf);
    });

    // Wait for exit or the deadline.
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

    // Collect the drained bytes under a hard upper bound. The drain thread sends as
    // soon as it hits EOF — prompt once the group kill above closes a well-behaved
    // tool's writers — or, for a writer that escaped the group, at its own deadline.
    // A short grace past the deadline covers the hand-off, so the caller always
    // returns bounded and never hangs on a pipe that is kept open, preserving the
    // "no read outlives the deadline" invariant.
    let remaining = (deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(500))
        .max(Duration::from_millis(500));
    let buf = rx.recv_timeout(remaining).unwrap_or_default();

    // Only a clean, timely exit is trusted — a non-zero or timed-out probe is `None`
    // (and so is never cached by the caller).
    if !status?.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&buf);
    text.lines().next().map(|line| line.trim().to_string()).filter(|s| !s.is_empty())
}

/// Reads `out` to EOF or until `deadline`, whichever comes first, returning up to
/// `cap` bytes. Bounding the read by the deadline is what stops a writer that escaped
/// the process group — so [`kill_process_group`] cannot reach it — and holds the pipe
/// open from wedging, or leaking, the drain thread forever: it waits for readability
/// in slices and gives up at the deadline with whatever it already has.
#[cfg(unix)]
fn drain_until(out: ChildStdout, deadline: Instant, cap: usize) -> Vec<u8> {
    use std::os::unix::io::AsRawFd;
    let fd = out.as_raw_fd();
    let mut out = out;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let wait_ms = (deadline - now).as_millis().min(1000) as libc::c_int;
        let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // Safety: a single initialised pollfd for a live fd; poll only reads it.
        let ready = unsafe { libc::poll(&mut pfd, 1, wait_ms) };
        if ready < 0 {
            break; // poll error
        }
        if ready == 0 {
            continue; // slice elapsed with no data; re-check the deadline
        }
        match out.read(&mut chunk) {
            Ok(0) | Err(_) => break, // EOF (all writers closed) or read error
            Ok(k) => {
                if buf.len() < cap {
                    let room = cap - buf.len();
                    buf.extend_from_slice(&chunk[..k.min(room)]);
                }
            }
        }
    }
    buf
}

/// Non-unix fallback: read to EOF. The caller's bounded receive still guarantees a
/// bounded return; a writer that keeps the pipe open can leak this thread until it
/// exits, which is why the escaped-group test is `cfg(unix)`.
#[cfg(not(unix))]
fn drain_until(mut out: ChildStdout, _deadline: Instant, cap: usize) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match out.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(k) => {
                if buf.len() < cap {
                    let room = cap - buf.len();
                    buf.extend_from_slice(&chunk[..k.min(room)]);
                }
            }
        }
    }
    buf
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
        // download() now refuses a yt-dlp older than the enforced minimum, so skip
        // this end-to-end check when the locally installed one is below the floor.
        if let Some(ytdlp) = tools.ytdlp() {
            if tool_version(&ytdlp).is_some_and(|v| ytdlp_below_min(&v)) {
                eprintln!("skipping: installed yt-dlp is older than the enforced minimum {MIN_YTDLP:?}");
                return;
            }
        }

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
        // The origin is served over loopback, so the test proxy must allow loopback.
        let policy = Arc::new(crate::proxy::Policy::allowing_loopback());
        let ok = download(&tools, &url, Some("clip"), &out, true, false, policy, &control, &mut diag, &mut |_| {});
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

    /// If the filtering proxy is unreachable, yt-dlp must fail rather than fall back
    /// to a direct connection — otherwise a down/crashed proxy would silently bypass
    /// the SSRF filter. The origin is served over loopback (so it *is* directly
    /// reachable): yt-dlp is pointed at a dead proxy port, and the download must
    /// fail with no file produced. A bypass would instead fetch the loopback origin
    /// and succeed. Gated on local ffmpeg/ffprobe/yt-dlp; served over loopback.
    #[test]
    fn a_down_proxy_makes_the_download_fail_instead_of_connecting_directly() {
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
        let Some(ytdlp) = tools.ytdlp() else {
            eprintln!("skipping: yt-dlp not found");
            return;
        };
        if tool_version(&ytdlp).is_some_and(|v| ytdlp_below_min(&v)) {
            eprintln!("skipping: installed yt-dlp is older than the enforced minimum {MIN_YTDLP:?}");
            return;
        }

        let dir = std::env::temp_dir().join(format!("reelden-downproxy-{}", video_core::devices::token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("clip.mp4");
        let made = Command::new(&ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=160x120:rate=15:duration=1",
                   "-c:v", "libx264"])
            .arg(&clip)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(made && clip.is_file(), "ffmpeg should produce a test clip");
        let bytes = std::fs::read(&clip).unwrap();

        // A loopback origin that would serve a real video/mp4 — so a bypassing
        // yt-dlp would succeed. The test asserts it does not.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin_port = listener.local_addr().unwrap().port();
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

        // A proxy port with nothing listening: bind then drop, so connecting to it
        // is refused (the proxy is "down").
        let dead = TcpListener::bind("127.0.0.1:0").unwrap();
        let dead_port = dead.local_addr().unwrap().port();
        drop(dead);
        let dead_proxy = format!("http://127.0.0.1:{dead_port}");

        let url = format!("http://127.0.0.1:{origin_port}/clip.mp4");
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let args = download_argv(&out, &named(Some("clip"), NAME_SUFFIX), false, false, None, &dead_proxy, &url);
        let control = Control::default();
        let mut diag = Diagnostics::new();
        let (success, _) = step(&tools, &ytdlp, &args, &control, true, &mut diag, &mut |_| {});
        assert!(!success, "a download through a down proxy must fail, not connect directly");
        let produced: Vec<_> = std::fs::read_dir(&out)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(produced.is_empty(), "a down proxy must leave no downloaded file (no direct bypass), found {produced:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A spawned network tool must not inherit any proxy environment variable — in
    /// particular `no_proxy`/`NO_PROXY`, which would make yt-dlp ignore `--proxy` and
    /// connect directly, defeating the SSRF filter. A fake child records its
    /// environment; after `scrub_proxy_env` none of the variables survive, even when
    /// the parent sets them all (including `no_proxy=*`).
    #[test]
    #[cfg(unix)]
    fn proxy_env_is_stripped_from_spawned_tools() {
        let (dir, script) = version_script("envdump", "#!/bin/sh\nenv > \"$1\"\n");
        let dump = dir.join("env.txt");
        let mut command = Command::new(&script);
        command.arg(&dump);
        // A hostile environment: every proxy variable set, including the bypass ones.
        command
            .env("no_proxy", "*").env("NO_PROXY", "*")
            .env("http_proxy", "http://evil:9").env("HTTP_PROXY", "http://evil:9")
            .env("https_proxy", "http://evil:9").env("HTTPS_PROXY", "http://evil:9")
            .env("all_proxy", "socks5://evil:9").env("ALL_PROXY", "socks5://evil:9");
        crate::proxy::scrub_proxy_env(&mut command);
        let status = command.status().unwrap();
        assert!(status.success(), "fake tool should run");
        let recorded = std::fs::read_to_string(&dump).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        for key in crate::proxy::PROXY_ENV_VARS {
            assert!(
                !recorded.lines().any(|l| l.split('=').next() == Some(key)),
                "spawned tool must not inherit {key}; recorded env:\n{recorded}"
            );
        }
    }

    /// End-to-end: an HLS source (playlist + segments) served over loopback must go
    /// through the proxy. `--hls-prefer-native` routes every segment through yt-dlp's
    /// native downloader (hence through `--proxy`) rather than FFmpegFD, which would
    /// bypass the filter. With the production policy the loopback origin is refused,
    /// so the HLS fetch fails (proving the playlist and its segments really traverse
    /// the proxy, no bypass); with a loopback-allowing policy the same source
    /// downloads cleanly (proving it is not falsely blocked). Gated on local
    /// ffmpeg/ffprobe/yt-dlp; served over loopback.
    #[test]
    fn hls_is_downloaded_through_the_proxy() {
        use std::collections::HashMap;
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
        if let Some(ytdlp) = tools.ytdlp() {
            if tool_version(&ytdlp).is_some_and(|v| ytdlp_below_min(&v)) {
                eprintln!("skipping: installed yt-dlp is older than the enforced minimum {MIN_YTDLP:?}");
                return;
            }
        }

        let dir = std::env::temp_dir().join(format!("reelden-hls-{}", video_core::devices::token(8)));
        let src = dir.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let made = Command::new(&ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=160x120:rate=15:duration=2",
                   "-c:v", "libx264", "-g", "15", "-hls_time", "1", "-hls_list_size", "0", "-f", "hls"])
            .arg(src.join("index.m3u8"))
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(made, "ffmpeg should produce an HLS playlist");

        // Load every generated file so the loopback server can serve it by name.
        let mut files: HashMap<String, Vec<u8>> = HashMap::new();
        for entry in std::fs::read_dir(&src).unwrap().filter_map(Result::ok) {
            files.insert(entry.file_name().to_string_lossy().into_owned(), std::fs::read(entry.path()).unwrap());
        }
        assert!(
            files.contains_key("index.m3u8") && files.keys().any(|k| k.ends_with(".ts")),
            "expected a playlist and at least one segment, got {:?}",
            files.keys().collect::<Vec<_>>()
        );

        // A path-aware loopback HTTP/1.0 server returning each file by basename.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut head = [0u8; 2048];
                let n = stream.read(&mut head).unwrap_or(0);
                let req = String::from_utf8_lossy(&head[..n]);
                let is_head = req.starts_with("HEAD");
                let name = req.lines().next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .map(|p| p.trim_start_matches('/').split('?').next().unwrap_or("").to_string())
                    .unwrap_or_default();
                match files.get(&name) {
                    Some(bytes) => {
                        let ctype = if name.ends_with(".m3u8") { "application/vnd.apple.mpegurl" } else { "video/mp2t" };
                        let header = format!(
                            "HTTP/1.0 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            bytes.len()
                        );
                        if stream.write_all(header.as_bytes()).is_ok() && !is_head {
                            let _ = stream.write_all(bytes);
                        }
                    }
                    None => {
                        let _ = stream.write_all(b"HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                }
            }
        });

        let url = format!("http://127.0.0.1:{port}/index.m3u8");
        let control = Control::default();

        // Production policy refuses the loopback origin, so the HLS fetch (playlist
        // and segments, both via the native downloader through the proxy) must fail.
        let mut diag = Diagnostics::new();
        let out_blocked = dir.join("blocked");
        let blocked = download(&tools, &url, Some("hls"), &out_blocked, false, false, Arc::new(crate::proxy::Policy::production()), &control, &mut diag, &mut |_| {});
        assert!(!blocked, "HLS through the production proxy must fail on a loopback origin (filtered, not bypassed)");

        // A loopback-allowing policy downloads the same source cleanly.
        let mut diag = Diagnostics::new();
        let out_ok = dir.join("ok");
        let ok = download(&tools, &url, Some("hls"), &out_ok, false, false, Arc::new(crate::proxy::Policy::allowing_loopback()), &control, &mut diag, &mut |_| {});
        assert!(ok, "HLS over loopback should download through the proxy with --hls-prefer-native");
        let produced: Vec<_> = std::fs::read_dir(&out_ok)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(!produced.is_empty(), "expected a downloaded HLS output, found {produced:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// HLS/DASH must use yt-dlp's native downloader (which honours `--proxy`), not
    /// FFmpegFD (a separate ffmpeg process that would bypass the filter).
    #[test]
    fn argv_forces_the_native_hls_downloader() {
        let args = download_argv(Path::new("/tmp/out"), "t.%(ext)s", false, false, None, "http://127.0.0.1:9", "https://example.com/v");
        assert!(
            args.iter().any(|a| a == "--hls-prefer-native"),
            "every download must force the native HLS downloader, got {args:?}"
        );
    }

    #[test]
    fn ytdlp_version_floor_is_enforced() {
        // A release older than the floor is rejected.
        assert!(ytdlp_below_min("2026.06.08"));
        assert!(ytdlp_below_min("2025.12.31"));
        assert!(ytdlp_below_min("2024.08.06"));
        assert!(ytdlp_below_min("yt-dlp 2026.01.01 (stable)"));
        // At or above the floor is accepted; a decorated or nightly line parses by date.
        assert!(!ytdlp_below_min("2026.06.09"));
        assert!(!ytdlp_below_min("2026.06.10"));
        assert!(!ytdlp_below_min("2027.01.01"));
        assert!(!ytdlp_below_min("2026.06.09.123456"));
        // No recognisable version → fail open (not treated as below the floor).
        assert!(!ytdlp_below_min("9.9.9"));
        assert!(!ytdlp_below_min("unknown build"));
        assert!(!ytdlp_below_min(""));
    }

    #[test]
    fn argv_never_carries_dangerous_flags_or_user_options() {
        // Inputs crafted to look like dangerous options. The name is sanitised by
        // chosen_name; the URL is used verbatim but only ever positionally.
        let name = chosen_name("--exec rm -rf ~").unwrap_or_default();
        let url = "https://example.com/v?x=1&--exec=touch~/tmp/pwn&--netrc-cmd=evil";
        let dir = Path::new("/tmp/reelden-argv-out");
        let marker = Path::new("/tmp/reelden-argv-marker");
        let template = named(Some(&name), NAME_SUFFIX);
        let args = download_argv(dir, &template, false, false, Some(marker), "http://127.0.0.1:9", url);

        // yt-dlp is routed through the local filtering proxy.
        let proxy = args.iter().position(|a| a == "--proxy").expect("--proxy present");
        assert_eq!(args[proxy + 1].to_string_lossy(), "http://127.0.0.1:9");

        // No element is a dangerous option, in exact or `--flag=value` form.
        for arg in &args {
            let text = arg.to_string_lossy();
            for bad in DANGEROUS_FLAGS {
                assert!(
                    text != *bad && !text.starts_with(&format!("{bad}=")),
                    "argv must never contain {bad}, found {text:?}"
                );
            }
        }
        // Exactly one `--` separator, and the URL is the positional argument after it.
        let sep = args.iter().position(|a| a == "--").expect("a -- separator is present");
        assert!(args.iter().skip(sep + 1).all(|a| a != "--"), "only one -- separator");
        assert_eq!(args[sep + 1].to_string_lossy(), url, "the URL is positional, after --");
        // The chosen name reaches yt-dlp only inside the --output template value,
        // with its % escaped — never as its own argument.
        let out = args.iter().position(|a| a == "--output").expect("--output present");
        assert!(
            args[out + 1].to_string_lossy().starts_with(&name.replace('%', "%%")),
            "the name is only ever the start of the --output template"
        );
        // Config reading is disabled, so a dangerous option cannot arrive via a config.
        assert!(args.iter().any(|a| a == "--ignore-config"), "--ignore-config must be set");
    }

    #[test]
    fn browser_fallback_argv_passes_media_url_positionally() {
        // The browser-fallback media URL is likewise only ever positional after --.
        let media = "https://93.184.216.34/index.m3u8";
        let args = download_argv(Path::new("/tmp/o"), &named(None, "[browser-abcd].%(ext)s"), false, false, None, "http://127.0.0.1:9", media);
        // No ready marker / before_dl on the fallback run.
        assert!(!args.iter().any(|a| a == "--print-to-file"), "fallback run omits before_dl");
        let sep = args.iter().position(|a| a == "--").expect("a -- separator");
        assert_eq!(args[sep + 1].to_string_lossy(), media);
    }

    /// Segment-marking flags appear only when the owner enabled the feature, the
    /// category list is the fixed constant, and the file is never cut: the removing
    /// variant is never present either way.
    #[test]
    fn sponsorblock_flags_present_only_when_enabled() {
        let url = "https://example.com/v";
        let template = named(None, NAME_SUFFIX);
        let has = |args: &[OsString], flag: &str| args.iter().any(|a| a == flag);

        let off = download_argv(Path::new("/tmp/o"), &template, false, false, None, "http://127.0.0.1:9", url);
        assert!(!has(&off, "--sponsorblock-mark"), "disabled: no marking flag");
        assert!(!has(&off, "--embed-chapters"), "disabled: no embed-chapters");

        let on = download_argv(Path::new("/tmp/o"), &template, false, true, None, "http://127.0.0.1:9", url);
        assert!(has(&on, "--sponsorblock-mark"), "enabled: marking flag present");
        assert!(has(&on, "--embed-chapters"), "enabled: chapters embedded");
        let mark = on.iter().position(|a| a == "--sponsorblock-mark").unwrap();
        assert_eq!(on[mark + 1].to_string_lossy(), "sponsor,selfpromo,interaction", "fixed category list");

        for args in [&off, &on] {
            assert!(!has(args, "--sponsorblock-remove"), "segments are never cut");
        }
    }

    /// Even with marking enabled, the argv carries no dangerous option and no
    /// user-controlled text beyond the positional URL and the --output template.
    #[test]
    fn sponsorblock_adds_no_dangerous_flag() {
        let args = download_argv(Path::new("/tmp/o"), &named(None, NAME_SUFFIX), false, true, None, "http://127.0.0.1:9", "https://example.com/v");
        for arg in &args {
            let text = arg.to_string_lossy();
            for bad in DANGEROUS_FLAGS {
                assert!(text != *bad && !text.starts_with(&format!("{bad}=")), "marking must not add {bad}");
            }
        }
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
    /// keeps stdout open far longer than the probe budget. The probe must kill the
    /// group so the drain reaches EOF and return the line — never wait for the
    /// grandchild to die.
    ///
    /// The non-blocking guarantee is proven structurally rather than by a tight
    /// timing margin: the grandchild holds stdout for 300s while the probe budget is
    /// 10s. A healthy child exits in milliseconds, so the line is drained and
    /// returned well inside the budget; a probe that instead waited for the pipe's
    /// natural EOF would block on the grandchild, hit its own 10s deadline, and
    /// return `None` — failing this assertion. Because 300s ≫ 10s ≫ normal
    /// completion, returning the line at all is itself the proof, with no reliance on
    /// a sub-second wall-clock margin that a loaded CI runner can blow (the cause of
    /// the earlier flake). Collection is now a deterministic join on the drain
    /// thread, so the grandchild never decides the result by timing.
    #[test]
    #[cfg(unix)]
    fn tool_version_does_not_block_on_a_grandchild_holding_stdout() {
        let (dir, script) = version_script("grandchild", "#!/bin/sh\nsleep 300 &\necho 'yt-dlp 1.2.3'\nexit 0\n");
        let got = tool_version_within(&script, Duration::from_secs(10));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got.as_deref(), Some("yt-dlp 1.2.3"),
            "the printed line is returned once the group is killed, not withheld until the grandchild exits");
    }

    /// A grandchild that escapes the process group (via `setsid`, run through perl so
    /// the test is portable across Linux and macOS) and holds stdout open cannot be
    /// reached by the group kill, so the pipe never closes on its own. The probe must
    /// still return within its budget plus a small grace — bounded by the deadline,
    /// not by the escapee — rather than block until the escapee finally exits.
    ///
    /// The probe runs on a side thread guarded by an outer receive so that a
    /// regression to unbounded collection (a plain `join`) fails this test by timeout
    /// instead of wedging the whole test binary. Swapping the bounded `recv_timeout`
    /// back to `drain.join()` turns this red (timeout), not the other tests.
    #[test]
    #[cfg(unix)]
    fn tool_version_does_not_block_on_a_grandchild_that_escaped_the_group() {
        // perl's setsid() detaches the sleeper into its own session/group; it inherits
        // stdout, so it holds the write end open while out of reach of killpg. A
        // readiness handshake (the sleeper touches `$HOLD` only after it has detached)
        // makes the escape deterministic: the script does not print and exit — and so
        // the probe does not reach its group kill — until the writer is provably out
        // of the group, closing the race where killpg could still catch it. If perl is
        // absent the wait is bounded (~4s) and the probe still returns the line; the
        // test can only under-exercise, never wedge.
        let (dir, script) = version_script(
            "escapee",
            "#!/bin/sh\n\
             d=$(dirname \"$0\")\n\
             export HOLD=\"$d/held\"\n\
             perl -e 'use POSIX qw(setsid); setsid(); open(F,\">\",$ENV{HOLD}); print F 1; close(F); exec(\"sleep\",\"30\")' &\n\
             i=0\n\
             while [ ! -f \"$HOLD\" ]; do i=$((i+1)); [ $i -gt 200 ] && break; sleep 0.02; done\n\
             echo 'yt-dlp 1.2.3'\n\
             exit 0\n",
        );
        let probe = script.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(tool_version_within(&probe, Duration::from_secs(5)));
        });
        let outcome = rx.recv_timeout(Duration::from_secs(8));
        let _ = std::fs::remove_dir_all(&dir);
        match outcome {
            Ok(got) => assert_eq!(
                got.as_deref(),
                Some("yt-dlp 1.2.3"),
                "the printed line is returned, bounded by the deadline, despite an escaped writer holding stdout",
            ),
            Err(_) => panic!(
                "tool_version_within did not return within budget+grace for an escaped grandchild: \
                 the output collection is not bounded",
            ),
        }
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
