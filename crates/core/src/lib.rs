//! explorer-core: file system domain logic for the Explorer app.
//!
//! This crate deliberately has **no UI dependencies** so it can be unit tested
//! in isolation and reused from background threads.

use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::{bail, Context as _, Result};

pub mod ops;

/// One row in the file list.
///
/// Cheap to clone (names + numbers only); the full path is kept so callers
/// never need to re-join it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub kind: EntryKind,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub hidden: bool,
    /// `.app`, `.dmg`, `.png` … lower-cased, without the dot. Empty if none.
    pub extension: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Directory,
    File,
    /// Something we could not stat (broken symlink, permission denied…).
    Unknown,
}

impl FileEntry {
    /// Finder-style size, e.g. `4 KB`, `1.2 MB`. Directories show `--`.
    pub fn human_size(&self) -> String {
        match self.kind {
            EntryKind::Directory => "--".to_string(),
            _ => format_size(self.size),
        }
    }
}

/// Binary (base-1024) size formatting, like Finder's default.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit: usize = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let unit = UNITS[unit];
    if value < 10.0 {
        format!("{value:.1} {unit}")
    } else {
        format!("{value:.0} {unit}")
    }
}

/// Read one directory and return its entries sorted Finder-style:
/// directories first, then files, both case-insensitive by name.
///
/// Unreadable entries are skipped rather than failing the whole listing;
/// only failure to open `dir` itself is an error.
pub fn read_dir(dir: &Path, show_hidden: bool) -> Result<Vec<FileEntry>> {
    let iter = fs::read_dir(dir).with_context(|| format!("cannot open {}", dir.display()))?;
    let mut entries: Vec<FileEntry> = iter
        .filter_map(|item| match item {
            Ok(entry) => Some(FileEntry::from_dir_entry(&entry)),
            Err(_) => None,
        })
        .filter(|e| show_hidden || !e.hidden)
        .collect();
    sort_entries(&mut entries);
    Ok(entries)
}

/// In-place Finder-style sort. Kept `pub` so the UI can re-sort cached lists
/// without touching the disk.
pub fn sort_entries(entries: &mut [FileEntry]) {
    entries.sort_by(|a, b| {
        let dir_a = a.kind == EntryKind::Directory;
        let dir_b = b.kind == EntryKind::Directory;
        dir_b
            .cmp(&dir_a)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
}

impl FileEntry {
    fn from_dir_entry(entry: &fs::DirEntry) -> Self {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();

        // Follow symlinks like Finder does; fall back to the link itself if
        // the target is gone.
        let meta = match entry.metadata() {
            Ok(m) => Some(m),
            Err(_) => fs::symlink_metadata(&path).ok(),
        };

        let (kind, size, modified) = match meta {
            Some(m) => (
                if m.is_dir() {
                    EntryKind::Directory
                } else if m.is_file() {
                    EntryKind::File
                } else {
                    EntryKind::Unknown
                },
                m.len(),
                m.modified().ok(),
            ),
            None => (EntryKind::Unknown, 0, None),
        };

        let extension = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();

        let hidden = is_hidden_name(&name);
        Self {
            name,
            path,
            kind,
            size,
            modified,
            hidden,
            extension,
        }
    }
}

/// Dot-prefixed names are hidden on macOS.
///
/// TODO: also honour the macOS "hidden" Finder flag (`UF_HIDDEN`) and the
/// `.hidden` file convention used by some tools.
pub fn is_hidden_name(name: &str) -> bool {
    name.starts_with('.') && name != "." && name != ".."
}

/// Finder-style modification timestamp in local time, e.g. `Nov 27, 2026 14:19`.
///
/// Falls back to `—` when the time is unknown or out of range.
pub fn format_modified(modified: Option<SystemTime>) -> String {
    use chrono::{DateTime, Local};
    modified
        .map(|t| {
            DateTime::<Local>::from(t)
                .naive_local()
                .format("%b %d, %Y %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "—".to_string())
}

/// Ensure a path exists and is a directory, otherwise return a helpful error.
pub fn ensure_dir(path: &Path) -> Result<()> {
    let meta = fs::metadata(path).with_context(|| format!("cannot stat {}", path.display()))?;
    if !meta.is_dir() {
        bail!("{} is not a directory", path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("explorer-core-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn format_size_uses_binary_units() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1024), "1.0 KB");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(10 * 1024 * 1024), "10 MB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024), "3.0 GB");
    }

    #[test]
    fn hidden_names() {
        assert!(is_hidden_name(".DS_Store"));
        assert!(is_hidden_name(".config"));
        assert!(!is_hidden_name("file.txt"));
        assert!(!is_hidden_name("."));
    }

    #[test]
    fn read_dir_sorts_dirs_first_then_case_insensitive() {
        let dir = tmp_dir("sort");
        fs::create_dir(dir.join("zeta-dir")).unwrap();
        fs::write(dir.join("Alpha.txt"), b"a").unwrap();
        fs::write(dir.join("bravo.md"), b"b").unwrap();
        fs::write(dir.join(".hidden"), b"h").unwrap();

        let names: Vec<String> = read_dir(&dir, false)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["zeta-dir", "Alpha.txt", "bravo.md"]);

        let names: Vec<String> = read_dir(&dir, true)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["zeta-dir", ".hidden", "Alpha.txt", "bravo.md"]);

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_dir_reports_sizes_and_kinds() {
        let dir = tmp_dir("meta");
        fs::write(dir.join("a.bin"), [0u8; 2048]).unwrap();
        let entries = read_dir(&dir, false).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, EntryKind::File);
        assert_eq!(entries[0].size, 2048);
        assert_eq!(entries[0].extension, "bin");
        assert!(entries[0].modified.is_some());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn format_modified_handles_known_and_missing() {
        assert_eq!(format_modified(None), "—");
        let t = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let s = format_modified(Some(t));
        assert!(s.contains("2001"), "{s}");
        // e.g. "Sep 09, 2001 09:46" — exact date depends on the local timezone.
        assert_eq!(s.len(), "Sep 09, 2001 09:46".len());
    }

    #[test]
    fn read_dir_missing_dir_is_error() {
        let err = read_dir(Path::new("/definitely/not/here"), false);
        assert!(err.is_err());
    }
}
