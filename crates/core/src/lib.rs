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

pub mod ai;
pub mod ops;
pub mod search;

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
    /// Unix permission bits (`st_mode & 0o7777`). 0 when unknown.
    pub mode: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Directory,
    File,
    /// Something we could not stat (broken symlink, permission denied…).
    Unknown,
}

impl FileEntry {
    /// The modification date in the local time zone, if known.
    pub fn modified_local_date(&self) -> Option<chrono::NaiveDate> {
        use chrono::{DateTime, Local};
        self.modified
            .map(|t| DateTime::<Local>::from(t).naive_local().date())
    }

    /// Finder-style size, e.g. `4 KB`, `1.2 MB`. Directories show `--`.
    pub fn human_size(&self) -> String {
        match self.kind {
            EntryKind::Directory => "--".to_string(),
            _ => format_size(self.size),
        }
    }
}

/// Unix mode bits as `rwxr-xr-x`, like `ls -l`.
pub fn permission_string(mode: u32) -> String {
    let mut out = String::with_capacity(9);
    for group in 0..3 {
        let shift = 6 - group * 3;
        let bits = (mode >> shift) & 0o7;
        out.push(if bits & 4 != 0 { 'r' } else { '-' });
        out.push(if bits & 2 != 0 { 'w' } else { '-' });
        let x = bits & 1 != 0;
        // setuid / setgid / sticky: lowercase when x is also set, else upper.
        const SPECIAL: [char; 3] = ['s', 's', 't'];
        let special = mode & (0o4000 >> group) != 0;
        out.push(match (x, special) {
            (true, true) => SPECIAL[group as usize],
            (false, true) => SPECIAL[group as usize].to_ascii_uppercase(),
            (true, false) => 'x',
            (false, false) => '-',
        });
    }
    out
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

/// In-place Finder-style sort (by name, folders first). Kept `pub` so the
/// UI can re-sort cached lists without touching the disk.
pub fn sort_entries(entries: &mut [FileEntry]) {
    sort_entries_by(entries, SortKey::Name, SortOrder::Ascending);
}

/// Which column the list is sorted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Kind,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Ascending,
    Descending,
}

/// Sort by `key`, like Finder: folders always come before files (in name
/// order within the folder group); the order applies to files only. Ties fall
/// back to a case-insensitive name comparison so the result is stable.
pub fn sort_entries_by(entries: &mut [FileEntry], key: SortKey, order: SortOrder) {
    entries.sort_by(|a, b| {
        let dir_a = a.kind == EntryKind::Directory;
        let dir_b = b.kind == EntryKind::Directory;
        if dir_a != dir_b {
            return dir_b.cmp(&dir_a);
        }
        let cmp = match key {
            // Folders sort by name for every key; files by the chosen column.
            SortKey::Name => name_cmp(a, b),
            SortKey::Size if !dir_a => a.size.cmp(&b.size).then_with(|| name_cmp(a, b)),
            SortKey::Kind if !dir_a => a.extension.cmp(&b.extension).then_with(|| name_cmp(a, b)),
            SortKey::Modified if !dir_a => a.modified.cmp(&b.modified).then_with(|| name_cmp(a, b)),
            _ => name_cmp(a, b),
        };
        match order {
            SortOrder::Ascending => cmp,
            SortOrder::Descending => cmp.reverse(),
        }
    });
}

fn name_cmp(a: &FileEntry, b: &FileEntry) -> std::cmp::Ordering {
    a.name
        .to_lowercase()
        .cmp(&b.name.to_lowercase())
        .then_with(|| a.name.cmp(&b.name))
}

impl FileEntry {
    pub(crate) fn from_dir_entry(entry: &fs::DirEntry) -> Self {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        Self::from_parts(name, path, entry.metadata().err().map(|_| ()))
    }

    /// Build an entry for an arbitrary path (used by search, which walks
    /// with a different iterator than `read_dir`).
    pub(crate) fn from_path(path: &Path) -> Self {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        Self::from_parts(name, path.to_path_buf(), None)
    }

    /// Shared constructor. `force_symlink_meta` is `Some` when the primary
    /// metadata call already failed, so we go straight to the link itself.
    fn from_parts(name: String, path: PathBuf, force_symlink_meta: Option<()>) -> Self {
        // Follow symlinks like Finder does; fall back to the link itself if
        // the target is gone.
        let meta = if force_symlink_meta.is_some() {
            fs::symlink_metadata(&path).ok()
        } else {
            match fs::metadata(&path) {
                Ok(m) => Some(m),
                Err(_) => fs::symlink_metadata(&path).ok(),
            }
        };

        let mode = meta
            .as_ref()
            .map(|m| {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    m.permissions().mode() & 0o7777
                }
                #[cfg(not(unix))]
                {
                    0
                }
            })
            .unwrap_or(0);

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
            mode,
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
    fn permission_strings_like_ls() {
        assert_eq!(permission_string(0o644), "rw-r--r--");
        assert_eq!(permission_string(0o755), "rwxr-xr-x");
        assert_eq!(permission_string(0o600), "rw-------");
        assert_eq!(permission_string(0o4755), "rwsr-xr-x");
        assert_eq!(permission_string(0o1644), "rw-r--r-T");
        assert_eq!(permission_string(0o2644), "rw-r-Sr--");
        assert_eq!(permission_string(0o1777), "rwxrwxrwt");
        assert_eq!(permission_string(0), "---------");
    }

    fn entry(name: &str, size: u64, dir: bool, modified: Option<SystemTime>) -> FileEntry {
        FileEntry {
            name: name.into(),
            path: PathBuf::from(name),
            kind: if dir {
                EntryKind::Directory
            } else {
                EntryKind::File
            },
            size,
            modified,
            hidden: false,
            extension: "bin".into(),
            mode: 0o644,
        }
    }

    #[test]
    fn sort_by_size_keeps_folders_first_and_reverses_files() {
        let mut v = vec![
            entry("z", 1, false, None),
            entry("A", 300, false, None),
            entry("m", 0, true, None),
            entry("b", 20, false, None),
        ];
        sort_entries_by(&mut v, SortKey::Size, SortOrder::Descending);
        let names: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["m", "A", "b", "z"]);
        sort_entries_by(&mut v, SortKey::Size, SortOrder::Ascending);
        let names: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["m", "z", "b", "A"]);
    }

    #[test]
    fn sort_by_modified_puts_unknown_last() {
        let t = |secs: u64| Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs));
        let mut v = vec![
            entry("none", 0, false, None),
            entry("old", 0, false, t(1)),
            entry("new", 0, false, t(2)),
        ];
        sort_entries_by(&mut v, SortKey::Modified, SortOrder::Descending);
        let names: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
        // Newest first; an unknown date sorts as oldest either way.
        assert_eq!(names, ["new", "old", "none"]);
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
