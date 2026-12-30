//! Library layout, folder validation and crash-safe publishing of downloads.

use regex::Regex;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{OnceLock, RwLock};

pub const VIDEO_TYPES: [(&str, &str); 5] = [
    ("mp4", "video/mp4"),
    ("m4v", "video/mp4"),
    ("webm", "video/webm"),
    ("mov", "video/quicktime"),
    ("ogv", "video/ogg"),
];

/// Audio containers a browser and AVPlayer can play directly. Audio-only
/// downloads standardise on m4a; mp3/aac cover files imported by hand.
pub const AUDIO_TYPES: [(&str, &str); 3] = [
    ("m4a", "audio/mp4"),
    ("mp3", "audio/mpeg"),
    ("aac", "audio/aac"),
];

pub fn video_type(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_lowercase();
    VIDEO_TYPES.iter().find(|(ext, _)| *ext == extension).map(|(_, mime)| *mime)
}

pub fn audio_type(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_lowercase();
    AUDIO_TYPES.iter().find(|(ext, _)| *ext == extension).map(|(_, mime)| *mime)
}

/// Mime type for a file that can be streamed and played directly (video or audio).
pub fn media_type(path: &Path) -> Option<&'static str> {
    video_type(path).or_else(|| audio_type(path))
}

pub fn playable(name: &str) -> bool {
    media_type(Path::new(name)).is_some()
}

/// Where videos live. `library` mode accepts any folder; volume mode keeps the
/// original layout `<volume>/Videos` and requires the disk to be mounted.
#[derive(Debug)]
pub struct Layout {
    pub disk: PathBuf,
    pub videos: PathBuf,
    /// Per-job temporary download folders.
    pub root: PathBuf,
    pub library_mode: bool,
    taxonomy: RwLock<Taxonomy>,
}

/// The library's top-level categories (in display order) and the default `category/folder`.
#[derive(Debug, Clone, Default)]
pub struct Taxonomy {
    pub categories: Vec<String>,
    pub unfiled: String,
}

/// Whether `name` may be a category or folder title: one visible path component.
pub fn valid_title(name: &str) -> bool {
    !(name.is_empty()
        || name.starts_with('.')
        || name.trim() != name
        || name.eq_ignore_ascii_case("web")
        || name.len() > 120
        || name.chars().any(|c| matches!(c, '/' | '\\' | ':') || (c as u32) < 32 || c as u32 == 0x7f))
}

/// Finder and other tools leave these next to real files.
pub fn hidden_entry(name: &str) -> bool {
    name.starts_with('.') || name.eq_ignore_ascii_case("Thumbs.db") || name.eq_ignore_ascii_case("desktop.ini")
}

/// Resolves symlinks of the existing part of a path, keeping the rest as-is.
pub fn resolve(path: &Path) -> PathBuf {
    if let Ok(resolved) = path.canonicalize() {
        return resolved;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => resolve(parent).join(name),
        _ => path.to_path_buf(),
    }
}

