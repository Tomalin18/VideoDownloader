//! Managed copies of yt-dlp and ffmpeg (PRD M6): installed into
//! `<state>/tools` when the computer has none, verified against the publisher's
//! SHA-256 list, and yt-dlp kept current (sites change often).
//!
//! Downloads use the system `curl` (macOS, Windows 10+ and Linux ship it), so
//! the engine needs no TLS stack of its own.

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use crate::download::search;

const YTDLP_RELEASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
const BTBN_RELEASE: &str = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest";
const MAC_FFMPEG: &str = "https://ffmpeg.martin-riedl.de";
const UPDATE_EVERY: Duration = Duration::from_secs(24 * 3600);

pub fn dir(state: &Path) -> PathBuf {
    state.join("tools")
}

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    pub ytdlp: bool,
    pub ffmpeg: bool,
    pub deno: bool,
    /// Tool being installed or updated right now.
    pub busy: Option<String>,
    pub error: Option<String>,
}

pub struct Manager {
    dir: PathBuf,
    path: OsString,
    status: Mutex<Status>,
}

impl Manager {
    /// `path` is the full tool search path (managed folder first).
    pub fn new(state: &Path, path: OsString) -> Self {
        let manager = Self { dir: dir(state), path, status: Mutex::new(Status::default()) };
        manager.refresh();
        manager
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    fn refresh(&self) {
        let mut status = self.status.lock().unwrap();
        status.ytdlp = std::env::var_os("VIDEO_YTDLP").is_some() || search(&self.path, "yt-dlp").is_some();
        status.deno = search(&self.path, "deno").is_some();
        status.ffmpeg = search(&self.path, "ffmpeg").is_some() && search(&self.path, "ffprobe").is_some();
    }

    fn set_busy(&self, busy: Option<&str>) {
        self.status.lock().unwrap().busy = busy.map(str::to_string);
    }

    /// Installs what is missing and updates the managed yt-dlp once a day.
    /// Returns quickly when everything is current.
    pub fn maintain(&self, stopping: &AtomicBool) {
        if std::env::var_os("VIDEO_NO_TOOL_INSTALL").is_some() {
            return;
        }
        // One maintainer per process, even across engine restarts.
        static RUNNING: AtomicBool = AtomicBool::new(false);
        if RUNNING.swap(true, Ordering::SeqCst) {
            return;
        }
        self.maintain_once(stopping);
        RUNNING.store(false, Ordering::SeqCst);
    }

    fn maintain_once(&self, stopping: &AtomicBool) {
        self.refresh();
        let mut errors = Vec::new();
        let status = self.status();
        // Prefer the publisher bundle (includes EJS) over unverified pip
        // environments. Explicitly configured executables still win.
        if !self.dir.join(exe("yt-dlp")).is_file() && std::env::var_os("VIDEO_YTDLP").is_none() && !stopping.load(Ordering::SeqCst) {
            self.set_busy(Some("yt-dlp"));
            if let Err(e) = self.install_ytdlp() {
                errors.push(format!("yt-dlp: {e}"));
            }
        } else if self.dir.join(exe("yt-dlp")).is_file() && self.due("yt-dlp") && !stopping.load(Ordering::SeqCst) {
            self.set_busy(Some("yt-dlp"));
            if self.update_ytdlp() {
                self.mark("yt-dlp");
            }
        }
        if !status.ffmpeg && !stopping.load(Ordering::SeqCst) {
            self.set_busy(Some("ffmpeg"));
            if let Err(e) = self.install_ffmpeg() {
                errors.push(format!("ffmpeg: {e}"));
            }
        }
        if !stopping.load(Ordering::SeqCst) && (!status.deno || !self.dir.join(".deno-2.9.10").is_file()) {
            self.set_busy(Some("deno"));
            if let Err(e) = self.install_deno() {
                errors.push(format!("deno: {e}"));
            }
        }
        self.set_busy(None);
        self.refresh();
        self.status.lock().unwrap().error = (!errors.is_empty()).then(|| errors.join("; "));
    }

    fn due(&self, name: &str) -> bool {
        let stamp = self.dir.join(format!(".{name}-checked"));
        fs::metadata(stamp).and_then(|m| m.modified()).ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_none_or(|age| age >= UPDATE_EVERY)
    }

    fn mark(&self, name: &str) {
        let _ = fs::write(self.dir.join(format!(".{name}-checked")), b"");
    }

    fn update_ytdlp(&self) -> bool {
        let program = self.dir.join(exe("yt-dlp"));
        run(Command::new(program).args(["-U", "--no-config"]), Duration::from_secs(300))
    }

    fn install_ytdlp(&self) -> Result<(), String> {
        let asset = match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", _) => "yt-dlp_macos",
            ("windows", "aarch64") => "yt-dlp_arm64.exe",
            ("windows", "x86") => "yt-dlp_x86.exe",
            ("windows", _) => "yt-dlp.exe",
            ("linux", "aarch64") => "yt-dlp_linux_aarch64",
            ("linux", _) => "yt-dlp_linux",
            _ => return Err("unsupported_platform".into()),
        };
        let sums = fetch_text(&format!("{YTDLP_RELEASE}/SHA2-256SUMS"))?;
        let expected = checksum_for(&sums, asset).ok_or("checksum_missing")?;
        fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let partial = self.dir.join(format!("{asset}.part"));
        download(&format!("{YTDLP_RELEASE}/{asset}"), &partial)?;
        verify(&partial, &expected)?;
        make_executable(&partial)?;
        fs::rename(&partial, self.dir.join(exe("yt-dlp"))).map_err(|e| e.to_string())?;
        self.mark("yt-dlp");
        Ok(())
    }

