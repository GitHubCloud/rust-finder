//! Explorer — a clean, keyboard-friendly macOS file manager built with GPUI.
//!
//! M1 scope: three-pane layout skeleton + list of the current directory.

mod theme;

use std::{path::PathBuf, rc::Rc};

use explorer_core::{EntryKind, FileEntry};
use gpui::{
    div, list, prelude::*, px, size, AnyElement, App, Bounds, Context, ListAlignment, ListState,
    Render, SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use theme::Theme;

use gpui_platform::application;

/// Row height of the file list.
const ROW_HEIGHT: f32 = 28.0;
/// Column widths inside a row: name (flex), size, kind, modified.
const COL_SIZE: f32 = 88.0;
const COL_KIND: f32 = 110.0;
const COL_MODIFIED: f32 = 160.0;

struct Explorer {
    /// Current directory being listed.
    current_dir: PathBuf,
    entries: Rc<Vec<FileEntry>>,
    list_state: ListState,
    /// Index of the highlighted row (keyboard cursor). M2 adds full selection.
    cursor: Option<usize>,
    error: Option<SharedString>,
}

impl Explorer {
    fn new(cx: &mut App) -> Self {
        let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        let (entries, error) = match explorer_core::read_dir(&home, false) {
            Ok(entries) => (Rc::new(entries), None),
            Err(err) => (Rc::new(Vec::new()), Some(err.to_string().into())),
        };
        let len = entries.len();
        Self {
            current_dir: home,
            entries,
            list_state: ListState::new(len, ListAlignment::Top, px(ROW_HEIGHT)),
            cursor: None,
            error,
        }
        .init_theme(cx)
    }

    fn init_theme(self, cx: &mut App) -> Self {
        theme::init(cx);
        self
    }
}

impl Render for Explorer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::current(cx);

        div()
            .id("root")
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_sm()
            .child(self.render_toolbar(&theme))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_row()
                    .min_h_0()
                    .child(self.render_sidebar(&theme))
                    .child(self.render_content(&theme))
                    .child(self.render_inspector(&theme)),
            )
            .child(self.render_status_bar(&theme))
    }
}

impl Explorer {
    fn render_toolbar(&self, t: &Theme) -> impl IntoElement {
        let dir_name = self
            .current_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.current_dir.display().to_string());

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
            .child(nav_button("back", "‹", t))
            .child(nav_button("forward", "›", t))
            .child(div().w_2())
            .child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_color(t.text)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(dir_name),
            )
            .child(div().flex_1())
            .child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_color(t.secondary_text)
                    .child(format!("{} items", self.entries.len())),
            )
    }

    fn render_sidebar(&self, t: &Theme) -> impl IntoElement {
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
            .child(sidebar_section("Favorites", t, |t| {
                ["Desktop", "Documents", "Downloads", "Pictures"]
                    .into_iter()
                    .map(|name| sidebar_item(name, t).into_any_element())
                    .collect::<Vec<_>>()
            }))
            .child(sidebar_section("Locations", t, |t| {
                [dir_name_of(&self.current_dir), "Macintosh HD".to_string()]
                    .into_iter()
                    .map(|name| sidebar_item(&name, t).into_any_element())
                    .collect::<Vec<_>>()
            }))
    }

    fn render_content(&self, t: &Theme) -> impl IntoElement {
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
                    .child(match &self.error {
                        Some(err) => div()
                            .p_4()
                            .text_color(t.danger)
                            .child(SharedString::from(format!("Could not open folder: {err}")))
                            .into_any_element(),
                        None => {
                            // `list` requires a `'static` closure: hand it owned data.
                            let entries = Rc::clone(&self.entries);
                            let theme = t.clone();
                            let cursor = self.cursor;
                            list(self.list_state.clone(), move |index, _window, _cx| {
                                render_row(&entries, cursor, index, &theme)
                            })
                            .flex_1()
                            .into_any_element()
                        }
                    }),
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
            .child(div().flex_1().child("Name"))
            .child(div().w(px(COL_SIZE)).text_right().child("Size"))
            .child(div().w(px(COL_KIND)).child("Kind"))
            .child(div().w(px(COL_MODIFIED)).child("Date Modified"))
    }
}