pub(crate) fn is_symlink(path: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else { return false };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions can redirect a recursive scan just like symbolic links.
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

#[cfg(unix)]
fn is_mount(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (Ok(own), Ok(parent)) = (fs::metadata(path), fs::metadata(path.join(".."))) else {
        return false;
    };
    own.dev() != parent.dev() || own.ino() == parent.ino()
}

#[cfg(not(unix))]
fn is_mount(path: &Path) -> bool {
    path.is_dir()
}

#[cfg(unix)]
fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { libc::access(c_path.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(not(unix))]
fn writable(path: &Path) -> bool {
    fs::metadata(path).map(|m| !m.permissions().readonly()).unwrap_or(false)
}

impl Layout {
    pub fn new(library: Option<PathBuf>, volume: PathBuf, categories: Vec<String>, unfiled: String) -> Self {
        let library_mode = library.is_some();
        let disk = library.unwrap_or(volume);
        let videos = if library_mode { disk.clone() } else { disk.join("Videos") };
        let root = videos.join("Web");
        Self { disk, videos, root, library_mode, taxonomy: RwLock::new(Taxonomy { categories, unfiled }) }
    }

    pub fn categories(&self) -> Vec<String> {
        self.taxonomy.read().unwrap().categories.clone()
    }

    pub fn unfiled(&self) -> String {
        self.taxonomy.read().unwrap().unfiled.clone()
    }

    pub fn set_taxonomy(&self, taxonomy: Taxonomy) {
        *self.taxonomy.write().unwrap() = taxonomy;
    }

    pub fn disk_ready(&self) -> bool {
        let present = if self.library_mode { self.disk.is_dir() } else { is_mount(&self.disk) };
        present && writable(&self.disk) && resolve(&self.root).starts_with(resolve(&self.disk))
    }

    /// Check every component, including ancestors of a not-yet-created folder.
    pub fn safe_folder(&self, name: &str) -> Option<PathBuf> {
        let categories = self.categories();
        let mut path = self.videos.clone();
        let relative = if let Some((category, relative)) = name.split_once('/') {
            if !categories.iter().any(|c| c == category) || !valid_title(category) {
                return None;
            }
            path.push(category);
            if is_symlink(&path) {
                return None;
            }
            relative
        } else {
            if is_symlink(&path) {
                return None;
            }
            name
        };
        for (index, part) in relative.split('/').enumerate() {
            if !valid_title(part) || (index == 0 && categories.iter().any(|c| c.to_lowercase() == part.to_lowercase())) {
                return None;
            }
            let child = path.join(part);
            if is_symlink(&child) || (child.exists() && (!child.is_dir() || resolve(&child).parent() != Some(resolve(&path).as_path()))) {
                return None;
            }
            path = child;
        }
        Some(path)
    }

    /// Legacy imported entry (`library.json`), confined to the videos folder.
    pub fn archived_file(&self, file: &str) -> Option<PathBuf> {
        if Path::new(file).components().any(|c| !matches!(c, Component::Normal(_))) {
            return None;
        }
        let directory = self.videos.canonicalize().ok()?;
        let source = directory.join(file).canonicalize().ok()?;
        (source.starts_with(&directory) && source.is_file() && video_type(&source).is_some()).then_some(source)
    }
}

fn file_hash(path: &Path) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(hasher.finalize().to_vec());
        }
        hasher.update(&buffer[..read]);
    }
}

#[cfg(unix)]
fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(_: &fs::Metadata, _: &fs::Metadata) -> bool {
    false
}

pub fn same_contents(source: &Path, target: &Path) -> bool {
    let (Ok(target_meta), Ok(source_meta)) = (fs::symlink_metadata(target), fs::metadata(source)) else {
        return false;
    };
    if !target_meta.is_file() {
        return false;
    }
    same_file(&source_meta, &target_meta)
        || (source_meta.len() == target_meta.len()
            && matches!((file_hash(source), file_hash(target)), (Ok(a), Ok(b)) if a == b))
}

fn link_unsupported(error: &io::Error) -> bool {
    #[cfg(unix)]
    if let Some(code) = error.raw_os_error() {
        if [libc::ENOTSUP, libc::EOPNOTSUPP, libc::EXDEV].contains(&code) {
            return true;
        }
    }
    matches!(error.kind(), io::ErrorKind::Unsupported | io::ErrorKind::CrossesDevices)
}

/// Places `source` at `target` without ever overwriting an existing file.
/// Uses a hard link when possible, otherwise a verified copy.
pub fn copy_exclusive(source: &Path, target: &Path) -> io::Result<()> {
    match fs::hard_link(source, target) {
        Ok(()) => return Ok(()),
        Err(error) if !link_unsupported(&error) => return Err(error),
        Err(_) => {}
    }
    let parent = target.parent().ok_or_else(|| io::Error::other("no parent"))?;
    let temporary = parent.join(format!(".video-{}", video_core::devices::token(8)));
    let result = (|| {
        fs::copy(source, &temporary)?;
        if !same_contents(source, &temporary) {
            return Err(io::Error::other("video copy failed integrity verification"));
        }
        let reserved = fs::OpenOptions::new().write(true).create_new(true).open(target)?;
        if let Err(error) = fs::rename(&temporary, target) {
            let ours = match (reserved.metadata(), fs::metadata(target)) {
                (Ok(a), Ok(b)) => same_file(&a, &b),
                _ => false,
            };
            if ours {
                let _ = fs::remove_file(target);
            }
            return Err(error);
        }
        Ok(())
    })();
    let _ = fs::remove_file(&temporary);
    result
}

fn episode(url: &str) -> Option<u64> {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| Regex::new(r"(?i)(?:^|[-_/])episode[-_](\d+)(?:/|$)").unwrap());
    let path = url::Url::parse(url).ok()?.path().to_string();
    pattern.captures(&path)?.get(1)?.as_str().parse().ok()
}

