//! File operations: rename, copy, move, duplicate, new folder, trash.
//!
//! All functions are synchronous and meant to run on a background thread.
//! Every function validates its input before touching the disk and returns
//! errors with the offending path in the message.
//!
//! Conflict policy: when a destination already exists the new item gets a
//! Finder-style unique name (`name 2.ext`). A replace/keep-both dialog can be
//! layered on top later without changing these primitives.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{bail, Context as _, Result};

/// Split a file name into (stem, extension-with-dot). Dotfiles (`.gitignore`)
/// keep their leading dot as part of the stem.
pub fn split_extension(name: &str) -> (&str, &str) {
    match (name.rfind('.'), name) {
        // No dot, or the only dot is the leading one (dotfile).
        (None, _) | (Some(0), _) => (name, ""),
        (Some(i), _) => (&name[..i], &name[i..]),
    }
}

/// `name.ext` -> `name 2.ext`, then `name 3.ext`, …
pub fn uniquified_name(name: &str, attempt: u32) -> String {
    let (stem, ext) = split_extension(name);
    format!("{stem} {attempt}{ext}")
}

/// The first non-existing `dir/name`, `dir/name 2`, `dir/name 3`, …
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    (2..)
        .map(|n| dir.join(uniquified_name(name, n)))
        .find(|p| !p.exists())
        .unwrap_or(candidate)
}

/// Rename/move `from` to `to`. `to` must not exist unless it is `from` itself
/// (a no-op rename). Parent directories are not created automatically.
pub fn rename(from: &Path, to: &Path) -> Result<()> {
    if from == to {
        return Ok(());
    }
    if !from.exists() && fs::symlink_metadata(from).is_err() {
        bail!("{} does not exist", from.display());
    }
    if to.exists() {
        bail!("{} already exists", to.display());
    }
    fs::rename(from, to).with_context(|| format!("renaming {} to {}", from.display(), to.display()))
}

/// Create a new folder inside `dir`, returning its path.
pub fn new_folder(dir: &Path, base_name: &str) -> Result<PathBuf> {
    let path = unique_path(dir, base_name);
    fs::create_dir(&path).with_context(|| format!("creating {}", path.display()))?;
    Ok(path)
}

/// Recursively copy one file or directory tree into `dest`, preserving
/// permissions. Symlinks are copied as symlinks.
fn copy_tree(src: &Path, dest: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(src).with_context(|| format!("statting {}", src.display()))?;
    if meta.file_type().is_symlink() {
        let target = fs::read_link(src)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, dest)?;
        #[cfg(not(unix))]
        fs::copy(src, dest)?;
        return Ok(());
    }
    if meta.is_dir() {
        fs::create_dir_all(dest).with_context(|| format!("creating {}", dest.display()))?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_tree(&entry.path(), &dest.join(entry.file_name()))?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dest, fs::Permissions::from_mode(meta.permissions().mode()))?;
        }
        Ok(())
    } else {
        // fs::copy also copies permissions.
        fs::copy(src, dest)
            .with_context(|| format!("copying {} to {}", src.display(), dest.display()))?;
        Ok(())
    }
}

/// Outcome of a copy/move of several items.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TransferReport {
    /// Paths created (final, possibly uniquified, destinations).
    pub created: Vec<PathBuf>,
    /// Items skipped because the source vanished or could not be read.
    pub skipped: Vec<(PathBuf, String)>,
}

/// Copy each item into `dest_dir`. Existing names are kept and the new item is
/// uniquified, so nothing is ever overwritten.
pub fn copy_items(paths: &[PathBuf], dest_dir: &Path) -> Result<TransferReport> {
    crate::ensure_dir(dest_dir)?;
    let mut report = TransferReport::default();
    for src in paths {
        let Some(name) = src.file_name() else {
            report.skipped.push((src.clone(), "no file name".into()));
            continue;
        };
        // Copying a folder into itself is impossible; skip like Finder does.
        if src.is_dir() && dest_dir.starts_with(src) {
            report
                .skipped
                .push((src.clone(), "cannot copy a folder into itself".into()));
            continue;
        }
        let dest = unique_path(dest_dir, &name.to_string_lossy());
        match copy_tree(src, &dest) {
            Ok(()) => report.created.push(dest),
            Err(err) => {
                // Clean up a half-written copy so we don't leave debris.
                let _ = fs::remove_dir_all(&dest);
                report.skipped.push((src.clone(), err.to_string()));
            }
        }
    }
    Ok(report)
}

