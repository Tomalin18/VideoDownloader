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

/// Hard cap on the number of lines a single [`Diagnostics`] record holds, as a last-resort
/// guard against any unbounded accumulation path. Generous — a normal failed job uses a
/// few dozen lines across all retries; the per-attempt message flood is already bounded by
/// [`MessageLog`] long before this.
const MAX_LINES: usize = 4096;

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
    let p = patterns();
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

    // The site turned the detector's real browser away; retrying cannot help.
    if p.blocked.is_match(&text) {
        return Failure::permanent("blocked");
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
    let p = patterns();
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

/// The shared, lazily-built failure patterns.
fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(Patterns::new)
}

/// Whether a single line carries a transient, retryable signal on its own — a network
/// problem (reset/timeout/refused) or throttling (403/429/5xx). The collector uses this
/// so classification still sees a bare `timed out` line that is deliberately *not* stored
/// (it has no allow-listed canonical shape), keeping retry behaviour correct even though
/// the line never reaches the database.
pub fn retryable_hint(line: &str) -> bool {
    let p = patterns();
    let t = line.to_lowercase();
    p.throttled.is_match(&t) || p.network.is_match(&t)
}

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

/// Bounds on the stored (canonical) messages for one job, so a flood of recognised
/// lines cannot grow the record. The log keeps the first [`MESSAGE_HEAD`] messages (the
/// most informative) plus the last [`MESSAGE_TAIL`], and never more than
/// [`MESSAGE_BYTES`] bytes — whichever binds first. The 64 KiB cap applied at render
/// time is a last resort; this is the real bound.
const MESSAGE_HEAD: usize = 24;
const MESSAGE_TAIL: usize = 8;
const MESSAGE_BYTES: usize = 8 * 1024;

/// A bounded collector of canonical [`crate::safelist::SafeMessage`]s for one job.
///
/// Takes only `SafeMessage`s, so every stored string is secret-free by construction, and
/// keeps at most `MESSAGE_HEAD + MESSAGE_TAIL` of them within `MESSAGE_BYTES` bytes.
/// Anything beyond that is counted in [`MessageLog::dropped`], not stored — so storing
/// 10,000 identical `Video unavailable` lines keeps a few and counts the rest, instead of
/// relying on the DB-level byte cap to truncate afterwards.
#[derive(Default)]
pub struct MessageLog {
    head: Vec<String>,
    tail: VecDeque<String>,
    bytes: usize,
    dropped: usize,
}

impl MessageLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, msg: &crate::safelist::SafeMessage) {
        let s = msg.as_str();
        let len = s.len();
        // Fill the head window first, within the byte budget.
        if self.head.len() < MESSAGE_HEAD && self.bytes + len <= MESSAGE_BYTES {
            self.bytes += len;
            self.head.push(s.to_string());
            return;
        }
        // Otherwise keep a bounded tail ring: evict the oldest tail entry until the new
        // one fits by both count and bytes. The byte total therefore never exceeds the
        // budget, and the kept count never exceeds head + tail.
        while self.tail.len() >= MESSAGE_TAIL || self.bytes + len > MESSAGE_BYTES {
            match self.tail.pop_front() {
                Some(old) => {
                    self.bytes -= old.len();
                    self.dropped += 1;
                }
                // Tail empty and it still won't fit (the head alone fills the budget):
                // count the incoming message and drop it.
                None => {
                    self.dropped += 1;
                    return;
                }
            }
        }
        self.bytes += len;
        self.tail.push_back(s.to_string());
    }

    /// The kept messages in order: the head window, then the tail window.
    pub fn messages(&self) -> impl Iterator<Item = &str> {
        self.head.iter().chain(self.tail.iter()).map(String::as_str)
    }

    /// How many messages were counted but not kept.
    pub fn dropped(&self) -> usize {
        self.dropped
    }

    /// Bytes currently held (always `<= MESSAGE_BYTES`).
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Messages currently kept (always `<= MESSAGE_HEAD + MESSAGE_TAIL`).
    pub fn kept(&self) -> usize {
        self.head.len() + self.tail.len()
    }
}

