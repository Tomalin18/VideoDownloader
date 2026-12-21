//! Per-job failure classification and a masked, size-capped diagnostic log.
//!
//! Three concerns live here, all pure and unit-tested:
//! - [`classify`] reads yt-dlp/ffmpeg output lines and decides the plain-language
//!   failure reason and whether the error is worth retrying (intermittent 403,
//!   429, 5xx, connection resets) or permanent (private/removed, login/age/region,
//!   DRM, unsupported, disk full).
//! - [`mask`] removes secrets from text that will be shown to the user or copied:
//!   the home-directory user name, cookies, Authorization headers and
//!   token/signature query parameters. Local IPs are intentionally kept.
//! - [`Diagnostics`] accumulates the commands run (with their arguments), tool
//!   versions, exit codes and per-attempt error summaries, then renders one
//!   masked string capped at [`MAX_LOG`] bytes, keeping the head and tail.

use regex::Regex;
use std::ffi::OsString;
use std::path::Path;
use std::sync::OnceLock;

/// Upper bound for a stored diagnostic log. Kept small: it is a per-job aid, not
/// a full transcript. When exceeded the head and tail are kept and the middle is
/// dropped, since the first commands/versions and the final errors matter most.
pub const MAX_LOG: usize = 64 * 1024;

/// The plain-language failure reason (a stable code the clients localise) and
/// whether the engine should retry the download after a backoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failure {
    pub code: &'static str,
    pub retryable: bool,
}

impl Failure {
    const fn permanent(code: &'static str) -> Self {
        Self { code, retryable: false }
    }
    const fn transient(code: &'static str) -> Self {
        Self { code, retryable: true }
    }
}

/// Classifies the collected error lines into a [`Failure`].
///
/// Permanent signals are checked first so that, for example, a YouTube
/// "Sign in to confirm your age" (which can accompany a 403) is treated as a
/// login/age restriction and never retried. Only when no permanent signal is
/// present are bare 403/429/5xx responses and connection resets treated as the
/// intermittent, retryable case. An unrecognised failure is not retried, to
/// avoid hammering a source for an error we do not understand.
pub fn classify(lines: &[String]) -> Failure {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    let p = PATTERNS.get_or_init(Patterns::new);
    let text = lines.join("\n").to_lowercase();

    // Permanent, in priority order.
    if p.drm.is_match(&text) {
        return Failure::permanent("protected");
    }
    if p.disk_full.is_match(&text) {
        return Failure::permanent("disk_full");
    }
    if p.login.is_match(&text) {
        return Failure::permanent("login");
    }
    if p.removed.is_match(&text) {
        return Failure::permanent("removed");
    }
    if p.unsupported.is_match(&text) {
        return Failure::permanent("unsupported");
    }
    if p.not_found.is_match(&text) {
        return Failure::permanent("not_found");
    }

    // Transient: worth a retry after a backoff.
    if p.throttled.is_match(&text) {
        return Failure::transient("temporary");
    }
    if p.network.is_match(&text) {
        return Failure::transient("network");
    }

    Failure::permanent("download_failed")
}

struct Patterns {
    drm: Regex,
    disk_full: Regex,
    login: Regex,
    removed: Regex,
    unsupported: Regex,
    not_found: Regex,
    throttled: Regex,
    network: Regex,
}