    // Pinned upstream release digests, independent of the archive download.
    fn install_deno(&self) -> Result<(), String> {
        let (asset, digest) = match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", "aarch64") => ("deno-aarch64-apple-darwin.zip", "ca251cc3a3e5372d6e3e45fe897f618b85b810996d23397d5c07c2581e7d0b85"),
            ("windows", "aarch64") => ("deno-aarch64-pc-windows-msvc.zip", "e596785f62cff5b634258f31b09bb13dc4ed5d545e8a6daad387d48821ca009f"),
            ("linux", "aarch64") => ("deno-aarch64-unknown-linux-gnu.zip", "1bd35139f9c0834e9b79d251584109cbe645954262f6378de313dae527d98e2c"),
            ("macos", "x86_64") => ("deno-x86_64-apple-darwin.zip", "23cf3f22b41bed39eb3b417f75420125241a6813f82d2e13c582b3d7da54f26c"),
            ("windows", "x86_64") => ("deno-x86_64-pc-windows-msvc.zip", "a450f28de01bcad49005eb4a1963883e871c19a0a1f642292882e5d079f3482d"),
            ("linux", "x86_64") => ("deno-x86_64-unknown-linux-gnu.zip", "8ce63c0f2940d01c56d01c24669876398f2308ace98791f0648e882e09cb2b63"),
            _ => return Err("unsupported_platform".into()),
        };
        let work = self.dir.join(".deno-work");
        let _ = fs::remove_dir_all(&work);
        fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        let archive = work.join(asset);
        let result = (|| {
            download(&format!("https://github.com/denoland/deno/releases/download/v2.9.10/{asset}"), &archive)?;
            verify(&archive, digest)?;
            if cfg!(target_os = "linux") {
                if !run(Command::new("unzip").arg("-o").arg(&archive).arg("-d").arg(&work), Duration::from_secs(120)) {
                    return Err("extract_failed".into());
                }
            } else { extract(&archive, &work)?; }
            install_binary(&work.join(exe("deno")), &self.dir.join(exe("deno")))?;
            fs::write(self.dir.join(".deno-2.9.10"), b"").map_err(|e| e.to_string())
        })();
        let _ = fs::remove_dir_all(&work);
        result
    }

    fn install_ffmpeg(&self) -> Result<(), String> {
        fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let work = self.dir.join(".ffmpeg-work");
        let _ = fs::remove_dir_all(&work);
        fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        let result = if cfg!(target_os = "macos") { self.ffmpeg_macos(&work) } else { self.ffmpeg_btbn(&work) };
        let _ = fs::remove_dir_all(&work);
        result
    }

    /// Static macOS builds (arm64 / x86_64), one zip per program with a .sha256 file.
    fn ffmpeg_macos(&self, work: &Path) -> Result<(), String> {
        let arch = if std::env::consts::ARCH == "aarch64" { "arm64" } else { "amd64" };
        let page = fetch_text(MAC_FFMPEG)?;
        for program in ["ffmpeg", "ffprobe"] {
            let link = latest_mac_build(&page, arch, program).ok_or("build_missing")?;
            let url = format!("{MAC_FFMPEG}{link}");
            let sums = fetch_text(&format!("{url}.sha256"))?;
            let expected = sums.split_whitespace().next().filter(|h| h.len() == 64).ok_or("checksum_missing")?.to_lowercase();
            let archive = work.join(format!("{program}.zip"));
            download(&url, &archive)?;
            verify(&archive, &expected)?;
            extract(&archive, work)?;
            install_binary(&work.join(program), &self.dir.join(program))?;
        }
        Ok(())
    }

    /// Windows / Linux static builds from the FFmpeg-Builds project.
    fn ffmpeg_btbn(&self, work: &Path) -> Result<(), String> {
        let asset = match (std::env::consts::OS, std::env::consts::ARCH) {
            ("windows", "aarch64") => "ffmpeg-master-latest-winarm64-gpl.zip",
            ("windows", _) => "ffmpeg-master-latest-win64-gpl.zip",
            ("linux", "aarch64") => "ffmpeg-master-latest-linuxarm64-gpl.tar.xz",
            ("linux", _) => "ffmpeg-master-latest-linux64-gpl.tar.xz",
            _ => return Err("unsupported_platform".into()),
        };
        let sums = fetch_text(&format!("{BTBN_RELEASE}/checksums.sha256"))?;
        let expected = checksum_for(&sums, asset).ok_or("checksum_missing")?;
        let archive = work.join(asset);
        download(&format!("{BTBN_RELEASE}/{asset}"), &archive)?;
        verify(&archive, &expected)?;
        extract(&archive, work)?;
        let folder = asset.trim_end_matches(".zip").trim_end_matches(".tar.xz");
        for program in ["ffmpeg", "ffprobe"] {
            install_binary(&work.join(folder).join("bin").join(exe(program)), &self.dir.join(exe(program)))?;
        }
        Ok(())
    }
}