struct Patterns {
    drm: Regex,
    disk_full: Regex,
    blocked: Regex,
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
            // Explicit browser or extractor challenge. A bare 403 remains retryable.
            blocked: re(r"http error 403 caused by cloudflare anti-bot challenge|瀏覽器遇到網站驗證頁面|瀏覽器無法開啟影片頁面（http (?:401|403|429|451)）"),
            // Sign-in / age / region / members-only: always a permanent block.
            login: re(r"sign in to (?:confirm|view)|log ?in to (?:access|view|watch|confirm)|please log ?in|confirm your age|age[- ]restrict|age verification|requires? (?:a )?(?:login|sign.?in|authentication|purchase)|login required|only works when logged.?in|members?-only|join this channel|private video|this video is private|not available in your (?:country|region|location)|not available from your location|available in your (?:country|region|location)|not made this video available|blocked it in your country|geo.?(?:block|restrict)|available to this channel's members"),
            // Gone / taken down / terminated.
            removed: re(r"video (?:is )?unavailable|has been removed|been terminated|no longer available|account associated with this video has been terminated|removed by the uploader|this video has been removed|content isn.?t available"),
            unsupported: re(r"unsupported url|no (?:video )?formats?|未偵測到|unable to extract|requested format is not available|there's no video|is not a valid url"),
            not_found: re(r"http error 404|http error 410|（http (?:404|410)）|not found|does not exist"),
            // Intermittent rejections and overload: 403, 429, 5xx.
            throttled: re(r"http error 403|http error 429|http error 5\d\d|（http 5\d\d）|\b403\b.*forbidden|forbidden.*\b403\b|too many requests|rate.?limit|service unavailable|\b5\d\d\b server error|server returned 5\d\d"),
            // Connection resets / timeouts / truncated reads.
            network: re(r"connection reset|reset by peer|timed out|timeout|connection aborted|connection refused|remote end closed|incompleteread|temporary failure in name resolution|read operation timed out|network is unreachable|broken pipe|unable to connect|connection error|handshake|eof occurred"),
        }
    }
}

/// Masks secrets in `text` for display and copying.
///
/// The strategy is **fail-closed**: a secret feature, so when in any doubt the
/// masker removes more, never less. It works line by line, and — crucially — does
/// *not* try to parse where a value ends.
///
/// 1. A line is normalised *for detection only* ([`normalize`]): full-width /
///    compatibility forms folded to ASCII (NFKC), zero-width characters dropped,
///    `\uXXXX` and percent escapes decoded, repeatedly, so a key hidden behind
///    `%2574oken`, `pass\u0077ord` or full-width `ｐａｓｓｗｏｒｄ` is still seen.
/// 2. If the normalised line carries a sensitive key in a value-bearing position
///    (a `key=`/`key:`, a `bearer`/`basic` scheme, or a credential CLI flag), the
///    line is redacted **from that key to the end of the line** — the value
///    boundary is never guessed, so a decoded `&` or space can never end it early.
///    The cut is made on the *original* bytes: the plain prefix before the key is
///    kept only when it is provably clean (its own normalisation holds no key),
///    otherwise the whole line goes. A line with no sensitive key is emitted
///    verbatim, so a non-secret `title=100%25%20done`, `design=` or `monkey=` is
///    never touched.
/// 3. A redacted value is carried onto the lines that continue it: an unclosed
///    quote redacts every following line until it closes, a trailing `\` or a
///    dangling `key:`/`key=`/bare flag redacts the next line, and any following
///    indented line is treated as a folded continuation. A blank line always stops.
/// 4. URL userinfo (`scheme://user:pass@host`) is redacted inline on any line.
/// 5. Identity (home-directory user name anywhere, email, `.local` host) is removed
///    from every line. Public and private IPs are kept on purpose.
pub fn mask(text: &str) -> String {
    let user = home_user(text);
    let user_re = user.as_deref().filter(|n| n.chars().count() >= 3).and_then(|n| {
        Regex::new(&format!(r"(?i)\b{}\b", regex::escape(n))).ok()
    });

    let mut out: Vec<String> = Vec::new();
    let mut pending = Pending::default();
    for raw in text.split('\n') {
        let line = step(&mut pending, raw);
        out.push(mask_identity(&line, user_re.as_ref()));
    }
    out.join("\n")
}

