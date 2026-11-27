//! A minimal single-line text input with IME (marked text) support, cursor
//! and selection rendering. Used for inline rename.
//!
//! Modelled on gpui's `examples/input.rs`, trimmed to what a rename field
//! needs: no placeholder, no multi-line, no mouse dragging.
//!
//! Communication happens through [`TextInputEvent`]s (committed / cancelled)
//! so the owner decides what to do with the text.

use std::ops::Range;

use gpui::{
    div, point, prelude::*, px, AnyElement, App, Bounds, ClipboardItem, Context, Element,
    ElementId, ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    GlobalElementId, InspectorElementId, Pixels, ShapedLine, SharedString, UTF16Selection,
    UnderlineStyle, Window,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::theme::{self, Theme};

pub enum TextInputEvent {
    /// Enter was pressed with the current text.
    Commit(String),
    /// Escape was pressed; discard the edit.
    Cancel,
    /// The field lost focus (the user clicked elsewhere / switched app).
    /// The owner decides whether that means "keep" or "discard".
    Blur,
    /// The text changed (typing, paste, cut, clear).
    Changed(String),
}

pub struct TextInput {
    pub focus_handle: FocusHandle,
    content: String,
    /// Selection as byte offsets into `content`.
    selected_range: Range<usize>,
    selection_reversed: bool,
    /// Range of in-progress IME composition text.
    marked_range: Option<Range<usize>>,
    /// Set by [`clear`](Self::clear): tell the platform input handler its
    /// text changed, from the next render where we have a window.
    needs_sync: bool,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
}

impl TextInput {
    pub fn new(initial: impl Into<String>, select: Range<usize>, cx: &mut Context<Self>) -> Self {
        let content = initial.into();
        let end = content.len();
        let select = select.start.min(end)..select.end.min(end);
        Self {
            focus_handle: cx.focus_handle(),
            content,
            selected_range: select,
            selection_reversed: false,
            marked_range: None,
            needs_sync: false,
            last_layout: None,
            last_bounds: None,
        }
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    /// Replace the whole text and drop the selection. Used to clear a search
    /// box programmatically. The platform input handler is re-synced on the
    /// next render (it needs the window).
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.content.clear();
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
        self.needs_sync = true;
        cx.emit(TextInputEvent::Changed(String::new()));
        cx.notify();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset;
        } else {
            self.selected_range.end = offset;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }

    // ---- utf16 <-> utf8 (the platform talks in utf16) ---------------------

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8 = 0;
        let mut utf16 = 0;
        for ch in self.content.chars() {
            if utf16 >= offset {
                break;
            }
            utf16 += ch.len_utf16();
            utf8 += ch.len_utf8();
        }
        utf8
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16 = 0;
        let mut utf8 = 0;
        for ch in self.content.chars() {
            if utf8 >= offset {
                break;
            }
            utf8 += ch.len_utf8();
            utf16 += ch.len_utf16();
        }
        utf16
    }

    fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(r.start)..self.offset_to_utf16(r.end)
    }

    fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(r.start)..self.offset_from_utf16(r.end)
    }

    // ---- keyboard ---------------------------------------------------------

    fn on_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        let (cmd, alt, shift) = (ks.modifiers.platform, ks.modifiers.alt, ks.modifiers.shift);
        // Typing is routed through the platform input handler (IME); only
        // navigation/editing keys are handled here.
        if cmd {
            match (ks.key.as_str(), shift) {
                ("a" | "A", _) => {
                    self.selected_range = 0..self.content.len();
                    self.selection_reversed = false;
                    window.notify_text_selection_changed(&self.focus_handle);
                }
                ("c" | "C", _) => self.copy(cx),
                ("x" | "X", _) => self.cut(window, cx),
                ("v" | "V", _) => self.paste(window, cx),
                // macOS: ⌘←/⌘→ jump to the start/end of the line.
                ("left", false) => self.move_to(0, window, cx),
                ("left", true) => self.select_to(0, window, cx),
                ("right", false) => self.move_to(self.content.len(), window, cx),
                ("right", true) => self.select_to(self.content.len(), window, cx),
                ("backspace", false) => self.delete_range(0..self.cursor_offset(), window, cx),
                _ => return,
            }
        } else if alt {
            let cursor = self.cursor_offset();
            match (ks.key.as_str(), shift) {
                // macOS: ⌥←/⌥→ move by word.
                ("left", false) => self.move_to(prev_word_start(&self.content, cursor), window, cx),
                ("left", true) => {
                    self.select_to(prev_word_start(&self.content, cursor), window, cx)
                }
                ("right", false) => self.move_to(next_word_end(&self.content, cursor), window, cx),
                ("right", true) => self.select_to(next_word_end(&self.content, cursor), window, cx),
                ("backspace", false) => {
                    self.delete_range(prev_word_start(&self.content, cursor)..cursor, window, cx)
                }
                _ => return,
            }
        } else {
            match (ks.key.as_str(), shift) {
                ("enter", _) => cx.emit(TextInputEvent::Commit(self.content.clone())),
                ("escape", _) => cx.emit(TextInputEvent::Cancel),
                ("backspace", _) => self.backspace(window, cx),
                ("delete", _) => self.delete(window, cx),
                ("left", false) => {
                    let target = if self.selected_range.is_empty() {
                        self.previous_boundary(self.cursor_offset())
                    } else {
                        self.selected_range.start
                    };
                    self.move_to(target, window, cx);
                }
                ("left", true) => {
                    self.select_to(self.previous_boundary(self.cursor_offset()), window, cx)
                }
                ("right", false) => {
                    let target = if self.selected_range.is_empty() {
                        self.next_boundary(self.selected_range.end)
                    } else {
                        self.selected_range.end
                    };
                    self.move_to(target, window, cx);
                }
                ("right", true) => {
                    self.select_to(self.next_boundary(self.cursor_offset()), window, cx)
                }
                ("home", false) => self.move_to(0, window, cx),
                ("home", true) => self.select_to(0, window, cx),
                ("end", false) => self.move_to(self.content.len(), window, cx),
                ("end", true) => self.select_to(self.content.len(), window, cx),
                _ => return,
            }
        }
        cx.stop_propagation();
    }

    /// Delete an explicit byte range (used by word/line deletions), placing
    /// the cursor at the start of the removed range.
    fn delete_range(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if range.is_empty() {
            return;
        }
        self.selected_range = range.clone();
        self.selection_reversed = false;
        self.replace_text_in_range(None, "", window, cx);
    }

    fn backspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if prev == self.cursor_offset() {
                return;
            }
            self.select_to(prev, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if next == self.cursor_offset() {
                return;
            }
            self.select_to(next, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn copy(&self, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }

    fn cut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let single_line = text.replace(['\n', '\r'], " ");
            self.replace_text_in_range(None, &single_line, window, cx);
        }
    }

    fn index_for_mouse_position(&self, position: gpui::Point<Pixels>) -> usize {
        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        line.closest_index_for_x(position.x - bounds.left())
    }
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        self.content = format!(
            "{}{new_text}{}",
            &self.content[..range.start],
            &self.content[range.end..]
        );
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.marked_range.take();
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(TextInputEvent::Changed(self.content.clone()));
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        self.content = format!(
            "{}{new_text}{}",
            &self.content[..range.start],
            &self.content[range.end..]
        );
        self.marked_range =
            (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        let inserted_utf16 = new_text.encode_utf16().count();
        let start_utf16 = self.offset_to_utf16(range.start);
        self.selected_range = new_selected_range_utf16
            .map(|sel| {
                let clamped = sel.start.min(inserted_utf16)..sel.end.min(inserted_utf16);
                self.range_from_utf16(&(start_utf16 + clamped.start..start_utf16 + clamped.end))
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let local = self.last_bounds?.localize(&point)?;
        let line = self.last_layout.as_ref()?;
        if line.text != self.content {
            return None;
        }
        Some(self.offset_to_utf16(line.closest_index_for_x(local.x)))
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let line = self.last_layout.as_ref()?;
        if line.text != self.content {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
        Some(Bounds::from_corners(
            point(bounds.left() + line.x_for_index(range.start), bounds.top()),
            point(bounds.left() + line.x_for_index(range.end), bounds.bottom()),
        ))
    }
}

/// Start of the word before byte `offset` (macOS ⌥← semantics: skip any
/// trailing punctuation, then the run of word characters). Word characters
/// are letters, digits and `_`.
pub fn prev_word_start(content: &str, offset: usize) -> usize {
    let chars: Vec<(usize, char)> = content.char_indices().collect();
    let mut pos = chars
        .iter()
        .position(|(i, _)| *i >= offset)
        .unwrap_or(chars.len());
    while pos > 0 && !is_word_char(chars[pos - 1].1) {
        pos -= 1;
    }
    while pos > 0 && is_word_char(chars[pos - 1].1) {
        pos -= 1;
    }
    chars.get(pos).map(|(i, _)| *i).unwrap_or(content.len())
}

/// End of the word after byte `offset` (macOS ⌥→ semantics).
pub fn next_word_end(content: &str, offset: usize) -> usize {
    let chars: Vec<(usize, char)> = content.char_indices().collect();
    let mut pos = chars
        .iter()
        .position(|(i, _)| *i >= offset)
        .unwrap_or(chars.len());
    while pos < chars.len() && !is_word_char(chars[pos].1) {
        pos += 1;
    }
    while pos < chars.len() && is_word_char(chars[pos].1) {
        pos += 1;
    }
    pos.saturating_sub(1)
        .checked_sub(0)
        .and_then(|p| chars.get(p).map(|(i, c)| i + c.len_utf8()))
        .unwrap_or(content.len())
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

// ---- rendering ---------------------------------------------------------------

struct TextField {
    input: gpui::Entity<TextInput>,
    theme: Theme,
}

impl Element for TextField {
    type RequestLayoutState = ();
    type PrepaintState = Option<ShapedLine>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, Self::RequestLayoutState) {
        let mut style = gpui::Style::default();
        style.size.width = gpui::relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let style = window.text_style();
        let run = gpui::TextRun {
            len: input.content.len(),
            font: style.font(),
            color: self.theme.text.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        // Underline the in-progress IME composition, if any.
        let runs = match &input.marked_range {
            Some(m) => vec![
                gpui::TextRun {
                    len: m.start,
                    ..run.clone()
                },
                gpui::TextRun {
                    len: m.end - m.start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                gpui::TextRun {
                    len: input.content.len() - m.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|r| r.len > 0)
            .collect(),
            None => vec![run],
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        Some(window.text_system().shape_line(
            SharedString::from(input.content.clone()),
            font_size,
            &runs,
            None,
        ))
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );

        let Some(line) = prepaint.take() else { return };
        let (selected_range, cursor, marked) = {
            let input = self.input.read(cx);
            (
                input.selected_range.clone(),
                input.cursor_offset(),
                input.marked_range.is_some(),
            )
        };

        // Selection highlight.
        if !selected_range.is_empty() {
            let x0 = line.x_for_index(selected_range.start);
            let x1 = line.x_for_index(selected_range.end);
            window.paint_quad(gpui::fill(
                Bounds::from_corners(
                    point(bounds.left() + x0, bounds.top()),
                    point(bounds.left() + x1, bounds.bottom()),
                ),
                self.theme.selection,
            ));
        }
        line.paint(
            bounds.origin,
            window.line_height(),
            gpui::TextAlign::Left,
            None,
            window,
            cx,
        )
        .ok();

        // Cursor (only while focused, and not during IME composition).
        if focus_handle.is_focused(window) && !marked {
            let x = line.x_for_index(cursor);
            window.paint_quad(gpui::fill(
                Bounds::from_corners(
                    point(bounds.left() + x, bounds.top()),
                    point(bounds.left() + x + px(1.5), bounds.bottom()),
                ),
                self.theme.text,
            ));
        }

        self.input.update(cx, |input, _| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::current(cx);
        // Focus listeners are per-frame: register on every render, the way
        // Zed does. Report focus loss so the owner can finish the edit.
        if self.needs_sync {
            self.needs_sync = false;
            window.notify_text_input_changed(&self.focus_handle);
        }
        let handle = self.focus_handle.clone();
        let this = cx.entity();
        window
            .on_focus_out(&handle, cx, move |_event, _window, cx| {
                this.update(cx, |_input, cx| cx.emit(TextInputEvent::Blur));
            })
            .detach();
        div()
            .id("text-input")
            .key_context("TextInput")
            .track_focus(&self.focus_handle)
            .cursor(gpui::CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    this.focus_handle.focus(window, cx);
                    this.move_to(this.index_for_mouse_position(event.position), window, cx);
                }),
            )
            .size_full()
            .flex()
            .items_center()
            .child(TextField {
                input: cx.entity(),
                theme,
            })
            .into_any_element()
    }
}

#[allow(dead_code)]
fn _assert_into_element(x: AnyElement) -> gpui::AnyElement {
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_navigation_like_macos() {
        let s = "APC_questions 2026-示例.docx";
        let len = s.len();
        // From the end, ⌥← lands on the start of "docx" (like macOS).
        let p = prev_word_start(s, len);
        assert_eq!(&s[p..], "docx");
        // Again: skip the "." and land on "示例" (CJK is alphanumeric).
        let p = prev_word_start(s, p);
        assert_eq!(&s[p..p + 6], "示例");
        // Again: skip "-" and land on "2026".
        let p = prev_word_start(s, p);
        assert_eq!(&s[p..p + 4], "2026");
        // ⌥→ from 0 goes to the end of "APC_questions".
        assert_eq!(next_word_end(s, 0), "APC_questions".len());
        // ⌥→ over the space lands at the end of "2026".
        assert_eq!(
            next_word_end(s, "APC_questions".len()),
            "APC_questions 2026".len()
        );
    }

    #[test]
    fn word_navigation_at_edges() {
        assert_eq!(prev_word_start("abc", 0), 0);
        assert_eq!(next_word_end("abc", 3), 3);
        assert_eq!(prev_word_start("", 0), 0);
        assert_eq!(next_word_end("", 0), 0);
        // From before "b", ⌥← goes to the start of "a" (the previous word).
        assert_eq!(prev_word_start("a b", 2), 0);
    }
}
