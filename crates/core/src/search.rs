//! Recursive, fuzzy file-name search inside a directory.
//!
//! Synchronous and meant to run on a background thread. The walk uses the
//! `ignore` crate's parallel walker, so it is multi-threaded and honours
//! `.gitignore` files; dependency and build caches (`node_modules`, `target`,
//! …) are skipped because they would drown out everything else. Hidden files
//! are skipped unless asked for.

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
};

use fuzzy_matcher::{skim::SkimMatcherV2, FuzzyMatcher as _};

use crate::FileEntry;

/// Directories that are never descended into: dependency and build caches
/// with tens of thousands of files that nobody searches for by hand.
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    ".build",
    "Pods",
    "__pycache__",
    ".cache",
    ".next",
    ".gradle",
    ".turbo",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchOptions {
    /// Stop after this many matches.
    pub max_results: usize,
    /// Maximum directory depth below `root`.
    pub max_depth: usize,
    /// Include dot-files and dot-folders (except `.git`).
    pub include_hidden: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            max_results: 500,
            max_depth: 32,
            include_hidden: false,
        }
    }
}

/// One search hit: the entry plus the path shown to the user (relative to
/// the search root, e.g. `projects/notes/todo.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub entry: FileEntry,
    pub display_path: String,
}

/// Collect up to `max_entries` files and folders under `root` (same walk
/// rules as [`search`]), sorted by path. Used as the local index the AI
/// filter is applied to.
pub fn collect_entries(root: &Path, max_entries: usize, include_hidden: bool) -> Vec<FileEntry> {
    collect_entries_with_cap(root, max_entries, include_hidden).0
}

/// Like [`collect_entries`], but also reports whether the cap was reached
/// (i.e. the index is incomplete).
pub fn collect_entries_with_cap(
    root: &Path,
    max_entries: usize,
    include_hidden: bool,
) -> (Vec<FileEntry>, bool) {
    let mut entries: Vec<FileEntry> = Vec::new();
    let mut truncated = false;
    let mut walker = ignore::WalkBuilder::new(root);
    walker
        .hidden(!include_hidden)
        .git_ignore(true)
        .max_depth(Some(48))
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            !is_skipped_dir_name(&name)
        });
    for item in walker.build().flatten() {
        if item.depth() == 0 {
            continue;
        }
        entries.push(FileEntry::from_path(item.path()));
        if entries.len() >= max_entries {
            truncated = true;
            break;
        }
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    (entries, truncated)
}

/// Fuzzy-search file names under `root`. An empty or whitespace-only query
/// returns nothing. Results are ordered by match score, then by path.
pub fn search(root: &Path, query: &str, opts: SearchOptions) -> Vec<SearchHit> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let root = root.to_path_buf();
    let query_lower = query.to_lowercase();
    let matcher = SkimMatcherV2::default();

    // Collect candidate paths from the parallel walker over a channel, score
    // them on this thread, and stop early once we have plenty of hits.
    let (tx, rx) = mpsc::channel::<PathBuf>();
    let seen = AtomicUsize::new(0);
    let stop_after = opts.max_results * 4;
    let mut walker = ignore::WalkBuilder::new(&root);
    let builder = walker
        .hidden(!opts.include_hidden)
        .git_ignore(true)
        .max_depth(Some(opts.max_depth + 1))
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            name != ".git" && !SKIP_DIRS.contains(&name.as_ref())
        });
    builder.build_parallel().run(|| {
        let tx = tx.clone();
        let seen = &seen;
        Box::new(move |result| {
            if seen.load(Ordering::Relaxed) > stop_after {
                return ignore::WalkState::Quit;
            }
            if let Ok(entry) = result {
                if entry.depth() == 0 {
                    return ignore::WalkState::Continue;
                }
                seen.fetch_add(1, Ordering::Relaxed);
                let _ = tx.send(entry.into_path());
            }
            ignore::WalkState::Continue
        })
    });
    drop(tx);

    let mut hits: Vec<(i64, SearchHit)> = rx
        .into_iter()
        .filter_map(|path| {
            let entry = FileEntry::from_path(&path);
            let score = matcher.fuzzy_match(&entry.name.to_lowercase(), &query_lower)?;
            let display_path = match path.strip_prefix(&root) {
                Ok(rel) => rel.to_string_lossy().into_owned(),
                Err(_) => path.to_string_lossy().into_owned(),
            };
            Some((
                score,
                SearchHit {
                    entry,
                    display_path,
                },
            ))
        })
        .collect();
    hits.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.display_path.cmp(&b.1.display_path))
    });
    hits.truncate(opts.max_results);
    hits.into_iter().map(|(_, hit)| hit).collect()
}