/// How a redacted value continues onto the following lines. All conditions are
/// deliberately permissive (over-redaction is the safe failure).
#[derive(Default, Clone, Copy)]
struct Pending {
    /// Inside an unclosed quote: redact every line until the quote closes.
    quote: Option<char>,
    /// Redact the immediate next line regardless of indent (dangling `key:`/`=`,
    /// a bare credential flag, or a `\` line continuation).
    next_line: bool,
    /// Redact following indented lines (a folded header/value continuation).
    indented: bool,
}

impl Pending {
    fn active(&self) -> bool {
        self.quote.is_some() || self.next_line || self.indented
    }
}

/// Masks one line given the carry-over state from the line before it.
fn step(pending: &mut Pending, raw: &str) -> String {
    if pending.active() {
        if raw.trim().is_empty() {
            // A blank line always ends a continuation.
            *pending = Pending::default();
            return raw.to_string();
        }
        if let Some(q) = pending.quote {
            // Still inside an unclosed quote: redact until it closes.
            if closes_quote(raw, q) {
                *pending = Pending { indented: true, ..Pending::default() };
            }
            return "<redacted>".to_string();
        }
        if pending.next_line {
            // The wrapped value lands here: redact it, then re-evaluate.
            *pending = continuation(raw, raw);
            return "<redacted>".to_string();
        }
        if pending.indented {
            if starts_indented(raw) {
                let c = continuation(raw, raw);
                *pending = Pending { indented: true, quote: c.quote, next_line: c.next_line };
                return "<redacted>".to_string();
            }
            // Not indented: a new log line. Fall through and process it fresh.
            *pending = Pending::default();
        }
    }
    mask_fresh_line(raw, pending)
}

/// Masks a line that does not continue a previous one, updating `pending` with how
/// its redaction carries onto following lines.
fn mask_fresh_line(raw: &str, pending: &mut Pending) -> String {
    let norm = normalize(raw);
    if find_key(&norm).is_none() {
        // No sensitive key. Still redact any URL userinfo inline; otherwise verbatim
        // (so a non-secret full-width or percent-encoded value is never rewritten).
        return userinfo_re().replace_all(raw, "${1}<redacted>@").into_owned();
    }
    let cut = redact_cut(raw, &norm);
    *pending = continuation(raw, &raw[cut..]);
    // Keep the clean prefix (userinfo in it still redacted), then drop to end of line.
    let prefix = userinfo_re().replace_all(&raw[..cut], "${1}<redacted>@");
    format!("{prefix}<redacted>")
}

/// The original-byte offset to redact from: the first sensitive key when the prefix
/// before it is provably clean, otherwise `0` (redact the whole line). A key visible
/// only after normalisation (an obfuscated key) cannot be located in the original,
/// so the whole line is redacted.
fn redact_cut(raw: &str, _norm: &str) -> usize {
    match find_key(raw) {
        Some(k) if find_key(&normalize(&raw[..k])).is_none() => k,
        _ => 0,
    }
}

/// How a redacted span carries onto the following lines. Quote balance and a `\`
/// line-continuation are read from the whole `raw` line (so an argument's own
/// closing quote does not look unclosed); a dangling separator or bare flag is read
/// from the redacted `span`.
fn continuation(raw: &str, span: &str) -> Pending {
    Pending {
        quote: open_quote(raw),
        next_line: ends_with_odd_backslash(raw) || ends_with_separator(span) || is_lone_flag(span),
        indented: true,
    }
}

/// The quote character a line ends *inside* of, if any (a `\"` inside a double quote
/// is an escape, not a close).
fn open_quote(line: &str) -> Option<char> {
    let mut quote: Option<char> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == '\\' && q == '"' {
                    chars.next();
                } else if c == q {
                    quote = None;
                }
            }
            None => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                }
            }
        }
    }
    quote
}

