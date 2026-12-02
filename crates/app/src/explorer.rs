//! The main Explorer view: state, async directory loading, navigation,
//! selection, keyboard/mouse handling, and the three-pane layout.

use std::{collections::HashMap, path::PathBuf, process::Command, rc::Rc, time::Duration};

use futures::channel::mpsc;
use notify::Watcher as _;

use gpui::{
    div, ease_in_out, list, point, prelude::*, px, uniform_list, Animation, AnimationExt,
    AnyElement, App, ClickEvent, Context, Div, ElementId, Entity, ExternalDragPayload,
    ExternalPaths, FileDragPaths, FocusHandle, KeyDownEvent, ListAlignment, ListOffset, ListState,
    MouseButton, MouseDownEvent, Pixels, Point, Render, ScrollDelta, ScrollEvent, ScrollHandle,
    SharedString, Stateful, StyleRefinement, Subscription, Task, TouchPhase, Window,
};
use rust_finder_core::ai::{self, AiFilter, LlmConfig, SearchContext};
use rust_finder_core::search::{self, SearchHit};
use rust_finder_core::{
    format_modified, ops, read_dir, sort_entries_by, EntryKind, FileEntry, SortKey, SortOrder,
};

use crate::menus::*;
use crate::tr;

/// Attach a typed `on_action` listener for every menu-bar action, all routed
/// to [`Explorer::on_menu_named`] by name.
macro_rules! wire_menu_actions {
    ($el:expr, $cx:expr; $($ty:ident),* $(,)?) => {{
        let el = $el;
        $(
            let el = el.on_action($cx.listener(move |this: &mut Explorer, _: &$ty, w, cx| {
                this.on_menu_named(stringify!($ty), w, cx)
            }));
        )*
        el
    }};
}

use crate::{
    config::{AppearanceSetting, Config, LangSetting},
    history::History,
    i18n::{self, Tr},
    icons::{IconCache, IconKey, INSPECTOR_ICON, ROW_ICON},
    menus::{self, MenuState},
    selection::{SelectModifiers, Selection},
    text_input::{TextInput, TextInputEvent},
    theme::{self, Theme},
};

/// Width of the context menu.
const MENU_WIDTH: f32 = 210.0;
/// How long a status-bar notice stays visible.
const NOTICE_DURATION: Duration = Duration::from_secs(4);
/// Pause after the last keystroke before a search runs.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(150);
/// AI search waits longer: each query costs a model call.
const AI_SEARCH_DEBOUNCE: Duration = Duration::from_millis(700);
/// Sidebar + inspector widths, for computing how many grid cells fit.
const SIDE_PANELS: f32 = 190.0 + 230.0;
/// Grid cell size range for ⌘+ / ⌘-.
const GRID_CELL_MIN: f32 = 80.0;
const GRID_CELL_MAX: f32 = 180.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    List,
    Grid,
    /// Miller columns (Finder's ⌘3): one column per folder along the path.
    Column,
}

/// Width of one column in the column view.
const COLUMN_WIDTH: f32 = 260.0;

/// What is being dragged inside the app: the selected entries (or the one
/// row the drag started on, if it was not selected).
#[derive(Debug, Clone)]
pub struct DragPayload {
    pub paths: Vec<PathBuf>,
}

impl DragPayload {
    fn label(&self) -> String {
        match self.paths.as_slice() {
            [one] => one
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| Tr::default().items(1)),
            many => Tr::default().drag_label(many.len()),
        }
    }
}

/// The little label that follows the cursor during a drag.
struct DragGhost {
    label: SharedString,
}

impl Render for DragGhost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::current(cx);
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(t.accent)
            .text_color(t.on_selection)
            .text_xs()
            .shadow_md()
            .opacity(0.92)
            .child(self.label.clone())
    }
}

/// Row height of the file list.
const ROW_HEIGHT: f32 = 28.0;
/// Column widths inside a row: name (flex), size, kind, modified.
const COL_SIZE: f32 = 88.0;
const COL_KIND: f32 = 110.0;
const COL_MODIFIED: f32 = 176.0;

/// Sidebar entries under "Favorites": folder names relative to the home dir.
const FAVORITES: [&str; 4] = ["Desktop", "Documents", "Downloads", "Pictures"];

/// What the content area is showing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadState {
    Idle,
    Loading,
    Failed(SharedString),
}

/// Whether the internal clipboard holds a copy or a move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipOp {
    Copy,
    Cut,
}

/// The app's own clipboard (file paths). Interop with the system pasteboard
/// comes with drag & drop in M5.
#[derive(Debug, Clone)]
struct Clipboard {
    op: ClipOp,
    paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoticeKind {
    Info,
    Error,
}

#[derive(Debug, Clone)]
struct Notice {
    text: String,
    kind: NoticeKind,
}

/// An in-progress inline rename: the entry being renamed and its text field.
struct RenameSession {
    path: PathBuf,
    input: Entity<TextInput>,
    _subscription: Subscription,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MenuAction {
    Open,
    Rename,
    Copy,
    Cut,
    Paste,
    Duplicate,
    Trash,
    NewFolder,
    SelectAll,
    /// Edit operations aimed at a specific text field (right-click menu).
    TextCut(Entity<TextInput>),
    TextCopy(Entity<TextInput>),
    TextPaste(Entity<TextInput>),
    TextSelectAll(Entity<TextInput>),
}

#[derive(Debug, Clone)]
struct MenuItem {
    action: MenuAction,
    label: String,
    enabled: bool,
    /// Draw a separator line above this item.
    separator: bool,
}

#[derive(Debug, Clone)]
struct ContextMenu {
    anchor: Point<Pixels>,
    items: Vec<MenuItem>,
}

pub struct Explorer {
    /// Directory we are displaying (or loading).
    current_dir: PathBuf,
    entries: Rc<Vec<FileEntry>>,
    load_state: LoadState,
    /// Bumped on every load; stale async results are dropped.
    load_generation: u64,
    show_hidden: bool,

    selection: Selection,
    list_state: ListState,
    history: History,
    focus_handle: FocusHandle,

    /// Sidebar shortcuts: label -> path. Only folders that exist are shown.
    favorites: Vec<(String, PathBuf)>,
    home: PathBuf,
    /// Watches `current_dir` so external changes show up without a manual
    /// reload. Recreated on every successful load.
    watcher: Option<notify::RecommendedWatcher>,

    clipboard: Option<Clipboard>,
    menu: Option<ContextMenu>,
    rename: Option<RenameSession>,
    notice: Option<Notice>,
    /// Task that clears `notice` after a while; replaced on every new notice.
    notice_task: Option<Task<()>>,
    /// Paths to select once the next (re)load lands: created, renamed or
    /// pasted items, so the user sees exactly what their action produced.
    pending_select: Vec<PathBuf>,
    /// Column sort: folders stay first regardless; the key applies to files.
    sort: (SortKey, SortOrder),
    /// Cached entry counts for folders shown in the inspector. `None` means
    /// a count is in flight so we don't launch one per frame.
    item_counts: HashMap<PathBuf, Option<usize>>,

    // ---- search ----
    search_input: Entity<TextInput>,
    _search_sub: Subscription,
    /// Current query (trimmed); `None` means the list shows the directory.
    search_query: Option<String>,
    /// Hits for `search_query`, parallel to `entries` while searching.
    search_hits: Option<Rc<Vec<SearchHit>>>,
    search_generation: u64,
    /// Pending debounce timer for the search.
    search_task: Option<Task<()>>,

    /// System file icons, loaded in the background.
    icons: Rc<IconCache>,
    view_mode: ViewMode,
    /// Scroll state for the icon grid (one item per row of cells).
    grid_state: ListState,
    grid_columns: usize,
    grid_rows: usize,
    /// Edge length of a grid cell in px.
    grid_cell: f32,
    /// Whether the keyboard-shortcut overview is showing.
    show_shortcuts: bool,
    /// Persisted preferences (appearance, language).
    config: Config,
    /// Two-finger swipe in progress.
    swipe: Option<Swipe>,
    /// Column view: the folder the columns start from. Navigating to a
    /// folder outside it moves the root.
    column_root: PathBuf,
    /// Listings of the ancestor columns (the active column uses `entries`).
    column_cache: HashMap<PathBuf, Rc<Vec<FileEntry>>>,
    /// Scroll state per ancestor column.
    column_scroll: HashMap<PathBuf, ListState>,
    /// Scroll handle of the horizontally scrolling column strip.
    column_strip_scroll: ScrollHandle,
    // ---- AI search settings dialog ----
    llm_key: Entity<TextInput>,
    llm_base: Entity<TextInput>,
    llm_model: Entity<TextInput>,
    /// Live contents of the dialog's fields.
    llm_draft: LlmConfig,
    _llm_subs: Vec<Subscription>,
    show_llm_dialog: bool,
    /// True while the dialog is the first-run invitation (different copy).
    llm_dialog_first_run: bool,
    /// Scrollbar thumb being dragged: the state it scrolls, plus (mouse y at
    /// press, thumb top, content max offset, thumb travel distance).
    scrollbar_drag: Option<(ListState, Pixels, Pixels, Pixels, Pixels)>,
    /// Timestamped debug lines shown in the bottom panel when enabled.
    logs: Vec<String>,
    /// Scroll state of the debug panel.
    log_scroll: ScrollHandle,
    /// Number of columns rendered last frame; a growth scrolls the strip.
    column_count_seen: usize,
}

/// A horizontal two-finger swipe navigates history once it exceeds this
/// many pixels (and is clearly horizontal).
const SWIPE_MIN_DX: f32 = 60.0;

/// A two-finger gesture being tracked. Once the dominant axis is known the
/// other axis is pinned to its starting offset, so a vertical scroll never
/// wiggles the column strip sideways (and vice versa).
struct Swipe {
    dx: f32,
    dy: f32,
    /// `Some(true)` once the gesture is locked to the vertical axis,
    /// `Some(false)` for horizontal, `None` until it is decided.
    vertical: Option<bool>,
    /// Scroll state at gesture start, restored on the locked-out axis.
    strip_x: Pixels,
    lists: Vec<(ListState, ListOffset)>,
}

impl Explorer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        // Test hook / power-user override for the directory shown at launch.
        let start = std::env::var_os("RUST_FINDER_START_DIR")
            .or_else(|| std::env::var_os("EXPLORER_START_DIR"))
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| home.clone());
        let favorites = FAVORITES
            .iter()
            .filter_map(|name| {
                let path = home.join(name);
                path.is_dir().then(|| (name.to_string(), path))
            })
            .collect();

