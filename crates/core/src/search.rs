//! Recursive, fuzzy file-name search inside a directory.
//!
//! Synchronous and meant to run on a background thread; results are capped
//! so a huge tree cannot stall the caller. Hidden files are skipped unless
//! asked for, and version-control internals (`.git`) are never descended
//! into because they drown out everything else.

use std::{
    path::{Path, PathBuf},
    vec,
};

use fuzzy_matcher::{skim::SkimMatcherV2, FuzzyMatcher as _};

use crate::FileEntry;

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

/// Fuzzy-search file names under `root`. An empty or whitespace-only query
/// returns nothing. Results are ordered by match score, then by path.
pub fn search(root: &Path, query: &str, opts: SearchOptions) -> Vec<SearchHit> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let matcher = SkimMatcherV2::default();
    let query_lower = query.to_lowercase();
    let mut hits: Vec<(i64, SearchHit)> = Vec::new();
    let root = root.to_path_buf();

    // Explicit stack instead of recursion so deep trees cannot overflow.
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.clone(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for item in read.flatten() {
            let entry = FileEntry::from_dir_entry(&item);
            let name = entry.name.as_str();
            if name == ".git" {
                continue;
            }
            if entry.hidden && !opts.include_hidden {
                continue;
            }
            if entry.kind == crate::EntryKind::Directory && depth < opts.max_depth {
                stack.push((entry.path.clone(), depth + 1));
            }
            let display_path = match entry.path.strip_prefix(&root) {
                Ok(rel) => rel.to_string_lossy().into_owned(),
                Err(_) => entry.path.to_string_lossy().into_owned(),
            };
            // Case-insensitive fuzzy match on the file name.
            if let Some(score) = matcher.fuzzy_match(&name.to_lowercase(), &query_lower) {
                hits.push((
                    score,
                    SearchHit {
                        entry,
                        display_path,
                    },
                ));
            }
        }
        if hits.len() >= opts.max_results * 4 {
            // Keep the best so far so memory stays bounded on huge trees.
            hits.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| a.1.display_path.cmp(&b.1.display_path))
            });
            hits.truncate(opts.max_results);
        }
    }

    hits.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.display_path.cmp(&b.1.display_path))
    });
    hits.truncate(opts.max_results);
    hits.into_iter().map(|(_, hit)| hit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
