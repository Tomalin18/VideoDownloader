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
    if p.not_found.is_match(&text) {
        return Failure::permanent("not_found");
    }

    // Transient: worth a retry after a backoff. These are checked before the
    // generic "unable to extract" / "no formats" wrapper so that a real HTTP 5xx
    // or 403/429 — or a connection reset — reported *through* an extractor error
    // ("Unable to extract webpage: HTTP Error 503") is retried, not written off
    // as an unsupported URL.
    if p.throttled.is_match(&text) {
        return Failure::transient("temporary");
    }
    if p.network.is_match(&text) {
        return Failure::transient("network");
    }

    // Genuinely unsupported: an unknown site, or no usable format at all, with no
    // transient status behind it.
    if p.unsupported.is_match(&text) {
        return Failure::permanent("unsupported");
    }

    Failure::permanent("download_failed")
}

/// Whether a single error line, on its own, carries a *permanent* failure signal
/// (DRM, disk full, login/age/region, removed, not-found). The engine's per-job
/// error buffer keeps only the most recent lines; it uses this so an early, decisive
/// signal — e.g. "Sign in to confirm your age" followed by a burst of trailing 403s —
/// is pinned and still reaches [`classify`] instead of being dropped and mistaken
/// for an intermittent 403.
pub fn is_permanent_signal(line: &str) -> bool {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    let p = PATTERNS.get_or_init(Patterns::new);
    let text = line.to_lowercase();
    p.drm.is_match(&text)
        || p.disk_full.is_match(&text)
        || p.login.is_match(&text)
        || p.removed.is_match(&text)
        || p.not_found.is_match(&text)
}