fn render_row(entries: &[FileEntry], cursor: Option<usize>, index: usize, t: &Theme) -> AnyElement {
    let Some(entry) = entries.get(index) else {
        return div().into_any_element();
    };
    let is_cursor = cursor == Some(index);
    let kind_label = kind_label(entry);

    div()
        .h(px(ROW_HEIGHT))
        .w_full()
        .flex()
        .items_center()
        .px_3()
        .gap_3()
        .rounded_sm()
        .bg(if is_cursor { t.selection } else { t.background })
        .text_color(if is_cursor { t.on_selection } else { t.text })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(if entry.kind == EntryKind::Directory {
                            t.accent
                        } else if is_cursor {
                            t.on_selection
                        } else {
                            t.secondary_text
                        })
                        .child(if entry.kind == EntryKind::Directory {
                            "▸"
                        } else {
                            "·"
                        }),
                )
                .child(
                    div()
                        .overflow_hidden()
                        .child(SharedString::from(entry.name.clone())),
                ),
        )
        .child(
            div()
                .w(px(COL_SIZE))
                .text_right()
                .text_color(if is_cursor {
                    t.on_selection
                } else {
                    t.secondary_text
                })
                .child(entry.human_size()),
        )
        .child(
            div()
                .w(px(COL_KIND))
                .text_color(if is_cursor {
                    t.on_selection
                } else {
                    t.secondary_text
                })
                .child(kind_label),
        )
        .child(
            div()
                .w(px(COL_MODIFIED))
                .text_color(if is_cursor {
                    t.on_selection
                } else {
                    t.secondary_text
                })
                .child(SharedString::from(modified_label(entry))),
        )
        .into_any_element()
}

impl Explorer {
    fn render_inspector(&self, t: &Theme) -> impl IntoElement {
        let body = match self.cursor.and_then(|i| self.entries.get(i)) {
            Some(entry) => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_base()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.text)
                        .child(SharedString::from(entry.name.clone())),
                )
                .child(meta_row("Kind", kind_label(entry), t))
                .child(meta_row("Size", entry.human_size(), t))
                .child(meta_row("Modified", modified_label(entry), t))
                .child(
                    div()
                        .text_xs()
                        .text_color(t.secondary_text)
                        .child(SharedString::from(entry.path.display().to_string())),
                )
                .into_any_element(),
            None => div()
                .text_color(t.secondary_text)
                .child("No selection")
                .into_any_element(),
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
        let selected = self.cursor.is_some() as usize;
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
            .child(format!("{} items", self.entries.len()))
            .child(div().flex_1())
            .child(if selected > 0 {
                "1 selected".to_string()
            } else {
                String::new()
            })
    }
}

// ---- small building blocks --------------------------------------------------

fn dir_name_of(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn nav_button(id: &'static str, glyph: &'static str, t: &Theme) -> impl IntoElement {
    div()
        .id(id)
        .size(px(28.0))
        .flex()
        .justify_center()
        .items_center()
        .rounded_md()
        .text_base()
        .text_color(t.secondary_text)
        .child(glyph)
}

fn sidebar_section(
    title: &str,
    t: &Theme,
    items: impl FnOnce(&Theme) -> Vec<AnyElement>,
) -> impl IntoElement {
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
        .children(items(t))
}

fn sidebar_item(name: &str, t: &Theme) -> impl IntoElement {
    div()
        .id(SharedString::from(name.to_string()))
        .px_2()
        .h(px(26.0))
        .flex()
        .items_center()
        .rounded_md()
        .text_color(t.text)
        .child(name.to_string())
}

fn kind_label(e: &FileEntry) -> String {
    match e.kind {
        EntryKind::Directory => "Folder".to_string(),
        _ if e.extension.is_empty() => "Document".to_string(),
        _ => e.extension.to_uppercase(),
    }
}

fn modified_label(e: &FileEntry) -> String {
    // M1: no date formatting dependency yet; show seconds since epoch is ugly,
    // so show a stable relative placeholder until `time` is added.
    match e.modified {
        Some(_) => "—".to_string(),
        None => "—".to_string(),
    }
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
        .child(div().text_sm().text_color(t.text).child(value))
}

fn run() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1180.0), px(760.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Explorer".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_, cx| cx.new(|cx| Explorer::new(cx)),
        )
        .expect("failed to open window");
        cx.activate(true);
    });
}

fn main() {
    run();
}
