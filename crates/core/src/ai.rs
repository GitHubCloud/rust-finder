//! AI semantic search: a chat model turns a natural-language request into a
//! structured filter, which is then applied to a local index of the folder.
//!
//! Nothing but the query and today's date leaves the machine — the file list
//! is never sent. Any OpenAI-compatible chat endpoint works (OpenAI, DeepSeek,
//! Moonshot, a local Ollama, …) by setting [`LlmConfig::base_url`].

use std::path::{Path, PathBuf};

use chrono::{Datelike, Local, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::{search::collect_entries, FileEntry};

/// Settings for the chat endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LlmConfig {
    pub api_key: String,
    /// OpenAI-compatible base URL, e.g. `https://api.deepseek.com/v1`.
    pub base_url: String,
    pub model: String,
}

pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_MODEL: &str = "gpt-4o-mini";

impl LlmConfig {
    pub fn is_configured(&self) -> bool {
        !self.api_key.trim().is_empty()
    }

    pub fn base_url_or_default(&self) -> &str {
        if self.base_url.trim().is_empty() {
            DEFAULT_BASE_URL
        } else {
            self.base_url.trim()
        }
    }

    pub fn model_or_default(&self) -> &str {
        if self.model.trim().is_empty() {
            DEFAULT_MODEL
        } else {
            self.model.trim()
        }
    }
}

/// The structured filter a query is turned into.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiFilter {
    /// Lower-case extensions without the dot. Empty = any kind.
    pub kinds: Vec<String>,
    /// Alternative substrings likely to appear in the file name.
    pub keywords: Vec<String>,
    /// Inclusive local-date range.
    pub after: Option<NaiveDate>,
    pub before: Option<NaiveDate>,
    /// `small` (< 1 MB), `medium` (1–100 MB), `large` (> 100 MB).
    pub size_hint: Option<String>,
    /// Folder or project names the request scoped itself to (e.g. a project
    /// directory the user mentioned). Empty = the current folder.
    pub folders: Vec<String>,
}

/// What the model may use to interpret a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchContext {
    /// The folder the user is looking at.
    pub cwd: PathBuf,
    pub today: NaiveDate,
}

impl SearchContext {
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            today: Local::now().date_naive(),
        }
    }
}

/// Upper bound on how many entries of a folder are considered.
pub const MAX_INDEX_ENTRIES: usize = 20_000;
pub const MAX_AI_RESULTS: usize = 500;

/// The system prompt sent with every request.
pub fn system_prompt(today: NaiveDate, cwd: &Path) -> String {
    format!(
        "You translate a user's file-search request into a JSON filter that is applied locally to a folder index. Reply with ONLY one JSON object, no prose, no markdown fences, matching exactly: {{\"kinds\":[...],\"keywords\":[...],\"after\":\"YYYY-MM-DD\"|null,\"before\":\"YYYY-MM-DD\"|null,\"size_hint\":\"small\"|\"medium\"|\"large\"|null,\"folders\":[...]}} Today is {today}. The user is currently in: {cwd_display}. Rules: (1) kinds: lower-case file extensions without the dot, e.g. [\"md\",\"txt\"] for markdown, [\"ppt\",\"pptx\",\"key\"] for presentations; empty array means any type. (2) keywords: 1-3 short lowercase substrings that would appear in a file NAME; give several alternatives, including both English and Chinese when the request could match either; do not include file extensions here. (3) after/before: resolve relative dates (\"yesterday\", \"last week\", \"this month\", \"昨天\", \"上周\") into inclusive local dates; leave both null unless the request has a time reference. (4) size_hint: set only when the request mentions size (\"那个很大的视频\"). (5) folders: when the user names a project, folder or directory (\"chatbot-service 里的\", \"APC Docs 目录中\", \"在 project x 里\"), put those folder names here, case-insensitive, without slashes. The app then searches inside the nearest matching folder instead of the current one. Empty array means search the current folder only. Do not be over-specific: prefer leaving a field empty over inventing constraints that could exclude the file. Examples: \"我昨天做的那个PPT\" -> {{\"kinds\":[\"ppt\",\"pptx\",\"key\"],\"keywords\":[],\"after\":\"{yesterday}\",\"before\":\"{today}\",\"size_hint\":null,\"folders\":[]}} \"chatbot-service 中的 markdown\" -> {{\"kinds\":[\"md\",\"markdown\"],\"keywords\":[],\"after\":null,\"before\":null,\"size_hint\":null,\"folders\":[\"chatbot-service\"]}} \"上个月那个很大的视频\" -> {{\"kinds\":[\"mov\",\"mp4\",\"mkv\"],\"keywords\":[],\"after\":\"{month_start}\",\"before\":\"{today}\",\"size_hint\":\"large\",\"folders\":[]}}",
        cwd_display = cwd.display(),
        yesterday = today - chrono::Duration::days(1),
        month_start = today.with_day(1).unwrap_or(today),
    )
}

