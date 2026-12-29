//! Public share links, platform-specific preferences and stable per-video identity.
use crate::net;
use regex::Regex;
use std::sync::OnceLock;
use url::Url;

fn domain(host: &str, site: &str) -> bool {
    host == site || host.strip_suffix(site).is_some_and(|s| s.ends_with('.'))
}

pub fn links(text: &str, single_video: bool) -> Result<Vec<Url>, &'static str> {
    static LINK: OnceLock<Regex> = OnceLock::new();
    let re =
        LINK.get_or_init(|| Regex::new(r#"(?i)https?://[^\s<>"「」【】《》，。！？、]+"#).unwrap());
    let mut result = Vec::new();
    for m in re.find_iter(text) {
        let raw = m
            .as_str()
            .trim_end_matches(['.', ',', '!', ';', '：', '）', '’', '”']);
        let raw = if raw.matches(')').count() > raw.matches('(').count() {
            raw.trim_end_matches(')')
        } else {
            raw
        };
        let mut url = net::parse_url(raw).map_err(|_| "invalid")?;
        if single_video
            && domain(url.host_str().unwrap_or(""), "youtube.com")
            && url.path() == "/watch"
        {
            if let Some(id) = param(&url, "v") {
                if valid_id(&id) {
                    url.set_query(None);
                    url.query_pairs_mut().append_pair("v", &id);
                }
            }
        }
        if !result.contains(&url) {
            result.push(url);
        }
        if result.len() > 30 {
            return Err("too_many");
        }
    }
    if result.is_empty() {
        return Err("invalid");
    }
    Ok(result)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn param(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

pub fn identity(url: &Url) -> String {
    let host = url.host_str().unwrap_or("");
    let path: Vec<_> = url.path_segments().into_iter().flatten().collect();
    let id = match path.as_slice() {
        [v, ..] if domain(host, "youtu.be") => Some(("yt", v.to_string())),
        ["watch"] if domain(host, "youtube.com") => param(url, "v").map(|id| ("yt", id)),
        ["shorts" | "embed" | "live", v, ..] if domain(host, "youtube.com") => {
            Some(("yt", v.to_string()))
        }
        ["video", v, ..] if domain(host, "bilibili.com") && valid_id(v) => {
            let part = param(url, "p")
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(1);
            return format!("bili:{v}:{part}");
        }
        ["reel" | "reels" | "p" | "tv", v, ..] if domain(host, "instagram.com") => {
            Some(("ig", v.to_string()))
        }
        [_, "status", v, ..] if domain(host, "x.com") || domain(host, "twitter.com") => {
            Some(("x", v.to_string()))
        }
        [_, "video", v, ..] if domain(host, "tiktok.com") => Some(("tt", v.to_string())),
        ["video", v, ..] if domain(host, "douyin.com") => Some(("dy", v.to_string())),
        ["videos", v, ..] if domain(host, "twitch.tv") => Some(("vod", v.to_string())),
        ["reel", v, ..] if domain(host, "facebook.com") => Some(("fb", v.to_string())),
        ["explore", v, ..] | ["discovery", "item", v, ..] if domain(host, "xiaohongshu.com") => {
            Some(("xhs", v.to_string()))
        }
        _ => None,
    };
    if let Some((site, id)) = id.filter(|(_, v)| valid_id(v)) {
        return format!("{site}:{id}");
    }
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(url.as_str().as_bytes()))
}

pub fn requires_picker(url: &Url) -> bool {
    let h = url.host_str().unwrap_or("");
    let path = url.path().trim_matches('/');
    (domain(h, "youtube.com")
        && (path == "playlist"
            || path.starts_with('@')
            || path.starts_with("channel/")
            || path.starts_with("user/")))
        || (matches!(h, "www.twitch.tv" | "twitch.tv")
            && (!path.contains('/') || path.ends_with("/videos")))
        || (h == "space.bilibili.com")
}

// Only resolve recognised share hosts. curl follows redirects through the
// same public-address filter as yt-dlp and never writes a response body.
pub fn short(url: &Url) -> bool {
    matches!(
        url.host_str(),
        Some(
            "b23.tv"
                | "bili2233.cn"
                | "vm.tiktok.com"
                | "vt.tiktok.com"
                | "v.douyin.com"
                | "xhslink.com"
                | "www.xhslink.com"
        )
    )
}
/// Bound concurrent short-link resolution across devices. A saturated
/// resolver leaves the original URL for yt-dlp's normal redirect handling.
pub async fn expand_batch(mut urls: Vec<Url>) -> Vec<Url> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(6);
    let mut pending = Vec::new();
    for (index, url) in urls.iter().enumerate().filter(|(_, u)| short(u)) {
        let Ok(permit) = SLOTS.try_acquire() else {
            break;
        };
        let url = url.clone();
        pending.push((
            index,
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                expand(url)
            }),
        ));
    }
    for (index, task) in pending {
        if let Ok(url) = task.await {
            urls[index] = url;
        }
    }
    urls
}