/// Move each item into `dest_dir`. Same-volume moves are a rename; crossing
/// volumes falls back to copy + delete. Nothing is overwritten.
pub fn move_items(paths: &[PathBuf], dest_dir: &Path) -> Result<TransferReport> {
    crate::ensure_dir(dest_dir)?;
    let mut report = TransferReport::default();
    for src in paths {
        let Some(name) = src.file_name() else {
            report.skipped.push((src.clone(), "no file name".into()));
            continue;
        };
        if src == dest_dir || dest_dir.starts_with(src) {
            report
                .skipped
                .push((src.clone(), "cannot move a folder into itself".into()));
            continue;
        }
        // Moving an item into the folder it already lives in is a no-op.
        if src.parent() == Some(dest_dir) {
            report
                .skipped
                .push((src.clone(), "already in this folder".into()));
            continue;
        }
        let dest = unique_path(dest_dir, &name.to_string_lossy());
        let moved = if fs::rename(src, &dest).is_ok() {
            true
        } else {
            // Different volume (or rename refused): copy, then remove source.
            copy_tree(src, &dest).is_ok() && remove_tree(src).is_ok()
        };
        if moved {
            report.created.push(dest);
        } else {
            let _ = fs::remove_dir_all(&dest);
            report.skipped.push((src.clone(), "move failed".into()));
        }
    }
    Ok(report)
}

/// Duplicate items in place (`name.ext` -> `name copy.ext`).
pub fn duplicate_items(paths: &[PathBuf]) -> Result<TransferReport> {
    let mut report = TransferReport::default();
    for src in paths {
        let Some(parent) = src.parent().map(PathBuf::from) else {
            continue;
        };
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (stem, ext) = split_extension(&name);
        let copy_name = format!("{stem} copy{ext}");
        let dest = unique_path(&parent, &copy_name);
        match copy_tree(src, &dest) {
            Ok(()) => report.created.push(dest),
            Err(err) => {
                let _ = fs::remove_dir_all(&dest);
                report.skipped.push((src.clone(), err.to_string()));
            }
        }
    }
    Ok(report)
}

fn remove_tree(path: &Path) -> Result<()> {
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
    .with_context(|| format!("removing {}", path.display()))
}

/// Number of entries directly inside `dir` (not recursive), including
/// hidden ones. 0 if the directory cannot be read.
pub fn count_items(dir: &Path) -> usize {
    fs::read_dir(dir).map(|it| it.count()).unwrap_or(0)
}

/// Move items to the macOS Trash. They stay recoverable from the Trash.
pub fn trash_items(paths: &[PathBuf]) -> Result<TransferReport> {
    let mut report = TransferReport::default();
    for path in paths {
        match trash::delete(path) {
            Ok(()) => report.created.push(path.clone()),
            Err(err) => report.skipped.push((path.clone(), err.to_string())),
        }
    }
    Ok(report)
}

/// A new folder inside `dir` named like Finder's default ("untitled folder"),
/// uniquified if one already exists.
pub fn default_new_folder_path(dir: &Path) -> PathBuf {
    unique_path(dir, "untitled folder")
}

