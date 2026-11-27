//! The main Explorer view: state, async directory loading, navigation,
//! selection, keyboard/mouse handling, and the three-pane layout.

use std::{path::PathBuf, process::Command, rc::Rc, time::Duration};

use futures::channel::mpsc;
use notify::Watcher as _;

use explorer_core::{format_modified, read_dir, EntryKind, FileEntry};
use gpui::{
    div, list, prelude::*, px, AnyElement, ClickEvent, Context, ElementId, FocusHandle,
    KeyDownEvent, ListAlignment, ListState, MouseButton, Render, SharedString, StyleRefinement,
    Window,
};

use crate::{
    history::History,
    selection::{SelectModifiers, Selection},
    theme::{self, Theme},
};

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
}

impl Explorer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        // Test hook / power-user override for the directory shown at launch.
        let start = std::env::var_os("EXPLORER_START_DIR")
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
        };
        this.load_dir(start, cx);
        this
    }

    // ---- navigation -------------------------------------------------------

    /// Navigate somewhere new (records history).
    pub fn navigate(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.history.push(path.clone());
        self.load_dir(path, cx);
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.history.go_back() {
            self.load_dir(path, cx);
        }
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.history.go_forward() {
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
        let indices: Vec<usize> = self.selection.selected().collect();
        if indices.len() == 1 {
            self.open_entry(indices[0], cx);
        } else if indices.is_empty() {
            // No selection: treat the directory itself as the thing to show.
            self.go_up(cx);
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

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { read_dir(&dir, show_hidden) })
                .await;
            this.update(cx, |this, cx| this.finish_load(generation, result, cx))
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
                self.load_state = LoadState::Idle;
                self.list_state
                    .reset_with_uniform_height(len, px(ROW_HEIGHT));
                self.watch_current_dir(cx);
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
    fn reload(&mut self, cx: &mut Context<Self>) {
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
                this.selection.clear();
                if let Some(i) =
                    cursor_name.and_then(|n| this.entries.iter().position(|e| e.name == n))
                {
                    this.selection.click(i, SelectModifiers::default(), len);
                }
                for path in selected_paths {
                    if let Some(i) = this.entries.iter().position(|e| e.path == path) {
                        this.selection.click(
                            i,
                            SelectModifiers {
                                toggle: true,
                                extend: false,
                            },
                            len,
                        );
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
            self.list_state.scroll_to_reveal_item(cursor);
        }
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection.select_all(self.entries.len());
        cx.notify();
    }

    fn handle_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let (cmd, shift) = (ks.modifiers.platform, ks.modifiers.shift);

        if !cmd {
            match ks.key.as_str() {
                "home" => return self.move_cursor_to(false, shift, cx),
                "end" => return self.move_cursor_to(true, shift, cx),
                _ => {}
            }
        }

        // Arrow keys: move / extend, with Finder's Left = back, Right = open.
        if !cmd {
            match ks.key.as_str() {
                "down" => return self.move_cursor(1, shift, cx),
                "up" => return self.move_cursor(-1, shift, cx),
                "left" if !shift => return self.go_back(cx),
                "right" if !shift => return self.open_selected(cx),
                _ => {}
            }
        }
        // gpui reports ⌘⇧. as key ">" with the shift flag already cleared
        // (it only keeps `shift` for lowercase letters), so match on the key.
        if cmd && !shift && matches!(ks.key.as_str(), "." | ">") {
            return self.toggle_hidden(cx);
        }
        if cmd && !shift {
            match ks.key.as_str() {
                "up" => return self.go_up(cx),
                "down" => return self.open_selected(cx),
                "a" => return self.select_all(cx),
                "[" => return self.go_back(cx),
                "]" => return self.go_forward(cx),
                _ => {}
            }
        }
        if !cmd && !shift {
            match ks.key.as_str() {
                "enter" => self.open_selected(cx),
                "escape" => {
                    self.selection.clear();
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
            LoadState::Loading => "Loading…".to_string(),
            LoadState::Failed(_) => "Unable to display this folder".to_string(),
            LoadState::Idle => {
                let n = self.entries.len();
                let s = self.selection.len();
                let mut s_text = format!("{n} item{}", if n == 1 { "" } else { "s" });
                if !self.selection.is_empty() {
                    s_text.push_str(&format!(", {s} selected"));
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
    let mut items = vec![("Macintosh HD".to_string(), root.clone())];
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::current(cx);
        let focus_handle = self.focus_handle.clone();
        let focus_handle_for_click = focus_handle.clone();

        div()
            .id("root")
            .track_focus(&focus_handle)
            .key_context("Explorer")
            .on_key_down(cx.listener(Self::handle_key))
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
            .child(self.render_toolbar(&theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(self.render_sidebar(&theme, cx))
                    .child(self.render_content(&theme, cx))
                    .child(self.render_inspector(&theme)),
            )
            .child(self.render_status_bar(&theme))
    }
}

impl Explorer {
    fn render_toolbar(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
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
                        .hover(move |s: StyleRefinement| s.bg(t.hover))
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
            .children(crumbs.into_iter().enumerate().map(|(i, (label, path))| {
                let this = this.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .child(
                        div()
                            .id(ElementId::NamedInteger("crumb".into(), i as u64))
                            .px_1p5()
                            .py_0p5()
                            .rounded_md()
                            .text_color(if i == last { t.text } else { t.secondary_text })
                            .cursor_pointer()
                            .hover(move |s: StyleRefinement| s.bg(t.hover))
                            .on_click(move |_e, _w, cx| {
                                this.update(cx, |this, cx| this.navigate(path.clone(), cx));
                            })
                            .child(label),
                    )
                    .when(i < last, |el| {
                        el.child(div().text_color(t.secondary_text).child("›"))
                    })
            }))
            .child(div().flex_1())
            .child(
                div()
                    .text_xs()
                    .text_color(t.secondary_text)
                    .child(if self.show_hidden {
                        "hidden files shown"
                    } else {
                        ""
                    }),
            )
    }

    fn render_sidebar(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let make_item = |id: SharedString, label: String, path: PathBuf, is_current: bool| {
            let this = this.clone();
            div()
                .id(id)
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
                .hover(move |s: StyleRefinement| s.bg(t.hover))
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
            .unwrap_or_else(|| "Home".to_string());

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
            ("Macintosh HD".to_string(), PathBuf::from("/")),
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
            .child(sidebar_section("Favorites", t, favorites))
            .child(sidebar_section("Locations", t, locations))
    }

    fn render_content(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let entries = Rc::clone(&self.entries);
        let selection = self.selection.clone();
        let theme = t.clone();
        let loading = self.load_state == LoadState::Loading;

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
                        .child("Could not open this folder"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(t.secondary_text)
                        .child(err.clone()),
                )
                .into_any_element(),
            _ => list(self.list_state.clone(), move |index, _window, _cx| {
                let is_selected = selection.contains(index);
                let is_cursor = selection.cursor() == Some(index) && !is_selected;
                let is_dir = entries
                    .get(index)
                    .is_some_and(|e| e.kind == EntryKind::Directory);
                let this_click = this.clone();
                div()
                    .id(ElementId::Integer(index as u64))
                    .h(px(ROW_HEIGHT))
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
                    .when(!is_selected, |el| {
                        el.hover(move |s: StyleRefinement| s.bg(theme.hover))
                    })
                    .on_click(move |event, window, cx| {
                        this_click
                            .update(cx, |this, cx| this.on_row_click(index, event, window, cx));
                    })
                    .child(row_icon(is_dir, is_selected, &theme))
                    .child(row_name(&entries[index], is_selected, &theme))
                    .child(row_size(&entries[index], is_selected, &theme))
                    .child(row_kind(&entries[index], is_selected, &theme))
                    .child(row_modified(&entries[index], is_selected, &theme))
                    .into_any_element()
            })
            .flex_1()
            .into_any_element(),
        };

        div()
            .id("content")
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(t.background)
            .child(self.render_table_header(t))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .when(loading, |el| el.opacity(0.6))
                    .child(body),
            )
    }

    fn render_table_header(&self, t: &Theme) -> impl IntoElement {
        div()
            .h(px(26.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .px_3()
            .gap_3()
            .text_xs()
            .text_color(t.secondary_text)
            .border_b_1()
            .border_color(t.border)
            .child(div().flex_1().pl(px(14.0)).child("Name"))
            .child(div().w(px(COL_SIZE)).text_right().child("Size"))
            .child(div().w(px(COL_KIND)).child("Kind"))
            .child(div().w(px(COL_MODIFIED)).child("Date Modified"))
    }

    fn render_inspector(&self, t: &Theme) -> impl IntoElement {
        let selected = self.selected_entries();

        let body: AnyElement = match self.selection.single() {
            None if selected.is_empty() => div()
                .text_color(t.secondary_text)
                .child("No selection")
                .into_any_element(),
            Some(_) => {
                let e = &selected[0];
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .line_clamp(2)
                            .child(SharedString::from(e.name.clone())),
                    )
                    .child(meta_row("Kind", kind_label(e), t))
                    .child(meta_row("Size", e.human_size(), t))
                    .child(meta_row("Modified", format_modified(e.modified), t))
                    .child(meta_row(
                        "Location",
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
                            .child(format!("{n} items selected")),
                    )
                    .child(meta_row("Folders", dirs.to_string(), t))
                    .child(meta_row("Files", (n - dirs).to_string(), t))
                    .child(meta_row("Total size", explorer_core::format_size(bytes), t))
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
                    .child("Inspector"),
            )
            .child(body)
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
            .child(SharedString::from(self.current_dir.display().to_string()))
    }
}

// ---- row pieces ---------------------------------------------------------------

fn row_icon(is_dir: bool, is_selected: bool, t: &Theme) -> AnyElement {
    div()
        .w(px(14.0))
        .flex()
        .justify_center()
        .text_xs()
        .text_color(if is_dir {
            t.accent
        } else if is_selected {
            t.on_selection
        } else {
            t.secondary_text
        })
        .child(if is_dir { "▸" } else { "·" })
        .into_any_element()
}

fn row_name(e: &FileEntry, is_selected: bool, t: &Theme) -> AnyElement {
    let color = if e.kind == EntryKind::Directory {
        t.text
    } else if is_selected {
        t.on_selection
    } else {
        t.text
    };
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .text_color(color)
        .child(SharedString::from(e.name.clone()))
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

// ---- shared helpers -----------------------------------------------------------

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
        EntryKind::Directory => "Folder".to_string(),
        _ if e.extension.is_empty() => "Document".to_string(),
        _ => e.extension.to_uppercase(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