/// Moves finished downloads into their library folder, naming single episodes
/// "第 N 集" and adding a suffix rather than overwriting a different file.
pub fn publish_files(layout: &Layout, directory: &Path, names: &[String], folder: &str, url: &str) -> io::Result<Vec<String>> {
    let destination = layout.safe_folder(folder).ok_or_else(|| io::Error::other("invalid folder"))?;
    fs::create_dir_all(&destination)?;
    let episode = episode(url).filter(|_| folder != layout.unfiled() && names.len() == 1);
    let tag: String = directory.file_name().and_then(|n| n.to_str()).unwrap_or("").chars().take(8).collect();
    let mut published = Vec::new();
    for name in names {
        let source = directory.join(name);
        if is_symlink(&source) || !source.is_file() {
            return Err(io::Error::other("download missing"));
        }
        let stem = match episode {
            Some(number) => format!("第 {number} 集"),
            None => source.file_stem().and_then(|s| s.to_str()).unwrap_or("video").to_string(),
        };
        let extension = source.extension().and_then(|e| e.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
        let mut placed = None;
        for attempt in 0..100 {
            let suffix = if attempt == 0 { String::new() } else { format!(" [{tag}-{attempt}]") };
            let target = destination.join(format!("{stem}{suffix}{extension}"));
            match copy_exclusive(&source, &target) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    if !same_contents(&source, &target) {
                        continue;
                    }
                }
                Err(error) => return Err(error),
            }
            placed = target.file_name().and_then(|n| n.to_str()).map(str::to_string);
            break;
        }
        published.push(placed.ok_or_else(|| io::Error::from(io::ErrorKind::AlreadyExists))?);
    }
    Ok(published)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        let dir = std::env::temp_dir().join(format!("video-layout-{}", video_core::devices::token(8)));
        fs::create_dir_all(&dir).unwrap();
        Layout::new(Some(dir), PathBuf::new(), vec!["アニメ".into(), "ビデオ".into()], "ビデオ/未分類".into())
    }

    #[test]
    fn audio_and_video_files_are_playable() {
        assert_eq!(media_type(Path::new("song.m4a")), Some("audio/mp4"));
        assert_eq!(media_type(Path::new("clip.mp4")), Some("video/mp4"));
        assert!(playable("song.m4a"), "m4a audio should be playable");
        assert!(playable("clip.MP4"), "video stays playable");
        assert!(!playable("notes.txt"), "non-media is not playable");
    }

    #[test]
    fn folders_are_confined_to_categories() {
        let layout = layout();
        assert!(layout.disk_ready());
        assert!(layout.safe_folder("ビデオ/作品").is_some());
        for bad in ["其他/作品", "ビデオ/.hidden", "ビデオ/web", "ビデオ/a:b", "ビデオ/ビデオ", "ビデオ/"] {
            assert!(layout.safe_folder(bad).is_none(), "{bad}");
        }
        assert!(layout.archived_file("../etc/passwd").is_none());
    }

    #[test]
    fn publishing_names_episodes_and_never_overwrites() {
        let layout = layout();
        let job = layout.root.join("0123456789abcdef0123456789abcdef");
        fs::create_dir_all(&job).unwrap();
        fs::write(job.join("clip.mp4"), b"one").unwrap();
        let url = "https://example.com/show/episode-07/";
        let first = publish_files(&layout, &job, &["clip.mp4".into()], "アニメ/作品", url).unwrap();
        assert_eq!(first, ["第 7 集.mp4"]);
        // Same content again: reuse. Different content: suffixed, original untouched.
        assert_eq!(publish_files(&layout, &job, &["clip.mp4".into()], "アニメ/作品", url).unwrap(), first);
        fs::remove_file(job.join("clip.mp4")).unwrap();
        fs::write(job.join("clip.mp4"), b"two").unwrap();
        let second = publish_files(&layout, &job, &["clip.mp4".into()], "アニメ/作品", url).unwrap();
        assert_eq!(second, ["第 7 集 [01234567-1].mp4"]);
        assert_eq!(fs::read(layout.videos.join("アニメ/作品/第 7 集.mp4")).unwrap(), b"one");
        let _ = fs::remove_dir_all(&layout.disk);
    }
}

/// Free and total bytes on the disk holding `path`.
pub fn space(path: &Path) -> Option<(u64, u64)> {
    Some((fs2::available_space(path).ok()?, fs2::total_space(path).ok()?))
}