pub fn expand(url: Url) -> Url {
    if !short(&url) {
        return url;
    }
    let Some(proxy) = crate::proxy::Proxy::start() else {
        return url;
    };
    let mut cmd = std::process::Command::new("curl");
    crate::proxy::scrub_proxy_env(&mut cmd);
    cmd.args([
        "-q",
        "--silent",
        "--head",
        "--location",
        "--max-redirs",
        "5",
        "--max-time",
        "6",
        "--proto",
        "=http,https",
        "--proxy",
        &proxy.url(),
        "--output",
        if cfg!(windows) { "NUL" } else { "/dev/null" },
        "--write-out",
        "%{url_effective}",
        "--",
        url.as_str(),
    ]);
    crate::media::run_for(&mut cmd, std::time::Duration::from_secs(8))
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|s| net::parse_url(&s).ok())
        .filter(|target| {
            target.host_str().is_some_and(|h| {
                [
                    "bilibili.com",
                    "tiktok.com",
                    "douyin.com",
                    "xiaohongshu.com",
                ]
                .iter()
                .any(|site| domain(h, site))
            })
        })
        .unwrap_or(url)
}

pub fn instagram(url: &str) -> bool {
    net::parse_url(url).ok().is_some_and(|u| {
        let h = u.host_str().unwrap_or("");
        ["instagram.com", "instagr.am", "cdninstagram.com"].iter().any(|site| domain(h, site))
    })
}

pub fn video_flags(url: &str) -> Vec<&'static str> {
    let Ok(url) = net::parse_url(url) else {
        return vec![];
    };
    let h = url.host_str().unwrap_or("");
    if instagram(url.as_str()) {
        return vec![
            "-f", "best[ext=mp4][vcodec^=avc1]/bestvideo[vcodec^=avc1]+bestaudio[ext=m4a]/bestvideo+bestaudio/best/bestvideo",
            "--merge-output-format", "mp4",
        ];
    }
    if [
        "x.com",
        "twitter.com",
        "facebook.com",
        "tiktok.com",
        "douyin.com",
        "xiaohongshu.com",
    ]
    .iter()
    .any(|s| domain(h, s))
    {
        vec![
            "-f",
            "best[ext=mp4][vcodec^=avc1]/bestvideo[ext=mp4]+bestaudio[ext=m4a]/best[ext=mp4]/bestvideo+bestaudio/best",
            "--merge-output-format", "mp4",
        ]
    } else if domain(h, "twitch.tv") {
        vec![
            "--format-sort",
            "res,fps,vcodec:h264",
            "--merge-output-format",
            "mp4",
        ]
    } else if ["youtube.com", "youtu.be", "bilibili.com", "vimeo.com"]
        .iter()
        .any(|s| domain(h, s))
    {
        vec![
            "--format-sort",
            "res,fps,vcodec:h264,acodec:aac",
            "--merge-output-format",
            "mp4/mkv",
            "--embed-subs",
            "--sub-langs",
            "zh.*,en.*,ja.*",
            "--sub-format",
            "vtt/srt/best",
        ]
    } else {
        vec![]
    }
}