        let config = Config::load();
        i18n::set_lang(config.effective_lang());
        crate::theme::set_appearance_override(match config.appearance {
            AppearanceSetting::System => None,
            AppearanceSetting::Light => Some(gpui::WindowAppearance::Light),
            AppearanceSetting::Dark => Some(gpui::WindowAppearance::Dark),
        });
        let llm_key = cx.new(|cx| TextInput::new(config.llm.api_key.clone(), 0..0, cx));
        let llm_base = cx.new(|cx| TextInput::new(config.llm.base_url.clone(), 0..0, cx));
        let llm_model = cx.new(|cx| TextInput::new(config.llm.model.clone(), 0..0, cx));
        let llm_subs = vec![
            cx.subscribe_in(
                &llm_key,
                window,
                |this, input, e: &TextInputEvent, window, cx| match e {
                    TextInputEvent::Changed(_) => {
                        this.llm_draft.api_key = input.read(cx).text().to_string();
                    }
                    TextInputEvent::ContextMenu(pos) => {
                        this.open_text_input_menu(input.clone(), *pos, window, cx)
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &llm_base,
                window,
                |this, input, e: &TextInputEvent, window, cx| match e {
                    TextInputEvent::Changed(_) => {
                        this.llm_draft.base_url = input.read(cx).text().to_string();
                    }
                    TextInputEvent::ContextMenu(pos) => {
                        this.open_text_input_menu(input.clone(), *pos, window, cx)
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &llm_model,
                window,
                |this, input, e: &TextInputEvent, window, cx| match e {
                    TextInputEvent::Changed(_) => {
                        this.llm_draft.model = input.read(cx).text().to_string();
                    }
                    TextInputEvent::ContextMenu(pos) => {
                        this.open_text_input_menu(input.clone(), *pos, window, cx)
                    }
                    _ => {}
                },
            ),
        ];
        llm_key.update(cx, |i, cx| {
            i.set_placeholder(
                tr!("sk-… (paste your API key)", "sk-…（粘贴你的 API Key）"),
                cx,
            )
        });
        llm_base.update(cx, |i, cx| {
            i.set_placeholder(
                tr!(
                    "e.g. https://api.deepseek.com/v1 (blank = OpenAI)",
                    "例：https://api.deepseek.com/v1（留空用 OpenAI）"
                ),
                cx,
            )
        });
        llm_model.update(cx, |i, cx| {
            i.set_placeholder(
                tr!(
                    "e.g. deepseek-chat (blank = gpt-4o-mini)",
                    "例：deepseek-chat（留空用 gpt-4o-mini）"
                ),
                cx,
            )
        });
        let llm_draft = config.llm.clone();
        let show_llm_dialog = !config.onboarding_done;
        let search_input = cx.new(|cx| TextInput::new("", 0..0, cx));
        let search_sub = cx.subscribe_in(
            &search_input,
            window,
            |this, input, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed(text) => this.on_search_changed(text.clone(), cx),
                TextInputEvent::Commit(_) | TextInputEvent::Cancel => {
                    if matches!(event, TextInputEvent::Cancel) {
                        input.update(cx, |input, cx| input.clear(cx));
                    }
                    // Back to the list so arrows act on the results.
                    this.focus_handle.focus(window, cx);
                }
                TextInputEvent::Blur => {}
                TextInputEvent::ContextMenu(pos) => {
                    this.open_text_input_menu(input.clone(), *pos, window, cx)
                }
            },
        );

        let mut this = Self {
            current_dir: home.clone(),
            entries: Rc::new(Vec::new()),
            load_state: LoadState::Idle,
            load_generation: 0,
            show_hidden: false,
            selection: Selection::default(),
            list_state: ListState::new(0, ListAlignment::Top, px(ROW_HEIGHT)),
            history: History::new(start.clone()),
            focus_handle: cx.focus_handle(),
            favorites,
            home,
            watcher: None,
            clipboard: None,
            menu: None,
            rename: None,
            notice: None,
            notice_task: None,
            pending_select: Vec::new(),
            sort: (SortKey::Name, SortOrder::Ascending),
            item_counts: HashMap::new(),
            search_input,
            _search_sub: search_sub,
            search_query: None,
            search_hits: None,
            search_generation: 0,
            search_task: None,
            icons: Rc::new(IconCache::new()),
            view_mode: ViewMode::List,
            grid_state: ListState::new(0, ListAlignment::Top, px(120.0)),
            grid_columns: 1,
            grid_rows: 0,
            grid_cell: 112.0,
            show_shortcuts: false,
            config,
            swipe: None,
            column_root: start.clone(),
            column_cache: HashMap::new(),
            column_scroll: HashMap::new(),
            column_strip_scroll: ScrollHandle::new(),
            llm_key,
            llm_base,
            llm_model,
            llm_draft,
            _llm_subs: llm_subs,
            show_llm_dialog,
            llm_dialog_first_run: show_llm_dialog,
            scrollbar_drag: None,
            logs: Vec::new(),
            log_scroll: ScrollHandle::new(),
            column_count_seen: 0,
        };
        this.refresh_menus(cx);
        this.load_dir(start, cx);
        this
    }

    // ---- search -----------------------------------------------------------

    fn is_searching(&self) -> bool {
        self.search_query.is_some()
    }

    /// Search box text changed: debounce, then search the current folder
    /// recursively. An empty query puts the directory listing back.
    fn on_search_changed(&mut self, text: String, cx: &mut Context<Self>) {
        let query = text.trim().to_string();
        self.search_query = (!query.is_empty()).then_some(query);
        self.search_generation += 1;
        let generation = self.search_generation;
        let ai = self.config.ai_search_enabled();
        let debounce = if ai {
            AI_SEARCH_DEBOUNCE
        } else {
            SEARCH_DEBOUNCE
        };
        self.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(debounce).await;
            this.update(cx, |this, cx| {
                if ai {
                    this.run_ai_search(generation, cx)
                } else {
                    this.run_search(generation, cx)
                }
            })
            .ok();
        }));
    }

    fn run_search(&mut self, generation: u64, cx: &mut Context<Self>) {
        // A newer query (or a navigation) superseded this debounce.
        if generation != self.search_generation {
            return;
        }
        let Some(query) = self.search_query.clone() else {
            self.search_hits = None;
            self.reload(cx);
            return;
        };
        let root = self.current_dir.clone();
        let opts = rust_finder_core::search::SearchOptions {
            include_hidden: self.show_hidden,
            ..Default::default()
        };
        self.load_generation += 1;
        self.selection.clear();
        self.rename = None;
        self.load_state = LoadState::Loading;
        cx.notify();
        let query_for_log = query.clone();
        cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            let hits = cx
                .background_spawn(async move { search::search(&root, &query, opts) })
                .await;
            let elapsed = started.elapsed();
            this.update(cx, |this, cx| {
                this.log(
                    format!(
                        "fuzzy search “{query_for_log}”: {} hits in {} ms",
                        hits.len(),
                        elapsed.as_millis()
                    ),
                    cx,
                );
                if generation != this.search_generation || !this.is_searching() {
                    return;
                }
                let len = hits.len();
                this.entries = Rc::new(hits.iter().map(|h| h.entry.clone()).collect());
                this.search_hits = Some(Rc::new(hits));
                this.load_state = LoadState::Idle;
                this.list_state
                    .reset_with_uniform_height(len, px(ROW_HEIGHT));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Toggle AI search from the ✨ button. Without a key it explains what is
    /// needed and opens the settings dialog instead.
    fn toggle_ai_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.config.llm.is_configured() {
            self.show_notice(
                tr!(
                    "AI search needs an LLM API key — configure it in Settings",
                    "AI 搜索需要先配置 LLM API Key"
                ),
                NoticeKind::Error,
                cx,
            );
            self.open_llm_dialog(false, window, cx);
            return;
        }
        let next = !self.config.ai_search_enabled();
        self.config.ai_search = Some(next);
        let _ = self.config.save();
        self.show_notice(
            if next {
                tr!("AI search on", "AI 搜索已开启").to_string()
            } else {
                tr!("AI search off", "AI 搜索已关闭").to_string()
            },
            NoticeKind::Info,
            cx,
        );
        // Re-run the current query the new way.
        if let Some(q) = self.search_query.take() {
            self.on_search_changed(q, cx);
        }
        cx.notify();
    }

    /// AI semantic search: the model turns the query into a filter, which is
    /// applied to a local index. Only the query leaves the machine.
    fn run_ai_search(&mut self, generation: u64, cx: &mut Context<Self>) {
        if generation != self.search_generation {
            return;
        }
        let Some(query) = self.search_query.clone() else {
            self.search_hits = None;
            self.reload(cx);
            return;
        };
        let root = self.current_dir.clone();
        let cfg = self.config.llm.clone();
        let show_hidden = self.show_hidden;
        let context = SearchContext::new(root.clone());
        self.load_generation += 1;
        self.selection.clear();
        self.rename = None;
        self.load_state = LoadState::Loading;
        cx.notify();
        self.log(
            format!("AI search “{query}” → {}", cfg.base_url_or_default()),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let llm_started = std::time::Instant::now();
            let filter = cx
                .background_spawn(async move { ai::interpret(&query, &cfg, &context) })
                .await;
            let llm_ms = llm_started.elapsed().as_millis();
            // A named folder ("chatbot-service 中的 …") moves the index root
            // to that folder's parent so it can actually be searched.
            let requested_folders = filter
                .as_ref()
                .map(|f| f.folders.clone())
                .unwrap_or_default();
            let (index_root, scope) = {
                let base = root.clone();
                let folders = requested_folders.clone();
                cx.background_spawn(async move {
                    match ai::resolve_scope(&base, &folders) {
                        Some((index_root, matched)) => (index_root, matched),
                        None => (base, Vec::new()),
                    }
                })
                .await
            };
            // Index the matched folders themselves; indexing their parent
            // (e.g. ~/Documents with ~900k entries) would hit the cap before
            // reaching the folder the user named.
            let index_roots = if scope.is_empty() {
                vec![index_root.clone()]
            } else {
                scope.clone()
            };
            let per_root_cap = if scope.is_empty() {
                ai::MAX_INDEX_ENTRIES
            } else {
                ai::MAX_SCOPED_ENTRIES
            };
            let started = std::time::Instant::now();
            let index_roots_bg = index_roots.clone();
            let (index, truncated) = cx
                .background_spawn(async move {
                    ai::build_index_roots(&index_roots_bg, show_hidden, per_root_cap)
                })
                .await;
            let index_ms = started.elapsed().as_millis();
            this.update(cx, |this, cx| {
                match &filter {
                    Ok(f) => this.log(
                        format!(
                            "AI filter (llm {} ms): {}",
                            llm_ms,
                            serde_json::to_string(f).unwrap_or_default()
                        ),
                        cx,
                    ),
                    Err(err) => this.log(format!("AI filter failed (llm {llm_ms} ms): {err}"), cx),
                }
                this.log(
                    format!(
                        "AI index [{}]: {} entries in {index_ms} ms{}",
                        index_roots
                            .iter()
                            .map(|p| p.display().to_string())
                            .collect::<Vec<_>>()
                            .join(", "),
                        index.len(),
                        if truncated {
                            " (truncated - narrow the query or scope)"
                        } else {
                            ""
                        }
                    ),
                    cx,
                );
                if generation != this.search_generation || !this.is_searching() {
                    return;
                }
                let filter = match filter {
                    Ok(f) => f,
                    Err(err) => {
                        this.show_notice(
                            format!("{}: {err}", tr!("AI search failed", "AI 搜索失败")),
                            NoticeKind::Error,
                            cx,
                        );
                        // Fall back to the plain fuzzy search for this query.
                        AiFilter::default()
                    }
                };
                let today = chrono::Local::now().date_naive();
                let matched = ai::apply_filter_in(&index, &filter, today, &scope);
                this.log(
                    format!(
                        "AI result: {} matches in {} ms",
                        matched.len(),
                        started.elapsed().as_millis()
                    ),
                    cx,
                );
                let root = index_root.clone();
                let hits: Vec<SearchHit> = matched
                    .into_iter()
                    .map(|entry| {
                        let display_path = match entry.path.strip_prefix(&root) {
                            Ok(rel) => rel.to_string_lossy().into_owned(),
                            Err(_) => entry.path.to_string_lossy().into_owned(),
                        };
                        SearchHit {
                            entry,
                            display_path,
                        }
                    })
                    .collect();
                let len = hits.len();
                this.entries = Rc::new(hits.iter().map(|h| h.entry.clone()).collect());
                this.search_hits = Some(Rc::new(hits));
                this.load_state = LoadState::Idle;
                this.list_state
                    .reset_with_uniform_height(len, px(ROW_HEIGHT));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_llm_dialog(&mut self, first_run: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_rename_on_blur(cx);
        self.llm_dialog_first_run = first_run;
        self.llm_draft = self.config.llm.clone();
        let (draft, key) = (self.llm_draft.clone(), self.llm_key.clone());
        let base = self.llm_base.clone();
        let model = self.llm_model.clone();
        cx.defer(move |cx| {
            for (input, text) in [
                (key, draft.api_key),
                (base, draft.base_url),
                (model, draft.model),
            ] {
                input.update(cx, |input, cx| input.set_text(&text, cx));
            }
        });
        self.show_llm_dialog = true;
        let handle = self.llm_key.read(cx).focus_handle.clone();
        handle.focus(window, cx);
        cx.notify();
    }

    fn close_llm_dialog(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        if save {
            self.config.llm = LlmConfig {
                api_key: self.llm_draft.api_key.trim().to_string(),
                base_url: self.llm_draft.base_url.trim().to_string(),
                model: self.llm_draft.model.trim().to_string(),
            };
            if self.config.ai_search.is_none() {
                self.config.ai_search = Some(self.config.llm.is_configured());
            }
        }
        self.config.onboarding_done = true;
        let _ = self.config.save();
        self.show_llm_dialog = false;
        self.focus_handle.focus(window, cx);
        // The current query may need re-running under the new setting.
        if save && self.is_searching() {
            if let Some(q) = self.search_query.take() {
                self.on_search_changed(q, cx);
            }
        }
        cx.notify();
    }

    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.search_input.read(cx).focus_handle.clone();
        handle.focus(window, cx);
    }

    // ---- navigation -------------------------------------------------------

    /// Navigate somewhere new (records history).
    pub fn navigate(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.history.push(path.clone());
        self.refresh_menus(cx);
        self.load_dir(path, cx);
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.history.go_back() {
            self.refresh_menus(cx);
            self.load_dir(path, cx);
        }
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.history.go_forward() {
            self.refresh_menus(cx);
            self.load_dir(path, cx);
        }
    }

    pub fn go_up(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = self.current_dir.parent().map(PathBuf::from) {
            self.navigate(parent, cx);
        }
    }

    /// Open the entry at `index`: descend into folders, hand files to the OS.
    fn open_entry(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(index) else {
            return;
        };
        match entry.kind {
            EntryKind::Directory => self.navigate(entry.path.clone(), cx),
            _ => open_with_default_app(&entry.path),
        }
    }

    /// Open the selection. Single folder/file only: batch-opening is too easy
    /// to trigger by accident with ⌘O on a wide selection.
    fn open_selected(&mut self, cx: &mut Context<Self>) {
        // Only a single item opens: batch-opening is too easy to trigger by
        // accident on a wide selection. With nothing selected, do nothing.
        let indices: Vec<usize> = self.selection.selected().collect();
        if indices.len() == 1 {
            self.open_entry(indices[0], cx);
        }
    }

    /// Start an async load of `dir`. The old list stays on screen until the
    /// new one arrives, with a "Loading…" indicator in the status bar.
    fn load_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.current_dir = dir.clone();
        self.load_state = LoadState::Loading;
        self.load_generation += 1;
        let generation = self.load_generation;
        let show_hidden = self.show_hidden;
        self.selection.clear();
        self.rename = None;
        self.menu = None;
        self.pending_select.clear();
        if self.is_searching() || self.search_hits.is_some() {
            self.search_hits = None;
            self.search_query = None;
            // Clearing emits Changed(""), which schedules a reload; bump the
            // generation afterwards so that stale debounce is dropped.
            self.search_input.update(cx, |input, cx| input.clear(cx));
            self.search_generation += 1;
        }

        self.log(format!("open {}", self.current_dir.display()), cx);
        cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            let result = cx
                .background_spawn(async move { read_dir(&dir, show_hidden) })
                .await;
            let elapsed = started.elapsed();
            this.update(cx, |this, cx| {
                let summary = match &result {
                    Ok(entries) => format!(
                        "read_dir ok: {} entries in {} ms",
                        entries.len(),
                        elapsed.as_millis()
                    ),
                    Err(err) => format!("read_dir failed after {} ms: {err}", elapsed.as_millis()),
                };
                this.log(summary, cx);
                this.finish_load(generation, result, cx)
            })
            .ok();
        })
        .detach();

        cx.notify();
    }

    fn finish_load(
        &mut self,
        generation: u64,
        result: anyhow::Result<Vec<FileEntry>>,
        cx: &mut Context<Self>,
    ) {
        // A newer navigation superseded this load.
        if generation != self.load_generation {
            return;
        }
        match result {
            Ok(entries) => {
                let len = entries.len();
                self.entries = Rc::new(entries);
                self.sort_entries_in_place();
                self.grid_rows = 0;
                self.load_state = LoadState::Idle;
                self.list_state
                    .reset_with_uniform_height(len, px(ROW_HEIGHT));
                self.watch_current_dir(cx);
                self.apply_pending_selection(len);
            }
            Err(err) => {
                self.entries = Rc::new(Vec::new());
                self.load_state = LoadState::Failed(err.to_string().into());
                self.list_state.reset_with_uniform_height(0, px(ROW_HEIGHT));
            }
        }
        self.selection.clear();
        cx.notify();
    }

    // ---- sorting ----------------------------------------------------------

    /// Re-apply the current sort to the entries in memory.
    fn sort_entries_in_place(&mut self) {
        let (key, order) = self.sort;
        let mut entries = (*self.entries).clone();
        sort_entries_by(&mut entries, key, order);
        self.entries = Rc::new(entries);
    }

    /// Clicking a header: same column flips the order, another column starts
    /// ascending. The selection follows the items, not the row positions.
    fn set_sort(&mut self, key: SortKey, cx: &mut Context<Self>) {
        self.sort = if self.sort.0 == key {
            let order = match self.sort.1 {
                SortOrder::Ascending => SortOrder::Descending,
                SortOrder::Descending => SortOrder::Ascending,
            };
            (key, order)
        } else {
            (key, SortOrder::Ascending)
        };
        let selected: Vec<PathBuf> = self.selected_paths();
        let cursor = self
            .selection
            .cursor()
            .and_then(|i| self.entries.get(i))
            .map(|e| e.path.clone());
        self.refresh_menus(cx);
        self.sort_entries_in_place();
        self.selection.clear();
        for path in selected {
            if let Some(i) = self.entries.iter().position(|e| e.path == path) {
                self.selection.insert(i);
            }
        }
        if let Some(i) = cursor.and_then(|p| self.entries.iter().position(|e| e.path == p)) {
            self.selection.set_cursor(i);
            self.reveal_cursor();
        }
        cx.notify();
    }

    // ---- file operations --------------------------------------------------

    /// Select the entries in `pending_select` (by path). Returns whether
    /// anything matched; always consumes the list.
    fn apply_pending_selection(&mut self, len: usize) -> bool {
        let pending = std::mem::take(&mut self.pending_select);
        if pending.is_empty() {
            return false;
        }
        self.selection.clear();
        let mut any = false;
        for path in pending {
            if let Some(i) = self.entries.iter().position(|e| e.path == path) {
                self.selection.click(
                    i,
                    SelectModifiers {
                        toggle: any,
                        extend: false,
                    },
                    len,
                );
                any = true;
            }
        }
        if let Some(cursor) = self.selection.cursor() {
            self.list_state.scroll_to_reveal_item(cursor);
        }
        any
    }

    /// Show a transient message in the status bar. A newer notice replaces
    /// the previous one and restarts its timer.
    fn show_notice(&mut self, text: impl Into<String>, kind: NoticeKind, cx: &mut Context<Self>) {
        self.notice = Some(Notice {
            text: text.into(),
            kind,
        });
        self.notice_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_DURATION).await;
            this.update(cx, |this, cx| {
                this.notice = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Run a file operation off the UI thread, then reload the directory,
    /// report the outcome, and select whatever the operation created.
    fn perform_op(
        &mut self,
        cx: &mut Context<Self>,
        op: impl FnOnce() -> anyhow::Result<(String, Vec<PathBuf>)> + Send + 'static,
    ) {
        self.menu = None;
        self.rename = None;
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { op() }).await;
            this.update(cx, |this, cx| {
                match result {
                    Ok((msg, select)) => {
                        this.log(format!("operation: {msg}"), cx);
                        this.show_notice(msg, NoticeKind::Info, cx);
                        this.pending_select = select;
                    }
                    Err(err) => {
                        this.log(format!("operation failed: {err}"), cx);
                        this.show_notice(err.to_string(), NoticeKind::Error, cx);
                    }
                }
                this.reload(cx);
            })
            .ok();
        })
        .detach();
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected_entries()
            .into_iter()
            .map(|e| e.path)
            .collect()
    }

    /// Turn a transfer report into a user-facing message. If nothing at all
    /// succeeded this is an error carrying the first reason, so the status
    /// bar never claims success for an operation that did nothing.
    fn outcome(
        success: impl Into<String>,
        nothing_done: String,
        report: ops::TransferReport,
    ) -> anyhow::Result<(String, Vec<PathBuf>)> {
        let tr = Tr::default();
        if report.created.is_empty() {
            if let Some((path, reason)) = report.skipped.first() {
                anyhow::bail!("{nothing_done} “{}”: {reason}", path.display());
            }
            anyhow::bail!(
                "{nothing_done}: {}",
                tr.pick("nothing to do", "没有可操作的项目")
            );
        }
        Ok((
            format!(
                "{}{}",
                success.into(),
                tr.skipped_suffix(report.skipped.len())
            ),
            report.created,
        ))
    }

    fn copy_selected(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let msg = Tr::default().copied_notice(paths.len());
        self.clipboard = Some(Clipboard {
            op: ClipOp::Copy,
            paths,
        });
        self.show_notice(msg, NoticeKind::Info, cx);
    }

    fn cut_selected(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let msg = Tr::default().cut_notice(paths.len());
        self.clipboard = Some(Clipboard {
            op: ClipOp::Cut,
            paths,
        });
        self.show_notice(msg, NoticeKind::Info, cx);
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(clip) = self.clipboard.clone() else {
            return;
        };
        if clip.paths.is_empty() {
            return;
        }
        let dest = self.current_dir.clone();
        let n = clip.paths.len();
        self.perform_op(cx, move || {
            let tr = Tr::default();
            let (verb_en, verb_zh, failed_en, failed_zh, report) = match clip.op {
                ClipOp::Copy => (
                    "Pasted",
                    "粘贴",
                    "paste",
                    "粘贴",
                    ops::copy_items(&clip.paths, &dest)?,
                ),
                ClipOp::Cut => (
                    "Moved",
                    "移动",
                    "move",
                    "移动",
                    ops::move_items(&clip.paths, &dest)?,
                ),
            };
            Self::outcome(
                tr.verb_count(verb_en, verb_zh, n),
                tr.could_not(failed_en, failed_zh),
                report,
            )
        });
    }

    fn trash_selected(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        self.perform_op(cx, move || {
            let report = ops::trash_items(&paths)?;
            let tr = Tr::default();
            Self::outcome(
                tr.trashed(paths.len()),
                tr.could_not("move to the Trash", "移到废纸篓"),
                report,
            )
        });
    }

    fn new_folder(&mut self, cx: &mut Context<Self>) {
        let dir = self.current_dir.clone();
        self.perform_op(cx, move || {
            let path = ops::new_folder(&dir, Tr::default().untitled_folder())?;
            Ok((
                tr!("New folder created", "已新建文件夹").to_string(),
                vec![path],
            ))
        });
    }

    fn duplicate_selected(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let n = paths.len();
        self.perform_op(cx, move || {
            let report = ops::duplicate_items(&paths)?;
            let tr = Tr::default();
            Self::outcome(
                tr.verb_count("Duplicated", "已创建副本", n),
                tr.could_not("duplicate", "创建副本"),
                report,
            )
        });
    }

    /// Begin an inline rename of the entry at `index`, pre-selecting the name
    /// without its extension like Finder does.
    fn start_rename(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            return;
        }
        let Some(entry) = self.entries.get(index) else {
            return;
        };
        let name = entry.name.clone();
        let (stem, ext) = ops::split_extension(&name);
        let select_end = if entry.kind == EntryKind::Directory || ext.is_empty() {
            name.len()
        } else {
            stem.len()
        };
        let input = cx.new(|cx| TextInput::new(name, 0..select_end, cx));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this, input, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::ContextMenu(pos) => {
                    this.open_text_input_menu(input.clone(), *pos, window, cx)
                }
                TextInputEvent::Commit(text) => this.commit_rename(text.clone(), window, cx),
                TextInputEvent::Cancel => this.cancel_rename(window, cx),
                TextInputEvent::Changed(_) => {}
                // Focus moved elsewhere (another row, the sidebar, another
                // app): keep what was typed, like Finder.
                TextInputEvent::Blur => this.commit_rename_on_blur(cx),
            },
        );
        self.selection.select_only(index);
        self.reveal_cursor();
        self.rename = Some(RenameSession {
            path: entry.path.clone(),
            input: input.clone(),
            _subscription: subscription,
        });
        input.read(cx).focus_handle.clone().focus(window, cx);
        cx.notify();
    }

    fn commit_rename(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.rename.take() else {
            return;
        };
        self.focus_handle.focus(window, cx);
        self.finish_rename(session, text, cx);
    }

    fn finish_rename(&mut self, session: RenameSession, text: String, cx: &mut Context<Self>) {
        let name = text.trim().to_string();
        if let Err(err) = ops::validate_name(&name) {
            self.show_notice(err.to_string(), NoticeKind::Error, cx);
            return;
        }
        let old = session.path.clone();
        let new = old.with_file_name(&name);
        if new == old {
            return;
        }
        self.perform_op(cx, move || {
            ops::rename(&old, &new)?;
            Ok((Tr::default().renamed_to(&name), vec![new]))
        });
    }

    /// Called when focus leaves the rename field without Enter/Escape
    /// (e.g. the user clicked another row): keep what was typed.
    fn commit_rename_on_blur(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self
            .rename
            .as_ref()
            .map(|s| s.input.read(cx).text().to_string())
        else {
            return;
        };
        // Called from focus callbacks: no window handle, but focus has
        // already moved on, so just finish the rename without refocusing.
        let Some(session) = self.rename.take() else {
            return;
        };
        self.finish_rename(session, text, cx);
    }

    fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rename = None;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    // ---- drag & drop ------------------------------------------------------

    /// Drop `paths` onto `target_dir`. Option held means copy; otherwise the
    /// Finder rule: move within the same volume (falling back to copy).
    fn drop_paths(
        &mut self,
        target_dir: PathBuf,
        paths: Vec<PathBuf>,
        copy: bool,
        cx: &mut Context<Self>,
    ) {
        let sources: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| p.parent() != Some(target_dir.as_path()))
            .collect();
        if sources.is_empty() {
            return;
        }
        let n = sources.len();
        let target = target_dir.clone();
        self.perform_op(cx, move || {
            let tr = Tr::default();
            let (verb_en, verb_zh, failed_en, failed_zh, report) = if copy {
                (
                    "Copied",
                    "拷贝",
                    "copy",
                    "拷贝",
                    ops::copy_items(&sources, &target)?,
                )
            } else {
                (
                    "Moved",
                    "移动",
                    "move",
                    "移动",
                    ops::move_items(&sources, &target)?,
                )
            };
            Self::outcome(
                tr.verb_count_to(verb_en, verb_zh, n, &target),
                tr.could_not(failed_en, failed_zh),
                report,
            )
        });
    }

    fn handle_drop(
        &mut self,
        target_dir: PathBuf,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        self.drop_paths(target_dir, paths, window.modifiers().alt, cx);
    }

    // ---- context menu -----------------------------------------------------

    /// The text field that currently has keyboard focus, if any.
    fn focused_text_input(&self, window: &Window, cx: &App) -> Option<Entity<TextInput>> {
        let candidates: Vec<Entity<TextInput>> = self
            .rename
            .as_ref()
            .map(|r| r.input.clone())
            .into_iter()
            .chain([
                self.search_input.clone(),
                self.llm_key.clone(),
                self.llm_base.clone(),
                self.llm_model.clone(),
            ])
            .collect();
        candidates
            .into_iter()
            .find(|input| input.read(cx).focus_handle.is_focused(window))
    }

    /// Right-click menu for a text field: cut / copy / paste / select all,
    /// aimed at that field.
    fn open_text_input_menu(
        &mut self,
        input: Entity<TextInput>,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = |action, label: String| MenuItem {
            action,
            label,
            enabled: true,
            separator: false,
        };
        self.menu = Some(ContextMenu {
            anchor,
            items: vec![
                item(
                    MenuAction::TextCut(input.clone()),
                    tr!("Cut", "剪切").to_string(),
                ),
                item(
                    MenuAction::TextCopy(input.clone()),
                    tr!("Copy", "拷贝").to_string(),
                ),
                item(
                    MenuAction::TextPaste(input.clone()),
                    tr!("Paste", "粘贴").to_string(),
                ),
                item(
                    MenuAction::TextSelectAll(input),
                    tr!("Select All", "全选").to_string(),
                ),
            ],
        });
        let _ = window;
        cx.notify();
    }

    fn open_menu(
        &mut self,
        anchor: Point<Pixels>,
        on_entry: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        // Right-clicking an unselected row selects it, like Finder.
        // (The row handler does this before calling us.)
        self.commit_rename_on_blur(cx);
        self.focus_handle.focus(window, cx);
        let has_selection = !self.selection.is_empty();
        let one = self.selection.single().is_some();
        let can_paste = self.clipboard.as_ref().is_some_and(|c| !c.paths.is_empty());
        let item = |action, label: String, enabled, separator| MenuItem {
            action,
            label,
            enabled,
            separator,
        };
        let items = if on_entry {
            vec![
                item(
                    MenuAction::Open,
                    tr!("Open", "打开").to_string(),
                    one,
                    false,
                ),
                item(
                    MenuAction::Rename,
                    tr!("Rename", "重新命名").to_string(),
                    one,
                    false,
                ),
                item(
                    MenuAction::Duplicate,
                    tr!("Duplicate", "创建副本").to_string(),
                    has_selection,
                    false,
                ),
                item(
                    MenuAction::Copy,
                    tr!("Copy", "拷贝").to_string(),
                    has_selection,
                    true,
                ),
                item(
                    MenuAction::Cut,
                    tr!("Cut", "剪切").to_string(),
                    has_selection,
                    false,
                ),
                item(
                    MenuAction::Paste,
                    tr!("Paste", "粘贴").to_string(),
                    can_paste,
                    false,
                ),
                item(
                    MenuAction::NewFolder,
                    tr!("New Folder", "新建文件夹").to_string(),
                    true,
                    true,
                ),
                item(
                    MenuAction::Trash,
                    tr!("Move to Trash", "移到废纸篓").to_string(),
                    has_selection,
                    true,
                ),
            ]
        } else {
            vec![
                item(
                    MenuAction::NewFolder,
                    tr!("New Folder", "新建文件夹").to_string(),
                    true,
                    false,
                ),
                item(
                    MenuAction::Paste,
                    tr!("Paste", "粘贴").to_string(),
                    can_paste,
                    true,
                ),
                item(
                    MenuAction::SelectAll,
                    tr!("Select All", "全选").to_string(),
                    !self.entries.is_empty(),
                    true,
                ),
            ]
        };
        self.menu = Some(ContextMenu { anchor, items });
        cx.notify();
    }

    fn on_row_right_click(
        &mut self,
        index: usize,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if self.rename.is_none() && !self.selection.contains(index) {
            self.selection.select_only(index);
        }
        self.open_menu(event.position, true, window, cx);
    }

    fn on_empty_area_right_click(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Like Finder: right-clicking empty space drops the selection so the
        // menu clearly applies to the folder, not to the old selection.
        self.selection.clear();
        self.open_menu(event.position, false, window, cx);
    }

    fn run_menu_action(&mut self, action: MenuAction, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.focus_handle.focus(window, cx);
        match action {
            MenuAction::Open => self.open_selected(cx),
            MenuAction::Rename => {
                if let Some(i) = self.selection.single() {
                    self.start_rename(i, window, cx);
                }
            }
            MenuAction::Copy => self.copy_selected(cx),
            MenuAction::Cut => self.cut_selected(cx),
            MenuAction::Paste => self.paste(cx),
            MenuAction::Duplicate => self.duplicate_selected(cx),
            MenuAction::Trash => self.trash_selected(cx),
            MenuAction::NewFolder => self.new_folder(cx),
            MenuAction::SelectAll => self.select_all(cx),
            MenuAction::TextCut(input) => input.update(cx, |i, cx| i.cut(window, cx)),
            MenuAction::TextCopy(input) => input.update(cx, |i, cx| i.copy(cx)),
            MenuAction::TextPaste(input) => input.update(cx, |i, cx| i.paste(window, cx)),
            MenuAction::TextSelectAll(input) => input.update(cx, |i, cx| i.select_all(window, cx)),
        }
    }

    fn set_appearance(&mut self, setting: AppearanceSetting, cx: &mut Context<Self>) {
        self.config.appearance = setting;
        crate::theme::set_appearance_override(match setting {
            AppearanceSetting::System => None,
            AppearanceSetting::Light => Some(gpui::WindowAppearance::Light),
            AppearanceSetting::Dark => Some(gpui::WindowAppearance::Dark),
        });
        let _ = self.config.save();
        self.refresh_menus(cx);
        cx.notify();
    }

    fn set_language(&mut self, setting: LangSetting, cx: &mut Context<Self>) {
        self.config.language = setting;
        i18n::set_lang(self.config.effective_lang());
        let _ = self.config.save();
        self.refresh_menus(cx);
        cx.notify();
    }

    /// Snapshot of what the menu bar shows as state.
    fn menu_state(&self) -> MenuState {
        MenuState {
            appearance: self.config.appearance,
            language: self.config.language,
            view_mode: match self.view_mode {
                ViewMode::List => menus::ViewModeAction::List,
                ViewMode::Grid => menus::ViewModeAction::Icon,
                ViewMode::Column => menus::ViewModeAction::Column,
            },
            sort: self.sort,
            show_hidden: self.show_hidden,
            debug: self.config.debug,
            can_go_back: self.history.can_go_back(),
            can_go_forward: self.history.can_go_forward(),
        }
    }

    /// Rebuild the native menu bar (check marks, enabled Back/Forward).
    fn refresh_menus(&self, cx: &mut Context<Self>) {
        menus::install(cx, &self.menu_state());
    }

    /// Handle an action dispatched from the native menu bar, by name.
    fn on_menu_named(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        match name {
            "NewFolder" => self.new_folder(cx),
            "Rename" => {
                if let Some(i) = self.selection.single() {
                    self.start_rename(i, window, cx);
                }
            }
            "MoveToTrash" => self.trash_selected(cx),
            "Cut" | "Copy" | "Paste" | "SelectAll" => {
                // ⌘X/⌘C/⌘V/⌘A arrive here from the menu bar. A focused text
                // field gets them; otherwise they act on the file selection.
                if let Some(input) = self.focused_text_input(window, cx) {
                    input.update(cx, |i, cx| match name {
                        "Cut" => i.cut(window, cx),
                        "Copy" => i.copy(cx),
                        "Paste" => i.paste(window, cx),
                        _ => i.select_all(window, cx),
                    });
                } else {
                    match name {
                        "Cut" => self.cut_selected(cx),
                        "Copy" => self.copy_selected(cx),
                        "Paste" => self.paste(cx),
                        _ => self.select_all(cx),
                    }
                }
            }
            "ToggleHidden" => self.toggle_hidden(cx),
            "ListView" => self.set_view_mode(ViewMode::List, cx),
            "IconView" => self.set_view_mode(ViewMode::Grid, cx),
            "ColumnView" => self.set_view_mode(ViewMode::Column, cx),
            "SortByName" => self.set_sort(SortKey::Name, cx),
            "SortBySize" => self.set_sort(SortKey::Size, cx),
            "SortByKind" => self.set_sort(SortKey::Kind, cx),
            "SortByModified" => self.set_sort(SortKey::Modified, cx),
            "AppearanceSystem" => self.set_appearance(AppearanceSetting::System, cx),
            "AppearanceLight" => self.set_appearance(AppearanceSetting::Light, cx),
            "AppearanceDark" => self.set_appearance(AppearanceSetting::Dark, cx),
            "LangSystem" => self.set_language(LangSetting::System, cx),
            "LangEnglish" => self.set_language(LangSetting::En, cx),
            "LangChinese" => self.set_language(LangSetting::ZhHans, cx),
            "ShowShortcuts" => {
                self.show_shortcuts = !self.show_shortcuts;
                cx.notify();
            }
            "GoBack" => self.go_back(cx),
            "GoForward" => self.go_forward(cx),
            "GoUp" => self.go_up(cx),
            "Search" => self.focus_search(window, cx),
            "LlmSettings" => self.open_llm_dialog(false, window, cx),
            "ToggleDebug" => {
                let next = !self.config.debug;
                self.set_debug(next, cx);
            }
            "ZoomIn" => self.zoom_grid(1.0, cx),
            "ZoomOut" => self.zoom_grid(-1.0, cx),
            "Minimize" => window.minimize_window(),
            "Zoom" => window.zoom_window(),
            "CloseWindow" => window.remove_window(),
            _ => {}
        }
    }

    // ---- external changes -------------------------------------------------

    /// Watch `current_dir` and reload it when something inside changes.
    ///
    /// notify delivers events on its own thread; events are forwarded through
    /// a channel to a foreground task that debounces (150 ms) and reloads.
    /// Dropping the watcher closes the channel, which ends the task, so
    /// switching directories never leaves stale tasks behind.
    fn watch_current_dir(&mut self, cx: &mut Context<Self>) {
        self.watcher = None;
        let dir = self.current_dir.clone();
        let (tx, mut rx) = mpsc::unbounded::<()>();

        let mut watcher = match notify::recommended_watcher(move |res: Result<notify::Event, _>| {
            // Ignore notify's own bookkeeping events.
            if let Ok(ev) = res {
                if !matches!(ev.kind, notify::EventKind::Other) {
                    let _ = tx.unbounded_send(());
                }
            }
        }) {
            Ok(w) => w,
            Err(err) => {
                log::debug!("file watcher unavailable: {err}");
                return;
            }
        };
        if watcher
            .watch(&dir, notify::RecursiveMode::NonRecursive)
            .is_err()
        {
            return;
        }

        cx.spawn(async move |this, cx| {
            loop {
                // Wait for the first event; `Err` means the sender is gone.
                if rx.recv().await.is_err() {
                    return;
                }
                // Debounce: collapse a burst of events into one reload.
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                while rx.try_recv().is_ok() {}
                this.update(cx, |this, cx| this.reload(cx)).ok();
            }
        })
        .detach();

        self.watcher = Some(watcher);
    }

    /// Re-read `current_dir` quietly (no "Loading" state), restoring the
    /// cursor and selection for entries that still exist.
    /// Re-read every cached ancestor column in place (old rows stay visible
    /// until the new listing arrives), so drops into a parent folder show up
    /// immediately.
    fn refresh_column_cache(&mut self, cx: &mut Context<Self>) {
        let dirs: Vec<PathBuf> = self.column_cache.keys().cloned().collect();
        let show_hidden = self.show_hidden;
        let (key, order) = self.sort;
        for dir in dirs {
            let dir_bg = dir.clone();
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_spawn(async move { read_dir(&dir_bg, show_hidden) })
                    .await;
                this.update(cx, |this, cx| {
                    if let Ok(mut entries) = result {
                        sort_entries_by(&mut entries, key, order);
                        this.column_cache.insert(dir, Rc::new(entries));
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.refresh_column_cache(cx);
        if self.is_searching() {
            self.search_generation += 1;
            let generation = self.search_generation;
            if self.config.ai_search_enabled() {
                self.run_ai_search(generation, cx);
            } else {
                self.run_search(generation, cx);
            }
            return;
        }
        let selected_paths: Vec<PathBuf> = self
            .selected_entries()
            .into_iter()
            .map(|e| e.path)
            .collect();
        let cursor_name = self
            .selection
            .cursor()
            .and_then(|i| self.entries.get(i))
            .map(|e| e.name.clone());
        let scroll_top = self.list_state.logical_scroll_top();

        let dir = self.current_dir.clone();
        self.load_generation += 1;
        let generation = self.load_generation;
        let show_hidden = self.show_hidden;

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { read_dir(&dir, show_hidden) })
                .await;
            this.update(cx, |this, cx| {
                if generation != this.load_generation {
                    return;
                }
                let Ok(entries) = result else { return };
                let len = entries.len();
                this.entries = Rc::new(entries);
                this.sort_entries_in_place();
                this.grid_rows = 0;
                if !this.apply_pending_selection(len) {
                    this.selection.clear();
                    if let Some(i) =
                        cursor_name.and_then(|n| this.entries.iter().position(|e| e.name == n))
                    {
                        this.selection.click(i, SelectModifiers::default(), len);
                    }
                    for path in selected_paths {
                        if let Some(i) = this.entries.iter().position(|e| e.path == path) {
                            this.selection.insert(i);
                        }
                    }
                }
                this.list_state
                    .reset_with_uniform_height(len, px(ROW_HEIGHT));
                this.list_state.scroll_to(scroll_top);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        self.show_hidden = !self.show_hidden;
        self.refresh_menus(cx);
        let dir = self.current_dir.clone();
        self.load_dir(dir, cx);
    }

    // ---- selection & input ------------------------------------------------

    fn on_row_click(
        &mut self,
        index: usize,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A click inside the rename field of this very row must not move
        // focus (that would end the rename) or change the selection.
        if self
            .rename
            .as_ref()
            .is_some_and(|r| self.entries.get(index).is_some_and(|e| e.path == r.path))
        {
            return;
        }
        self.focus_handle.focus(window, cx);
        let ClickEvent::Mouse(mouse) = event else {
            return;
        };
        if mouse.up.button != MouseButton::Left {
            return;
        }
        let mods = SelectModifiers {
            toggle: mouse.up.modifiers.platform,
            extend: mouse.up.modifiers.shift,
        };
        self.selection.click(index, mods, self.entries.len());
        // Column view: a plain single click on a folder opens it as the next
        // column (Finder behaviour); files still need a double click.
        let plain_click = !mods.toggle && !mods.extend && mouse.up.click_count == 1;
        let folder = self
            .entries
            .get(index)
            .is_some_and(|e| e.kind == EntryKind::Directory);
        if self.view_mode == ViewMode::Column && plain_click && folder {
            if let Some(path) = self.entries.get(index).map(|e| e.path.clone()) {
                self.navigate(path, cx);
                return;
            }
        }
        if mouse.up.click_count == 2 {
            self.open_entry(index, cx);
        }
        cx.notify();
    }

    fn move_cursor(&mut self, delta: i32, extend: bool, cx: &mut Context<Self>) {
        self.selection
            .move_cursor(delta, extend, self.entries.len());
        self.reveal_cursor();
        cx.notify();
    }

    fn move_cursor_to(&mut self, last: bool, extend: bool, cx: &mut Context<Self>) {
        self.selection
            .move_cursor_to(last, extend, self.entries.len());
        self.reveal_cursor();
        cx.notify();
    }

    fn reveal_cursor(&self) {
        if let Some(cursor) = self.selection.cursor() {
            match self.view_mode {
                ViewMode::List | ViewMode::Column => self.list_state.scroll_to_reveal_item(cursor),
                ViewMode::Grid => self
                    .grid_state
                    .scroll_to_reveal_item(cursor / self.grid_columns.max(1)),
            }
        }
    }

    /// Two-finger horizontal swipe: left = back, right = forward. Deltas
    /// accumulate over the gesture; the decision is made on
    /// touch-phase Ended so a half-finished swipe never triggers.
    /// Two-finger gesture tracking: horizontal swipes navigate history
    /// (left = back, right = forward); once an axis is dominant, the other
    /// axis is pinned so nested scrollers never move diagonally.
    fn on_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (dx, dy) = match event.delta {
            ScrollDelta::Pixels(p) => (p.x.as_f32(), p.y.as_f32()),
            // Lines are ~40px each; only used by mouse wheels, never swipes.
            ScrollDelta::Lines(l) => (l.x * 40.0, l.y * 40.0),
        };
        match event.touch_phase {
            TouchPhase::Started => {
                // Remember every scroll offset so the locked-out axis can be
                // restored after the containers have already consumed the event.
                let mut lists = vec![(
                    self.list_state.clone(),
                    self.list_state.logical_scroll_top(),
                )];
                if self.view_mode == ViewMode::Column {
                    for dir in self.column_ancestors() {
                        if let Some(state) = self.column_scroll.get(&dir) {
                            lists.push((state.clone(), state.logical_scroll_top()));
                        }
                    }
                }
                self.swipe = Some(Swipe {
                    dx: 0.0,
                    dy: 0.0,
                    vertical: None,
                    strip_x: self.column_strip_scroll.offset().x,
                    lists,
                });
            }
            TouchPhase::Moved => {
                if let Some(swipe) = self.swipe.as_mut() {
                    swipe.dx += dx;
                    swipe.dy += dy;
                    // Decide the axis from the first few pixels of movement.
                    if swipe.vertical.is_none() && (swipe.dx.abs() > 6.0 || swipe.dy.abs() > 6.0) {
                        swipe.vertical = Some(swipe.dy.abs() > swipe.dx.abs());
                    }
                    match swipe.vertical {
                        // Vertical gesture: keep the column strip where it was.
                        Some(true) => {
                            let x = swipe.strip_x;
                            self.column_strip_scroll.set_offset(point(x, px(0.)));
                        }
                        // Horizontal gesture: keep every list where it was.
                        Some(false) => {
                            for (state, top) in &swipe.lists {
                                state.scroll_to(*top);
                            }
                        }
                        None => {}
                    }
                }
            }
            TouchPhase::Ended => {
                let swipe = self.swipe.take();
                if let Some(swipe) = swipe {
                    let total_dx = swipe.dx;
                    let total_dy = swipe.dy;
                    // Near-pure horizontal only, so scrolling a list
                    // vertically never navigates.
                    let horizontal_enough = total_dx.abs() >= SWIPE_MIN_DX && total_dy.abs() < 30.0;
                    // Verified on a trackpad: fingers moving left reports a
                    // negative delta.
                    if horizontal_enough
                        && self.rename.is_none()
                        && self.view_mode != ViewMode::Column
                    {
                        if total_dx < 0.0 {
                            self.go_forward(cx);
                        } else {
                            self.go_back(cx);
                        }
                    }
                }
            }
            TouchPhase::Cancelled => self.swipe = None,
        }
    }

    /// Column view's ←: go to the parent folder and select the folder we
    /// just left.
    fn go_up_selecting_self(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = self.current_dir.parent().map(PathBuf::from) {
            let me = self.current_dir.clone();
            self.navigate(parent, cx);
            self.pending_select = vec![me];
        }
    }

    // ---- column view -------------------------------------------------------

    /// Ancestor folders from `column_root` (inclusive) down to the parent of
    /// `current_dir`. Empty when the current folder is the root itself.
    fn column_ancestors(&self) -> Vec<PathBuf> {
        if let Ok(rel) = self.current_dir.strip_prefix(&self.column_root) {
            let mut acc = self.column_root.clone();
            let mut out = Vec::new();
            for comp in rel.components() {
                acc.push(comp);
                if acc == self.current_dir {
                    break;
                }
                out.push(acc.clone());
            }
            out
        } else {
            Vec::new()
        }
    }

    /// Make sure the listing of `dir` is cached for an ancestor column.
    fn ensure_column_cached(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if self.column_cache.contains_key(&dir) {
            return;
        }
        let show_hidden = self.show_hidden;
        let (key, order) = self.sort;
        self.column_cache.insert(dir.clone(), Rc::new(Vec::new()));
        let dir_bg = dir.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { read_dir(&dir_bg, show_hidden) })
                .await;
            this.update(cx, |this, cx| {
                if let Ok(mut entries) = result {
                    sort_entries_by(&mut entries, key, order);
                    this.column_cache.insert(dir, Rc::new(entries));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Render the Miller columns: ancestors, then the active column.
    fn render_columns(&mut self, t: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let hover_ok = !self.overlay_open();
        // Keep the root sensible when we navigated outside it.
        if !self.current_dir.starts_with(&self.column_root) {
            self.column_root = self.current_dir.clone();
            self.column_cache.clear();
            self.column_scroll.clear();
        }
        let ancestors = self.column_ancestors();
        for dir in &ancestors {
            if !self.column_cache.contains_key(dir) {
                self.ensure_column_cached(dir.clone(), cx);
            }
            self.column_scroll
                .entry(dir.clone())
                .or_insert_with(|| ListState::new(0, ListAlignment::Top, px(ROW_HEIGHT)));
        }

        let this = cx.entity();
        let mut columns: Vec<AnyElement> = Vec::with_capacity(ancestors.len() + 1);

        // Ancestor columns: highlight the folder that leads to the next column.
        let mut chain = ancestors.to_vec();
        chain.push(self.current_dir.clone());
        for (i, dir) in ancestors.iter().enumerate() {
            let next = chain[i + 1].clone();
            let entries = self.column_cache.get(dir).cloned().unwrap_or_default();
            let theme = t.clone();
            let this_click = this.clone();
            let this_menu = this.clone();
            let this_drag = this.clone();
            let scroll = self
                .column_scroll
                .get(dir)
                .cloned()
                .unwrap_or_else(|| ListState::new(0, ListAlignment::Top, px(ROW_HEIGHT)));
            let len = entries.len();
            scroll.reset_with_uniform_height(len, px(ROW_HEIGHT));
            let icons = Rc::clone(&self.icons);
            for entry in entries.iter() {
                let key = IconKey::for_entry(entry);
                icons.ensure_loaded(key, ROW_ICON, entry.path.clone(), cx);
            }
            let dir_clone = dir.clone();
            let this_col = this.clone();
            columns.push(
                // Dropping on a column's blank space moves into that
                // column's folder, like Finder.
                attach_drop_only(
                    div(),
                    ElementId::NamedInteger("column".into(), path_hash(&dir_clone)),
                    dir_clone.clone(),
                    this_col,
                    t,
                )
                .w(px(COLUMN_WIDTH))
                .flex_shrink_0()
                .h_full()
                .min_h_0()
                .flex()
                .flex_col()
                .border_r_1()
                .border_color(t.border)
                .child(
                    uniform_list(
                        ElementId::NamedInteger("column-list".into(), path_hash(dir)),
                        len,
                        move |range, _window, _cx| {
                            range
                                .map(|index| {
                                    let entry = &entries[index];
                                    let on_path = entry.path == next;
                                    let is_dir = entry.kind == EntryKind::Directory;
                                    let icon = icons.get(&IconKey::for_entry(entry), ROW_ICON);
                                    let this_click = this_click.clone();
                                    let this_menu = this_menu.clone();
                                    let this_drag = this_drag.clone();
                                    let (payload, drop_target) =
                                        drag_for(index, &entries, &Selection::default());
                                    let entry_path = entry.path.clone();
                                    let entry_path_rc = entry_path.clone();
                                    let entry_dir = entry_dir_is_dir(entry);
                                    attach_drag(
                                        div(),
                                        ElementId::NamedInteger(
                                            "column-row".into(),
                                            path_hash(&entry.path),
                                        ),
                                        payload,
                                        drop_target,
                                        this_drag,
                                        &theme,
                                    )
                                    .h(px(ROW_HEIGHT))
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .px_3()
                                    .gap_2()
                                    .rounded_sm()
                                    .bg(if on_path {
                                        theme.selection
                                    } else {
                                        theme.background
                                    })
                                    .when(!on_path && hover_ok, |el| {
                                        el.hover(move |s: StyleRefinement| s.bg(theme.hover))
                                    })
                                    .on_mouse_down(MouseButton::Left, |_e, _w, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                                        this_menu.update(cx, |this, cx| {
                                            this.column_navigate_to(
                                                entry_path_rc.clone(),
                                                entry_dir,
                                                window,
                                                cx,
                                            );
                                            let _ = event;
                                        });
                                    })
                                    .on_click(move |_e, window, cx| {
                                        this_click.update(cx, |this, cx| {
                                            this.column_navigate_to(
                                                entry_path.clone(),
                                                entry_dir,
                                                window,
                                                cx,
                                            )
                                        })
                                    })
                                    .child(row_icon(entry, icon, on_path, &theme))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_color(if on_path {
                                                theme.on_selection
                                            } else {
                                                theme.text
                                            })
                                            .child(SharedString::from(entry.name.clone())),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if on_path {
                                                theme.on_selection
                                            } else {
                                                theme.secondary_text
                                            })
                                            .child(if is_dir { "›" } else { "" }),
                                    )
                                    .into_any_element()
                                })
                                .collect()
                        },
                    )
                    .flex_1()
                    .min_h_0(),
                )
                .into_any_element(),
            );
        }

        // Active column: the regular list rows, reusing `entries`/`selection`.
        let entries = Rc::clone(&self.entries);
        let selection = self.selection.clone();
        let theme = t.clone();
        let icons = Rc::clone(&self.icons);
        let cut_paths: Rc<Vec<PathBuf>> = Rc::new(
            self.clipboard
                .as_ref()
                .filter(|c| c.op == ClipOp::Cut)
                .map(|c| c.paths.clone())
                .unwrap_or_default(),
        );
        let rename = self.rename.as_ref().map(|r| {
            let index = self
                .entries
                .iter()
                .position(|e| e.path == r.path)
                .unwrap_or(usize::MAX);
            (index, r.input.clone())
        });
        let name_width = COLUMN_WIDTH - 60.0;
        if let Some((_, input)) = &rename {
            input.update(cx, |input, cx| {
                input.set_wrap_width(Some(px(name_width)), cx)
            });
        }
        let loading = self.load_state == LoadState::Loading;
        let failed = matches!(self.load_state, LoadState::Failed(_));
        let this_row = this.clone();
        let active: AnyElement = if failed {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .justify_center()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_color(t.danger)
                        .child(tr!("Could not open this folder", "无法打开此文件夹")),
                )
                .into_any_element()
        } else {
            list(self.list_state.clone(), move |index, _window, _cx| {
                let is_selected = selection.contains(index);
                let is_cursor = selection.cursor() == Some(index) && !is_selected;
                let is_cut = cut_paths.contains(&entries[index].path);
                let this_click = this_row.clone();
                let this_press = this_row.clone();
                let pressed_path = entries[index].path.clone();
                let (payload, drop_target) = drag_for(index, &entries, &selection);
                let this_drag = this_row.clone();
                let name_cell: AnyElement = match &rename {
                    Some((i, input)) if *i == index => div()
                        .flex_1()
                        .min_w_0()
                        .min_h(px(22.0))
                        .py(px(3.0))
                        .px_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(theme.accent)
                        .bg(theme.background)
                        .text_color(theme.text)
                        .child(input.clone())
                        .into_any_element(),
                    _ => row_name(
                        &entries[index],
                        None,
                        is_selected,
                        is_cut,
                        &theme,
                        name_width,
                    ),
                };
                attach_drag(
                    div(),
                    ElementId::Integer(index as u64),
                    payload,
                    drop_target,
                    this_drag,
                    &theme,
                )
                .h(px(ROW_HEIGHT))
                .w_full()
                .flex()
                .items_center()
                .px_3()
                .gap_2()
                .rounded_sm()
                .bg(if is_selected {
                    theme.selection
                } else {
                    theme.background
                })
                .when(is_cursor, |el| {
                    el.border_1().border_color(theme.cursor_ring)
                })
                .when(!is_selected && hover_ok, |el| {
                    el.hover(move |s: StyleRefinement| s.bg(theme.hover))
                })
                .on_mouse_down(MouseButton::Left, move |_e, _w, cx| {
                    cx.stop_propagation();
                    this_press.update(cx, |this, cx| {
                        let renaming_other =
                            this.rename.as_ref().is_some_and(|r| r.path != pressed_path);
                        if renaming_other {
                            this.commit_rename_on_blur(cx);
                        }
                    });
                })
                .on_click(move |event, window, cx| {
                    this_click.update(cx, |this, cx| this.on_row_click(index, event, window, cx));
                })
                .child(row_icon(
                    &entries[index],
                    icons.get(&IconKey::for_entry(&entries[index]), ROW_ICON),
                    is_selected,
                    &theme,
                ))
                .child(name_cell)
                .into_any_element()
            })
            .flex_1()
            .min_h_0()
            .when(loading, |el| el.opacity(0.6))
            .into_any_element()
        };
        columns.push(
            attach_drop_only(
                div(),
                "column-active",
                self.current_dir.clone(),
                this.clone(),
                t,
            )
            .flex_1()
            .min_w(px(COLUMN_WIDTH))
            .h_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(active)
            .into_any_element(),
        );

        // Keep the newest (rightmost) column in view when the strip grows.
        // Children bounds are known inside on_children_prepainted, so the
        // target offset comes from the last column's right edge rather than
        // max_offset(), which lags one frame behind the layout.
        let scroll_right = columns.len() > self.column_count_seen;
        self.column_count_seen = columns.len();
        let strip = self.column_strip_scroll.clone();
        let strip_cb = strip.clone();
        let fallback_width = window.viewport_size().width.as_f32() - SIDE_PANELS - 2.0;
        div()
            .on_children_prepainted(move |child_bounds, window, _cx| {
                if !scroll_right {
                    return;
                }
                let Some(last) = child_bounds.last().copied() else {
                    return;
                };
                let strip_bounds = strip_cb.bounds();
                let visible_right = if strip_bounds.size.width > px(0.) {
                    strip_bounds.right()
                } else {
                    // Container not measured yet: assume it spans the content area.
                    px(fallback_width)
                };
                let target = (last.right() - visible_right + px(12.0)).max(px(0.));
                strip_cb.set_offset(point(target, px(0.)));
                window.refresh();
            })
            .id("columns")
            .track_scroll(&strip)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_row()
            // x-only: never convert vertical deltas into horizontal scrolling.
            .restrict_scroll_to_axis()
            .overflow_x_scroll()
            .children(columns)
            .into_any_element()
    }

    /// Clicking a row in an ancestor column: folders (and files alike)
    /// navigate so that the clicked item ends up selected in the active
    /// column, exactly like Finder.
    fn column_navigate_to(
        &mut self,
        path: PathBuf,
        is_dir: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if is_dir {
            // A folder in an ancestor column becomes the active column: its
            // children appear as the next column, siblings close implicitly.
            self.navigate(path, cx);
        } else if let Some(parent) = path.parent().map(PathBuf::from) {
            // A file: go to its column and select it.
            self.navigate(parent, cx);
            self.pending_select = vec![path];
        }
    }

    /// Append a debug line (and mirror it to stderr). Cheap when debug is off.
    fn log(&mut self, message: impl AsRef<str>, cx: &mut Context<Self>) {
        let line = format!(
            "{} {}",
            chrono::Local::now().format("%H:%M:%S"),
            message.as_ref()
        );
        if self.config.debug {
            eprintln!("[rust-finder] {line}");
            self.logs.push(line);
            self.log_scroll.scroll_to_bottom();
            if self.logs.len() > 400 {
                let excess = self.logs.len() - 400;
                self.logs.drain(..excess);
            }
            cx.notify();
        }
    }

    fn set_debug(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.debug = enabled;
        let _ = self.config.save();
        self.refresh_menus(cx);
        self.log(
            if enabled {
                "debug mode on"
            } else {
                "debug mode off"
            },
            cx,
        );
        cx.notify();
    }

    /// True while a modal layer (dialog, shortcuts panel, menu) covers the
    /// window. GPUI hover ignores occlusion, so hover styles are switched off
    /// underneath to avoid rows lighting up behind a dialog.
    fn overlay_open(&self) -> bool {
        self.show_llm_dialog || self.show_shortcuts || self.menu.is_some()
    }

    fn set_view_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        if self.view_mode != mode {
            self.refresh_menus(cx);
            self.view_mode = mode;
            self.rename = None;
            self.reveal_cursor();
            cx.notify();
        }
    }

    fn zoom_grid(&mut self, delta: f32, cx: &mut Context<Self>) {
        let next = (self.grid_cell + delta * 12.0).clamp(GRID_CELL_MIN, GRID_CELL_MAX);
        if next != self.grid_cell {
            self.grid_cell = next;
            self.grid_rows = 0; // force the grid to re-measure
            self.reveal_cursor();
            cx.notify();
        }
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection.select_all(self.entries.len());
        cx.notify();
    }

    fn handle_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // While renaming, the text field owns the keyboard.
        if self.rename.is_some() {
            return;
        }
        let ks = &event.keystroke;
        let (cmd, shift) = (ks.modifiers.platform, ks.modifiers.shift);

        // The shortcut overview: ⌘/ or ? toggles, Escape closes.
        if (cmd && ks.key == "/") || (!cmd && ks.key == "?") {
            self.show_shortcuts = !self.show_shortcuts;
            cx.notify();
            return;
        }
        if self.show_shortcuts && ks.key == "escape" {
            self.show_shortcuts = false;
            cx.notify();
            return;
        }

        if !cmd {
            match (ks.key.as_str(), self.view_mode) {
                ("home", _) => return self.move_cursor_to(false, shift, cx),
                ("end", _) => return self.move_cursor_to(true, shift, cx),
                // List: Right opens. Grid: arrows move by one cell, a row at a
                // time vertically.
                ("down", ViewMode::List | ViewMode::Column) => {
                    return self.move_cursor(1, shift, cx)
                }
                ("up", ViewMode::List | ViewMode::Column) => {
                    return self.move_cursor(-1, shift, cx)
                }
                ("right", ViewMode::List | ViewMode::Column) if !shift => {
                    return self.open_selected(cx)
                }
                // Column view: ← focuses the parent column, keeping the
                // folder we came from selected (Finder semantics).
                ("left", ViewMode::Column) if !shift => return self.go_up_selecting_self(cx),
                ("down", ViewMode::Grid) => {
                    let cols = self.grid_columns.max(1) as i32;
                    return self.move_cursor(cols, shift, cx);
                }
                ("up", ViewMode::Grid) => {
                    let cols = -(self.grid_columns.max(1) as i32);
                    return self.move_cursor(cols, shift, cx);
                }
                ("left", ViewMode::Grid) => return self.move_cursor(-1, shift, cx),
                ("right", ViewMode::Grid) => return self.move_cursor(1, shift, cx),
                _ => {}
            }
        }
        if cmd {
            // gpui reports ⌘⇧. as key ">" and clears the shift flag for
            // non-letter keys; letters keep shift (⌘⇧N arrives as "n"+shift).
            match (ks.key.as_str(), shift) {
                ("." | ">", _) => return self.toggle_hidden(cx),
                ("up", false) => return self.go_up(cx),
                ("down", false) => return self.open_selected(cx),
                ("o", false) => return self.open_selected(cx),
                ("f", _) => return self.focus_search(window, cx),
                ("1", _) => return self.set_view_mode(ViewMode::List, cx),
                ("2", _) => return self.set_view_mode(ViewMode::Grid, cx),
                ("3", _) => return self.set_view_mode(ViewMode::Column, cx),
                ("-", _) => return self.zoom_grid(-1.0, cx),
                ("=" | "+", _) => return self.zoom_grid(1.0, cx),
                ("a", false) => return self.select_all(cx),
                ("[", false) => return self.go_back(cx),
                ("]", false) => return self.go_forward(cx),
                ("c", _) => return self.copy_selected(cx),
                ("x", _) => return self.cut_selected(cx),
                ("v", _) => return self.paste(cx),
                ("d", false) => return self.duplicate_selected(cx),
                ("backspace", false) => return self.trash_selected(cx),
                ("n" | "N", true) => return self.new_folder(cx),
                _ => {}
            }
            return;
        }
        if !shift {
            match ks.key.as_str() {
                // Finder: Return renames.
                "enter" => {
                    if let Some(i) = self.selection.single() {
                        self.start_rename(i, window, cx);
                    }
                }
                "escape" => {
                    if self.menu.take().is_none() {
                        self.selection.clear();
                    }
                    cx.notify();
                }
                _ => {}
            }
        }
    }

    // ---- derived data -----------------------------------------------------

    fn crumbs(&self) -> Vec<(String, PathBuf)> {
        breadcrumb_items(&self.current_dir)
    }

    fn selected_entries(&self) -> Vec<FileEntry> {
        self.selection
            .selected()
            .filter_map(|i| self.entries.get(i).cloned())
            .collect()
    }

    fn status_text(&self) -> String {
        match &self.load_state {
            LoadState::Loading if self.is_searching() => {
                if self.config.ai_search_enabled() {
                    tr!("AI searching…", "AI 搜索中…").to_string()
                } else {
                    tr!("Searching…", "正在搜索…").to_string()
                }
            }
            LoadState::Loading => tr!("Loading…", "正在加载…").to_string(),
            LoadState::Failed(_) => {
                tr!("Unable to display this folder", "无法显示此文件夹").to_string()
            }
            LoadState::Idle if self.is_searching() => {
                let n = self.entries.len();
                let q = self.search_query.as_deref().unwrap_or("");
                if self.config.ai_search_enabled() {
                    format!("{} · {}", tr!("AI", "AI"), Tr::default().results_for(n, q))
                } else {
                    Tr::default().results_for(n, q)
                }
            }
            LoadState::Idle => {
                let n = self.entries.len();
                let s = self.selection.len();
                let tr = Tr::default();
                let mut s_text = tr.items(n);
                if !self.selection.is_empty() {
                    s_text.push_str(&tr.selected_suffix(s));
                }
                s_text
            }
        }
    }
}

