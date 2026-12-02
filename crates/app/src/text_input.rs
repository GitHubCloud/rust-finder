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
    div, point, prelude::*, px, App, Bounds, ClipboardItem, Context, Element, ElementId,
    ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId,
    Hsla, InspectorElementId, Pixels, Point, SharedString, UTF16Selection, UnderlineStyle, Window,
    WrappedLine,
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
    /// The field was right-clicked at this window position.
    ContextMenu(gpui::Point<Pixels>),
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
    /// Last shaped, wrapped layout (one entry per hard line break).
    last_lines: Option<Vec<WrappedLine>>,
    last_bounds: Option<Bounds<Pixels>>,
    /// Wrap text to this width (rename fields wrap like Finder's); `None`
    /// shapes a single unbounded line.
    wrap_width: Option<Pixels>,
    /// Line height used for the last layout (mouse hit-testing needs it).
    last_line_height: Pixels,
    /// Horizontal scroll applied to a single-line field so the cursor stays
    /// visible; hit-testing must subtract it too.
    last_shift_x: Pixels,
    /// Background colour for the selection highlight.
    selection_bg: Hsla,
    /// Greyed-out hint shown while the field is empty.
    placeholder: SharedString,
    /// Drag-selection in progress: the fixed end of the range.
    drag_anchor: Option<usize>,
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
            last_lines: None,
            last_bounds: None,
            wrap_width: None,
            last_line_height: px(0.),
            last_shift_x: px(0.),
            selection_bg: gpui::rgb(0x0a84ff).into(),
            placeholder: "".into(),
            drag_anchor: None,
        }
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    /// Set the hint shown while the field is empty.
    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let placeholder: SharedString = placeholder.into();
        if self.placeholder != placeholder {
            self.placeholder = placeholder;
            cx.notify();
        }
    }

    /// Replace the whole text with the cursor at the end (used to fill a
    /// dialog field programmatically).
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.content = text.to_string();
        self.selected_range = self.content.len()..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.needs_sync = true;
        cx.emit(TextInputEvent::Changed(self.content.clone()));
        cx.notify();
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

    /// The word around `offset` (used by double-click selection).
    fn word_range_at(&self, offset: usize) -> Range<usize> {
        let mut fallback = 0..self.content.len();
        for (start, word) in self.content.split_word_bound_indices() {
            let end = start + word.len();
            if start <= offset && offset <= end {
                if word.chars().all(char::is_whitespace) {
                    // Double-clicking a gap selects the gap itself.
                    return start..end;
                }
                return start..end;
            }
            if start > offset {
                break;
            }
            fallback = start..end;
        }
        fallback
    }

    fn set_selection(
        &mut self,
        start: usize,
        end: usize,
        reversed: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let (lo, hi) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        self.selected_range = lo..hi;
        self.selection_reversed = reversed;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    /// Mouse-down: place the cursor and start a drag selection.
    fn begin_drag_selection(
        &mut self,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        let index = self.index_for_mouse_position(position, self.last_line_height);
        self.drag_anchor = Some(index);
        self.move_to(index, window, cx);
    }

    /// Mouse-move while the button is down: extend the selection.
    fn extend_drag_selection(
        &mut self,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(anchor) = self.drag_anchor else {
            return;
        };
        let index = self.index_for_mouse_position(position, self.last_line_height);
        self.set_selection(anchor, index, index < anchor, window, cx);
    }

    fn end_drag_selection(&mut self) {
        self.drag_anchor = None;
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

    /// Select the whole text.
    pub fn select_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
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

    /// Copy the selection to the clipboard.
    pub fn copy(&self, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }

    /// Copy the selection and remove it.
    pub fn cut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    /// Paste the clipboard at the cursor (newlines become spaces).
    pub fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let single_line = text.replace(['\n', '\r'], " ");
            self.replace_text_in_range(None, &single_line, window, cx);
        }
    }

    /// Enable/disable wrapping (rename fields wrap so a long name never
    /// spills into neighbouring columns).
    pub fn set_wrap_width(&mut self, width: Option<Pixels>, cx: &mut Context<Self>) {
        if self.wrap_width != width {
            self.wrap_width = width;
            cx.notify();
        }
    }

    fn index_for_mouse_position(
        &self,
        position: gpui::Point<Pixels>,
        line_height: Pixels,
    ) -> usize {
        let Some(bounds) = self.last_bounds.as_ref() else {
            return 0;
        };
        let Some(lines) = self.last_lines.as_ref() else {
            return 0;
        };
        let local = position - bounds.origin - point(self.last_shift_x, px(0.));
        let mut y_offset = px(0.);
        for line in lines {
            let h = line.size(line_height).height;
            if local.y < y_offset + h {
                let p = local - point(px(0.), y_offset);
                return match line.closest_index_for_position(p, line_height) {
                    Ok(i) | Err(i) => i.min(self.content.len()),
                };
            }
            y_offset += h;
        }
        self.content.len()
    }

    /// Text runs with the selection highlighted and the in-progress IME
    /// composition underlined, split at the relevant boundaries.
    fn runs(&self, base: gpui::TextRun) -> Vec<gpui::TextRun> {
        let mut bounds = vec![0, self.content.len()];
        if !self.selected_range.is_empty() {
            bounds.extend([self.selected_range.start, self.selected_range.end]);
        }
        if let Some(m) = &self.marked_range {
            bounds.extend([m.start, m.end]);
        }
        bounds.sort_unstable();
        bounds.dedup();
        bounds
            .windows(2)
            .filter(|w| w[0] < w[1])
            .map(|w| {
                let (start, end) = (w[0], w[1]);
                let selected = !self.selected_range.is_empty()
                    && self.selected_range.start <= start
                    && end <= self.selected_range.end;
                let marked = self
                    .marked_range
                    .as_ref()
                    .is_some_and(|m| m.start <= start && end <= m.end);
                gpui::TextRun {
                    len: end - start,
                    background_color: selected.then_some(self.selection_bg),
                    underline: marked.then(|| UnderlineStyle {
                        color: Some(base.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..base.clone()
                }
            })
            .collect()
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
        let _ = self.last_bounds?;
        Some(self.offset_to_utf16(self.index_for_mouse_position(point, self.last_line_height)))
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let lines = self.last_lines.as_ref()?;
        let line_height = self.last_line_height;
        let range = self.range_from_utf16(&range_utf16);
        // Locate the start and end of the range across wrapped lines.
        let mut origin_y = px(0.);
        let mut start: Option<Point<Pixels>> = None;
        let mut end: Option<Point<Pixels>> = None;
        for line in lines {
            let h = line.size(line_height).height;
            if start.is_none() {
                if let Some(p) = line.position_for_index(range.start, line_height) {
                    start = Some(p + point(px(0.), origin_y));
                }
            }
            if end.is_none() {
                if let Some(p) = line.position_for_index(range.end, line_height) {
                    end = Some(p + point(px(0.), origin_y));
                }
            }
            origin_y += h;
        }
        let start = start.unwrap_or_default();
        let end = end.unwrap_or_else(|| start + point(px(0.), line_height));
        Some(Bounds::from_corners(
            bounds.origin + start,
            bounds.origin + point(end.x, start.y + line_height),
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

struct TextFieldState {
    lines: Vec<WrappedLine>,
}

impl TextField {
    /// Shape the current text (wrapped if a wrap width is set). Called from
    /// `request_layout` so the element's height is right on the first frame.
    fn shape(&self, window: &Window, cx: &App) -> (Vec<WrappedLine>, Pixels) {
        let input = self.input.read(cx);
        let style = window.text_style();
        let base = gpui::TextRun {
            len: input.content.len(),
            font: style.font(),
            color: self.theme.text.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = input.runs(base);
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let lines: Vec<WrappedLine> = window
            .text_system()
            .shape_text(
                SharedString::from(input.content.clone()),
                font_size,
                &runs,
                input.wrap_width.map(|w| w.max(px(1.))),
                None,
            )
            .unwrap_or_default()
            .into_iter()
            .collect();
        let height = if lines.is_empty() {
            line_height
        } else {
            lines.iter().map(|l| l.size(line_height).height).sum()
        };
        (lines, height)
    }
}

impl Element for TextField {
    type RequestLayoutState = Vec<WrappedLine>;
    type PrepaintState = Option<TextFieldState>;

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
        let (lines, height) = self.shape(window, cx);
        let mut style = gpui::Style::default();
        style.size.width = gpui::relative(1.).into();
        style.size.height = height.into();
        (window.request_layout(style, [], cx), lines)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let line_height = window.line_height();
        let selection_bg: Hsla = self.theme.selection.into();
        self.input.update(cx, |input, _| {
            input.selection_bg = selection_bg;
            input.last_line_height = line_height;
        });
        Some(TextFieldState {
            lines: std::mem::take(request_layout),
        })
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

        let Some(state) = prepaint.take() else { return };
        let TextFieldState { lines } = state;
        let line_height = window.line_height();
        let (cursor, marked, wrapped) = {
            let input = self.input.read(cx);
            (
                input.cursor_offset(),
                input.marked_range.is_some(),
                input.wrap_width.is_some(),
            )
        };

        // Single-line fields scroll horizontally so the cursor stays visible
        // instead of running off the edge; everything is clipped to the box.
        let shift_x = if wrapped {
            px(0.)
        } else {
            let cursor_x = lines
                .first()
                .and_then(|l| l.position_for_index(cursor, line_height))
                .map(|p| p.x)
                .unwrap_or_default();
            let limit = (bounds.size.width - px(6.0)).max(px(0.));
            if cursor_x > limit {
                limit - cursor_x
            } else {
                px(0.)
            }
        };

        let mask = gpui::ContentMask { bounds };
        window.with_content_mask(Some(mask), |window| {
            // Selection highlight first (under the glyphs), then the text,
            // per wrapped line.
            let mut origin_y = px(0.);
            for line in &lines {
                let h = line.size(line_height).height;
                let origin = point(bounds.left() + shift_x, bounds.top() + origin_y);
                line.paint_background(origin, line_height, gpui::TextAlign::Left, None, window, cx)
                    .ok();
                line.paint(origin, line_height, gpui::TextAlign::Left, None, window, cx)
                    .ok();
                origin_y += h;
            }

            // Cursor (only while focused, and not during IME composition).
            if focus_handle.is_focused(window) && !marked {
                let mut origin_y = px(0.);
                for line in &lines {
                    let h = line.size(line_height).height;
                    if let Some(p) = line.position_for_index(cursor, line_height) {
                        let top = bounds.top() + origin_y + p.y;
                        window.paint_quad(gpui::fill(
                            Bounds::from_corners(
                                point(bounds.left() + shift_x + p.x, top),
                                point(bounds.left() + shift_x + p.x + px(1.5), top + line_height),
                            ),
                            self.theme.text,
                        ));
                        break;
                    }
                    origin_y += h;
                }
            }
        });

        self.input.update(cx, |input, _| {
            input.last_lines = Some(lines);
            input.last_bounds = Some(bounds);
            input.last_shift_x = shift_x;
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::current(cx);
        if self.needs_sync {
            self.needs_sync = false;
            window.notify_text_input_changed(&self.focus_handle);
        }
        // Focus listeners are per-frame: register on every render, the way
        // Zed does. Report focus loss so the owner can finish the edit.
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
            .relative()
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    this.begin_drag_selection(event.position, window, cx);
                }),
            )
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                let gpui::ClickEvent::Mouse(mouse) = event else {
                    return;
                };
                match mouse.up.click_count {
                    // Double-click selects a word, triple-click everything.
                    2 => {
                        let index =
                            this.index_for_mouse_position(mouse.up.position, this.last_line_height);
                        let range = this.word_range_at(index);
                        this.set_selection(range.start, range.end, false, window, cx);
                        this.drag_anchor = None;
                    }
                    count if count >= 3 => {
                        this.select_all(window, cx);
                        this.drag_anchor = None;
                    }
                    _ => {}
                }
            }))
            .on_mouse_move(
                cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                    this.extend_drag_selection(event.position, window, cx);
                }),
            )
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _e, _w, _cx| this.end_drag_selection()),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _e, _w, _cx| this.end_drag_selection()),
            )
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|_this, event: &gpui::MouseDownEvent, _w, cx| {
                    // A text field owns its right click: the owner shows the
                    // cut/copy/paste menu instead of the file menu.
                    cx.stop_propagation();
                    cx.emit(TextInputEvent::ContextMenu(event.position));
                }),
            )
            .size_full()
            .flex()
            .items_center()
            .when(
                self.content.is_empty() && !self.placeholder.is_empty(),
                |el| {
                    let color = theme.secondary_text;
                    el.child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .size_full()
                            .flex()
                            .items_center()
                            .text_color(color)
                            .child(self.placeholder.clone()),
                    )
                },
            )
            .child(TextField {
                input: cx.entity(),
                theme,
            })
            .into_any_element()
    }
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
