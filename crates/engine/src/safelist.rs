//! Allow-list that turns a diagnostic line into a *canonical, secret-free* message.
//!
//! The diagnostic log is privacy-first and works by **allow-list, not block-list**. But
//! matching a known shape is not enough: a recognised line still has variable slots — an
//! extractor name, a video id, a host, an HTTP reason phrase — and a fake credential can
//! sit in any of them (`ERROR: [<secret>] HTTP Error 403: Forbidden`). So this module
//! does **not** store the original text. `safe_line` recognises the *category* of a line
//! and returns a [`SafeMessage`] built only from fixed strings plus a validated numeric
//! HTTP code. Every variable slot — extractor, id, host, reason text — is discarded. The
//! only way to obtain a `SafeMessage` is this module, so a value that reaches the database
//! as one cannot carry a secret from a slot.
//!
//! Classification/retry do **not** use these canonical messages — they run on the raw
//! error text in memory (never stored); see the collector in `lib.rs`. This module is
//! only about what is safe to *persist*.
//!
//! Known trade-off (documented, intentional): a real error phrased in a way not listed
//! here is withheld (the user sees a count). A handful of common messages are therefore
//! not stored — a bare `timed out`, "This live event will begin in…", copyright claims,
//! `Unsupported URL: <url>`, ffmpeg `Invalid data found…` — because each would either
//! need a free-text slot (unsafe) or is not worth a dedicated rule. Retry behaviour for
//! those is still correct because classification runs on the raw text.

use regex::Regex;
use std::sync::OnceLock;

/// Longest line we will even consider. Checked against the *raw* length before trimming,
/// so a 1 MiB line (even one that is mostly whitespace around a short known phrase) is
/// rejected in O(1) without running the regex.
const MAX_SAFE_LEN: usize = 512;

/// A diagnostic message proven safe to store: fixed text plus, at most, a validated
/// 3-digit HTTP code. Constructible only here.
pub struct SafeMessage(String);

impl SafeMessage {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Canonicalises one diagnostic line, or `None` if it is not a recognised safe shape.
/// The result never contains any of the line's variable slots (extractor, id, host,
/// reason text) — only fixed category text and a validated numeric code.
pub fn safe_line(line: &str) -> Option<SafeMessage> {
    // Length guard on the RAW line, before trimming: whitespace padding cannot smuggle a
    // huge line past the limit.
    if line.len() > MAX_SAFE_LEN {
        return None;
    }
    let body = strip_prefix(line.trim());
    canonical(body).map(SafeMessage)
}

/// Strips (for matching only; the stripped text is discarded) an optional leading
/// severity/tool word, an extractor in brackets, and a yt-dlp id before a colon.
fn strip_prefix(t: &str) -> &str {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            r"(?i)^(?:\[debug\]\s+)?(?:[a-z0-9_.+-]{1,20}:\s+)?(?:\[[^\]\n]{0,60}\]\s+)?(?:[^\s:\n]{1,80}:\s+)?",
        )
        .unwrap()
    });
    match re.find(t) {
        Some(m) => &t[m.end()..],
        None => t,
    }
}

/// Maps a prefix-stripped body to its canonical message, or `None`.
fn canonical(body: &str) -> Option<String> {
    if body == "瀏覽器遇到網站驗證頁面。" {
        return Some("Browser: verification required".into());
    }
    if let Some(code) = http_code(body) {
        return Some(http_message(code));
    }
    if let Some(code) = body.strip_prefix("瀏覽器無法開啟影片頁面（HTTP ").and_then(|s| s.strip_suffix("）。"))
        .filter(|s| s.len() == 3).and_then(|s| s.parse::<u16>().ok()).filter(|c| (100..=599).contains(c)) {
        return Some(format!("Browser: {}", http_message(code)));
    }
    rules().iter().find(|r| r.re.is_match(body)).map(|r| r.canon.to_string())
}

/// The 3-digit HTTP status in a body like `HTTP Error 403: …` or `unable to download: HTTP
/// Error 503: …`, if it is a real status code (100–599). The reason phrase (after the
/// code) is never captured, and an out-of-range number (`000`, `999`) is rejected so it
/// is not stored as if it were a status.
fn http_code(body: &str) -> Option<u16> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)^(?:unable to [a-z ]{1,40}:?\s*)?http error (\d{3})\b").unwrap()
    });
    re.captures(body)
        .and_then(|c| c[1].parse::<u16>().ok())
        .filter(|&code| (100..=599).contains(&code))
}