/// Split a path into breadcrumb items: label + the absolute path it leads to.
/// The root volume is labelled "Macintosh HD" like Finder does.
pub fn breadcrumb_items(path: &std::path::Path) -> Vec<(String, PathBuf)> {
    use std::path::Component;
    let root = PathBuf::from("/");
    let mut items = vec![(
        tr!("Macintosh HD", "Macintosh HD").to_string(),
        root.clone(),
    )];
    let mut acc = root;
    for comp in path.components() {
        if let Component::Normal(name) = comp {
            acc.push(name);
            items.push((name.to_string_lossy().into_owned(), acc.clone()));
        }
    }
    items
}

/// Hand a file to Launch Services (`open`), off the UI thread.
fn open_with_default_app(path: &std::path::Path) {
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let _ = Command::new("open").arg(&path).status();
    });
}

// ---- rendering -------------------------------------------------------------

impl Render for Explorer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::current(cx);
        let focus_handle = self.focus_handle.clone();
        let focus_handle_for_click = focus_handle.clone();
        // Repaint when the system switches light/dark.
        window
            .observe_window_appearance(|_w, cx| cx.refresh_windows())
            .detach();
        let menu_layer: Option<AnyElement> = self.menu.clone().map(|menu| {
            self.render_menu(menu, &theme, window, cx)
                .into_any_element()
        });

        let root = div()
            .id("root")
            .track_focus(&focus_handle)
            .key_context("Explorer")
            .on_key_down(cx.listener(Self::handle_key));
        let root = wire_menu_actions!(
            root,
            cx;
            NewFolder,
            Rename,
            MoveToTrash,
            Cut,
            Copy,
            Paste,
            SelectAll,
            ToggleHidden,
            ListView,
            IconView,
            ColumnView,
            SortByName,
            SortBySize,
            SortByKind,
            SortByModified,
            AppearanceSystem,
            AppearanceLight,
            AppearanceDark,
            LangSystem,
            LangEnglish,
            LangChinese,
            ShowShortcuts,
            GoBack,
            GoForward,
            GoUp,
            Search,
            ZoomIn,
            ZoomOut,
            LlmSettings,
            ToggleDebug,
            Minimize,
            Zoom,
            CloseWindow,
        );
        root.on_scroll(cx.listener(Self::on_scroll_wheel))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _w, cx| {
                this.on_scrollbar_drag(event.position, cx)
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _e, _w, _cx| this.end_scrollbar_drag()),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _e, _w, _cx| this.end_scrollbar_drag()),
            )
            .on_mouse_down(MouseButton::Left, move |_e, window, cx| {
                let focus_handle = focus_handle_for_click.clone();
                // Clicking anywhere in the window brings keyboard focus back.
                focus_handle.focus(window, cx);
            })
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_sm()
            .child(self.render_toolbar(&theme, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(self.render_sidebar(&theme, cx))
                    .child(self.render_content(&theme, window, cx))
                    .child(self.render_inspector(&theme, cx)),
            )
            .when(self.config.debug, |el| {
                el.child(self.render_debug_panel(&theme, cx))
            })
            .child(self.render_status_bar(&theme))
            .when(self.show_shortcuts, |el| {
                el.child(self.render_shortcuts(&theme, window, cx))
            })
            .when(self.show_llm_dialog, |el| {
                el.child(self.render_llm_dialog(&theme, window, cx))
            })
            // Menus go last so they sit above dialogs and panels.
            .children(menu_layer)
    }
}