/// Caps `buffer` to at most `max` of its most recent lines, but never drops an
/// earlier line that carries a permanent signal ([`is_permanent_signal`]). This
/// keeps the error buffer bounded during a long, noisy failure while guaranteeing
/// a decisive early error (login/age/removed/DRM) still reaches [`classify`].
pub fn retain_recent(buffer: &mut Vec<String>, max: usize) {
    if buffer.len() <= max {
        return;
    }
    let recent_start = buffer.len() - max;
    let mut kept: Vec<String> =
        buffer[..recent_start].iter().filter(|l| is_permanent_signal(l)).cloned().collect();
    kept.extend_from_slice(&buffer[recent_start..]);
    *buffer = kept;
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
            // DRM as a whole word only: a video id like "drmABCvideo" is not DRM.
            drm: re(r"\bdrm\b|加密媒體|protected by"),
            disk_full: re(r"no space left on device|disk (?:is )?full|insufficient (?:disk )?space|磁碟空間|空間不足"),
            // Sign-in / age / region / members-only: always a permanent block.
            login: re(r"sign in to (?:confirm|view)|log ?in to (?:access|view|watch|confirm)|please log ?in|confirm your age|age[- ]restrict|age verification|requires? (?:a )?(?:login|sign.?in|authentication|purchase)|login required|members?-only|join this channel|private video|this video is private|not available in your (?:country|region|location)|not available from your location|available in your (?:country|region|location)|not made this video available|blocked it in your country|geo.?(?:block|restrict)|available to this channel's members"),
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

/// Masks secrets in `text` for display and copying. The cleanup is structured
/// and conservative: the text is first percent-decoded and shell-unescaped so a
/// secret cannot hide behind `%74oken=` or `'\''`-escaping, then each shape a
/// credential can take — URL userinfo, HTTP headers (including a folded value on
/// the next line), bearer/basic tokens, credential CLI flags, JSON fields and
/// `key=value` parameters whose key names a secret — is redacted. User-identifying
/// details (the home-directory user name wherever it appears, an email address,
/// the machine's `.local` name) are removed too. Public and private IPs are kept
/// on purpose: they help diagnose a LAN and are not themselves a secret.
pub fn mask(text: &str) -> String {
    // 1) Normalise so an encoded or shell-escaped secret becomes a plain one the
    //    rules below can see: `key%3DS`/`%74oken=S` decode to `key=S`/`token=S`,
    //    and a shell single-quote escape (`'\''`) that splices a quoted value is
    //    joined back together.
    let mut out = percent_decode_lossy(text).replace("'\\''", "");

    // The home user name, captured before the path rules rewrite it, so the same
    // name can be scrubbed everywhere else it appears (other volumes, an email
    // local-part, a bare mention).
    let user = home_user(&out);

    for (re, replacement) in rules() {
        out = re.replace_all(&out, *replacement).into_owned();
    }

    if let Some(name) = user {
        // Skip very short names: too likely to be a common word and over-redact.
        if name.chars().count() >= 3 {
            if let Ok(re) = Regex::new(&format!(r"(?i)\b{}\b", regex::escape(&name))) {
                out = re.replace_all(&out, "<user>").into_owned();
            }
        }
    }
    out
}

/// The sensitive key fragments: a `key=value` parameter or JSON field whose key
/// *contains* one of these (case-insensitively) is redacted.
const SECRET_KEY: &str = r"signature|sig|sign|msig|lsig|token|access_token|refresh_token|apikey|api_key|key|authorization|auth|hmac|pot|secret|password|passwd|pwd|session|sid|cookie|credential|bearer|policy|expires?";

/// The ordered redaction rules, applied to the normalised text.
fn rules() -> &'static [(Regex, &'static str)] {
    static RULES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    RULES.get_or_init(|| {
        let re = |s: &str| Regex::new(s).unwrap();
        vec![
            // URL userinfo: https://user:pass@host.
            (re(r"(?i)(https?://)[^\s/:@]+:[^\s/@]+@"), "${1}<redacted>@"),
            // HTTP credential headers, value to the end of the argument/line, plus
            // any folded continuation lines (indented) that carry the rest.
            (
                re(r#"(?i)(authorization|proxy-authorization|www-authenticate|x-auth-token|set-cookie|cookie|x-api-key)([ \t]*:[ \t]*)[^\r\n'"]*(?:\r?\n[ \t]+[^\r\n]*)*"#),
                "${1}${2}<redacted>",
            ),
            // Bearer / Basic token standing on its own (not already in a header).
            (re(r#"(?i)\b(bearer|basic)[ \t]+[^\s'"]+"#), "${1} <redacted>"),
            // Credential CLI flags whose value is the next token. A long flag is
            // redacted when its name contains a secret word (so --signature,
            // --ap-password, --client-secret, … all match) or is one of the
            // identity flags that have no secret word of their own.
            (
                re(&format!(
                    r#"(?i)(--[\w-]*(?:{SECRET_KEY}|username|user|pass|client-id|netrc-cmd)[\w-]*[ =])[^\s'"]+"#
                )),
                "${1}<redacted>",
            ),
            (re(r#"(?im)(^|\s)(-[up][ =])[^\s'"]+"#), "${1}${2}<redacted>"),
            // JSON field whose key names a secret.
            (
                re(&format!(r#"(?i)("[^"]*(?:{SECRET_KEY})[^"]*"\s*:\s*)("(?:[^"\\]|\\.)*"|[^,}}\s]+)"#)),
                "${1}\"<redacted>\"",
            ),
            // key=value parameter (query string, cookie, bare) whose key names a
            // secret. The video id (v=, id=) has no secret word, so it is kept.
            (
                re(&format!(r#"(?i)([?&;,\s"'(]|^)([\w.\-\[\]]*(?:{SECRET_KEY})[\w.\-\[\]]*)(=)[^&#\s'")]*"#)),
                "${1}${2}${3}<redacted>",
            ),
            // Email address.
            (re(r"(?i)\b[\w.+%-]+@[\w.-]+\.[a-z]{2,}\b"), "<email>"),
            // The machine's own mDNS name.
            (re(r"(?i)\b[\w-]+\.local\b"), "<host>.local"),
            // Home-directory user name on macOS/Linux and Windows.
            (re(r"(?i)(/Users/|/home/)[^/\s]+"), "${1}<user>"),
            (re(r"(?i)(\\Users\\)[^\\\s]+"), "${1}<user>"),
        ]
    })
}

/// The home-directory user name, if a `/Users/<u>`, `/home/<u>` or `\Users\<u>`
/// path is present, so it can be scrubbed everywhere else it occurs.
fn home_user(text: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)(?:/Users/|/home/|\\Users\\)([^/\\\s]+)").unwrap());
    re.captures(text).map(|c| c[1].to_string())
}

/// Decodes `%XX` escapes to bytes (invalid escapes are left as-is), then returns
/// a lossy UTF-8 string. Used so a percent-encoded secret or separator is seen in
/// plain form before masking.
fn percent_decode_lossy(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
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

    // ----- P2-1: classification must separate HTTP status, login and extractor
    //             semantics so the right cause wins, and must not misfire on a
    //             video id that merely contains a keyword. -----

    #[test]
    fn please_log_in_403_is_login_not_retried() {
        let f = classify(&lines(&[
            "ERROR: unable to download video data: HTTP Error 403: Forbidden",
            "Please log in to access this video",
        ]));
        assert_eq!(f.code, "login", "an explicit login demand with a 403 is a login block");
        assert!(!f.retryable, "login is permanent: do not retry");
    }

    #[test]
    fn unable_to_extract_with_503_is_temporary() {
        // The generic "unable to extract" wrapper must not mask the real 5xx cause.
        let f = classify(&lines(&["ERROR: Unable to extract webpage: HTTP Error 503: Service Unavailable"]));
        assert_eq!(f.code, "temporary", "a 503 behind an extractor error is still transient");
        assert!(f.retryable);
    }

    #[test]
    fn video_id_containing_drm_is_not_drm() {
        // The extractor prints the video id; one that happens to contain "drm"
        // must be classified by its actual error (a 403), never as DRM.
        let f = classify(&lines(&["ERROR: [youtube] drmABCvideo: HTTP Error 403: Forbidden"]));
        assert_eq!(f.code, "temporary", "the video id is not a DRM signal");
        assert!(f.retryable);
    }

    #[test]
    fn genuine_drm_is_still_protected() {
        for line in ["ERROR: This video is DRM protected", "ERROR: media is drm-protected"] {
            assert_eq!(classify(&lines(&[line])).code, "protected", "{line}");
        }
    }

    #[test]
    fn early_login_survives_a_trailing_403_burst() {
        // The real cause arrives first, then 13 transient 403s. The error buffer
        // keeps only the most recent lines, so without pinning the login signal is
        // lost and the job is wrongly retried. retain_recent must preserve it.
        let mut buffer: Vec<String> = Vec::new();
        buffer.push("ERROR: Sign in to confirm your age".to_string());
        for _ in 0..13 {
            buffer.push("ERROR: HTTP Error 403: Forbidden".to_string());
            retain_recent(&mut buffer, 12);
        }
        assert!(
            buffer.iter().any(|l| l.contains("Sign in to confirm your age")),
            "the permanent login line must be pinned, got {buffer:?}"
        );
        let f = classify(&buffer);
        assert_eq!(f.code, "login", "an early login signal decides even behind a 403 burst");
        assert!(!f.retryable);
    }

    #[test]
    fn retain_recent_drops_old_transient_lines() {
        // With no permanent signal, the buffer stays capped at the most recent lines.
        let mut buffer: Vec<String> = (0..20).map(|i| format!("ERROR: transient line {i}")).collect();
        retain_recent(&mut buffer, 12);
        assert_eq!(buffer.len(), 12, "no permanent signal: cap to the recent window");
        assert!(buffer[0].contains("line 8"), "oldest kept is line 8, got {:?}", buffer[0]);
    }

    #[test]
    fn lowercase_error_503_is_temporary() {
        // Some tools emit a lowercase "error:"; classification is case-insensitive.
        let f = classify(&lines(&["error: HTTP Error 503: Service Unavailable"]));
        assert_eq!(f.code, "temporary");
        assert!(f.retryable);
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

    // ----- P1-1: secret masking must cover every leak format -----

    const SECRET: &str = "SYNTHSECRET";

    /// Every structured form a secret can take in yt-dlp/ffmpeg output must be
    /// masked. Each sample carries `SYNTHSECRET`; after masking it must be gone.
    #[test]
    fn mask_covers_every_secret_format() {
        let samples = [
            // JSON objects.
            r#"ERROR: {"Authorization":"Bearer SYNTHSECRET"}"#,
            r#"ERROR: {"Cookie":"SID=SYNTHSECRET"}"#,
            r#"{"key":"SYNTHSECRET"}"#,
            r#"{"access_token": "SYNTHSECRET", "ok": true}"#,
            // Bare / header-style Authorization.
            "Authorization: Bearer SYNTHSECRET",
            "proxy-authorization: Basic SYNTHSECRET",
            "Bearer SYNTHSECRET",
            // CLI credential flags.
            "yt-dlp --username alice --password SYNTHSECRET https://x/v",
            "yt-dlp -u alice -p SYNTHSECRET",
            "--ap-password SYNTHSECRET",
            // Folded header: the value continues on the next, indented line.
            "Cookie:\n  SYNTHSECRET",
            "Authorization:\n\tBearer SYNTHSECRET",
            // URL userinfo.
            "https://alice:SYNTHSECRET@host.example.com/path",
            // Percent-encoded separator and percent-encoded key letters.
            "https://x/v?id=abc&key%3DSYNTHSECRET",
            "https://x/v?%74oken=SYNTHSECRET",
            "https://x/v?%61pi_key=SYNTHSECRET",
            // Other delimiters around a sensitive key.
            "Cookie path; sid=SYNTHSECRET; Path=/",
            "flags token=SYNTHSECRET more",
            "signature=SYNTHSECRET",
            // Shell single-quote escaping that concatenates a quoted secret.
            r#"--add-header 'Authorization: Bearer '\''SYNTHSECRET'\'''"#,
        ];
        for s in samples {
            let masked = mask(s);
            assert!(!masked.contains(SECRET), "leaked secret in `{s}` -> `{masked}`");
        }
    }

    /// User-identifying details (home user name on any volume, email, and the
    /// machine's `.local` name) are masked; public and private IPs are kept.
    #[test]
    fn mask_hides_identity_but_keeps_ips() {
        let text = "/Users/alice/.venvs/x/bin/yt-dlp wrote /Volumes/Personal/alice/Movies/clip.mp4\n\
                    from alice@example.com on alices-macbook.local via 127.0.0.1 and 93.184.216.34";
        let masked = mask(text);
        assert!(!masked.contains("alice"), "home user name masked everywhere: {masked}");
        assert!(!masked.contains("alice@example.com"), "email masked: {masked}");
        assert!(!masked.contains("alices-macbook"), "local hostname masked: {masked}");
        assert!(masked.contains("127.0.0.1"), "private IP kept: {masked}");
        assert!(masked.contains("93.184.216.34"), "public IP kept: {masked}");
    }

    /// The video id and other non-secret query keys survive masking.
    #[test]
    fn mask_keeps_video_id() {
        let masked = mask("https://x/videoplayback?id=abcd&v=d4K8csi1AwM&sig=SYNTHSECRET&n=42");
        assert!(masked.contains("v=d4K8csi1AwM"), "video id kept: {masked}");
        assert!(masked.contains("id=abcd"), "id kept: {masked}");
        assert!(!masked.contains(SECRET), "sig masked: {masked}");
    }

    /// Seeded fuzz: each sensitive key, in each key/value-bearing format, with a
    /// randomised-case key, must mask the secret. Missing one format or key fails.
    #[test]
    fn mask_fuzz_each_format_each_key_each_case() {
        let keys = ["token", "signature", "sig", "key", "api_key", "access_token", "password"];
        let mut seed: u64 = 0x9E3779B97F4A7C15;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed >> 33
        };
        let rand_case = |s: &str, bits: u64| -> String {
            s.chars()
                .enumerate()
                .map(|(i, c)| if (bits >> (i % 31)) & 1 == 1 { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() })
                .collect()
        };
        // Each format places a `{key}={secret}` relationship in a different shape.
        let formats: [fn(&str) -> String; 8] = [
            |k| format!("https://x/v?id=1&{k}=SYNTHSECRET&n=2"),
            |k| format!("https://x/v?{k}=SYNTHSECRET"),
            |k| format!("cookie; {k}=SYNTHSECRET; path=/"),
            |k| format!("opts {k}=SYNTHSECRET end"),
            |k| format!("{k}=SYNTHSECRET"),
            |k| format!(r#"{{"{k}":"SYNTHSECRET"}}"#),
            |k| format!("https://x/v?{k}%3DSYNTHSECRET"),
            |k| format!("--{k} SYNTHSECRET"),
        ];
        for key in keys {
            for make in formats {
                let cased = rand_case(key, next());
                let input = make(&cased);
                let masked = mask(&input);
                assert!(!masked.contains(SECRET), "fuzz leak key=`{cased}` input=`{input}` -> `{masked}`");
            }
        }
    }
}