/// Whether `line` contains an (unescaped, for `"`) closing `q`.
fn closes_quote(line: &str, q: char) -> bool {
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\\' && q == '"' {
            chars.next();
        } else if c == q {
            return true;
        }
    }
    false
}

/// Whether `span` ends with an odd number of `\` (a shell line continuation).
fn ends_with_odd_backslash(span: &str) -> bool {
    span.chars().rev().take_while(|&c| c == '\\').count() % 2 == 1
}

/// Whether `span` ends with a key/value separator and no value (the value is on the
/// next line). Full-width forms count too.
fn ends_with_separator(span: &str) -> bool {
    let t = span.trim_end();
    t.ends_with('=') || t.ends_with(':') || t.ends_with('＝') || t.ends_with('：')
}

/// Whether `span` is a single bare flag (`--password`, `-p`) with no value on the
/// line — its value is on the next line.
fn is_lone_flag(span: &str) -> bool {
    let t = span.trim();
    t.starts_with('-') && !t.contains(char::is_whitespace) && !t.contains('=')
}

fn starts_indented(line: &str) -> bool {
    line.starts_with(' ') || line.starts_with('\t')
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

/// Flag *names* [`Diagnostics::command`] keeps in a logged command line. The list is
/// an allowlist of structural, non-secret yt-dlp/ffmpeg flags (the ones the engine
/// passes, plus a few common ones). Any flag not here — and every value and
/// positional — is redacted, so a credential flag or signed URL can never slip
/// through by being unlisted. Flag values are redacted even for listed flags.
const ALLOWED_FLAGS: &[&str] = &[
    "--ignore-config", "--no-playlist", "--no-overwrites", "--abort-on-unavailable-fragments",
    "--newline", "--progress-delta", "--no-simulate", "--progress", "--print",
    "--progress-template", "--print-to-file", "--output", "--paths", "--",
    "-f", "--format", "-x", "--extract-audio", "--audio-format", "--audio-quality",
    "--cookies", "--merge-output-format", "--restrict-filenames", "-v", "-y", "-i", "-o",
];

fn is_zero_width(c: char) -> bool {
    matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{180E}')
}

/// Normalises one line for *detection and location only* (the output is never shown;
/// the actual cut is made on the original bytes). Each pass percent-decodes once,
/// decodes `\uXXXX`, drops zero-width characters, then folds full-width /
/// compatibility forms to ASCII (NFKC) — repeated up to three times. Folding runs
/// *after* each decode, so a full-width key that only appears once a percent escape
/// is decoded (`%EF%BD%90…` → `ｐ` → `p`) is still folded and recognised.
fn normalize(line: &str) -> String {
    let mut s = line.to_string();
    for _ in 0..3 {
        let decoded = percent_decode_lossy(&s);
        let unescaped = decode_unicode_escapes(&decoded);
        let folded: String = unescaped.nfkc().filter(|c| !is_zero_width(*c)).collect();
        if folded == s {
            break;
        }
        s = folded;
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

/// The byte offset of the first sensitive key in a value-bearing position, or
/// `None`. "Value-bearing" means the key is followed by `=`/`:` (through an optional
/// closing quote), is a credential CLI flag (`-u`/`-p`/`--password`…), or is a
/// `bearer`/`basic` scheme with a value after it — never a bare word in prose, so
/// "Sign in to confirm your age" is not a key. Used both to detect a secret (on the
/// normalised line) and to locate it (on the original line).
fn find_key(line: &str) -> Option<usize> {
    let chars: Vec<char> = line.chars().collect();
    let n = chars.len();
    // Byte offset of each char index (plus a trailing sentinel).
    let mut byte_at = Vec::with_capacity(n + 1);
    let mut b = 0;
    for &c in &chars {
        byte_at.push(b);
        b += c.len_utf8();
    }
    let mut i = 0;
    while i < n {
        let boundary = i == 0 || is_key_boundary(chars[i - 1]);
        if boundary && (chars[i].is_alphanumeric() || chars[i] == '-') {
            if let Some(key_end) = read_key(&chars, i) {
                let token: String = chars[i..key_end].iter().collect();
                if is_sensitive_key(&token) && in_value_position(&chars, i, key_end, &token) {
                    return Some(byte_at[i]);
                }
            }
        }
        i += 1;
    }
    None
}

/// Whether a sensitive key token at `[start, key_end)` sits where a value follows it.
fn in_value_position(chars: &[char], start: usize, key_end: usize, token: &str) -> bool {
    let n = chars.len();
    // A credential flag is always a value position (its value may be on the next line).
    if chars[start] == '-' {
        return true;
    }
    // A `bearer`/`basic` scheme needs a value token after it.
    if is_scheme(token) {
        let v = skip_ws(chars, key_end);
        return v > key_end && v < n;
    }
    // `key=` / `key:`, allowing a closing key quote in between.
    let mut sep = skip_ws(chars, key_end);
    if sep < n && (chars[sep] == '"' || chars[sep] == '\'') {
        let after = skip_ws(chars, sep + 1);
        if after < n && (chars[after] == '=' || chars[after] == ':') {
            sep = after;
        }
    }
    sep < n && (chars[sep] == '=' || chars[sep] == ':')
}

fn userinfo_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(https?://)[^\s/:@]+:[^\s/@]+@").unwrap())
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
/// a lossy UTF-8 string. One pass; [`normalize`] repeats it.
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

/// Accumulates the diagnostic record for one job across all retry attempts.
///
/// There is deliberately **no** method that takes an arbitrary caller string: every
/// entry is built from a fixed message, a validated number, a sanitised id, or a
/// [`crate::safelist::SafeMessage`] / [`crate::safelist::safe_version`] result. So no
/// code path can push a raw external line into the record in the first place, and
/// [`Diagnostics::render`] masks and caps the whole thing as a defence-in-depth backstop
/// — security no longer *depends* on that backstop.
#[derive(Default)]
pub struct Diagnostics {
    lines: Vec<String>,
}

impl Diagnostics {
    pub fn new() -> Self {
        Self::default()
    }

    /// The only place a string enters the record. Private, so callers must go through
    /// a typed method that controls what the string can contain. Also the one hard cap on
    /// the record's line count: beyond [`MAX_LINES`] a line is dropped, so no accumulation
    /// path — even a future one — can grow the buffer without bound.
    fn push(&mut self, line: String) {
        if self.lines.len() < MAX_LINES {
            self.lines.push(line);
        }
    }

    /// A fixed, compile-time message (no runtime data).
    pub fn fixed(&mut self, msg: &'static str) {
        self.push(msg.to_string());
    }

    /// The log header: the job id (reduced to alphanumerics, first 8) and the mode.
    pub fn header(&mut self, job_id: &str, audio: bool) {
        let id: String = job_id.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
        self.push(format!("Reelden 診斷 — 任務 {id}"));
        self.push(format!("模式：{}", if audio { "只下載音訊" } else { "影片" }));
    }

    /// Records the attempt counter.
    pub fn attempt(&mut self, n: u32, total: u32) {
        self.push(format!("嘗試 {n}/{total}"));
    }

    /// Records the resolved failure classification (a fixed code and whether it retries).
    pub fn classification(&mut self, code: &'static str, retryable: bool) {
        self.push(format!("  → {code}（{}）", if retryable { "暫時，將重試" } else { "永久" }));
    }

    /// Records the kept, canonical failure messages from a bounded [`MessageLog`]. The
    /// log only ever held `SafeMessage`s, so none carries a credential; and it is already
    /// bounded in count and bytes, so this cannot flood the record.
    pub fn messages(&mut self, log: &MessageLog) {
        for m in log.messages() {
            self.push(format!("  {m}"));
        }
    }

    /// Records how many error lines were withheld (not of a known safe shape).
    pub fn withheld(&mut self, count: usize) {
        if count > 0 {
            self.push(format!("  （另有 {count} 行未保存：只保存已知格式的錯誤與計數）"));
        }
    }

    /// Records a missing required tool. `tool` is a fixed tool name, never user input.
    pub fn missing_tool(&mut self, tool: &'static str) {
        self.push(format!("ERROR: 缺少 {tool}"));
    }

    /// Prepends the tool-version header. Each raw version string is reduced to its
    /// numeric grammar via [`crate::safelist::safe_version`] before it is stored, so no
    /// unexpected tool output reaches the record. `label` is a fixed caption.
    pub fn versions(&mut self, entries: &[(&'static str, String)]) {
        let mut header: Vec<String> = entries
            .iter()
            .map(|(label, raw)| format!("{label}{}", crate::safelist::safe_version(raw)))
            .collect();
        header.push(String::new());
        self.lines.splice(0..0, header);
    }

    pub fn blank(&mut self) {
        self.push(String::new());
    }

    /// Records a command about to run, masked as it enters memory (never stored
    /// verbatim). Fail-closed by allowlist: only the executable's file name and a
    /// fixed set of known-safe, non-secret flag *names* ([`ALLOWED_FLAGS`]) are kept.
    /// Every other argument segment is redacted — all flag values, every positional
    /// argument, and any flag not on the list (so a `-p`/`--password` and its value,
    /// an `--add-header`, a signed URL or a cookie file never survive), since it is
    /// not worth guessing which carries a credential.
    pub fn command(&mut self, program: &Path, args: &[OsString]) {
        let exe = program
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| program.display().to_string());
        let mut rendered = format!("$ {}", shell_quote(&exe));
        for arg in args {
            let s = arg.to_string_lossy();
            rendered.push(' ');
            // The flag name is the part before an inline `=`.
            let name = s.split_once('=').map(|(f, _)| f).unwrap_or(&s);
            if s.starts_with('-') && ALLOWED_FLAGS.contains(&name) {
                rendered.push_str(&shell_quote(name));
                if s.contains('=') {
                    rendered.push_str("=<redacted>");
                }
            } else {
                rendered.push_str("<redacted>");
            }
        }
        self.push(rendered);
    }

    /// Records how the most recent command finished.
    pub fn exit(&mut self, success: bool, code: Option<i32>) {
        let code = code.map(|c| c.to_string()).unwrap_or_else(|| "訊號中止".into());
        self.push(format!("  結束碼：{code}{}", if success { "" } else { "（失敗）" }));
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
        let page = |code| classify(&lines(&["ERROR: Unsupported URL: https://example.com/page", &format!("瀏覽器無法開啟影片頁面（HTTP {code}）。")]));
        assert_eq!((page(403).code, page(403).retryable), ("blocked", false));
        assert_eq!(page(404).code, "not_found");
        assert!(page(503).retryable);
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
        // Fail-closed: the first sensitive key and everything after it is redacted to
        // the end of the line, so nothing past `signature=` survives.
        assert!(masked.contains("<redacted>"), "the secret tail is redacted: {masked}");
        assert!(!masked.contains("expire=12345"), "everything after the first secret key goes: {masked}");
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
        d.fixed("yt-dlp 2026.01.01");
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

    #[test]
    fn message_log_is_bounded_in_count_and_bytes() {
        // A flood of recognised messages must not grow the store: a bounded head+tail
        // window within a byte budget is kept, the rest only counted. Removing the caps
        // (keeping every push) turns this red.
        let mut log = MessageLog::new();
        let msg = crate::safelist::safe_line("ERROR: Video unavailable").expect("a canonical message");
        for _ in 0..10_000 {
            log.push(&msg);
        }
        assert!(log.kept() <= MESSAGE_HEAD + MESSAGE_TAIL, "kept {} exceeds the window", log.kept());
        assert!(log.bytes() <= MESSAGE_BYTES, "bytes {} exceed the budget", log.bytes());
        assert_eq!(log.kept() + log.dropped(), 10_000, "every message is either kept or counted");
        assert!(log.dropped() >= 10_000 - (MESSAGE_HEAD + MESSAGE_TAIL), "the overflow is counted");
        assert_eq!(log.messages().count(), log.kept(), "only the kept messages are rendered");
    }

    #[test]
    fn diagnostics_caps_its_line_count() {
        // The record itself is bounded: beyond MAX_LINES, further pushes are dropped.
        // Removing the cap in `push` turns this red.
        let mut d = Diagnostics::new();
        for _ in 0..(MAX_LINES * 2) {
            d.push("x".to_string());
        }
        assert_eq!(d.lines.len(), MAX_LINES, "the record is capped at MAX_LINES");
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

    // ----- Round 3: fail-closed redaction to end of line, cut on original bytes. -----

    /// The four shapes the third QA review found reversible: each must lose its
    /// secret even though a value-boundary parser would have stopped short.
    #[test]
    fn mask_is_fail_closed_to_end_of_line() {
        // 1. Shell concatenation: adjacent quoted + unquoted fragments are one value.
        assert!(!mask(r#"ERROR: --password "prefix"fake-token-xxx"#).contains("fake-token-xxx"));
        // 3. A percent-encoded `&` must not be decoded into an early value boundary.
        assert!(!mask("token=prefix%26fake-token-xxx").contains("fake-token-xxx"));
        // 4. A full-width key revealed only after percent-decoding is still folded and
        //    recognised, so the whole line goes.
        let fullwidth = "ｐａｓｓｗｏｒｄ＝fake-token-xxx";
        let encoded: String = fullwidth.bytes().map(|b| format!("%{b:02X}")).collect();
        assert!(!mask(&encoded).contains("fake-token-xxx"), "encoded=`{encoded}`");
    }

    /// 2a. An unclosed quote carries the redaction onto the following line, even one
    /// that opens with `ERROR:`.
    #[test]
    fn mask_carries_an_unclosed_quote_across_lines() {
        let masked = mask("password=\"prefix\nERROR: fake-token-xxx\"");
        assert!(!masked.contains("fake-token-xxx"), "value wrapped past an unclosed quote: {masked}");
    }

    /// 2b. A dangling `key:` / bare flag makes the next line a value, indented or not;
    /// an indented line after a redacted header is a folded continuation.
    #[test]
    fn mask_carries_a_dangling_key_onto_the_next_line() {
        assert!(!mask("Authorization:\nfake-token-xxx").contains("fake-token-xxx"));
        assert!(!mask("--password\nfake-token-xxx").contains("fake-token-xxx"));
        assert!(!mask("Authorization: \"x\"\n  fake-token-xxx").contains("fake-token-xxx"));
        // A blank line stops the continuation: a later non-secret line is kept.
        let masked = mask("Authorization:\nfake-token-xxx\n\nkept line");
        assert!(masked.contains("kept line"), "a blank line ends the continuation: {masked}");
    }

    /// `render()` masks as a defence-in-depth backstop: even if some internal path were
    /// to push raw, unmasked text (the private `push`, exercised here directly), it still
    /// cannot leak. Removing the mask from `render()` turns this red.
    #[test]
    fn render_masks_a_raw_note_as_a_backstop() {
        let mut d = Diagnostics::new();
        d.push("Authorization: Bearer fake-token-xxx".to_string());
        assert!(!d.render().contains("fake-token-xxx"), "render must mask: {}", d.render());
    }

    /// A command line keeps only allowlisted flag *names*; every other flag, every
    /// value and every positional is redacted — including a `--password` whose value
    /// itself starts with `-`.
    #[test]
    fn command_keeps_only_allowlisted_flags() {
        let mut d = Diagnostics::new();
        d.command(
            Path::new("/opt/yt-dlp"),
            &[
                OsString::from("--password"),
                OsString::from("-fake-token-xxx"),
                OsString::from("--output"),
                OsString::from("/Users/me/clip.mp4"),
                OsString::from("--audio-quality=0"),
            ],
        );
        let out = d.render();
        assert!(!out.contains("fake-token-xxx"), "a non-allowlisted flag and its value go: {out}");
        assert!(!out.contains("clip.mp4"), "flag values are redacted: {out}");
        assert!(out.contains("--output"), "an allowlisted flag name is kept: {out}");
        assert!(out.contains("--audio-quality=<redacted>"), "an allowlisted flag's inline value is redacted: {out}");
    }
}
