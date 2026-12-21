//! Allow-list of diagnostic lines that are safe to store.
//!
//! The diagnostic log is privacy-first and works by **allow-list, not block-list**: a
//! stderr/stdout line is stored only when the *whole* line matches one of the known,
//! safe shapes below. Everything else is never stored — the collector counts it as
//! withheld instead. The security consequence is the point: a line can carry a
//! credential only in a shape we do not recognise, and an unrecognised shape is never
//! stored, so a *new* secret format cannot leak just because nobody thought to mask
//! it. (Compare a block-list masker, which leaks whenever it misses a format — the
//! failure mode that recurred across four review rounds.)
//!
//! Why this is safe to store verbatim: every pattern is whole-line anchored, and the
//! only *variable* slots are charset-restricted to shapes a credential cannot live
//! in. Free prose is spelled out as fixed words. The variable slots are:
//!   - an extractor name in brackets: `[A-Za-z0-9_.:+-]` — no `@`, `=`, `/`, `"`.
//!   - a yt-dlp id before a `:` — `[A-Za-z0-9_.-]{1,64}` (public video ids live here).
//!   - an HTTP status code `\d{3}` and a reason phrase `[A-Za-z ]` (letters/space only,
//!     so a hyphen/`=`-bearing token cannot match).
//!   - an optional host after "connect to host" — `[A-Za-z0-9_.:-]`, no `@`/userinfo.
//! None of these admits a `key=value`, a quoted value, URL userinfo, a percent- or
//! unicode-escaped blob, or a long opaque token: those all fail the match and are
//! withheld.
//!
//! The known-message list is derived from the yt-dlp/ffmpeg output the engine already
//! classifies (`diagnostics::classify`) plus the strings the tests exercise. It is
//! intentionally conservative: a real error phrased in a way not listed here is simply
//! withheld (the user sees a count), which is the deliberate privacy trade. Add new
//! phrasings here, with a test, rather than loosening a slot's charset.

use regex::Regex;
use std::sync::OnceLock;

/// Longest line we will even test. A known message is short; anything larger cannot be
/// one, so it is rejected in O(1) without running the regex (keeps a 1 MiB line cheap).
const MAX_SAFE_LEN: usize = 512;

/// Known-safe message bodies (the part after an optional severity/extractor/id prefix).
/// Each is a whole-message alternative; prose is fixed, variable parts use the
/// restricted slots documented above. Case-insensitive at match time.
const MESSAGES: &[&str] = &[
    // HTTP status, optionally with a letters-only reason phrase.
    r"http error \d{3}(?::?\s*[a-z][a-z ]{0,58})?",
    // Download / extract / connect failures, optionally wrapping an HTTP status.
    r"unable to (?:download(?: video data| webpage| web page)?|connect(?: to host [a-z0-9_.:-]{1,60})?|extract [a-z ]{1,40})(?::?\s*http error \d{3}(?::?\s*[a-z][a-z ]{0,58})?)?",
    // Format availability.
    r"requested formats? (?:is|are) not available(?:\. use --list-formats for a list of available formats)?",
    r"no (?:video )?formats? found",
    // Availability / removal.
    r"video unavailable(?:\. this video (?:has been removed(?: by the uploader)?|is no longer available|is not available))?",
    r"this video (?:is not available|is no longer available|is private|is unavailable|has been removed(?: by the uploader)?|is drm[ -]protected)",
    r"this video is not available in your country",
    r"the uploader has not made this video available in your country",
    r"media is drm[ -]protected",
    // Login / age / membership.
    r"private video(?:\. sign in if you(?:'|’)?ve been granted access(?: to this video)?)?",
    r"sign in to confirm your age(?:\. this video may be inappropriate for some users\.?)?",
    r"sign in to confirm you(?:'|’)?re not a bot",
    r"please log ?in to (?:access|view|watch) this video",
    r"this video is available to this channel(?:'|’)?s members",
    r"join this channel to get access to members-only content",
    // Network / disk.
    r"connection reset(?: by peer)?",
    r"\[errno \d{1,3}\] connection reset(?: by peer)?",
    r"(?:the )?read operation timed out",
    r"connection timed out",
    r"temporary failure in name resolution",
    r"no space left on device",
];