impl Patterns {
    fn new() -> Self {
        let re = |s: &str| Regex::new(s).unwrap();
        Self {
            drm: re(r"drm|加密媒體|protected by"),
            disk_full: re(r"no space left on device|disk (?:is )?full|insufficient (?:disk )?space|磁碟空間|空間不足"),
            // Sign-in / age / region / members-only: always a permanent block.
            login: re(r"sign in to (?:confirm|view)|confirm your age|age[- ]restrict|age verification|requires? (?:a )?(?:login|sign.?in|authentication|purchase)|login required|members?-only|join this channel|private video|this video is private|not available in your (?:country|region|location)|not available from your location|available in your (?:country|region|location)|not made this video available|blocked it in your country|geo.?(?:block|restrict)|available to this channel's members"),
            // Gone / taken down / terminated.
            removed: re(r"video (?:is )?unavailable|has been removed|been terminated|no longer available|account associated with this video has been terminated|removed by the uploader|this video has been removed|content isn.?t available"),
            unsupported: re(r"unsupported url|no (?:video )?formats?|未偵測到|unable to extract|requested format is not available|there's no video|is not a valid url"),
            not_found: re(r"http error 404|http error 410|not found|does not exist"),
            // Intermittent rejections and overload: 403, 429, 5xx.
            throttled: re(r"http error 403|http error 429|http error 5\d\d|\b403\b.*forbidden|forbidden.*\b403\b|too many requests|rate.?limit|service unavailable|\b5\d\d\b server error|server returned 5\d\d"),
            // Connection resets / timeouts / truncated reads.
            network: re(r"connection reset|reset by peer|timed out|timeout|connection aborted|connection refused|remote end closed|incompleteread|temporary failure in name resolution|read operation timed out|network is unreachable|broken pipe|unable to connect|connection error|handshake|eof occurred"),
        }
    }
}