/// Extract a JSON object from a model reply that may be wrapped in prose or
/// markdown fences.
pub fn extract_json(reply: &str) -> Option<&str> {
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    if end < start {
        return None;
    }
    Some(&reply[start..=end])
}

/// Parse the model's reply into a filter; unknown fields are ignored and a
/// reply without a JSON object is an error.
pub fn parse_filter(reply: &str) -> anyhow::Result<AiFilter> {
    let json = extract_json(reply).ok_or_else(|| anyhow::anyhow!("no JSON object in reply"))?;
    let mut filter: AiFilter = serde_json::from_str(json)?;
    filter.kinds = normalize_kinds(&filter.kinds);
    filter.keywords.retain(|k| !k.trim().is_empty());
    filter.folders = filter
        .folders
        .iter()
        .map(|f| f.trim().trim_matches('/').to_lowercase())
        .filter(|f| !f.is_empty())
        .collect();
    filter.folders.dedup();
    Ok(filter)
}

fn normalize_kinds(kinds: &[String]) -> Vec<String> {
    let mut out: Vec<String> = kinds
        .iter()
        .map(|k| k.trim().trim_start_matches('.').to_lowercase())
        .filter(|k| !k.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Call the chat endpoint and return the filter for `query`.
pub fn interpret(
    query: &str,
    cfg: &LlmConfig,
    context: &SearchContext,
) -> anyhow::Result<AiFilter> {
    let url = format!(
        "{}/chat/completions",
        cfg.base_url_or_default().trim_end_matches('/')
    );
    let body = serde_json::json!({
        "model": cfg.model_or_default(),
        "temperature": 0,
        "messages": [
            {"role": "system", "content": system_prompt(context.today, &context.cwd)},
            {"role": "user", "content": query}
        ]
    });
    let mut resp = ureq::post(&url)
        .header("Authorization", format!("Bearer {}", cfg.api_key.trim()))
        .header("Content-Type", "application/json")
        .config()
        .timeout_global(Some(std::time::Duration::from_secs(30)))
        .build()
        .send_json(&body)
        .map_err(|e| match e {
            ureq::Error::StatusCode(code) => anyhow::anyhow!("HTTP {code} from {url}"),
            other => anyhow::anyhow!("{other}"),
        })?;
    #[derive(Deserialize)]
    struct Reply {
        choices: Vec<ReplyChoice>,
    }
    #[derive(Deserialize)]
    struct ReplyChoice {
        message: ReplyMessage,
    }
    #[derive(Deserialize)]
    struct ReplyMessage {
        content: String,
    }
    let reply: Reply = resp.body_mut().read_json()?;
    let content = reply
        .choices
        .into_iter()
        .next()
        .map(|c| c.message.content)
        .ok_or_else(|| anyhow::anyhow!("empty reply from model"))?;
    parse_filter(&content)
}

/// How many levels above the current folder are searched for a named folder.
pub const MAX_SCOPE_UP: usize = 6;

/// Locate the folders a filter scoped itself to.
///
/// Walks up from `base` (inclusive) looking for direct children whose name
/// contains one of `folders`; the first level with a hit wins. Returns the
/// index root and the matched folder paths.
pub fn resolve_scope(base: &Path, folders: &[String]) -> Option<(PathBuf, Vec<PathBuf>)> {
    if folders.is_empty() {
        return None;
    }
    let needles: Vec<String> = folders
        .iter()
        .map(|f| f.trim().to_lowercase())
        .filter(|f| !f.is_empty())
        .collect();
    if needles.is_empty() {
        return None;
    }
    for (level, root) in base.ancestors().take(MAX_SCOPE_UP + 1).enumerate() {
        let _ = level;
        let Ok(read) = std::fs::read_dir(root) else {
            continue;
        };
        let matches: Vec<PathBuf> = read
            .flatten()
            .filter(|e| {
                e.file_type().map(|t| t.is_dir()).unwrap_or(false)
                    && needles
                        .iter()
                        .any(|n| e.file_name().to_string_lossy().to_lowercase().contains(n))
            })
            .map(|e| e.path())
            .collect();
        if !matches.is_empty() {
            return Some((root.to_path_buf(), matches));
        }
    }
    None
}

/// Cap for a single scoped folder (a project is usually small).
pub const MAX_SCOPED_ENTRIES: usize = 50_000;

/// Build the local index for `root` to apply a filter to.
pub fn build_index(root: &Path, include_hidden: bool) -> Vec<FileEntry> {
    collect_entries(root, MAX_INDEX_ENTRIES, include_hidden)
}

/// Build an index over one or more roots (the named folders when a filter
/// scoped itself). Searching the folders themselves rather than their parent
/// is what makes a request like "chatbot-service 中的 json" work: the parent
/// may hold hundreds of thousands of entries and hit the cap long before the
/// folder of interest is reached.
///
/// Returns the entries and whether any root hit its cap (index incomplete).
pub fn build_index_roots(
    roots: &[PathBuf],
    include_hidden: bool,
    per_root_cap: usize,
) -> (Vec<FileEntry>, bool) {
    let mut all = Vec::new();
    let mut truncated = false;
    for root in roots {
        let (mut entries, was_truncated) =
            crate::search::collect_entries_with_cap(root, per_root_cap, include_hidden);
        truncated |= was_truncated;
        all.append(&mut entries);
        if all.len() >= per_root_cap * roots.len().max(1) {
            break;
        }
    }
    all.sort_by(|a, b| a.path.cmp(&b.path));
    (all, truncated)
}

/// Score every entry against the filter; only positive matches are kept,
/// best first. `today` is passed in for deterministic tests.
pub fn apply_filter(entries: &[FileEntry], filter: &AiFilter, today: NaiveDate) -> Vec<FileEntry> {
    apply_filter_in(entries, filter, today, &[])
}

/// Like [`apply_filter`], but restricts results to `scope` when it is
/// non-empty (the folders the request named).
pub fn apply_filter_in(
    entries: &[FileEntry],
    filter: &AiFilter,
    today: NaiveDate,
    scope: &[PathBuf],
) -> Vec<FileEntry> {
    let mut scored: Vec<(i64, FileEntry)> = entries
        .iter()
        .filter(|e| scope.is_empty() || scope.iter().any(|s| e.path.starts_with(s)))
        .filter_map(|e| {
            let score = score_entry(e, filter, today);
            (score > 0).then(|| (score, e.clone()))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.modified.cmp(&a.1.modified))
            .then_with(|| a.1.path.cmp(&b.1.path))
    });
    scored.truncate(MAX_AI_RESULTS);
    scored.into_iter().map(|(_, e)| e).collect()
}

fn score_entry(e: &FileEntry, filter: &AiFilter, today: NaiveDate) -> i64 {
    let mut score = 0i64;
    let name = e.name.to_lowercase();
    let path_lower = e.path.to_string_lossy().to_lowercase();

    let kind_matches = filter.kinds.is_empty() || filter.kinds.iter().any(|k| k == &e.extension);
    if !kind_matches {
        return 0;
    }
    if !filter.kinds.is_empty() && kind_matches {
        score += 6;
    }

    let hits = filter
        .keywords
        .iter()
        .filter(|k| {
            let k = k.to_lowercase();
            !k.is_empty() && (name.contains(&k) || path_lower.contains(&k))
        })
        .count() as i64;
    score += hits * 10;
    // Every keyword matching is a strong signal.
    if !filter.keywords.is_empty() && hits as usize == filter.keywords.len() {
        score += 10;
    }

    if let Some(modified) = e.modified_local_date() {
        if let Some(after) = filter.after {
            if modified < after {
                return 0;
            }
            score += 4;
        }
        if let Some(before) = filter.before {
            if modified > before {
                return 0;
            }
            score += 4;
        }
        // Inside a time range, prefer the more recent end of it.
        let age_days = (today - modified).num_days().max(0);
        if (filter.after.is_some() || filter.before.is_some()) && age_days <= 7 {
            score += 2;
        }
    } else if filter.after.is_some() || filter.before.is_some() {
        return 0;
    }

    if let Some(hint) = filter.size_hint.as_deref() {
        let fits = match hint {
            "small" => e.size < 1_000_000,
            "medium" => (1_000_000..100_000_000).contains(&e.size),
            "large" => e.size >= 100_000_000,
            _ => true,
        };
        if !fits {
            return 0;
        }
        score += 3;
    }

    // A filter that says nothing matches everything weakly; let the caller
    // decide by giving such entries the lowest positive score.
    if filter.kinds.is_empty()
        && filter.keywords.is_empty()
        && filter.after.is_none()
        && filter.before.is_none()
        && filter.size_hint.is_none()
    {
        return 1;
    }
    if score == 0 {
        return 0;
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EntryKind;
    use std::time::{Duration, SystemTime};

    fn entry(name: &str, ext: &str, modified_days_ago: i64, size: u64) -> FileEntry {
        let modified = SystemTime::now() - Duration::from_secs(modified_days_ago as u64 * 86_400);
        FileEntry {
            name: name.into(),
            path: Path::new("/Users/me/Documents").join(name),
            kind: EntryKind::File,
            size,
            modified: Some(modified),
            hidden: false,
            extension: ext.into(),
            mode: 0o644,
        }
    }

    #[test]
    fn parses_reply_with_fences_and_normalizes_kinds() {
        let reply = "Sure!\n```json\n{\"kinds\":[\".PPT\",\"pptx\"],\"keywords\":[\"方案\",\"proposal\"],\"after\":\"2026-11-30\",\"before\":null,\"size_hint\":null,\"extra\":1}\n```";
        let f = parse_filter(reply).unwrap();
        assert_eq!(f.kinds, ["ppt", "pptx"]);
        assert_eq!(f.keywords, ["方案", "proposal"]);
        assert_eq!(f.after, NaiveDate::from_ymd_opt(2026, 11, 30));
        assert!(parse_filter("no json here").is_err());
    }

    #[test]
    fn yesterday_ppt_finds_recent_presentations_and_ranks_them() {
        let today = Local::now().date_naive();
        let entries = vec![
            entry("Q3 复盘.pptx", "pptx", 1, 300_000),
            entry("old-notes.pptx", "pptx", 40, 300_000),
            entry("holiday.jpg", "jpg", 1, 2_000_000),
            entry("yesterday.txt", "txt", 1, 10),
        ];
        let filter = AiFilter {
            kinds: vec!["ppt".into(), "pptx".into()],
            keywords: vec![],
            after: Some(today - chrono::Duration::days(1)),
            before: Some(today),
            size_hint: None,
            folders: vec![],
        };
        let hits = apply_filter(&entries, &filter, today);
        // Only the presentation from yesterday; the 40-day-old one and the
        // non-presentations are excluded.
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "Q3 复盘.pptx");
        assert!(!hits.iter().any(|e| e.name == "holiday.jpg"));
    }

    #[test]
    fn keywords_match_case_insensitively_and_empty_filter_is_weak() {
        let today = Local::now().date_naive();
        let entries = vec![
            entry("AI 搜索方案.md", "md", 2, 100),
            entry("random.md", "md", 2, 100),
            entry("photo.png", "png", 2, 100),
        ];
        let filter = AiFilter {
            kinds: vec![],
            keywords: vec!["搜索".into(), "SEARCH".into()],
            after: None,
            before: None,
            size_hint: None,
            folders: vec![],
        };
        let hits = apply_filter(&entries, &filter, today);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "AI 搜索方案.md");

        let everything = apply_filter(&entries, &AiFilter::default(), today);
        assert_eq!(everything.len(), 3);
    }

    #[test]
    fn size_hint_filters() {
        let today = Local::now().date_naive();
        let entries = vec![
            entry("big.mov", "mov", 1, 500_000_000),
            entry("small.mov", "mov", 1, 5_000_000),
        ];
        let filter = AiFilter {
            kinds: vec!["mov".into()],
            keywords: vec![],
            after: None,
            before: None,
            size_hint: Some("large".into()),
            folders: vec![],
        };
        let hits = apply_filter(&entries, &filter, today);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "big.mov");
    }

    #[test]
    fn named_folder_is_found_by_walking_up() {
        let base = std::env::temp_dir().join(format!("explorer-ai-scope-{}", std::process::id()));
        let project = base.join("chatbot-service").join("src");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(base.join("other-project")).unwrap();
        // From deep inside another branch, the named folder is found in the
        // common ancestor.
        let elsewhere = base.join("other-project").join("nested");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let (root, matched) = resolve_scope(&elsewhere, &["chatbot-service".into()]).unwrap();
        assert_eq!(root, base);
        assert_eq!(matched, [base.join("chatbot-service")]);

        // No match -> None.
        assert!(resolve_scope(&elsewhere, &["does-not-exist".into()]).is_none());
        // Empty list -> None (the caller keeps the current folder).
        assert!(resolve_scope(&elsewhere, &[]).is_none());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn scope_restricts_results_to_the_named_folder() {
        let today = Local::now().date_naive();
        let base = Path::new("/Users/me/work");
        let project = base.join("chatbot-service");
        let mut a = entry("README.md", "md", 1, 100);
        a.path = project.join("README.md");
        let mut b = entry("notes.md", "md", 1, 100);
        b.path = base.join("other/notes.md");
        let entries = vec![a, b];
        let filter = AiFilter {
            kinds: vec!["md".into()],
            ..Default::default()
        };
        assert_eq!(apply_filter(&entries, &filter, today).len(), 2);
        let scoped = apply_filter_in(&entries, &filter, today, &[project]);
        assert_eq!(scoped.len(), 1);
        assert_eq!(
            scoped[0].path,
            Path::new("/Users/me/work/chatbot-service/README.md")
        );
    }

    #[test]
    fn scoped_index_is_built_from_the_named_folder() {
        let base = std::env::temp_dir().join(format!("explorer-ai-index-{}", std::process::id()));
        let project = base.join("chatbot-service");
        std::fs::create_dir_all(project.join("test")).unwrap();
        std::fs::write(project.join("package.json"), b"{}").unwrap();
        std::fs::write(project.join("test/jest.json"), b"{}").unwrap();
        // A sibling full of noise that would eat an unscoped cap.
        std::fs::create_dir_all(base.join("noise")).unwrap();
        for i in 0..50 {
            std::fs::write(base.join("noise").join(format!("f{i}.txt")), b"").unwrap();
        }

        // Indexing the parent with a tiny cap never reaches the project.
        let (parent_index, truncated) = {
            let (entries, t) = crate::search::collect_entries_with_cap(&base, 5, false);
            (entries, t)
        };
        assert!(truncated, "parent index should report truncation");
        let filter = AiFilter {
            kinds: vec!["json".into()],
            folders: vec!["chatbot-service".into()],
            ..Default::default()
        };
        let today = Local::now().date_naive();
        let parent_hits = apply_filter_in(
            &parent_index,
            &filter,
            today,
            std::slice::from_ref(&project),
        );
        assert!(
            parent_hits.is_empty(),
            "the truncated parent index cannot see the project"
        );

        // Indexing the project itself finds both files.
        let (index, truncated) =
            build_index_roots(std::slice::from_ref(&project), false, MAX_SCOPED_ENTRIES);
        assert!(!truncated);
        let hits = apply_filter_in(&index, &filter, today, &[project]);
        assert_eq!(hits.len(), 2);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn prompt_mentions_folders_and_current_directory() {
        let p = system_prompt(
            NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
            Path::new("/Users/me/work"),
        );
        assert!(p.contains("/Users/me/work"));
        assert!(p.contains("chatbot-service"));
        assert!(p.contains("folders"));
    }

    #[test]
    fn config_defaults() {
        let cfg = LlmConfig::default();
        assert!(!cfg.is_configured());
        assert_eq!(cfg.base_url_or_default(), DEFAULT_BASE_URL);
        assert_eq!(cfg.model_or_default(), DEFAULT_MODEL);
        let cfg = LlmConfig {
            api_key: " k ".into(),
            base_url: "https://api.deepseek.com/v1/".into(),
            model: " ".into(),
        };
        assert!(cfg.is_configured());
        assert_eq!(cfg.base_url_or_default(), "https://api.deepseek.com/v1/");
        assert_eq!(cfg.model_or_default(), DEFAULT_MODEL);
    }
}