/// A fixed, reason phrase for a validated HTTP code (the server's own reason text is
/// discarded). An unknown code keeps only the digits.
fn http_message(code: u16) -> String {
    let phrase = match code {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        410 => "Gone",
        416 => "Range Not Satisfiable",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => return format!("HTTP Error {code}"),
    };
    format!("HTTP Error {code}: {phrase}")
}

struct Rule {
    re: Regex,
    canon: &'static str,
}

/// Recognised message bodies and the fixed canonical text each maps to. Each regex is
/// whole-body anchored; any variable tail it allows (a host, a trailing clause) is matched
/// only to confirm the category and is discarded — the output is the fixed `canon`.
fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let r = |pat: &str, canon: &'static str| Rule {
            re: Regex::new(&format!(r"(?i)^(?:{pat})$")).unwrap(),
            canon,
        };
        vec![
            r(r"unable to download(?: video data| webpage| web page)?", "Unable to download"),
            r(r"unable to extract [a-z ]{1,40}", "Unable to extract"),
            r(r"unable to connect(?: to host .*)?", "Unable to connect"),
            r(
                r"requested formats? (?:is|are) not available(?:\. use --list-formats for a list of available formats)?",
                "Requested format not available",
            ),
            r(r"no (?:video )?formats? found", "No video formats found"),
            r(
                r"video unavailable(?:\. this video (?:has been removed(?: by the uploader)?|is no longer available|is not available))?",
                "Video unavailable",
            ),
            r(
                r"this video (?:is not available|is no longer available|is private|is unavailable|has been removed(?: by the uploader)?)",
                "Video unavailable",
            ),
            r(r"(?:this video is|media is) drm[ -]protected", "DRM protected"),
            r(
                r"private video(?:\. sign in if you(?:'|’)?ve been granted access(?: to this video)?)?",
                "Private video",
            ),
            r(
                r"sign in to confirm your age(?:\. this video may be inappropriate for some users\.?)?",
                "Sign in to confirm your age",
            ),
            r(r"sign in to confirm you(?:'|’)?re not a bot", "Sign in to confirm you're not a bot"),
            r(r"please log ?in to (?:access|view|watch) this video", "Please log in"),
            r(
                r"(?:this video is available to this channel(?:'|’)?s members|join this channel to get access to members-only content)",
                "Members-only video",
            ),
            r(
                r"(?:this video is not available in your country|the uploader has not made this video available in your country)",
                "Not available in your country",
            ),
            r(r"no space left on device", "No space left on device"),
            r(r"(?:\[errno \d{1,3}\] )?connection reset(?: by peer)?", "Connection reset"),
            r(r"(?:the )?read operation timed out", "Read timed out"),
            r(r"connection timed out", "Connection timed out"),
        ]
    })
}