/// Newest release (not snapshot) link for a program, else the newest snapshot.
fn latest_mac_build(page: &str, arch: &str, program: &str) -> Option<String> {
    let prefix = format!("/download/macos/{arch}/");
    let suffix = format!("/{program}.zip");
    let links: Vec<&str> = page.split('"')
        .filter(|part| part.starts_with(&prefix) && part.ends_with(&suffix))
        .collect();
    let build = |link: &&str| link[prefix.len()..link.len() - suffix.len()].to_string();
    let release = links.iter().filter(|link| !build(link).contains("_N-")).max_by_key(|link| build(link));
    release.or_else(|| links.iter().max_by_key(|link| build(link))).map(|link| link.to_string())
}

fn checksum_for(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        (name == asset && hash.len() == 64).then(|| hash.to_lowercase())
    })
}

/// Only invoked by the explicit desktop menu action. Never fetch models
/// from the upload API or during engine startup.
pub fn meeting_models(state: &Path) -> Result<(), &'static str> {
    let tools = crate::download::Tools::detect(None, Some(state));
    for name in ["whisper-cli", "ffmpeg"] {
        crate::download::search(&tools.path, name).ok_or("tray.tools_missing")?;
    }
    let model = state.join("ggml-small.bin");
    if !model.is_file() && std::env::var_os("VIDEO_WHISPER_MODEL").is_none() {
        let part = state.join("ggml-small.bin.part");
        download("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin", &part)
            .and_then(|_| verify(&part, "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b"))
            .and_then(|_| fs::rename(&part, &model).map_err(|e| e.to_string()))
            .map_err(|_| "tray.model_failed")?;
    }
    crate::download::search(&tools.path, "codex").ok_or("tray.codex_missing")?;
    Ok(())
}

fn curl() -> Command {
    let mut command = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    command.args(["--fail", "--silent", "--show-error", "--location", "--proto", "=https", "--retry", "2",
        "--connect-timeout", "20", "--max-time", "900"]);
    command
}

fn fetch_text(url: &str) -> Result<String, String> {
    let output = curl().arg(url).stdin(Stdio::null()).output().map_err(|_| "curl_missing")?;
    if !output.status.success() {
        return Err(format!("download_failed: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    String::from_utf8(output.stdout).map_err(|_| "download_failed".into())
}

fn download(url: &str, target: &Path) -> Result<(), String> {
    let ok = run(curl().arg("--output").arg(target).arg(url), Duration::from_secs(900));
    if ok { Ok(()) } else { Err("download_failed".into()) }
}

fn verify(path: &Path, expected: &str) -> Result<(), String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher).map_err(|e| e.to_string())?;
    if hex::encode(hasher.finalize()) == expected {
        Ok(())
    } else {
        let _ = fs::remove_file(path);
        Err("checksum_mismatch".into())
    }
}

fn extract(archive: &Path, into: &Path) -> Result<(), String> {
    // bsdtar on macOS and Windows reads zip as well as tar.xz.
    let ok = run(Command::new("tar").arg("-xf").arg(archive).arg("-C").arg(into), Duration::from_secs(300));
    if ok { Ok(()) } else { Err("extract_failed".into()) }
}

fn install_binary(source: &Path, target: &Path) -> Result<(), String> {
    if !source.is_file() {
        return Err("archive_layout".into());
    }
    let partial = target.with_extension("part");
    fs::copy(source, &partial).map_err(|e| e.to_string())?;
    make_executable(&partial)?;
    fs::rename(&partial, target).map_err(|e| e.to_string())
}

fn make_executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    let _ = path;
    Ok(())
}

fn run(command: &mut Command, limit: Duration) -> bool {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else { return false };
    let deadline = std::time::Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(200)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_checksums_and_builds() {
        let sums = "aa  other\n".to_string() + &"b".repeat(64) + "  yt-dlp_macos\n";
        assert_eq!(checksum_for(&sums, "yt-dlp_macos"), Some("b".repeat(64)));
        assert_eq!(checksum_for(&sums, "yt-dlp"), None);
        let page = r#"<a href="/download/macos/arm64/1797_N-1/ffmpeg.zip"></a><a href="/download/macos/arm64/1795_9.1/ffmpeg.zip">
            <a href="/download/macos/amd64/1799_9.2/ffmpeg.zip"><a href="/download/macos/arm64/1795_9.1/ffprobe.zip">"#;
        assert_eq!(latest_mac_build(page, "arm64", "ffmpeg").as_deref(), Some("/download/macos/arm64/1795_9.1/ffmpeg.zip"));
        assert_eq!(latest_mac_build(page, "arm64", "ffplay"), None);
    }
}