impl Explorer {
    fn render_toolbar(
        &self,
        t: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover_ok = !self.overlay_open();
        let search_focused = self.search_input.read(cx).focus_handle.is_focused(window);
        let search_expanded = search_focused || self.is_searching();
        let this = cx.entity();

        let nav_button = |id: &'static str,
                          glyph: &'static str,
                          enabled: bool,
                          go: fn(&mut Self, &mut Context<Self>)| {
            let this = this.clone();
            div()
                .id(id)
                .size(px(28.0))
                .flex()
                .justify_center()
                .items_center()
                .rounded_md()
                .text_color(if enabled { t.text } else { t.disabled })
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .when(hover_ok, |el| {
                            el.hover(move |s: StyleRefinement| s.bg(t.hover))
                        })
                        .on_click(move |_e, _w, cx| this.update(cx, go))
                })
                .child(glyph)
        };

        let crumbs = self.crumbs();
        let last = crumbs.len().saturating_sub(1);

        div()
            .h(px(44.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_1()
            .px_3()
            .bg(t.sidebar)
            .border_b_1()
            .border_color(t.border)
            .child(nav_button(
                "nav-back",
                "‹",
                self.history.can_go_back(),
                Self::go_back,
            ))
            .child(nav_button(
                "nav-forward",
                "›",
                self.history.can_go_forward(),
                Self::go_forward,
            ))
            .child(div().w_2())
            .child(
                // Breadcrumbs shrink and are clipped from the start, so the
                // current folder stays visible and the search box never gets
                // pushed out of the window.
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .children(crumbs.into_iter().enumerate().map(|(i, (label, path))| {
                        let this = this.clone();
                        let (this_drop, path_drop) = (this.clone(), path.clone());
                        div()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .child(
                                attach_drop_only(
                                    div(),
                                    ElementId::NamedInteger("crumb".into(), i as u64),
                                    path_drop,
                                    this_drop,
                                    t,
                                )
                                .id(ElementId::NamedInteger("crumb".into(), i as u64))
                                .px_1p5()
                                .py_0p5()
                                .rounded_md()
                                .flex_shrink_0()
                                .whitespace_nowrap()
                                .text_color(if i == last { t.text } else { t.secondary_text })
                                .cursor_pointer()
                                .when(hover_ok, |el| {
                                    el.hover(move |s: StyleRefinement| s.bg(t.hover))
                                })
                                .on_click(move |_e, _w, cx| {
                                    this.update(cx, |this, cx| this.navigate(path.clone(), cx));
                                })
                                .child(label),
                            )
                            .when(i < last, |el| {
                                el.child(div().text_color(t.secondary_text).child("›"))
                            })
                    })),
            )
            .child(div().w_2())
            .child(div().flex_shrink_0().child(self.render_view_toggle(t, cx)))
            .child(div().w_2())
            .child(
                div()
                    .id("search-box")
                    .w(px(240.0))
                    .h(px(26.0))
                    .flex_shrink_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(if search_expanded { t.accent } else { t.border })
                    .when(search_focused, |el| el.shadow_sm())
                    .when(hover_ok, |el| {
                        el.hover(move |s: StyleRefinement| s.border_color(t.accent))
                    })
                    .bg(t.background)
                    .text_color(t.secondary_text)
                    .on_mouse_down(MouseButton::Left, |_e, _w, cx| {
                        // Keep clicks on the box away from the empty-area
                        // handlers; the field inside handles focus itself.
                        cx.stop_propagation();
                    })
                    .child("🔍")
                    .child(div().flex_1().min_w_0().child(self.search_input.clone()))
                    .child(self.render_ai_toggle(t, cx))
                    .when(self.is_searching(), |el| {
                        el.child(
                            div()
                                .id("search-clear")
                                .text_xs()
                                .cursor_pointer()
                                .text_color(t.secondary_text)
                                .when(hover_ok, |el| {
                                    el.hover(move |s: StyleRefinement| s.bg(t.hover))
                                })
                                .on_click(cx.listener(|this, _e, _w, cx| {
                                    this.search_input.update(cx, |input, cx| input.clear(cx));
                                }))
                                .child("✕"),
                        )
                    })
                    .with_animation(
                        ElementId::NamedInteger("search-box-width".into(), search_expanded as u64),
                        Animation::new(Duration::from_millis(160)).with_easing(ease_in_out),
                        // Both directions animate: 240 → 320 on focus and
                        // 320 → 240 when focus leaves.
                        move |el, delta| {
                            let width = if search_expanded {
                                240.0 + 80.0 * delta
                            } else {
                                320.0 - 80.0 * delta
                            };
                            el.w(px(width))
                        },
                    ),
            )
    }

    /// List / Grid switch, like Finder's view buttons.
    fn render_view_toggle(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let hover_ok = !self.overlay_open();
        let this = cx.entity();
        let button =
            |id: &'static str, glyph: &'static str, mode: ViewMode, tooltip: &'static str| {
                let this = this.clone();
                let active = self.view_mode == mode;
                div()
                    .id(id)
                    .tooltip(move |_w, cx| {
                        cx.new(|_| TooltipLabel {
                            text: SharedString::from(tooltip),
                        })
                        .into()
                    })
                    .size(px(26.0))
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded_md()
                    .text_color(if active {
                        t.on_selection
                    } else {
                        t.secondary_text
                    })
                    .bg(if active { t.accent } else { t.sidebar })
                    .cursor_pointer()
                    .when(hover_ok, |el| {
                        el.hover(move |s: StyleRefinement| s.bg(t.hover))
                    })
                    .on_click(move |_e, _w, cx| {
                        this.update(cx, |this, cx| this.set_view_mode(mode, cx))
                    })
                    .child(glyph)
            };
        div()
            .flex()
            .items_center()
            .gap_0p5()
            .p(px(2.0))
            .rounded_md()
            .bg(t.background)
            .border_1()
            .border_color(t.border)
            .child(button(
                "view-list",
                "☰",
                ViewMode::List,
                tr!("List view (⌘1)", "列表视图 (⌘1)"),
            ))
            .child(button(
                "view-grid",
                "▦",
                ViewMode::Grid,
                tr!("Icon view (⌘2)", "图标视图 (⌘2)"),
            ))
            .child(button(
                "view-column",
                "ǁ",
                ViewMode::Column,
                tr!("Column view (⌘3)", "分栏视图 (⌘3)"),
            ))
    }

    /// ✨ in the search box: on/off when a key is configured, disabled grey
    /// otherwise (clicking then explains what to do).
    fn render_ai_toggle(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let hover_ok = !self.overlay_open();
        let this = cx.entity();
        let configured = self.config.llm.is_configured();
        let active = configured && self.config.ai_search_enabled();
        let label = if !configured {
            tr!(
                "AI search: configure an API key",
                "AI 搜索：需要配置 API Key"
            )
            .to_string()
        } else if active {
            tr!("AI search on", "AI 搜索已开启").to_string()
        } else {
            tr!("AI search off", "AI 搜索已关闭").to_string()
        };
        div()
            .id("ai-toggle")
            .tooltip(move |_w, cx| {
                cx.new(|_| TooltipLabel {
                    text: SharedString::from(label.clone()),
                })
                .into()
            })
            .size(px(20.0))
            .flex()
            .justify_center()
            .items_center()
            .rounded_full()
            .text_xs()
            .bg(if active { t.accent } else { t.background })
            .text_color(if active {
                t.on_selection
            } else if configured {
                t.text
            } else {
                t.disabled
            })
            // Always clickable: without a key it opens the setup dialog.
            .cursor_pointer()
            .when(hover_ok, |el| {
                el.hover(move |s: StyleRefinement| s.bg(t.hover))
            })
            .on_click(move |_e, window, cx| {
                this.update(cx, |this, cx| this.toggle_ai_search(window, cx));
            })
            .child("✨")
    }

    /// First-run invitation / settings dialog for the LLM endpoint.
    fn render_llm_dialog(
        &self,
        t: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let this = cx.entity();
        let first_run = self.llm_dialog_first_run;
        let field = |label: String, input: Entity<TextInput>| {
            let field_id = SharedString::from(format!("llm-field-{label}"));
            let focused = input.read(cx).focus_handle.is_focused(window);
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_xs().text_color(t.secondary_text).child(label))
                .child(
                    div()
                        .id(field_id)
                        .w_full()
                        .h(px(28.0))
                        .px_2()
                        .flex()
                        .items_center()
                        .rounded_md()
                        .border_1()
                        .border_color(if focused { t.accent } else { t.border })
                        .when(focused, |el| el.shadow_sm())
                        .bg(t.background)
                        .hover(move |s: StyleRefinement| s.border_color(t.accent))
                        .child(div().flex_1().min_w_0().child(input)),
                )
        };
        let this_cancel = this.clone();
        let this_save = this.clone();
        div()
            .id("llm-overlay")
            .absolute()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x00000066))
            .on_mouse_down(MouseButton::Left, |_e, _w, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_e, _w, cx| cx.stop_propagation())
            .child(
                div()
                    .id("llm-card")
                    .w(px(520.0))
                    .p(px(24.0))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .bg(t.menu_bg)
                    .rounded_lg()
                    .border_1()
                    .border_color(t.border)
                    .shadow_lg()
                    .with_animation(
                        "llm-card",
                        Animation::new(Duration::from_millis(160)).with_easing(ease_in_out),
                        |el, delta| el.opacity(delta),
                    )
                    .child(
                        div()
                            .text_lg()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .child(if first_run {
                                tr!(
                                    "Set up AI search",
                                    "设置 AI 语义搜索"
                                )
                            } else {
                                tr!("AI Search Settings", "AI 搜索设置")
                            }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(t.secondary_text)
                            .child(tr!(
                                "Describe what you are looking for in plain language (e.g. “the PPT I made yesterday”) and an LLM turns it into a search. Any OpenAI-compatible API works; the key stays on this Mac. You can configure this later in Settings › AI Search.",
                                "用自然语言描述要找的文件（如“我昨天做的那个PPT”），由 LLM 把它变成搜索条件。支持任何 OpenAI 兼容的接口；Key 只保存在本机。之后可在 菜单 › 设置 › AI 搜索设置 中配置。"
                            )),
                    )
                    .child(field(
                        tr!("API Key", "API Key").to_string(),
                        self.llm_key.clone(),))
                    .child(field(
                        tr!("Base URL (optional)", "Base URL（可选）").to_string(),
                        self.llm_base.clone(),))
                    .child(field(
                        tr!("Model (optional)", "模型（可选）").to_string(),
                        self.llm_model.clone(),))
                    .child(
                        div().text_xs().text_color(t.secondary_text).child(tr!(
                            "Leave base URL and model empty for OpenAI (gpt-4o-mini). Examples: https://api.deepseek.com/v1 with model deepseek-chat; http://localhost:11434/v1 for Ollama.",
                            "Base URL 和模型留空则使用 OpenAI（gpt-4o-mini）。例如：https://api.deepseek.com/v1 + deepseek-chat；Ollama 用 http://localhost:11434/v1。"
                        )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                div()
                                    .id("llm-cancel")
                                    .px_3()
                                    .h(px(30.0))
                                    .flex()
                                    .items_center()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .text_color(t.text)
                                    .hover(move |s: StyleRefinement| s.bg(t.hover))
                                    .on_click(move |_e, window, cx| {
                                        this_cancel.update(cx, |this, cx| {
                                            this.close_llm_dialog(false, window, cx)
                                        });
                                    })
                                    .child(if first_run {
                                        tr!("Set up later", "稍后配置")
                                    } else {
                                        tr!("Cancel", "取消")
                                    }),
                            )
                            .child(
                                div()
                                    .id("llm-save")
                                    .px_3()
                                    .h(px(30.0))
                                    .flex()
                                    .items_center()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(t.accent)
                                    .text_color(t.on_selection)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .hover(move |s: StyleRefinement| s.opacity(0.9))
                                    .on_click(move |_e, window, cx| {
                                        this_save.update(cx, |this, cx| {
                                            this.close_llm_dialog(true, window, cx)
                                        });
                                    })
                                    .child(tr!("Save", "保存")),
                            ),
                    ),
            )
    }

    fn render_sidebar(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let hover_ok = !self.overlay_open();
        let this = cx.entity();
        let make_item = |id: SharedString, label: String, path: PathBuf, is_current: bool| {
            let this = this.clone();
            let (this_drop, path_drop) = (this.clone(), path.clone());
            attach_drop_only(div(), id, path_drop, this_drop, t)
                .px_2()
                .h(px(26.0))
                .flex()
                .items_center()
                .rounded_md()
                .text_color(t.text)
                .bg(if is_current {
                    t.sidebar_active
                } else {
                    t.sidebar
                })
                .cursor_pointer()
                .when(hover_ok, |el| {
                    el.hover(move |s: StyleRefinement| s.bg(t.hover))
                })
                .on_click(move |_e, _w, cx| {
                    this.update(cx, |this, cx| this.navigate(path.clone(), cx));
                })
                .child(label)
                .into_any_element()
        };

        let home_label = self
            .home
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| tr!("Home", "个人目录").to_string());

        let favorites: Vec<AnyElement> = self
            .favorites
            .iter()
            .map(|(label, path)| {
                let is_current = self.current_dir == *path;
                make_item(
                    format!("fav-{label}").into(),
                    label.clone(),
                    path.clone(),
                    is_current,
                )
            })
            .collect();

        let locations: Vec<AnyElement> = [
            (home_label, self.home.clone()),
            (
                tr!("Macintosh HD", "Macintosh HD").to_string(),
                PathBuf::from("/"),
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (label, path))| {
            let is_current = self.current_dir == path;
            make_item(format!("loc-{i}").into(), label, path, is_current)
        })
        .collect();

        div()
            .w(px(190.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .py_2()
            .px_2()
            .gap_4()
            .bg(t.sidebar)
            .border_r_1()
            .border_color(t.border)
            .child(sidebar_section(tr!("Favorites", "个人收藏"), t, favorites))
            .child(sidebar_section(tr!("Locations", "位置"), t, locations))
    }

    fn render_content(&mut self, t: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let hover_ok = !self.overlay_open();
        let this = cx.entity();
        // Grid geometry depends on the available width and the zoom level.
        let grid_cell = self.grid_cell;
        let avail = window.viewport_size().width.as_f32() - SIDE_PANELS - 24.0;
        self.grid_columns = ((avail / (grid_cell + 8.0)).floor() as usize).max(1);
        let grid_rows = self.entries.len().div_ceil(self.grid_columns);
        if grid_rows != self.grid_rows {
            self.grid_rows = grid_rows;
            self.grid_state
                .reset_with_uniform_height(grid_rows, px(grid_cell + 8.0));
        }
        if self.view_mode == ViewMode::Grid {
            for entry in self.entries.iter() {
                let key = IconKey::for_entry(entry);
                self.icons
                    .clone()
                    .ensure_loaded(key, INSPECTOR_ICON, entry.path.clone(), cx);
            }
        }
        let grid_columns = self.grid_columns;
        let is_grid = self.view_mode == ViewMode::Grid;
        let entries = Rc::clone(&self.entries);
        let selection = self.selection.clone();
        let theme = t.clone();
        let loading = self.load_state == LoadState::Loading;
        let rename = self.rename.as_ref().map(|r| {
            let index = self
                .entries
                .iter()
                .position(|e| e.path == r.path)
                .unwrap_or(usize::MAX);
            (index, r.input.clone())
        });
        let search_hits = self.search_hits.clone();
        let icons = Rc::clone(&self.icons);
        if !is_grid {
            for entry in self.entries.iter() {
                let key = IconKey::for_entry(entry);
                icons.ensure_loaded(key, ROW_ICON, entry.path.clone(), cx);
            }
        }
        let name_width = name_column_width(window.viewport_size().width);
        // The rename field wraps to the Name column, like Finder, instead of
        // spilling into the columns to its right.
        let wrap_width = px((name_width - 28.0).max(80.0));
        if let Some((_, input)) = &rename {
            input.update(cx, |input, cx| input.set_wrap_width(Some(wrap_width), cx));
        }
        let cut_paths: Rc<Vec<PathBuf>> = Rc::new(
            self.clipboard
                .as_ref()
                .filter(|c| c.op == ClipOp::Cut)
                .map(|c| c.paths.clone())
                .unwrap_or_default(),
        );

        if self.view_mode == ViewMode::Column {
            let _ = is_grid;
            return self.render_columns(t, window, cx);
        }
        let body: AnyElement = match &self.load_state {
            LoadState::Failed(err) => div()
                .id("content-error")
                .flex_1()
                .flex()
                .flex_col()
                .justify_center()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_color(t.danger)
                        .child(tr!("Could not open this folder", "无法打开此文件夹")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(t.secondary_text)
                        .child(err.clone()),
                )
                .into_any_element(),
            _ if is_grid => {
                let this_click = this.clone();
                let this_menu = this.clone();
                let this_press = this.clone();
                let icons = icons.clone();
                let cell_px = grid_cell;
                uniform_list("grid", grid_rows, move |row_range, _window, _cx| {
                    row_range
                        .map(|row| {
                            let cells = (0..grid_columns)
                                .filter_map(|col| {
                                    let index = row * grid_columns + col;
                                    let entry = entries.get(index)?;
                                    let is_selected = selection.contains(index);
                                    let is_cursor =
                                        selection.cursor() == Some(index) && !is_selected;
                                    let is_cut = cut_paths.contains(&entry.path);
                                    let icon =
                                        icons.get(&IconKey::for_entry(entry), INSPECTOR_ICON);
                                    let renaming =
                                        matches!(&rename, Some((i, input)) if *i == index)
                                            .then(|| rename.as_ref().unwrap().1.clone());
                                    let this_click = this_click.clone();
                                    let this_menu = this_menu.clone();
                                    let this_press = this_press.clone();
                                    let pressed_path = entry.path.clone();
                                    let (payload, drop_target) =
                                        drag_for(index, &entries, &selection);
                                    let this_drag = this_click.clone();
                                    Some(
                                        attach_drag(
                                            div(),
                                            ElementId::Integer(index as u64),
                                            payload,
                                            drop_target,
                                            this_drag,
                                            &theme,
                                        )
                                        .w(px(cell_px))
                                        .h(px(cell_px + 4.0))
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .justify_start()
                                        .gap_1()
                                        .pt(px(8.0))
                                        .px(px(4.0))
                                        .rounded_md()
                                        .bg(if is_selected {
                                            theme.selection
                                        } else {
                                            theme.background
                                        })
                                        .when(is_cursor, |el| {
                                            el.border_1().border_color(theme.cursor_ring)
                                        })
                                        .when(!is_selected && hover_ok, |el| {
                                            el.hover(move |s: StyleRefinement| s.bg(theme.hover))
                                        })
                                        .on_mouse_down(MouseButton::Left, move |_e, _w, cx| {
                                            cx.stop_propagation();
                                            this_press.update(cx, |this, cx| {
                                                let renaming_other = this
                                                    .rename
                                                    .as_ref()
                                                    .is_some_and(|r| r.path != pressed_path);
                                                if renaming_other {
                                                    this.commit_rename_on_blur(cx);
                                                }
                                            });
                                        })
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            move |event, window, cx| {
                                                this_menu.update(cx, |this, cx| {
                                                    this.on_row_right_click(
                                                        index, event, window, cx,
                                                    )
                                                });
                                            },
                                        )
                                        .on_click(move |event, window, cx| {
                                            this_click.update(cx, |this, cx| {
                                                this.on_row_click(index, event, window, cx)
                                            });
                                        })
                                        .child(match renaming {
                                            Some(input) => div()
                                                .w_full()
                                                .min_h(px(20.0))
                                                .child(input)
                                                .into_any_element(),
                                            None => {
                                                // The icon scales with the cell (⌘+ / ⌘−).
                                                let icon_px = (cell_px * 0.5).clamp(24.0, 96.0);
                                                div()
                                                    .flex()
                                                    .justify_center()
                                                    .items_center()
                                                    .h(px(icon_px + 4.0))
                                                    .child(match icon {
                                                        Some(image) => gpui::img(image)
                                                            .size(px(icon_px))
                                                            .into_any_element(),
                                                        None => div()
                                                            .text_xs()
                                                            .text_color(theme.secondary_text)
                                                            .child("·")
                                                            .into_any_element(),
                                                    })
                                                    .into_any_element()
                                            }
                                        })
                                        .child(
                                            div()
                                                .w_full()
                                                .text_xs()
                                                .text_center()
                                                .line_clamp(2)
                                                .overflow_hidden()
                                                .text_color(if is_selected {
                                                    theme.on_selection
                                                } else {
                                                    theme.text
                                                })
                                                .when(is_cut && !is_selected, |el| el.opacity(0.45))
                                                .child(SharedString::from(entry.name.clone())),
                                        )
                                        .into_any_element(),
                                    )
                                })
                                .collect::<Vec<_>>();
                            div()
                                .w_full()
                                .flex()
                                .items_start()
                                .gap(px(8.0))
                                .children(cells)
                                .into_any_element()
                        })
                        .collect()
                })
                .flex_1()
                .into_any_element()
            }
            _ => list(self.list_state.clone(), move |index, _window, _cx| {
                let is_selected = selection.contains(index);
                let is_cursor = selection.cursor() == Some(index) && !is_selected;
                let this_click = this.clone();
                let this_menu = this.clone();
                let this_press = this.clone();
                let this_drag = this.clone();
                let pressed_path = entries[index].path.clone();
                let (payload, drop_target) = drag_for(index, &entries, &selection);
                let is_cut = cut_paths.contains(&entries[index].path);
                let name_cell: AnyElement = match &rename {
                    Some((i, input)) if *i == index => div()
                        .flex_1()
                        .min_w_0()
                        .min_h(px(22.0))
                        .py(px(3.0))
                        .px_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(theme.accent)
                        .bg(theme.background)
                        .text_color(theme.text)
                        .child(input.clone())
                        .into_any_element(),
                    _ => row_name(
                        &entries[index],
                        search_hits
                            .as_ref()
                            .and_then(|hits| hits.get(index))
                            .map(|h| h.display_path.as_str()),
                        is_selected,
                        is_cut,
                        &theme,
                        name_width,
                    ),
                };
                let is_renaming = matches!(&rename, Some((i, _)) if *i == index);
                attach_drag(
                    div(),
                    ElementId::Integer(index as u64),
                    payload,
                    drop_target,
                    this_drag,
                    &theme,
                )
                // A row being renamed grows to fit the wrapped field.
                .when(is_renaming, |el| el.min_h(px(ROW_HEIGHT)))
                .when(!is_renaming, |el| el.h(px(ROW_HEIGHT)))
                .w_full()
                .flex()
                .items_center()
                .px_3()
                .gap_3()
                .rounded_sm()
                .bg(if is_selected {
                    theme.selection
                } else {
                    theme.background
                })
                .when(is_cursor, |el| {
                    el.border_1().border_color(theme.cursor_ring)
                })
                .when(!is_selected && hover_ok, |el| {
                    el.hover(move |s: StyleRefinement| s.bg(theme.hover))
                })
                // Keep clicks on rows away from the empty-area handlers,
                // and end a rename of *another* entry the moment the
                // mouse goes down, without waiting for focus changes.
                .on_mouse_down(MouseButton::Left, move |_e, _w, cx| {
                    cx.stop_propagation();
                    this_press.update(cx, |this, cx| {
                        let renaming_other =
                            this.rename.as_ref().is_some_and(|r| r.path != pressed_path);
                        if renaming_other {
                            this.commit_rename_on_blur(cx);
                        }
                    });
                })
                .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                    this_menu.update(cx, |this, cx| {
                        this.on_row_right_click(index, event, window, cx)
                    });
                })
                .on_click(move |event, window, cx| {
                    this_click.update(cx, |this, cx| this.on_row_click(index, event, window, cx));
                })
                .child(row_icon(
                    &entries[index],
                    icons.get(&IconKey::for_entry(&entries[index]), ROW_ICON),
                    is_selected,
                    &theme,
                ))
                .child(name_cell)
                .child(row_size(&entries[index], is_selected, &theme))
                .child(row_kind(&entries[index], is_selected, &theme))
                .child(row_modified(&entries[index], is_selected, &theme))
                .into_any_element()
            })
            .flex_1()
            .into_any_element(),
        };

        let this = cx.entity();
        let this_empty = this.clone();
        let this_empty_r = this.clone();
        let this_body_drop = this.clone();
        let body_drop_dir = self.current_dir.clone();
        div()
            .id("content")
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(t.background)
            .when(!is_grid, |el| el.child(self.render_table_header(t, cx)))
            .child(
                attach_drop_only(div(), "content-body", body_drop_dir, this_body_drop, t)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .relative()
                    .when(loading, |el| el.opacity(0.6))
                    // Clicking empty space clears the selection; right-click
                    // opens the folder menu.
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        this_empty.update(cx, |this, cx| {
                            this.commit_rename_on_blur(cx);
                            this.focus_handle.focus(window, cx);
                            this.selection.clear();
                            cx.notify();
                        });
                    })
                    .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                        this_empty_r.update(cx, |this, cx| {
                            this.on_empty_area_right_click(event, window, cx)
                        });
                    })
                    .child(body)
                    .child(self.render_scrollbar(t, cx)),
            )
            .into_any_element()
    }

    fn render_table_header(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let hover_ok = !self.overlay_open();
        let this = cx.entity();
        let (key, order) = self.sort;
        let arrow = match order {
            SortOrder::Ascending => "↑",
            SortOrder::Descending => "↓",
        };
        let column = |id: &'static str,
                      label: &'static str,
                      col_key: SortKey,
                      width: Option<Pixels>,
                      right: bool| {
            let this = this.clone();
            let active = key == col_key;
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_1()
                .px_1p5()
                .h(px(20.0))
                .rounded_sm()
                .when(width.is_some(), |el| el.w(width.unwrap()))
                .when(right, |el| el.justify_end())
                .cursor_pointer()
                .text_color(if active { t.text } else { t.secondary_text })
                .when(hover_ok, |el| {
                    el.hover(move |s: StyleRefinement| s.bg(t.hover))
                })
                .on_click(move |_e, _w, cx| this.update(cx, |this, cx| this.set_sort(col_key, cx)))
                .child(label)
                .when(active, |el| el.child(arrow))
        };

        div()
            .h(px(26.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .px_3()
            .gap_3()
            .text_xs()
            .border_b_1()
            .border_color(t.border)
            .child(div().flex_1().pl(px(ROW_ICON_SIZE + 12.0)).child(column(
                "col-name",
                tr!("Name", "名称"),
                SortKey::Name,
                None,
                false,
            )))
            .child(column(
                "col-size",
                tr!("Size", "大小"),
                SortKey::Size,
                Some(px(COL_SIZE)),
                true,
            ))
            .child(column(
                "col-kind",
                tr!("Kind", "种类"),
                SortKey::Kind,
                Some(px(COL_KIND)),
                false,
            ))
            .child(column(
                "col-modified",
                tr!("Date Modified", "修改时间"),
                SortKey::Modified,
                Some(px(COL_MODIFIED)),
                false,
            ))
    }

    fn render_inspector(&mut self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_entry = self
            .selection
            .single()
            .and_then(|i| self.entries.get(i).cloned());
        if let Some(e) = &selected_entry {
            let key = IconKey::for_entry(e);
            self.icons
                .clone()
                .ensure_loaded(key, INSPECTOR_ICON, e.path.clone(), cx);
        }
        let big_icon = selected_entry
            .as_ref()
            .and_then(|e| self.icons.get(&IconKey::for_entry(e), INSPECTOR_ICON));
        // Kick off a background count for a selected folder if we don't have one.
        if let Some(e) = selected_entry
            .as_ref()
            .filter(|e| e.kind == EntryKind::Directory)
        {
            let path = e.path.clone();
            if !self.item_counts.contains_key(&path) {
                self.item_counts.insert(path.clone(), None);
                let path_clone = path.clone();
                cx.spawn(async move |this, cx| {
                    let count = cx
                        .background_spawn(async move { ops::count_items(&path_clone) })
                        .await;
                    this.update(cx, |this, cx| {
                        this.item_counts.insert(path, Some(count));
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
        let selected = self.selected_entries();

        let body: AnyElement = match self.selection.single() {
            None if selected.is_empty() => div()
                .text_color(t.secondary_text)
                .child(tr!("No selection", "未选择任何项目"))
                .into_any_element(),
            Some(_) => {
                let e = &selected[0];
                // Fade in whenever a different item is selected: the
                // animation id changes with the path.
                let id = ElementId::NamedInteger("inspector".into(), path_hash(&e.path));
                div()
                    .id(id.clone())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .with_animation(
                        id,
                        Animation::new(Duration::from_millis(160)).with_easing(ease_in_out),
                        |el, delta| el.opacity(delta),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_center()
                            .py(px(8.0))
                            .when_some(big_icon, |el, image| {
                                el.child(gpui::img(image).size(px(64.0)))
                            }),
                    )
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .line_clamp(2)
                            .child(SharedString::from(e.name.clone())),
                    )
                    .child(meta_row(tr!("Kind", "种类"), kind_label(e), t))
                    .child(if e.kind == EntryKind::Directory {
                        let count = self
                            .item_counts
                            .get(&e.path)
                            .and_then(|c| *c)
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| "…".to_string());
                        meta_row(tr!("Items", "项目数"), count, t)
                    } else {
                        meta_row(tr!("Size", "大小"), e.human_size(), t)
                    })
                    .child(meta_row(
                        tr!("Modified", "修改时间"),
                        format_modified(e.modified),
                        t,
                    ))
                    .child(meta_row(
                        tr!("Permissions", "权限"),
                        format!(
                            "{} ({:o})",
                            rust_finder_core::permission_string(e.mode),
                            e.mode & 0o777
                        ),
                        t,
                    ))
                    .child(meta_row(
                        tr!("Location", "位置"),
                        self.current_dir.display().to_string(),
                        t,
                    ))
                    .into_any_element()
            }
            None => {
                let n = selected.len();
                let bytes: u64 = selected.iter().map(|e| e.size).sum();
                let dirs = selected
                    .iter()
                    .filter(|e| e.kind == EntryKind::Directory)
                    .count();
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .child(Tr::default().items_selected(n)),
                    )
                    .child(meta_row(tr!("Folders", "文件夹"), dirs.to_string(), t))
                    .child(meta_row(tr!("Files", "文件"), (n - dirs).to_string(), t))
                    .child(meta_row(
                        tr!("Total size", "总大小"),
                        rust_finder_core::format_size(bytes),
                        t,
                    ))
                    .into_any_element()
            }
        };

        div()
            .w(px(230.0))
            .flex_shrink_0()
            .p_3()
            .bg(t.sidebar)
            .border_l_1()
            .border_color(t.border)
            .child(
                div()
                    .mb_3()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t.secondary_text)
                    .child(tr!("Inspector", "检查器")),
            )
            .child(body)
    }

    /// The list state that owns the vertical scrolling right now.
    fn active_list_state(&self) -> ListState {
        match self.view_mode {
            ViewMode::Grid => self.grid_state.clone(),
            _ => self.list_state.clone(),
        }
    }

    /// Begin dragging the scrollbar thumb.
    fn begin_scrollbar_drag(
        &mut self,
        mouse_y: Pixels,
        thumb_top: Pixels,
        max_offset: Pixels,
        track_space: Pixels,
        cx: &mut Context<Self>,
    ) {
        let state = self.active_list_state();
        state.scrollbar_drag_started();
        self.scrollbar_drag = Some((state, mouse_y, thumb_top, max_offset, track_space));
        cx.notify();
    }

    fn on_scrollbar_drag(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((state, start_y, start_top, max_offset, track_space)) =
            self.scrollbar_drag.clone()
        else {
            return;
        };
        if track_space <= px(0.) || max_offset <= px(0.) {
            return;
        }
        let moved = position.y - start_y;
        let thumb_top = (start_top + moved).clamp(px(0.), track_space);
        let scroll_top = thumb_top / track_space * max_offset;
        // `set_offset_from_scrollbar` takes the negative of the scroll offset.
        state.set_offset_from_scrollbar(point(px(0.), -scroll_top));
        cx.notify();
    }

    fn end_scrollbar_drag(&mut self) {
        if let Some((state, ..)) = self.scrollbar_drag.take() {
            state.scrollbar_drag_ended();
        }
    }

    /// A visible, draggable scrollbar on the right edge of the content area.
    fn render_scrollbar(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let state = self.active_list_state();
        let max_offset = state.max_offset_for_scrollbar().y;
        let viewport_h = state.viewport_bounds().size.height;
        if max_offset <= px(0.) || viewport_h <= px(0.) {
            return div().into_any_element();
        }
        let current = (-state.scroll_px_offset_for_scrollbar().y).clamp(px(0.), max_offset);
        let total = (viewport_h + max_offset).as_f32();
        let vp = viewport_h.as_f32();
        let thumb_h = px((vp * vp / total.max(1.0)).max(32.0)).min(viewport_h);
        let track_space = viewport_h - thumb_h;
        let fraction = if max_offset > px(0.) {
            (current / max_offset).clamp(0., 1.)
        } else {
            0.
        };
        let thumb_top = track_space * fraction;
        let this = cx.entity();
        let dragging = self.scrollbar_drag.is_some();
        let (track, thumb) = if dragging {
            (gpui::rgba(0x00000022), t.secondary_text)
        } else {
            (gpui::rgba(0x00000000), gpui::rgba(0x88888855))
        };
        div()
            .id("scrollbar-track")
            .absolute()
            .right(px(0.0))
            .top(px(0.0))
            .h_full()
            .w(px(10.0))
            .flex()
            .flex_col()
            .items_center()
            .bg(track)
            .on_mouse_down(MouseButton::Left, |_e, _w, cx| cx.stop_propagation())
            .child(
                div()
                    .id("scrollbar-thumb")
                    .absolute()
                    .top(thumb_top)
                    .w(px(6.0))
                    .h(thumb_h)
                    .rounded_full()
                    .bg(thumb)
                    .hover(move |s: StyleRefinement| s.bg(t.secondary_text))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |event, _w, cx| {
                        cx.stop_propagation();
                        let max_offset = max_offset;
                        this.update(cx, |this, cx| {
                            this.begin_scrollbar_drag(
                                event.position.y,
                                thumb_top,
                                max_offset,
                                track_space,
                                cx,
                            )
                        });
                    }),
            )
            .into_any_element()
    }

    /// The debug console: the last few hundred log lines, monospaced.
    fn render_debug_panel(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let lines: Vec<AnyElement> = self
            .logs
            .iter()
            .map(|line| {
                div()
                    .w_full()
                    .whitespace_nowrap()
                    .child(SharedString::from(line.clone()))
                    .into_any_element()
            })
            .collect();
        div()
            .id("debug-panel")
            .h(px(140.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(t.border)
            .bg(t.background)
            .child(
                div()
                    .h(px(22.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .px_3()
                    .gap_3()
                    .bg(t.sidebar)
                    .border_b_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.secondary_text)
                            .child("Debug log"),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("debug-clear")
                            .text_xs()
                            .cursor_pointer()
                            .text_color(t.secondary_text)
                            .hover(move |s: StyleRefinement| s.bg(t.hover))
                            .on_click(move |_e, _w, cx| {
                                this.update(cx, |this, cx| {
                                    this.logs.clear();
                                    cx.notify();
                                });
                            })
                            .child("clear"),
                    ),
            )
            .child(
                div()
                    .id("debug-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.log_scroll)
                    .px_3()
                    .py_1()
                    .font_family("Menlo")
                    .text_xs()
                    .text_color(t.secondary_text)
                    .children(lines),
            )
    }

    fn render_status_bar(&self, t: &Theme) -> impl IntoElement {
        div()
            .h(px(24.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .px_3()
            .text_xs()
            .bg(t.sidebar)
            .text_color(t.secondary_text)
            .border_t_1()
            .border_color(t.border)
            .child(self.status_text())
            .child(div().flex_1())
            .when_some(self.notice.clone(), |el, notice| {
                let color = match notice.kind {
                    NoticeKind::Info => t.accent,
                    NoticeKind::Error => t.danger,
                };
                let id = ElementId::NamedInteger(
                    "notice".into(),
                    path_hash(PathBuf::from(notice.text.clone()).as_path()),
                );
                el.child(
                    div()
                        .id(id.clone())
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(color)
                        .with_animation(
                            id,
                            Animation::new(Duration::from_millis(200)).with_easing(ease_in_out),
                            |el, delta| el.opacity(delta),
                        )
                        .child(SharedString::from(notice.text.clone())),
                )
            })
            .child(div().flex_1())
            .child(SharedString::from(self.current_dir.display().to_string()))
    }

    /// The right-click menu: a full-window transparent layer that closes on
    /// any click, with the menu itself positioned at the cursor.
    fn render_menu(
        &self,
        menu: ContextMenu,
        t: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let this = cx.entity();
        let vp = window.viewport_size();
        let row_h = px(24.0);
        let height = px(menu.items.len() as f32 * 26.0 + 8.0);
        let mut x = menu.anchor.x;
        let mut y = menu.anchor.y;
        let max_x = vp.width - px(MENU_WIDTH) - px(8.0);
        let max_y = vp.height - height - px(8.0);
        if x > max_x {
            x = max_x;
        }
        if y > max_y {
            y = max_y;
        }

        let items = menu
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let this = this.clone();
                let action = item.action.clone();
                div()
                    .when(item.separator, |el| {
                        el.border_t_1()
                            .border_color(t.border)
                            .mt(px(4.0))
                            .pt(px(4.0))
                    })
                    .child(
                        div()
                            .id(ElementId::NamedInteger("menu-item".into(), i as u64))
                            .h(row_h)
                            .px_3()
                            .flex()
                            .items_center()
                            .rounded_sm()
                            .text_color(if item.enabled { t.text } else { t.disabled })
                            .when(item.enabled, |el| {
                                el.cursor_pointer()
                                    .hover(move |s: StyleRefinement| {
                                        s.bg(t.menu_hover).text_color(t.on_menu_hover)
                                    })
                                    .on_click(move |_e, window, cx| {
                                        this.update(cx, |this, cx| {
                                            this.run_menu_action(action.clone(), window, cx)
                                        });
                                    })
                            })
                            .child(item.label.clone()),
                    )
            })
            .collect::<Vec<_>>();

        let this_close = this.clone();
        let this_close_r = this.clone();
        div()
            .id("menu-overlay")
            .absolute()
            .size_full()
            .on_mouse_down(MouseButton::Left, move |_e, _w, cx| {
                cx.stop_propagation();
                this_close.update(cx, |this, cx| {
                    this.menu = None;
                    cx.notify();
                });
            })
            .on_mouse_down(MouseButton::Right, move |_e, _w, cx| {
                cx.stop_propagation();
                this_close_r.update(cx, |this, cx| {
                    this.menu = None;
                    cx.notify();
                });
            })
            .child(
                div()
                    .absolute()
                    .left(x)
                    .top(y)
                    .w(px(MENU_WIDTH))
                    .py(px(4.0))
                    .flex()
                    .flex_col()
                    .bg(t.menu_bg)
                    .rounded_md()
                    .border_1()
                    .border_color(t.border)
                    .shadow_lg()
                    .text_sm()
                    // Presses inside the menu must not reach the overlay,
                    // which would close the menu before the click completes.
                    .on_mouse_down(MouseButton::Left, |_e, _w, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_e, _w, cx| cx.stop_propagation())
                    .children(items),
            )
    }
}

// ---- row pieces ---------------------------------------------------------------

fn entry_dir_is_dir(e: &FileEntry) -> bool {
    e.kind == EntryKind::Directory
}

/// What a row/cell drags and whether it accepts drops: dragging a selected
/// row drags the whole selection (Finder behaviour); only folders accept
/// drops.
fn drag_for(
    index: usize,
    entries: &[FileEntry],
    selection: &Selection,
) -> (DragPayload, Option<PathBuf>) {
    let entry = &entries[index];
    let paths = if selection.contains(index) {
        selection
            .selected()
            .filter_map(|i| entries.get(i).map(|e| e.path.clone()))
            .collect()
    } else {
        vec![entry.path.clone()]
    };
    let drop_target = (entry.kind == EntryKind::Directory).then(|| entry.path.clone());
    (DragPayload { paths }, drop_target)
}

/// Make `el` draggable (with a ghost label and a native file payload for
/// other apps) and, when `drop_target` is a folder, a highlighted drop zone
/// for both internal drags and files dragged in from Finder.
fn attach_drag(
    el: Div,
    id: impl Into<ElementId>,
    payload: DragPayload,
    drop_target: Option<PathBuf>,
    this: Entity<Explorer>,
    t: &Theme,
) -> Stateful<Div> {
    let el = el
        .id(id)
        .on_drag(payload.clone(), |p: &DragPayload, _origin, _window, cx| {
            cx.new(|_| DragGhost {
                label: SharedString::from(p.label()),
            })
        })
        .external_drag_payload(|p: &DragPayload, _window, _cx| {
            Some(ExternalDragPayload::Files(FileDragPaths::new(
                p.paths.iter().cloned().map(|path| {
                    let is_dir = path.is_dir();
                    (path, is_dir)
                }),
            )))
        });
    let Some(target) = drop_target else { return el };
    let target_external = target.clone();
    let this_internal = this.clone();
    let this_external = this;
    let (accent, border) = (t.accent, t.border);
    el.drag_over::<DragPayload>(move |s, _dragged, _w, _cx| {
        s.bg(border).border_1().border_color(accent)
    })
    .drag_over::<ExternalPaths>(move |s, _dragged, _w, _cx| {
        s.bg(border).border_1().border_color(accent)
    })
    .on_drop(move |dragged: &DragPayload, window, cx| {
        this_internal.update(cx, |this, cx| {
            this.handle_drop(target.clone(), dragged.paths.clone(), window, cx)
        })
    })
    .on_drop(move |external: &ExternalPaths, window, cx| {
        this_external.update(cx, |this, cx| {
            this.handle_drop(
                target_external.clone(),
                external.paths().to_vec(),
                window,
                cx,
            )
        })
    })
}

/// Make `el` a highlighted drop zone for internal drags and Finder files,
/// dropping into `target`.
fn attach_drop_only(
    el: Div,
    id: impl Into<ElementId>,
    target: PathBuf,
    this: Entity<Explorer>,
    t: &Theme,
) -> Stateful<Div> {
    let el = el.id(id);
    let this_internal = this.clone();
    let this_external = this;
    let target_external = target.clone();
    let (accent, border) = (t.accent, t.border);
    el.drag_over::<DragPayload>(move |s, _dragged, _w, _cx| {
        s.bg(border).border_1().border_color(accent)
    })
    .drag_over::<ExternalPaths>(move |s, _dragged, _w, _cx| {
        s.bg(border).border_1().border_color(accent)
    })
    .on_drop(move |dragged: &DragPayload, window, cx| {
        this_internal.update(cx, |this, cx| {
            this.handle_drop(target.clone(), dragged.paths.clone(), window, cx)
        })
    })
    .on_drop(move |external: &ExternalPaths, window, cx| {
        this_external.update(cx, |this, cx| {
            this.handle_drop(
                target_external.clone(),
                external.paths().to_vec(),
                window,
                cx,
            )
        })
    })
}

/// On-screen size of a row icon. Icons are rendered at 2x for crispness.
const ROW_ICON_SIZE: f32 = 16.0;

/// Row icon: the system icon once loaded, a plain glyph until then.
fn row_icon(
    e: &FileEntry,
    icon: Option<std::sync::Arc<gpui::RenderImage>>,
    is_selected: bool,
    t: &Theme,
) -> AnyElement {
    let is_dir = e.kind == EntryKind::Directory;
    let slot = div()
        .w(px(ROW_ICON_SIZE))
        .flex()
        .justify_center()
        .items_center();
    match icon {
        Some(image) => slot
            .child(gpui::img(image).size(px(ROW_ICON_SIZE)).flex_shrink_0())
            .into_any_element(),
        None => slot
            .text_xs()
            .text_color(if is_dir {
                t.accent
            } else if is_selected {
                t.on_selection
            } else {
                t.secondary_text
            })
            .child(if is_dir { "▸" } else { "·" })
            .into_any_element(),
    }
}

/// Width available to the Name column for a window of `viewport_width`.
/// Fixed chrome: sidebar, inspector, the three other columns and paddings.
fn name_column_width(viewport_width: Pixels) -> f32 {
    const CHROME: f32 = 190.0 + 230.0 + COL_SIZE + COL_KIND + COL_MODIFIED + 80.0;
    (viewport_width.as_f32() - CHROME).max(120.0)
}

/// Shorten `text` from the middle to fit roughly `width` px, keeping the
/// start (what makes a name recognisable) and the end (usually the
/// extension). Returns the shortened label and whether it was shortened.
fn middle_ellipsize(text: &str, width: f32) -> (String, bool) {
    // Average glyph advance for the UI font is ~7px; CJK glyphs are ~13px.
    let estimate = |s: &str| -> f32 {
        s.chars()
            .map(|c| if (c as u32) > 0x2E7F { 13.0 } else { 7.0 })
            .sum()
    };
    if estimate(text) <= width {
        return (text.to_string(), false);
    }
    let chars: Vec<char> = text.chars().collect();
    let budget = (width - 8.0).max(20.0);
    // Walk inward from both ends until the halves plus "…" fill the budget.
    let mut head = 0usize;
    let mut tail = 0usize;
    let mut used = 8.0;
    let mut next_head = true;
    while head + tail < chars.len() {
        // Strictly alternate so both the recognisable start and the
        // extension survive; if one side cannot afford its next glyph, spend
        // the budget on the other side instead of stopping.
        let mut take_from_head = next_head;
        if take_from_head && used + head_cjk(chars[head]) > budget {
            take_from_head = false;
        }
        let cost = if take_from_head {
            head_cjk(chars[head])
        } else {
            head_cjk(chars[chars.len() - 1 - tail])
        };
        if used + cost > budget {
            break;
        }
        used += cost;
        if take_from_head {
            head += 1;
        } else {
            tail += 1;
        }
        next_head = !next_head;
    }
    let shortened: String = chars[..head]
        .iter()
        .chain(std::iter::once(&'…'))
        .chain(chars[chars.len() - tail..].iter())
        .collect();
    (shortened, true)
}

#[inline]
fn head_cjk(c: char) -> f32 {
    if (c as u32) > 0x2E7F {
        13.0
    } else {
        7.0
    }
}

fn row_name(
    e: &FileEntry,
    display_path: Option<&str>,
    is_selected: bool,
    is_cut: bool,
    t: &Theme,
    name_width: f32,
) -> AnyElement {
    let color = if is_selected { t.on_selection } else { t.text };
    // Search results show where the item lives, relative to the folder.
    let full = display_path.unwrap_or(e.name.as_str()).to_string();
    let (label, shortened) = middle_ellipsize(&full, name_width);
    div()
        .id(SharedString::from(format!("name-{}", e.path.display())))
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_color(color)
        // Items waiting to be moved elsewhere look dimmed, like Finder.
        .when(is_cut && !is_selected, |el| el.opacity(0.45))
        // Hover shows the full name when it had to be shortened.
        .when(shortened, |el| {
            el.tooltip(move |_w, cx| {
                cx.new(|_| TooltipLabel {
                    text: SharedString::from(full.clone()),
                })
                .into()
            })
        })
        .child(SharedString::from(label))
        .into_any_element()
}

fn row_size(e: &FileEntry, is_selected: bool, t: &Theme) -> AnyElement {
    div()
        .w(px(COL_SIZE))
        .text_right()
        .text_color(if is_selected {
            t.on_selection
        } else {
            t.secondary_text
        })
        .child(e.human_size())
        .into_any_element()
}

fn row_kind(e: &FileEntry, is_selected: bool, t: &Theme) -> AnyElement {
    div()
        .w(px(COL_KIND))
        .text_color(if is_selected {
            t.on_selection
        } else {
            t.secondary_text
        })
        .child(kind_label(e))
        .into_any_element()
}

fn row_modified(e: &FileEntry, is_selected: bool, t: &Theme) -> AnyElement {
    div()
        .w(px(COL_MODIFIED))
        .text_color(if is_selected {
            t.on_selection
        } else {
            t.secondary_text
        })
        .child(format_modified(e.modified))
        .into_any_element()
}

/// Stable hash for animation ids (so they change exactly when the item does).
fn path_hash(path: &std::path::Path) -> u64 {
    use std::hash::{Hash, Hasher as _};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    h.finish()
}

/// The keyboard shortcuts shown in the overview (⌘/ or ?), in the active
/// language: (group title, [(keys, description)]).
fn shortcut_groups() -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    vec![
        (
            tr!("Navigate", "导航"),
            vec![
                ("⌘↑", tr!("Go to parent folder", "回到上一级文件夹")),
                ("⌘[  ·  ⏪", tr!("Back", "后退")),
                ("⌘]  ·  ⏩", tr!("Forward", "前进")),
                ("⌘↓  ·  ⌘O  ·  →", tr!("Open selection", "打开所选项目")),
                (
                    "⌘1  ·  ⌘2  ·  ⌘3",
                    tr!("List · Icon · Column view", "列表 · 图标 · 分栏视图"),
                ),
                (
                    "⌘+  ·  ⌘−",
                    tr!("Bigger · smaller icons", "放大 · 缩小图标"),
                ),
            ],
        ),
        (
            tr!("Select", "选择"),
            vec![
                ("↑ ↓ ← →", tr!("Move selection", "移动选择")),
                ("⇧ + arrows", tr!("Extend selection", "扩展选择")),
                ("⌘-click  ·  ⇧-click", tr!("Toggle · range", "切换 · 范围")),
                ("⌘A", tr!("Select all", "全选")),
                (
                    "Home  ·  End",
                    tr!("First · last item", "第一项 · 最后一项"),
                ),
                ("Esc", tr!("Select none", "取消选择")),
            ],
        ),
        (
            tr!("Files", "文件"),
            vec![
                ("Enter", tr!("Rename", "重新命名")),
                (
                    "⌘C  ·  ⌘X  ·  ⌘V",
                    tr!("Copy · cut · paste", "拷贝 · 剪切 · 粘贴"),
                ),
                ("⌘D", tr!("Duplicate", "创建副本")),
                ("⌘⇧N", tr!("New folder", "新建文件夹")),
                ("⌘⌫", tr!("Move to Trash", "移到废纸篓")),
                ("Drag  ·  ⌥-drag", tr!("Move · copy", "移动 · 复制")),
            ],
        ),
        (
            tr!("View", "视图"),
            vec![
                ("⌘F", tr!("Search this folder", "搜索此文件夹")),
                ("⌘⇧.", tr!("Show hidden files", "显示隐藏文件")),
                ("Click headers", tr!("Sort columns", "按列排序")),
                ("Right-click", tr!("Context menu", "右键菜单")),
                ("⌘/  ·  ?", tr!("This overview", "本快捷键总览")),
                (
                    "⌘Q  ·  ⌘H  ·  ⌘W",
                    tr!("Quit · hide · close window", "退出 · 隐藏 · 关闭窗口"),
                ),
            ],
        ),
    ]
}

impl Explorer {
    /// A dimmed overlay with the keyboard shortcuts, grouped in two columns.
    fn render_shortcuts(
        &self,
        t: &Theme,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let this_close = cx.entity();
        let group = |title: &'static str, rows: &[(&'static str, &'static str)]| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .pb_1()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.text)
                        .child(title),
                )
                .children(rows.iter().map(|(keys, what)| {
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .h(px(22.0))
                        .child(
                            div()
                                .w(px(150.0))
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(t.accent)
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .child(SharedString::from(keys.to_string())),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(t.secondary_text)
                                .child(SharedString::from(what.to_string())),
                        )
                }))
        };
        let column = |groups: &[(&'static str, Vec<(&'static str, &'static str)>)]| {
            div().flex_1().min_w_0().flex().flex_col().gap_4().children(
                groups
                    .iter()
                    .map(|(title, rows)| group(title, rows.as_slice())),
            )
        };
        let groups = shortcut_groups();
        div()
            .id("shortcuts-overlay")
            .absolute()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x00000066))
            .on_mouse_down(MouseButton::Left, move |_e, _w, cx| {
                cx.stop_propagation();
                this_close.update(cx, |this, cx| {
                    this.show_shortcuts = false;
                    cx.notify();
                });
            })
            .on_mouse_down(MouseButton::Right, |_e, _w, cx| cx.stop_propagation())
            .child(
                div()
                    .id("shortcuts-card")
                    .w(px(720.0))
                    .p(px(20.0))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .bg(t.menu_bg)
                    .rounded_lg()
                    .border_1()
                    .border_color(t.border)
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_e, _w, cx| cx.stop_propagation())
                    .with_animation(
                        "shortcuts-card",
                        Animation::new(Duration::from_millis(160)).with_easing(ease_in_out),
                        |el, delta| el.opacity(delta),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t.text)
                                    .child(tr!("Keyboard Shortcuts", "键盘快捷键")),
                            )
                            .child(div().text_xs().text_color(t.secondary_text).child(tr!(
                                "Press Esc or click outside to close",
                                "按 Esc 或点击外部关闭"
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(24.0))
                            .child(column(&groups[..2]))
                            .child(column(&groups[2..])),
                    ),
            )
    }
}