/// Validate a new file name: non-empty, no path separators, not `.`/`..`.
pub fn validate_name(name: &str) -> Result<()> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        bail!("the name cannot be empty");
    }
    if trimmed == "." || trimmed == ".." {
        bail!("“{trimmed}” is not a valid name");
    }
    if name.contains('/') || name.contains(':') {
        bail!("the name cannot contain “/” or “:”");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("explorer-ops-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn split_extension_handles_dotfiles_and_double_ext() {
        assert_eq!(split_extension("photo.png"), ("photo", ".png"));
        assert_eq!(split_extension("archive.tar.gz"), ("archive.tar", ".gz"));
        assert_eq!(split_extension(".gitignore"), (".gitignore", ""));
        assert_eq!(split_extension("README"), ("README", ""));
    }

    #[test]
    fn unique_path_counts_up() {
        let dir = tmp("unique");
        assert_eq!(unique_path(&dir, "a.txt"), dir.join("a.txt"));
        fs::write(dir.join("a.txt"), b"").unwrap();
        assert_eq!(unique_path(&dir, "a.txt"), dir.join("a 2.txt"));
        fs::write(dir.join("a 2.txt"), b"").unwrap();
        assert_eq!(unique_path(&dir, "a.txt"), dir.join("a 3.txt"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rename_rejects_missing_and_existing() {
        let dir = tmp("rename");
        fs::write(dir.join("a"), b"a").unwrap();
        fs::write(dir.join("b"), b"b").unwrap();
        assert!(rename(&dir.join("nope"), &dir.join("x")).is_err());
        assert!(rename(&dir.join("a"), &dir.join("b")).is_err());
        rename(&dir.join("a"), &dir.join("c")).unwrap();
        assert!(dir.join("c").exists() && !dir.join("a").exists());
        // Renaming to the same path is a no-op, not an error.
        rename(&dir.join("c"), &dir.join("c")).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn new_folder_is_unique() {
        let dir = tmp("newfolder");
        let a = new_folder(&dir, "untitled folder").unwrap();
        let b = new_folder(&dir, "untitled folder").unwrap();
        assert_eq!(a, dir.join("untitled folder"));
        assert_eq!(b, dir.join("untitled folder 2"));
        assert!(b.is_dir());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn copy_items_keeps_both_on_conflict() {
        let dir = tmp("copy");
        let dest = dir.join("dest");
        fs::create_dir(&dest).unwrap();
        fs::write(dir.join("a.txt"), b"1").unwrap();
        fs::write(dest.join("a.txt"), b"old").unwrap();
        fs::create_dir_all(dir.join("sub/inner")).unwrap();
        fs::write(dir.join("sub/inner/x"), b"x").unwrap();

        let report = copy_items(&[dir.join("a.txt"), dir.join("sub")], &dest).unwrap();
        assert_eq!(report.created, [dest.join("a 2.txt"), dest.join("sub")]);
        assert!(report.skipped.is_empty());
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "old");
        assert_eq!(fs::read_to_string(dest.join("a 2.txt")).unwrap(), "1");
        assert!(dest.join("sub/inner/x").is_file());

        // A folder cannot be copied into itself.
        let report = copy_items(&[dir.join("sub")], &dir.join("sub")).unwrap();
        assert_eq!(report.skipped.len(), 1);
        assert!(report.created.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn copy_items_reports_missing_sources_without_failing() {
        let dir = tmp("copy-missing");
        let report = copy_items(&[dir.join("ghost")], &dir).unwrap();
        assert!(report.created.is_empty());
        assert_eq!(report.skipped.len(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn move_items_renames_and_skips_self_moves() {
        let dir = tmp("move");
        let dest = dir.join("dest");
        fs::create_dir(&dest).unwrap();
        fs::write(dir.join("a.txt"), b"a").unwrap();

        let report = move_items(&[dir.join("a.txt")], &dest).unwrap();
        assert_eq!(report.created, [dest.join("a.txt")]);
        assert!(!dir.join("a.txt").exists());

        // Moving an item into the folder it already lives in is skipped.
        let report = move_items(&[dest.join("a.txt")], &dest).unwrap();
        assert!(report.created.is_empty());
        assert_eq!(report.skipped.len(), 1);

        // Moving a folder into itself is skipped.
        let report = move_items(std::slice::from_ref(&dest), &dest).unwrap();
        assert_eq!(report.skipped.len(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn duplicate_names_copy_and_stay_unique() {
        let dir = tmp("dup");
        fs::write(dir.join("notes.md"), b"n").unwrap();
        fs::create_dir_all(dir.join("proj/src")).unwrap();
        fs::write(dir.join("proj/src/main.rs"), b"fn main(){}").unwrap();

        let report = duplicate_items(&[dir.join("notes.md"), dir.join("proj")]).unwrap();
        assert_eq!(
            report.created,
            [dir.join("notes copy.md"), dir.join("proj copy")]
        );
        assert_eq!(fs::read_to_string(dir.join("notes copy.md")).unwrap(), "n");
        assert!(dir.join("proj copy/src/main.rs").is_file());

        let again = duplicate_items(&[dir.join("notes.md")]).unwrap();
        assert_eq!(again.created, [dir.join("notes copy 2.md")]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn validate_name_rules() {
        assert!(validate_name("ok.txt").is_ok());
        assert!(validate_name("  ").is_err());
        assert!(validate_name(".").is_err());
        assert!(validate_name("..").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("a:b").is_err());
    }

    #[test]
    fn transfers_to_a_non_directory_fail_cleanly() {
        // e.g. the destination vanished (unmounted volume, deleted folder).
        let dir = tmp("non-dir");
        let file = dir.join("file.txt");
        fs::write(&file, b"").unwrap();
        let src = dir.join("src.txt");
        fs::write(&src, b"").unwrap();
        assert!(copy_items(std::slice::from_ref(&src), &file).is_err());
        assert!(move_items(std::slice::from_ref(&src), &file).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sources_vanishing_before_the_transfer_are_skipped_not_fatal() {
        let dir = tmp("vanish");
        let dest = dir.join("dest");
        fs::create_dir(&dest).unwrap();
        let ghost = dir.join("ghost.txt");
        let real = dir.join("real.txt");
        fs::write(&real, b"r").unwrap();
        let report = move_items(&[ghost, real], &dest).unwrap();
        assert_eq!(report.created, [dest.join("real.txt")]);
        assert_eq!(report.skipped.len(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn default_new_folder_path_is_untitled_folder() {
        let dir = tmp("default-folder");
        assert_eq!(default_new_folder_path(&dir), dir.join("untitled folder"));
        fs::remove_dir_all(&dir).unwrap();
    }
}