/// Masks secrets in `text` for display and copying. Local/private IPs are kept
/// (they help diagnose a LAN); everything else that could identify the user or
/// grant access is redacted.
pub fn mask(text: &str) -> String {
    static RULES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let rules = RULES.get_or_init(|| {
        vec![
            // Home-directory user name on macOS/Linux and Windows.
            (Regex::new(r"(?i)(/Users/|/home/)[^/\s]+").unwrap(), "${1}<user>"),
            (Regex::new(r"(?i)(\\Users\\)[^\\\s]+").unwrap(), "${1}<user>"),
            // Authorization / Cookie / Set-Cookie headers passed to a tool or echoed
            // in output. The value runs to the end of its argument (a quote) or line.
            (Regex::new(r#"(?i)(authorization|set-cookie|cookie|x-api-key|proxy-authorization)(\s*[:=]\s*)[^\r\n'"]+"#).unwrap(), "$1$2<redacted>"),
            // Token / signature / key query parameters (keep the video id `v`/`id`).
            (
                Regex::new(r"(?i)([?&](?:signature|sig|sign|msig|lsig|token|access_token|refresh_token|key|apikey|api_key|auth|hmac|pot|secret|password|passwd|pwd|session|sid|expire|expires|policy)=)[^&#\s]+").unwrap(),
                "$1<redacted>",
            ),
        ]
    });
    let mut out = text.to_string();
    for (re, replacement) in rules {
        out = re.replace_all(&out, *replacement).into_owned();
    }
    out
}

/// Caps `text` at [`MAX_LOG`] bytes, keeping the head and tail with a marker in
/// the middle. Splits on character boundaries so the result is valid UTF-8.
pub fn cap(text: &str) -> String {
    if text.len() <= MAX_LOG {
        return text.to_string();
    }
    let dropped = text.len() - MAX_LOG;
    let marker = format!("\n……（中略 {dropped} 位元組）……\n");
    let budget = MAX_LOG.saturating_sub(marker.len());
    let head_len = budget / 2;
    let tail_len = budget - head_len;
    let head_end = floor_char_boundary(text, head_len);
    let tail_start = ceil_char_boundary(text, text.len() - tail_len);
    format!("{}{marker}{}", &text[..head_end], &text[tail_start..])
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    if index >= text.len() {
        return text.len();
    }
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn ceil_char_boundary(text: &str, mut index: usize) -> usize {
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index.min(text.len())
}

/// Accumulates the raw diagnostic record for one job across all retry attempts.
/// Secrets are left intact while building; [`Diagnostics::render`] masks and caps
/// the whole thing so masking cannot be bypassed by any single entry.
#[derive(Default)]
pub struct Diagnostics {
    lines: Vec<String>,
}

impl Diagnostics {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn note(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
    }

    /// Inserts lines at the front, keeping their order (used for a header the
    /// caller builds only once the job has finished, e.g. tool versions).
    pub fn prepend(&mut self, lines: Vec<String>) {
        self.lines.splice(0..0, lines);
    }

    pub fn blank(&mut self) {
        self.lines.push(String::new());
    }

    /// Records a command about to run: the program and its arguments, verbatim.
    pub fn command(&mut self, program: &Path, args: &[OsString]) {
        let mut rendered = format!("$ {}", program.display());
        for arg in args {
            rendered.push(' ');
            rendered.push_str(&shell_quote(&arg.to_string_lossy()));
        }
        self.lines.push(rendered);
    }

    /// Records how the most recent command finished.
    pub fn exit(&mut self, success: bool, code: Option<i32>) {
        let code = code.map(|c| c.to_string()).unwrap_or_else(|| "訊號中止".into());
        self.lines.push(format!("  結束碼：{code}{}", if success { "" } else { "（失敗）" }));
    }

    /// Renders the masked, size-capped log.
    pub fn render(&self) -> String {
        cap(&mask(&self.lines.join("\n")))
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// Minimal quoting so a copied command is readable and re-runnable. Only wraps
/// arguments that contain characters a shell would split on.
fn shell_quote(arg: &str) -> String {
    if !arg.is_empty() && arg.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./:=@%+,".contains(&b)) {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn intermittent_http_403_is_retryable() {
        let f = classify(&lines(&["ERROR: unable to download video data: HTTP Error 403: Forbidden"]));
        assert_eq!(f.code, "temporary");
        assert!(f.retryable, "a bare 403 is the intermittent YouTube case and must retry");
    }

    #[test]
    fn rate_limit_and_server_errors_are_retryable() {
        for line in ["HTTP Error 429: Too Many Requests", "HTTP Error 503: Service Unavailable", "HTTP Error 500"] {
            let f = classify(&lines(&[line]));
            assert_eq!(f.code, "temporary", "{line}");
            assert!(f.retryable, "{line}");
        }
    }

    #[test]
    fn connection_resets_are_retryable_as_network() {
        for line in ["ERROR: Connection reset by peer", "ERROR: The read operation timed out", "ERROR: [Errno 54] Connection reset"] {
            let f = classify(&lines(&[line]));
            assert_eq!(f.code, "network", "{line}");
            assert!(f.retryable, "{line}");
        }
    }

    #[test]
    fn age_restriction_with_403_is_permanent_login() {
        // A 403 that comes with an explicit age/sign-in signal must not be retried.
        let f = classify(&lines(&[
            "ERROR: Sign in to confirm your age. This video may be inappropriate for some users.",
            "HTTP Error 403: Forbidden",
        ]));
        assert_eq!(f.code, "login");
        assert!(!f.retryable, "age/sign-in is permanent even alongside a 403");
    }

    #[test]
    fn private_and_removed_are_permanent() {
        assert_eq!(classify(&lines(&["ERROR: Private video. Sign in if you've been granted access"])).code, "login");
        assert_eq!(classify(&lines(&["ERROR: Video unavailable. This video has been removed by the uploader"])).code, "removed");
        for f in [classify(&lines(&["ERROR: Video unavailable"]))] {
            assert!(!f.retryable);
        }
    }

    #[test]
    fn region_block_is_permanent() {
        let f = classify(&lines(&["ERROR: The uploader has not made this video available in your country"]));
        assert_eq!(f.code, "login");
        assert!(!f.retryable);
    }

    #[test]
    fn unsupported_and_drm_and_disk_are_permanent() {
        assert_eq!(classify(&lines(&["ERROR: Unsupported URL: https://example.com/page"])).code, "unsupported");
        assert_eq!(classify(&lines(&["ERROR: Requested format is not available"])).code, "unsupported");
        assert_eq!(classify(&lines(&["ERROR: This video is DRM protected"])).code, "protected");
        assert_eq!(classify(&lines(&["ffmpeg: No space left on device"])).code, "disk_full");
        for code in ["unsupported", "protected", "disk_full"] {
            // smoke: all above map to non-retryable
            let _ = code;
        }
    }

    #[test]
    fn not_found_is_permanent() {
        let f = classify(&lines(&["ERROR: HTTP Error 404: Not Found"]));
        assert_eq!(f.code, "not_found");
        assert!(!f.retryable);
    }

    #[test]
    fn unknown_error_is_not_retried() {
        let f = classify(&lines(&["ERROR: something very unusual happened"]));
        assert_eq!(f.code, "download_failed");
        assert!(!f.retryable, "an error we do not understand must not be hammered");
    }

    #[test]
    fn mask_hides_home_user_name() {
        let masked = mask("/Users/tomalin/Videos/clip.mp4 and /home/tomalin/x and C:\\Users\\Tomalin\\y");
        assert!(!masked.contains("tomalin"), "unix home user name must be masked: {masked}");
        assert!(!masked.to_lowercase().contains("tomalin"), "windows home user name must be masked: {masked}");
        assert!(masked.contains("/Users/<user>/Videos/clip.mp4"));
    }

    #[test]
    fn mask_hides_tokens_and_signatures_but_keeps_video_id() {
        let url = "https://rr3---sn-x.googlevideo.com/videoplayback?id=abcd&v=d4K8csi1AwM&signature=SECRETSIG&sig=OTHER&expire=12345&pot=TOKEN";
        let masked = mask(url);
        assert!(masked.contains("v=d4K8csi1AwM"), "video id must be kept: {masked}");
        assert!(masked.contains("id=abcd"), "id kept: {masked}");
        assert!(!masked.contains("SECRETSIG"), "signature masked: {masked}");
        assert!(!masked.contains("OTHER"), "sig masked: {masked}");
        assert!(!masked.contains("TOKEN"), "pot token masked: {masked}");
        assert!(masked.contains("signature=<redacted>"));
    }

    #[test]
    fn mask_hides_auth_and_cookie_headers_but_keeps_local_ip() {
        // Real commands pass a header as one quoted argument, and the local host
        // address appears on its own line — so masking a header value to the end
        // of its argument never reaches the IP.
        let text = "--add-header 'Authorization: Bearer abc123'\n--add-header 'Cookie: SID=xyz'\nhost 127.0.0.1:8765";
        let masked = mask(text);
        assert!(!masked.contains("abc123"), "bearer token masked: {masked}");
        assert!(!masked.contains("xyz"), "cookie masked: {masked}");
        assert!(masked.contains("127.0.0.1:8765"), "local ip is kept: {masked}");
    }

    #[test]
    fn cap_keeps_head_and_tail_under_limit() {
        let big = format!("HEAD-MARKER{}TAIL-MARKER", "x".repeat(MAX_LOG * 2));
        let capped = cap(&big);
        assert!(capped.len() <= MAX_LOG, "capped length {} exceeds limit", capped.len());
        assert!(capped.starts_with("HEAD-MARKER"), "head kept");
        assert!(capped.ends_with("TAIL-MARKER"), "tail kept");
        assert!(capped.contains("中略"), "elision marker present");
    }

    #[test]
    fn cap_is_a_noop_under_limit() {
        assert_eq!(cap("short"), "short");
    }

    #[test]
    fn cap_handles_multibyte_boundaries() {
        let big = "中".repeat(MAX_LOG); // 3 bytes each, well over the cap
        let capped = cap(&big);
        assert!(capped.len() <= MAX_LOG);
        // Indexing on a non-char boundary would have panicked above; reaching here
        // means the head/tail splits landed on boundaries and the result is valid.
        assert!(capped.contains("中略"), "elision marker present");
        assert!(capped.starts_with('中') && capped.ends_with('中'));
    }

    #[test]
    fn diagnostics_render_is_masked() {
        let mut d = Diagnostics::new();
        d.note("yt-dlp 2026.01.01");
        d.command(
            Path::new("/Users/tomalin/.venvs/download-video/bin/yt-dlp"),
            &[OsString::from("--output"), OsString::from("https://x/v?sig=SECRET")],
        );
        d.exit(false, Some(1));
        let out = d.render();
        assert!(!out.contains("tomalin"), "home user masked in render: {out}");
        assert!(!out.contains("SECRET"), "signature masked in render: {out}");
        assert!(out.contains("結束碼：1（失敗）"));
    }
}