/// Whether `path` would be descended into by [`search`].
pub fn is_skipped_dir_name(name: &str) -> bool {
    name == ".git" || SKIP_DIRS.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EntryKind;

    fn tmp(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("explorer-search-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_files_recursively_with_relative_paths() {
        let root = tmp("basic");
        std::fs::create_dir_all(root.join("projects/notes")).unwrap();
        std::fs::write(root.join("projects/notes/todo.md"), b"").unwrap();
        std::fs::write(root.join("README.md"), b"").unwrap();
        std::fs::write(root.join("other.txt"), b"").unwrap();

        let hits = search(&root, "todo", SearchOptions::default());
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].display_path, "projects/notes/todo.md");
        assert_eq!(hits[0].entry.name, "todo.md");
        assert_eq!(hits[0].entry.kind, EntryKind::File);

        let hits = search(&root, "readme", SearchOptions::default());
        assert_eq!(hits[0].display_path, "README.md");

        let hits = search(&root, "tdo", SearchOptions::default());
        assert_eq!(hits[0].entry.name, "todo.md");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn empty_query_returns_nothing() {
        let root = tmp("empty");
        std::fs::write(root.join("a.txt"), b"").unwrap();
        assert!(search(&root, "", SearchOptions::default()).is_empty());
        assert!(search(&root, "   ", SearchOptions::default()).is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn hidden_and_git_internals_are_skipped_unless_requested() {
        let root = tmp("hidden");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".config")).unwrap();
        std::fs::write(root.join(".git/secret-config"), b"").unwrap();
        std::fs::write(root.join(".config/settings-config"), b"").unwrap();
        std::fs::write(root.join("visible-config"), b"").unwrap();

        let hits = search(&root, "config", SearchOptions::default());
        let paths: Vec<&str> = hits.iter().map(|h| h.display_path.as_str()).collect();
        assert_eq!(paths, ["visible-config"]);

        let opts = SearchOptions {
            include_hidden: true,
            ..Default::default()
        };
        let hits = search(&root, "config", opts);
        let paths: Vec<&str> = hits.iter().map(|h| h.display_path.as_str()).collect();
        assert!(paths.contains(&".config/settings-config"));
        assert!(!paths.iter().any(|p| p.starts_with(".git")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn dependency_caches_are_skipped() {
        let root = tmp("caches");
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::write(root.join("node_modules/pkg/needle.js"), b"").unwrap();
        std::fs::write(root.join("needle.txt"), b"").unwrap();
        let hits = search(&root, "needle", SearchOptions::default());
        let paths: Vec<&str> = hits.iter().map(|h| h.display_path.as_str()).collect();
        assert_eq!(paths, ["needle.txt"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn missing_root_yields_no_hits_and_no_panic() {
        // e.g. an unmounted network volume.
        let hits = search(
            Path::new("/Volumes/definitely-not-mounted-xyz"),
            "anything",
            SearchOptions::default(),
        );
        assert!(hits.is_empty());
    }

    #[test]
    fn results_are_capped() {
        let root = tmp("cap");
        for i in 0..50 {
            std::fs::write(root.join(format!("findme-{i:02}.txt")), b"").unwrap();
        }
        let opts = SearchOptions {
            max_results: 10,
            ..Default::default()
        };
        assert_eq!(search(&root, "findme", opts).len(), 10);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