/// A tool version, reduced to the dotted-number grammar the tool prints (yt-dlp
/// `YYYY.MM.DD`, ffmpeg `7.1.1`). Only the numeric version is kept; any surrounding text
/// — a label, a build tag, or anything unexpected — is discarded, and a string with no
/// such number becomes a fixed placeholder. External output never reaches storage raw.
pub fn safe_version(v: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\d{1,4}(?:\.\d{1,4}){1,3}").unwrap());
    if v.len() <= 256 {
        if let Some(m) = re.find(v) {
            return m.as_str().to_string();
        }
    }
    "〔不明〕".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonicalises_known_errors_without_their_slots() {
        // Known categories are stored as a fixed canonical message; the id/extractor/host
        // and the server's reason text never appear in the output.
        let cases = [
            ("ERROR: HTTP Error 403: Forbidden", "HTTP Error 403: Forbidden"),
            ("HTTP Error 429: Too Many Requests", "HTTP Error 429: Too Many Requests"),
            ("ERROR: unable to download: HTTP Error 503: Service Unavailable", "HTTP Error 503: Service Unavailable"),
            // The reason phrase is replaced by the fixed one, never echoed.
            ("ERROR: HTTP Error 403: fake token xxx", "HTTP Error 403: Forbidden"),
            // An unknown code keeps only the digits.
            ("ERROR: HTTP Error 418: fake", "HTTP Error 418"),
            // Extractor and id slots are dropped.
            ("ERROR: [youtube] dQw4w9WgXcQ: Video unavailable", "Video unavailable"),
            ("ERROR: [youtube] dQw4w9WgXcQ: Private video. Sign in if you've been granted access to this video", "Private video"),
            ("ERROR: Sign in to confirm your age. This video may be inappropriate for some users.", "Sign in to confirm your age"),
            ("ERROR: The uploader has not made this video available in your country", "Not available in your country"),
            ("ERROR: Requested format is not available", "Requested format not available"),
            ("ERROR: This video is DRM protected", "DRM protected"),
            ("ffmpeg: No space left on device", "No space left on device"),
            ("ERROR: Connection reset by peer", "Connection reset"),
            ("ERROR: The read operation timed out", "Read timed out"),
            // The host slot is dropped.
            ("ERROR: unable to connect to host fake-token-xxx", "Unable to connect"),
        ];
        for (line, canon) in cases {
            assert_eq!(safe_line(line).map(|m| m.as_str().to_string()).as_deref(), Some(canon), "line: {line}");
        }
    }

    #[test]
    fn never_stores_a_slot_value() {
        // Fake values placed in each variable slot must not appear in the stored output.
        let in_slots = [
            "ERROR: [fake-token-xxx] HTTP Error 403: Forbidden",
            "ERROR: [youtube] fake-token-xxx: Video unavailable",
            "ERROR: unable to connect to host fake-token-xxx",
            "ERROR: HTTP Error 403: fake-token-xxx",
            "ERROR: HTTP Error 403: fake token xxx",
        ];
        for line in in_slots {
            let stored = safe_line(line).map(|m| m.as_str().to_string()).unwrap_or_default();
            assert!(!stored.contains("fake"), "slot value leaked from `{line}` into `{stored}`");
        }
    }

    #[test]
    fn withholds_every_secret_shape() {
        let secrets = [
            r#"ERROR: --password "prefix"fake-token-xxx"#,
            "password=\"prefix",
            "ERROR: fake-token-xxx\"",
            "token=prefix%26fake-token-xxx",
            "ERROR: %25252570assword=fake-token-xxx",
            "--password fake\\ token-xxx",
            "https://alice:fake-secret@host.example.com/path",
            "Authorization: Bearer fake-token-xxx",
            "Cookie: SID=fake-token-xxx",
            "cookie; sid=fake-token-xxx; path=/",
            r#"{"access_token":"fake-token-xxx"}"#,
            "ERROR: Unsupported URL: https://host/path?token=fake-token-xxx",
            "fake-token-old-orphan-truncated",
            "ERROR: user:fake-pass@host",
        ];
        for line in secrets {
            assert!(safe_line(line).is_none(), "a secret shape must be withheld: {line}");
        }
    }

    #[test]
    fn rejects_out_of_range_http_codes() {
        // A number in HTTP-error shape but not a real status (100–599) is not a code: it
        // must not be stored as one. Relaxing the range check turns this red.
        for line in ["ERROR: HTTP Error 000: weird", "ERROR: HTTP Error 999: weird", "ERROR: HTTP Error 099"] {
            assert!(safe_line(line).is_none(), "an out-of-range HTTP number must be withheld: {line}");
        }
        // The boundaries of the valid range are kept.
        assert_eq!(safe_line("ERROR: HTTP Error 100").map(|m| m.as_str().to_string()).as_deref(), Some("HTTP Error 100"));
        assert_eq!(safe_line("ERROR: HTTP Error 599").map(|m| m.as_str().to_string()).as_deref(), Some("HTTP Error 599"));
    }

    #[test]
    fn withholds_non_secret_but_unknown_lines() {
        for line in ["design=fake-value", "monkey=fake-value", "signal=fake-value", "title=100%25%20done"] {
            assert!(safe_line(line).is_none(), "unknown shape is withheld: {line}");
        }
    }

    #[test]
    fn rejects_overlong_lines_even_when_mostly_whitespace() {
        // A 1 MiB line is rejected on raw length — before trim — so whitespace padding
        // around a known short phrase cannot slip past.
        let padded = format!("{}ERROR: HTTP Error 403: Forbidden{}", " ".repeat(1 << 20), " ".repeat(16));
        assert!(safe_line(&padded).is_none(), "whitespace-padded overlong line must be withheld");
        let dense = format!("ERROR: {}", "a".repeat(1 << 20));
        let start = std::time::Instant::now();
        assert!(safe_line(&dense).is_none());
        assert!(start.elapsed().as_millis() < 50, "overlong rejection must be cheap");
    }

    #[test]
    fn version_keeps_only_the_numeric_grammar() {
        assert_eq!(safe_version("yt-dlp 9.9.9 (fake)"), "9.9.9");
        assert_eq!(safe_version("2026.01.01"), "2026.01.01");
        assert_eq!(safe_version("ffmpeg version 7.1.1 Copyright (c) 2000"), "7.1.1");
        assert_eq!(safe_version("fake-token-xxx"), "〔不明〕");
        assert_eq!(safe_version("/Users/alice/bin/yt-dlp"), "〔不明〕");
    }
}