// ---- shared helpers -----------------------------------------------------------

/// Plain text tooltip bubble.
struct TooltipLabel {
    text: SharedString,
}

impl Render for TooltipLabel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::current(cx);
        div()
            .px_2()
            .py_1()
            .max_w(px(480.0))
            .rounded_md()
            .border_1()
            .border_color(t.border)
            .bg(t.menu_bg)
            .text_color(t.text)
            .text_xs()
            .shadow_md()
            .whitespace_nowrap()
            .child(self.text.clone())
    }
}

fn sidebar_section(title: &str, t: &Theme, items: Vec<AnyElement>) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(
            div()
                .px_2()
                .pb_1()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(t.secondary_text)
                .child(title.to_string()),
        )
        .children(items)
}

fn meta_row(label: &str, value: String, t: &Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(
            div()
                .text_xs()
                .text_color(t.secondary_text)
                .child(label.to_string()),
        )
        .child(div().text_color(t.text).child(value))
}

/// Human label for the Kind column and the inspector.
fn kind_label(e: &FileEntry) -> String {
    match e.kind {
        EntryKind::Directory => tr!("Folder", "文件夹").to_string(),
        _ if e.extension.is_empty() => tr!("Document", "文稿").to_string(),
        _ => e.extension.to_uppercase(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn middle_ellipsize_keeps_head_and_tail() {
        let (short, changed) = middle_ellipsize("short.txt", 500.0);
        assert!(!changed);
        assert_eq!(short, "short.txt");

        let long = "AE Agent Knowledges/APC Docs/APC questions_20260402 示例.xlsx";
        let (short, changed) = middle_ellipsize(long, 200.0);
        assert!(changed);
        assert!(short.contains('…'));
        assert!(short.starts_with("AE Agent"));
        assert!(short.ends_with("示例.xlsx"), "{short}");
        assert!(short.len() < long.len());
    }

    #[test]
    fn middle_ellipsize_tiny_budget_still_yields_a_label() {
        let (short, changed) = middle_ellipsize("a-very-long-file-name.pdf", 10.0);
        assert!(changed);
        assert!(short.contains('…'));
    }

    #[test]
    fn breadcrumbs_split_into_clickable_prefixes() {
        let items = breadcrumb_items(std::path::Path::new("/Users/liuclo/Documents"));
        let labels: Vec<&str> = items.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, ["Macintosh HD", "Users", "liuclo", "Documents"]);
        assert_eq!(items[2].1, PathBuf::from("/Users/liuclo"));
        assert_eq!(items[3].1, PathBuf::from("/Users/liuclo/Documents"));
    }

    #[test]
    fn root_has_only_volume_crumb() {
        assert_eq!(breadcrumb_items(std::path::Path::new("/")).len(), 1);
    }
}
