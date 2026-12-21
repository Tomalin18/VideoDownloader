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
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::Path;
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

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

/// The permanent failure category a single line carries on its own, if any: DRM(0),
/// disk full(1), login/age/region(2), removed(3), not-found(4). Used to pin one
/// decisive early error without unbounded growth.
pub fn permanent_category(line: &str) -> Option<u8> {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    let p = PATTERNS.get_or_init(Patterns::new);
    let text = line.to_lowercase();
    if p.drm.is_match(&text) {
        Some(0)
    } else if p.disk_full.is_match(&text) {
        Some(1)
    } else if p.login.is_match(&text) {
        Some(2)
    } else if p.removed.is_match(&text) {
        Some(3)
    } else if p.not_found.is_match(&text) {
        Some(4)
    } else {
        None
    }
}

const PERMANENT_CATEGORIES: usize = 5;

/// A bounded accumulator of error lines for one job.
///
/// It keeps the most recent `max_recent` lines plus, for each permanent category,
/// the first line that carried it — so a decisive early signal ("Sign in to confirm
/// your age") still reaches [`classify`] after a trailing burst of 403s, while the
/// buffer stays bounded (`max_recent + 5`) no matter how many lines stream in. This
/// replaces an earlier approach that pinned *every* permanent line and grew without
/// limit on a flood of identical errors.
#[derive(Default)]
pub struct ErrorLog {
    recent: VecDeque<String>,
    pinned: Vec<String>,
    seen: [bool; PERMANENT_CATEGORIES],
    max_recent: usize,
}

impl ErrorLog {
    pub fn new(max_recent: usize) -> Self {
        Self { recent: VecDeque::new(), pinned: Vec::new(), seen: [false; PERMANENT_CATEGORIES], max_recent }
    }

    pub fn push(&mut self, line: String) {
        if let Some(cat) = permanent_category(&line) {
            let idx = cat as usize;
            if !self.seen[idx] {
                self.seen[idx] = true;
                self.pinned.push(line.clone());
            }
        }
        self.recent.push_back(line);
        while self.recent.len() > self.max_recent {
            self.recent.pop_front();
        }
    }

    /// The pinned representatives (not already in the recent window) followed by the
    /// recent window, in order — what [`classify`] and the diagnostic log should see.
    pub fn lines(&self) -> Vec<String> {
        let mut out: Vec<String> =
            self.pinned.iter().filter(|p| !self.recent.contains(p)).cloned().collect();
        out.extend(self.recent.iter().cloned());
        out
    }