/// An optional prefix: a severity/tool word (`ERROR:`/`WARNING:`/`ffmpeg:`), an
/// extractor in brackets, and a yt-dlp id before a colon — each independently optional
/// and charset-restricted.
const PREFIX: &str =
    r"(?:\[debug\]\s+)?(?:[a-z0-9_.+-]{1,20}:\s+)?(?:\[[a-z0-9_.:+-]{1,40}\]\s+)?(?:[a-z0-9_.-]{1,64}:\s+)?";

fn pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        let msgs = MESSAGES.join("|");
        Regex::new(&format!(r"(?i)^{PREFIX}(?:{msgs})$")).unwrap()
    })
}

/// Returns the (trimmed) line if it is a known-safe diagnostic worth storing, else
/// `None` (the caller counts it as withheld). Because the whole line must match an
/// anchored safe shape, no cross-line state is needed: a wrapped, quote-unclosed or
/// backslash-continued line simply fails and is withheld.
pub fn safe_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_SAFE_LEN {
        return None;
    }
    pattern().is_match(trimmed).then(|| trimmed.to_string())
}

/// A tool version string, restricted to a safe charset (digits, letters, spaces and a
/// little punctuation). External program output, so anything unexpected becomes a fixed
/// placeholder rather than being stored verbatim.
pub fn safe_version(v: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9 ._()+:,-]{1,60}$").unwrap());
    let t = v.trim();
    if re.is_match(t) {
        t.to_string()
    } else {
        "〔不明〕".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_known_error_lines() {
        // The downloader errors the engine classifies must be stored, unchanged.
        let known = [
            "ERROR: HTTP Error 403: Forbidden",
            "HTTP Error 429: Too Many Requests",
            "ERROR: unable to download: HTTP Error 403: Forbidden",
            "ERROR: unable to download video data: HTTP Error 503: Service Unavailable",
            "ERROR: Video unavailable",
            "ERROR: Video unavailable. This video has been removed by the uploader",
            "error: Video unavailable. This video has been removed",
            "ERROR: [youtube] dQw4w9WgXcQ: Private video. Sign in if you've been granted access to this video",
            "ERROR: [youtube] dQw4w9WgXcQ: Sign in to confirm your age. This video may be inappropriate for some users.",
            "ERROR: The uploader has not made this video available in your country",
            "ERROR: Requested format is not available",
            "ERROR: This video is DRM protected",
            "ERROR: media is drm-protected",
            "ffmpeg: No space left on device",
            "ERROR: Connection reset by peer",
            "ERROR: The read operation timed out",
        ];
        for line in known {
            assert_eq!(safe_line(line).as_deref(), Some(line), "known-safe line must be kept: {line}");
        }
    }

    #[test]
    fn withholds_every_secret_shape() {
        // None of the credential shapes (any review round) is a known message, so each
        // is withheld. A secret can only reach the log by matching an allow-listed
        // shape, and these do not.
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
            assert_eq!(safe_line(line), None, "a secret shape must be withheld: {line}");
        }
    }

    #[test]
    fn withholds_non_secret_but_unknown_lines() {
        // The deliberate trade: a line with no sensitive key but no known shape is still
        // withheld (we cannot prove it safe), including these over-redaction foils.
        for line in ["design=fake-value", "monkey=fake-value", "signal=fake-value", "title=100%25%20done"] {
            assert_eq!(safe_line(line), None, "unknown shape is withheld: {line}");
        }
    }

    #[test]
    fn rejects_overlong_lines_in_constant_time() {
        // A 1 MiB single line is rejected on length alone, without running the regex.
        let big = format!("ERROR: {}", "a".repeat(1 << 20));
        let start = std::time::Instant::now();
        assert_eq!(safe_line(&big), None);
        assert!(start.elapsed().as_millis() < 50, "overlong rejection must be cheap");
    }

    #[test]
    fn version_is_charset_restricted() {
        assert_eq!(safe_version("yt-dlp 9.9.9 (fake)"), "yt-dlp 9.9.9 (fake)");
        assert_eq!(safe_version("2026.01.01"), "2026.01.01");
        assert_eq!(safe_version("v=secret token=fake"), "〔不明〕");
        assert_eq!(safe_version("/Users/alice/bin/yt-dlp"), "〔不明〕");
    }
}
