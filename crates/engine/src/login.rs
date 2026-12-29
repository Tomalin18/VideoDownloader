//! The owner's own website sign-ins, imported as a Netscape `cookies.txt`.
//!
//! Kept in one owner-only file on this computer. Values are never returned by the API
//! or logged, and a download is only ever handed the cookies of the site it is for.
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use url::Url;

/// Largest accepted import, and how many sites it may cover: a whole-browser export
/// would also carry mail and bank sessions, so it is refused rather than stored.
pub const MAX_BYTES: usize = 512 * 1024;
const MAX_SITES: usize = 10;
const HEADER: &str = "# Netscape HTTP Cookie File\n";

/// The site a host belongs to, with names of the same service folded together.
fn site(host: &str) -> Option<String> {
    let host = host.trim_start_matches('.').trim_end_matches('.').to_ascii_lowercase();
    let labels: Vec<&str> = host.split('.').collect();
    let valid = |l: &&str| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if labels.len() < 2 || !labels.iter().all(|l| valid(&l)) || labels[labels.len() - 1].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let second = labels[labels.len() - 2];
    let shared = labels[labels.len() - 1].len() == 2 && matches!(second, "co" | "com" | "net" | "org" | "ac" | "ne" | "or" | "go" | "gov" | "edu");
    let take = if shared { 3 } else { 2 };
    if labels.len() < take {
        return None;
    }
    let name = labels[labels.len() - take..].join(".");
    Some(match name.as_str() {
        "youtu.be" => "youtube.com",
        "twitter.com" => "x.com",
        "b23.tv" => "bilibili.com",
        "fb.watch" => "facebook.com",
        "instagr.am" => "instagram.com",
        _ => return Some(name),
    }.into())
}

fn file(state: &Path) -> PathBuf {
    state.join("site-logins.txt")
}

/// `(site, cookie line)` for every well-formed line; anything else is dropped.
fn parse(text: &str) -> Vec<(String, String)> {
    text.trim_start_matches('\u{feff}').lines().filter_map(|line| {
        let line = line.trim_end_matches('\r');
        let fields: Vec<&str> = line.strip_prefix("#HttpOnly_").unwrap_or(line).split('\t').collect();
        let flag = |v: &str| matches!(v, "TRUE" | "FALSE");
        if fields.len() != 7 || !flag(fields[1]) || !flag(fields[3]) || fields[5].is_empty() || line.chars().any(|c| c.is_control() && c != '\t') {
            return None;
        }
        Some((site(fields[0])?, line.to_string()))
    }).collect()
}

fn read(state: &Path) -> Vec<(String, String)> {
    std::fs::read_to_string(file(state)).map(|text| parse(&text)).unwrap_or_default()
}

/// Creates `path` readable by this user only; fails if it already exists.
fn create(path: &Path, lines: &[(String, String)]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut out = options.open(path)?;
    out.write_all(HEADER.as_bytes())?;
    for (_, line) in lines {
        writeln!(out, "{line}")?;
    }
    out.sync_all()
}

fn temporary(state: &Path) -> PathBuf {
    state.join(format!("site-login-{}.tmp", video_core::devices::token(16)))
}

fn write(state: &Path, lines: &[(String, String)]) -> Result<(), &'static str> {
    let part = Session(temporary(state));
    create(&part.0, lines).and_then(|()| std::fs::rename(&part.0, file(state))).map_err(|_| "state_unwritable")
}

/// Sites with a stored sign-in, by name.
pub fn sites(state: &Path) -> Vec<String> {
    read(state).into_iter().map(|(site, _)| site).collect::<BTreeSet<_>>().into_iter().collect()
}

/// Stores an import. Sites it covers are replaced; the others are kept.
pub fn import(state: &Path, text: &str) -> Result<(), &'static str> {
    let new = parse(text);
    let covered: BTreeSet<String> = new.iter().map(|(site, _)| site.clone()).collect();
    if covered.is_empty() {
        return Err("login_file_invalid");
    }
    if covered.len() > MAX_SITES {
        return Err("login_file_sites");
    }
    let mut lines: Vec<_> = read(state).into_iter().filter(|(site, _)| !covered.contains(site)).collect();
    lines.extend(new);
    write(state, &lines)
}

pub fn remove(state: &Path, site: &str) -> Result<(), &'static str> {
    let lines: Vec<_> = read(state).into_iter().filter(|(name, _)| name != site).collect();
    write(state, &lines)
}

/// A private copy for one yt-dlp run, deleted when dropped. yt-dlp rewrites the file
/// it is given, so parallel downloads must not share one.
pub struct Session(PathBuf);

impl Session {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The cookies for `url`'s own site, or `None` when there is no sign-in for it.
pub fn session(state: Option<&Path>, url: &str) -> Option<Session> {
    let state = state?;
    let wanted = site(Url::parse(url).ok()?.host_str()?)?;
    let lines: Vec<_> = read(state).into_iter().filter(|(name, _)| *name == wanted).collect();
    if lines.is_empty() {
        return None;
    }
    let session = Session(temporary(state));
    create(&session.0, &lines).ok()?;
    Some(session)
}

/// Removes copies left behind by a crash.
pub fn clean(state: &Path) {
    for entry in std::fs::read_dir(state).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("site-login-") && name.ends_with(".tmp") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(domain: &str, value: &str) -> String {
        format!("{domain}\tTRUE\t/\tTRUE\t0\tsid\t{value}\n")
    }

    #[test]
    fn a_download_only_gets_its_own_sites_cookies() {
        let state = std::env::temp_dir().join(format!("reelden-login-{}", video_core::devices::token(8)));
        std::fs::create_dir_all(&state).unwrap();
        import(&state, &(HEADER.to_string() + &cookie(".vimeo.com", "one") + &cookie("#HttpOnly_.twitter.com", "two"))).unwrap();
        import(&state, &cookie(".vimeo.com", "three")).unwrap();
        assert_eq!(sites(&state), ["vimeo.com", "x.com"]);

        let copy = session(Some(&state), "https://player.vimeo.com/video/1").unwrap();
        let text = std::fs::read_to_string(copy.path()).unwrap();
        assert!(text.contains("three") && !text.contains("one") && !text.contains("two"), "{text}");
        #[cfg(unix)]
        for path in [copy.path().to_path_buf(), file(&state)] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let path = copy.path().to_path_buf();
        drop(copy);
        assert!(!path.exists());
        assert!(session(Some(&state), "https://x.com/a/status/1").is_some());
        for other in ["https://notvimeo.com/1", "https://vimeo.com.example.org/1", "https://1.1.1.1/"] {
            assert!(session(Some(&state), other).is_none(), "{other}");
        }

        assert_eq!(import(&state, "<html>").unwrap_err(), "login_file_invalid");
        let many: String = (0..11).map(|i| cookie(&format!("site{i}.com"), "x")).collect();
        assert_eq!(import(&state, &many).unwrap_err(), "login_file_sites");
        remove(&state, "vimeo.com").unwrap();
        assert_eq!(sites(&state), ["x.com"]);
        let _ = std::fs::remove_dir_all(state);
    }
}