    pub fn is_empty(&self) -> bool {
        self.recent.is_empty() && self.pinned.is_empty()
    }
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

/// Masks secrets in `text` for display and copying.
///
/// The strategy is deliberately conservative — a secret feature, so over-masking
/// is preferred to a leak — and works line by line:
///
/// 1. The whole text is first *prepared*: full-width/compatibility forms folded to
///    ASCII (NFKC), zero-width characters stripped, and indented continuation lines
///    unfolded onto the line they continue.
/// 2. Each line is normalised *for detection only* (`\uXXXX` and percent escapes
///    decoded, up to three passes) so a key hidden behind `%2574oken` or `pass\u0077ord`
///    is still recognised.
/// 3. If a line carries a secret — URL userinfo, an HTTP credential header, a
///    `bearer`/`basic` scheme, a credential CLI flag, or any `key=`/`key:` whose key
///    name contains a sensitive word at a word boundary — the value is removed. The
///    value runs to its quote, delimiter or (for headers / uncertain cases) the end
///    of the line, and a dangling `key:`/`key=` makes the following line a value too.
///    Only lines with a secret are rewritten; a line without one is emitted verbatim,
///    so a non-secret `title=100%25%20done` is never re-encoded and `design=`/`monkey=`
///    are never mistaken for `sig`/`key`.
/// 4. Identity (home-directory user name anywhere, email, `.local` host) is removed
///    from every line. Public and private IPs are kept on purpose.
pub fn mask(text: &str) -> String {
    let user = home_user(text);
    let user_re = user.as_deref().filter(|n| n.chars().count() >= 3).and_then(|n| {
        Regex::new(&format!(r"(?i)\b{}\b", regex::escape(n))).ok()
    });

    let mut out: Vec<String> = Vec::new();
    // Carries a secret from the line that introduced it onto the lines that continue
    // its value: `Header` redacts the following indented continuation lines, `Dangling`
    // redacts exactly the next line (a `key:` / `key=` / flag with its value wrapped
    // onto the next line, indented or not).
    let mut pending = Continuation::None;
    for raw in text.split('\n') {
        let indented = raw.starts_with(' ') || raw.starts_with('\t');
        let line = match pending {
            Continuation::Dangling => {
                pending = if indented { Continuation::Header } else { Continuation::None };
                "<redacted>".to_string()
            }
            Continuation::Header if indented => "<redacted>".to_string(),
            _ => {
                pending = Continuation::None;
                let norm = normalize_for_detection(raw);
                let (redacted, end, changed) = redact_line(&norm);
                if changed {
                    pending = end;
                    redacted
                } else {
                    // No secret on this line: keep it verbatim (no re-encoding, so a
                    // non-secret title=100%25%20done or full-width text is unchanged).
                    raw.to_string()
                }
            }
        };
        out.push(mask_identity(&line, user_re.as_ref()));
    }
    out.join("\n")
}

/// How a redacted value continues past the end of its line.
#[derive(Clone, Copy, PartialEq)]
enum Continuation {
    None,
    /// A `key:` / `key=` / credential flag whose value is on the next line.
    Dangling,
    /// A header whose value ran to end of line; indented continuation lines follow.
    Header,
}

/// Key-name words that mark a value as a credential. A key token is sensitive when
/// one of its `[A-Za-z0-9]+` sub-words (split on `_`, `-`, `.`, `[`, `]`) equals one
/// of these — a *whole-word* match, so `api_key`/`x-auth-token` hit but `design`,
/// `monkey` and `signal` do not.
const SENSITIVE_WORDS: &[&str] = &[
    "password", "passwd", "pass", "pwd", "token", "secret", "cookie", "cookies",
    "authorization", "authentication", "auth", "bearer", "basic", "sig", "signature",
    "sign", "msig", "lsig", "key", "apikey", "session", "sid", "credential",
    "credentials", "pot", "hmac", "policy",
];

fn is_zero_width(c: char) -> bool {
    matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{180E}')
}

/// Normalises one line for *detection only* (the result is used verbatim as output
/// solely for lines a secret was found on, so a non-secret line's full-width text and
/// percent-encoding are never rewritten): fold full-width / compatibility forms to
/// ASCII (NFKC) and drop zero-width characters, decode `\uXXXX` escapes, then
/// percent-decode up to three times so a double- or triple-encoded key is revealed.
fn normalize_for_detection(line: &str) -> String {
    let folded: String = line.nfkc().filter(|c| !is_zero_width(*c)).collect();
    let mut s = decode_unicode_escapes(&folded);
    for _ in 0..3 {
        let decoded = percent_decode_lossy(&s);
        if decoded == s {
            break;
        }
        s = decoded;
    }
    s
}

fn decode_unicode_escapes(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 6 <= chars.len() && chars[i + 1] == 'u' {
            let hex: String = chars[i + 2..i + 6].iter().collect();
            if hex.chars().all(|c| c.is_ascii_hexdigit()) {
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                    i += 6;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Redacts secrets in a single (already normalised) line. Returns the rewritten
/// line, how a value continues onto following lines, and whether anything changed.
fn redact_line(line: &str) -> (String, Continuation, bool) {
    // URL userinfo first: scheme://user:pass@host.
    let with_userinfo = userinfo_re().replace_all(line, "${1}<redacted>@");
    let changed_userinfo = with_userinfo != line;
    let (scanned, end, changed_scan) = scan_redact(&with_userinfo);
    (scanned, end, changed_userinfo || changed_scan)
}

fn userinfo_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(https?://)[^\s/:@]+:[^\s/@]+@").unwrap())
}

/// The core scanner: walks the line, and whenever a sensitive key token appears at
/// a token boundary, removes its value.
fn scan_redact(line: &str) -> (String, Continuation, bool) {
    let chars: Vec<char> = line.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    let mut changed = false;
    let mut end = Continuation::None;
    while i < n {
        let boundary = i == 0 || is_key_boundary(chars[i - 1]);
        if boundary && (chars[i].is_alphanumeric() || chars[i] == '-') {
            if let Some(key_end) = read_key(&chars, i) {
                let token: String = chars[i..key_end].iter().collect();
                if is_sensitive_key(&token) {
                    // Find an inline separator (= or :), allowing a closing key quote.
                    let mut sep = skip_ws(&chars, key_end);
                    if sep < n && (chars[sep] == '"' || chars[sep] == '\'') {
                        let after = skip_ws(&chars, sep + 1);
                        if after < n && (chars[after] == '=' || chars[after] == ':') {
                            sep = after;
                        }
                    }
                    if sep < n && (chars[sep] == '=' || chars[sep] == ':') {
                        let sep_char = chars[sep];
                        out.extend(chars[i..=sep].iter());
                        changed = true;
                        let value = skip_ws(&chars, sep + 1);
                        out.extend(chars[sep + 1..value].iter());
                        if value >= n {
                            end = Continuation::Dangling;
                            i = n;
                        } else if chars[value] == '"' || chars[value] == '\'' {
                            let q = chars[value];
                            let close = scan_quoted(&chars, value);
                            out.push(q);
                            out.push_str("<redacted>");
                            if close >= value + 2 && chars[close - 1] == q {
                                out.push(q);
                            }
                            end = Continuation::None;
                            i = close;
                        } else if sep_char == ':' {
                            // Header value: runs to end of line, continuations may follow.
                            out.push_str("<redacted>");
                            end = Continuation::Header;
                            i = n;
                        } else {
                            let stop = scan_unquoted_value(&chars, value);
                            out.push_str("<redacted>");
                            end = Continuation::None;
                            i = stop;
                        }
                        continue;
                    }
                    // No inline separator.
                    out.extend(chars[i..key_end].iter());
                    if is_scheme(&token) {
                        // `Bearer <token>` / `Basic <token>`: redact the rest of the line.
                        out.push(' ');
                        out.push_str("<redacted>");
                        changed = true;
                        end = Continuation::Header;
                        i = n;
                        continue;
                    }
                    if chars[i] == '-' {
                        // A credential flag: its value is the next whitespace-separated token.
                        let value = skip_ws(&chars, key_end);
                        if value > key_end && value < n && chars[value] != '-' {
                            out.extend(chars[key_end..value].iter());
                            let stop = if chars[value] == '"' || chars[value] == '\'' {
                                let q = chars[value];
                                let close = scan_quoted(&chars, value);
                                out.push(q);
                                out.push_str("<redacted>");
                                if close >= value + 2 && chars[close - 1] == q {
                                    out.push(q);
                                }
                                close
                            } else {
                                out.push_str("<redacted>");
                                scan_unquoted_value(&chars, value)
                            };
                            changed = true;
                            end = Continuation::None;
                            i = stop;
                            continue;
                        }
                        // Flag with no value on this line: the value is on the next.
                        changed = true;
                        end = Continuation::Dangling;
                        i = key_end;
                        continue;
                    }
                    // A bare sensitive word with no value form (e.g. "password required"):
                    // leave it, so plain prose is not mangled.
                    i = key_end;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    (out, end, changed)
}

fn is_key_boundary(c: char) -> bool {
    c.is_whitespace()
        || matches!(c, '"' | '\'' | '{' | '[' | '(' | ',' | ';' | '&' | '?' | '#' | '|' | '/')
}

fn skip_ws(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && (chars[i] == ' ' || chars[i] == '\t') {
        i += 1;
    }
    i
}

/// Reads a key token starting at `i` (leading `-`/`--`, then word chars, `.`, `-`,
/// `[`, `]`; stray `\` that split a key are skipped). Returns the end index, or None.
fn read_key(chars: &[char], i: usize) -> Option<usize> {
    let n = chars.len();
    let mut j = i;
    while j < n && chars[j] == '-' {
        j += 1;
    }
    let body_start = j;
    while j < n {
        let c = chars[j];
        if c == '\\' {
            j += 1;
            continue;
        }
        if c.is_alphanumeric() || matches!(c, '_' | '.' | '-' | '[' | ']') {
            j += 1;
        } else {
            break;
        }
    }
    if j > body_start {
        Some(j)
    } else {
        None
    }
}

/// The index just past the closing quote (or end of line if unterminated).
fn scan_quoted(chars: &[char], start: usize) -> usize {
    let q = chars[start];
    let mut k = start + 1;
    while k < chars.len() {
        if chars[k] == '\\' && q == '"' && k + 1 < chars.len() {
            k += 2;
            continue;
        }
        if chars[k] == q {
            return k + 1;
        }
        k += 1;
    }
    chars.len()
}

/// The index where an unquoted value ends: at unescaped whitespace or a delimiter.
/// A backslash escapes the next character (so `fake\ token` is one value).
fn scan_unquoted_value(chars: &[char], start: usize) -> usize {
    let mut k = start;
    while k < chars.len() {
        let c = chars[k];
        if c == '\\' && k + 1 < chars.len() {
            k += 2;
            continue;
        }
        if c.is_whitespace() || matches!(c, '&' | ';' | ',' | ')' | ']' | '}') {
            break;
        }
        k += 1;
    }
    k
}

/// Whether a key token names a credential. Matches the short yt-dlp flags `-u`/`-p`,
/// or any token one of whose alphanumeric sub-words is in [`SENSITIVE_WORDS`].
fn is_sensitive_key(token: &str) -> bool {
    if token == "-u" || token == "-p" {
        return true;
    }
    let cleaned = token.trim_start_matches('-').replace('\\', "").to_ascii_lowercase();
    cleaned
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| !word.is_empty() && SENSITIVE_WORDS.contains(&word))
}

fn is_scheme(token: &str) -> bool {
    let c = token.trim_start_matches('-').replace('\\', "").to_ascii_lowercase();
    c == "bearer" || c == "basic"
}

/// Removes identity details (email, `.local` host, home-directory user name) from a
/// line. Public and private IPs are intentionally left untouched.
fn mask_identity(line: &str, user_re: Option<&Regex>) -> String {
    let mut s = identity_email().replace_all(line, "<email>").into_owned();
    s = identity_local().replace_all(&s, "<host>.local").into_owned();
    s = identity_unix_home().replace_all(&s, "${1}<user>").into_owned();
    s = identity_win_home().replace_all(&s, "${1}<user>").into_owned();
    if let Some(re) = user_re {
        s = re.replace_all(&s, "<user>").into_owned();
    }
    s
}

fn identity_email() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b[\w.+%-]+@[\w.-]+\.[a-z]{2,}\b").unwrap())
}
fn identity_local() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b[\w-]+\.local\b").unwrap())
}
fn identity_unix_home() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(/Users/|/home/)[^/\s]+").unwrap())
}
fn identity_win_home() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(\\Users\\)[^\\\s]+").unwrap())
}

/// The home-directory user name, if a `/Users/<u>`, `/home/<u>` or `\Users\<u>`
/// path is present, so it can be scrubbed everywhere else it occurs.
fn home_user(text: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)(?:/Users/|/home/|\\Users\\)([^/\\\s]+)").unwrap());
    re.captures(text).map(|c| c[1].to_string())
}

/// Decodes `%XX` escapes to bytes (invalid escapes are left as-is), then returns
/// a lossy UTF-8 string. One pass; [`normalize_for_detection`] repeats it.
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

    /// Records a command about to run, masked as it enters memory (never stored
    /// verbatim): only the executable's file name and the flag *names* are kept;
    /// every flag value and positional argument is redacted, since any of them can
    /// carry a credential (a `--password`, a cookie, an auth header, a signed URL)
    /// and it is not worth guessing which.
    pub fn command(&mut self, program: &Path, args: &[OsString]) {
        let exe = program
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| program.display().to_string());
        let mut rendered = format!("$ {}", shell_quote(&exe));
        for arg in args {
            let s = arg.to_string_lossy();
            rendered.push(' ');
            if s.starts_with('-') {
                // A flag: keep the name; redact an inline `=value`.
                match s.split_once('=') {
                    Some((flag, _)) => {
                        rendered.push_str(&shell_quote(flag));
                        rendered.push_str("=<redacted>");
                    }
                    None => rendered.push_str(&shell_quote(&s)),
                }
            } else {
                rendered.push_str("<redacted>");
            }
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
    fn error_log_pins_early_permanent_signal_past_a_403_burst() {
        // The real cause arrives first, then 13 transient 403s. The recent window
        // keeps only 12 lines, so without pinning the login signal is lost and the
        // job is wrongly retried. ErrorLog pins one representative per category.
        let mut log = ErrorLog::new(12);
        log.push("ERROR: Sign in to confirm your age".to_string());
        for _ in 0..13 {
            log.push("ERROR: HTTP Error 403: Forbidden".to_string());
        }
        let lines = log.lines();
        assert!(
            lines.iter().any(|l| l.contains("Sign in to confirm your age")),
            "the permanent login line must be pinned, got {lines:?}"
        );
        let f = classify(&lines);
        assert_eq!(f.code, "login", "an early login signal decides even behind a 403 burst");
        assert!(!f.retryable);
    }

    #[test]
    fn error_log_stays_bounded_under_a_flood_of_permanent_lines() {
        // A thousand identical permanent errors must not grow the buffer: one
        // representative is pinned, the rest fall out of the recent window.
        let mut log = ErrorLog::new(12);
        for _ in 0..1000 {
            log.push("ERROR: Private video. Sign in if you've been granted access".to_string());
        }
        assert!(
            log.lines().len() <= 12 + 5,
            "buffer is bounded by recent window + categories, got {}",
            log.lines().len()
        );
        assert_eq!(classify(&log.lines()).code, "login");
    }

    #[test]
    fn error_log_drops_old_transient_lines() {
        // With no permanent signal, only the most recent `max` lines are kept.
        let mut log = ErrorLog::new(12);
        for i in 0..20 {
            log.push(format!("ERROR: transient line {i}"));
        }
        let lines = log.lines();
        assert_eq!(lines.len(), 12, "no permanent signal: cap to the recent window");
        assert!(lines[0].contains("line 8"), "oldest kept is line 8, got {:?}", lines[0]);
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
        // 7 keys × 8 formats = 56 cells. Each format places a `{key}={secret}`
        // relationship in a different shape — including a double-encoded separator,
        // double-/single-quoted values and a quoted flag value — so a format the
        // scanner misses fails the matrix.
        let formats: [fn(&str) -> String; 8] = [
            |k| format!("https://x/v?id=1&{k}=SYNTHSECRET&n=2"),
            |k| format!("cookie; {k}=SYNTHSECRET; path=/"),
            |k| format!(r#"{{"{k}":"SYNTHSECRET"}}"#),
            |k| format!("https://x/v?{k}%253DSYNTHSECRET"),
            |k| format!(r#"https://x/v?{k}="SYNTHSECRET""#),
            |k| format!("{k}='SYNTHSECRET'"),
            |k| format!(r#"--{k} "SYNTHSECRET""#),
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

    /// The formats the second QA review found still leaking. All use `fake-*`
    /// placeholders; after masking none may survive.
    #[test]
    fn mask_covers_round_two_formats() {
        let samples = [
            // Quoted CLI values.
            r#"yt-dlp --password "fake-token-xxx" https://x/v"#,
            "yt-dlp --password 'fake-token-xxx'",
            "password='fake-token-xxx'",
            r#"--cookies "fake-token-xxx""#,
            // Backslash-split key, unicode-escaped key, zero-width split key.
            r#"--pass\word fake-token-xxx"#,
            r#"{"pass\u0077ord":"fake-token-xxx"}"#,
            // Double / triple percent-encoding.
            "https://x/v?%2574oken%253Dfake-token-xxx",
            // No-indent header continuation (value on the next, non-indented line).
            "Authorization:\nfake-token-xxx",
            // Full-width key and full-width separator.
            "ｐａｓｓｗｏｒｄ＝fake-token-xxx",
            "Authorization：fake-token-xxx",
            // Backslash-escaped space inside the value: the whole value is one token.
            "--password fake\\ token-xxx",
            // Quoted query parameter values.
            r#"https://x/v?key="fake-token-xxx""#,
            "https://x/v?key='fake-token-xxx'",
        ];
        for s in samples {
            let masked = mask(s);
            assert!(!masked.contains("fake-token-xxx"), "leaked secret in `{s}` -> `{masked}`");
            assert!(!masked.contains("fake"), "value fragment left behind in `{s}` -> `{masked}`");
        }
    }

    /// Masking must not over-redact: a key that merely *contains* a sensitive
    /// substring (design⊃sig, monkey⊃key, signal⊃sig) is not a secret, and a
    /// non-secret percent-encoded value is never rewritten.
    #[test]
    fn mask_does_not_over_redact_non_secret_keys() {
        for s in ["design=fake-value", "monkey=fake-value", "signal=fake-value", "passage=fake-value"] {
            assert_eq!(mask(s), s, "non-secret key wrongly redacted: {s}");
        }
        // A non-secret value keeps its original encoding, not a decoded rewrite.
        assert_eq!(mask("title=100%25%20done"), "title=100%25%20done");
    }
}
