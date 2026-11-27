//! Selection state for the file list: which rows are selected, where the
//! keyboard cursor is, and where range-selection anchors.
//!
//! Pure logic, no UI dependencies, fully unit tested.

use std::collections::BTreeSet;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Selection {
    /// Selected row indices, kept sorted so iteration order is stable.
    selected: BTreeSet<usize>,
    /// Row the keyboard cursor rests on. Always selected once set.
    cursor: Option<usize>,
    /// Fixed end of a shift-range; the other end follows the cursor.
    anchor: Option<usize>,
}

/// Modifier state relevant to selection, in platform-neutral terms.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SelectModifiers {
    /// Cmd on macOS. Toggles individual rows.
    pub toggle: bool,
    /// Shift. Extends a range from the anchor to the clicked row.
    pub extend: bool,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    pub fn len(&self) -> usize {
        self.selected.len()
    }

    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    /// Selected indices in ascending order.
    pub fn selected(&self) -> impl Iterator<Item = usize> + '_ {
        self.selected.iter().copied()
    }

    /// The single selected index, if exactly one row is selected.
    pub fn single(&self) -> Option<usize> {
        let mut it = self.selected.iter();
        match (it.next(), it.next()) {
            (Some(&only), None) => Some(only),
            _ => None,
        }
    }

    pub fn contains(&self, index: usize) -> bool {
        self.selected.contains(&index)
    }

    pub fn clear(&mut self) {
        self.selected.clear();
        self.cursor = None;
        self.anchor = None;
    }

    /// Replace the selection with `index` (a plain click or a cursor move).
    pub fn select_only(&mut self, index: usize) {
        self.selected.clear();
        self.selected.insert(index);
        self.cursor = Some(index);
        self.anchor = Some(index);
    }

    /// Move the cursor to `index` and make it the range anchor, ensuring it
    /// is selected. Does not disturb other selected rows.
    pub fn set_cursor(&mut self, index: usize) {
        self.selected.insert(index);
        self.cursor = Some(index);
        self.anchor = Some(index);
    }

    /// Make sure `index` is selected, without toggling anything else.
    /// Used when restoring a selection after the list changes.
    pub fn insert(&mut self, index: usize) {
        self.selected.insert(index);
    }

    /// Handle a mouse click on `index`.
    pub fn click(&mut self, index: usize, mods: SelectModifiers, len: usize) {
        if index >= len {
            return;
        }
        match (mods.toggle, mods.extend) {
            // Cmd-Shift-click: add the whole range from the anchor.
            (true, true) => {
                let anchor = self.anchor.unwrap_or(index);
                let (lo, hi) = if anchor <= index {
                    (anchor, index)
                } else {
                    (index, anchor)
                };
                self.selected.extend(lo..=hi);
                self.cursor = Some(index);
            }
            // Cmd-click: toggle this row, keep the others.
            (true, false) => {
                if self.selected.contains(&index) {
                    self.selected.remove(&index);
                } else {
                    self.selected.insert(index);
                }
                self.cursor = Some(index);
                self.anchor = Some(index);
            }
            // Shift-click: range from anchor replaces the current selection.
            (false, true) => {
                let anchor = self.anchor.unwrap_or(index);
                self.selected.clear();
                let (lo, hi) = if anchor <= index {
                    (anchor, index)
                } else {
                    (index, anchor)
                };
                self.selected.extend(lo..=hi);
                self.cursor = Some(index);
            }
            // Plain click.
            (false, false) => self.select_only(index),
        }
    }

    /// Move the cursor by `delta`, clamped to `0..len`. With `extend`, grows
    /// a range from the anchor; otherwise selects only the new cursor row.
    pub fn move_cursor(&mut self, delta: i32, extend: bool, len: usize) {
        if len == 0 {
            return;
        }
        let new_cursor = match self.cursor {
            Some(c) => (c as i32 + delta).clamp(0, len as i32 - 1) as usize,
            None => {
                if delta < 0 {
                    len - 1
                } else {
                    0
                }
            }
        };
        if extend {
            let anchor = self.anchor.unwrap_or(new_cursor);
            self.selected.clear();
            let (lo, hi) = if anchor <= new_cursor {
                (anchor, new_cursor)
            } else {
                (new_cursor, anchor)
            };
            self.selected.extend(lo..=hi);
            self.cursor = Some(new_cursor);
        } else {
            self.select_only(new_cursor);
        }
    }

    /// Jump to the first or last row.
    pub fn move_cursor_to(&mut self, last: bool, extend: bool, len: usize) {
        if len == 0 {
            return;
        }
        let target = if last { len - 1 } else { 0 };
        if extend {
            let anchor = self.anchor.unwrap_or(target);
            self.selected.clear();
            let (lo, hi) = if anchor <= target {
                (anchor, target)
            } else {
                (target, anchor)
            };
            self.selected.extend(lo..=hi);
            self.cursor = Some(target);
        } else {
            self.select_only(target);
        }
    }

    pub fn select_all(&mut self, len: usize) {
        self.selected.extend(0..len);
        if self.cursor.is_none() {
            self.cursor = Some(0);
            self.anchor = Some(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(toggle: bool, extend: bool) -> SelectModifiers {
        SelectModifiers { toggle, extend }
    }

    fn sel(s: &Selection) -> Vec<usize> {
        s.selected().collect()
    }

    #[test]
    fn plain_click_selects_one() {
        let mut s = Selection::default();
        s.click(2, mods(false, false), 5);
        s.click(4, mods(false, false), 5);
        assert_eq!(sel(&s), [4]);
        assert_eq!(s.cursor(), Some(4));
    }

    #[test]
    fn toggle_click_adds_and_removes() {
        let mut s = Selection::default();
        s.click(1, mods(false, false), 5);
        s.click(3, mods(true, false), 5);
        assert_eq!(sel(&s), [1, 3]);
        s.click(1, mods(true, false), 5);
        assert_eq!(sel(&s), [3]);
        // Anchor stayed on 1, so shift-clicking 3 re-selects 1..=3.
        s.click(3, mods(false, true), 5);
        assert_eq!(sel(&s), [1, 2, 3]);
    }

    #[test]
    fn shift_click_ranges_from_anchor() {
        let mut s = Selection::default();
        s.click(1, mods(false, false), 5);
        s.click(4, mods(false, true), 5);
        assert_eq!(sel(&s), [1, 2, 3, 4]);
        s.click(0, mods(false, true), 5);
        assert_eq!(sel(&s), [0, 1]);
    }

    #[test]
    fn cmd_shift_click_keeps_existing_and_adds_range() {
        let mut s = Selection::default();
        s.click(0, mods(false, false), 6);
        s.click(3, mods(true, false), 6);
        s.click(5, mods(true, true), 6);
        assert_eq!(sel(&s), [0, 3, 4, 5]);
    }

    #[test]
    fn click_out_of_range_is_ignored() {
        let mut s = Selection::default();
        s.click(9, mods(false, false), 3);
        assert!(s.is_empty());
    }

    #[test]
    fn move_cursor_clamps_and_extends() {
        let mut s = Selection::default();
        s.move_cursor(1, false, 5);
        assert_eq!(s.cursor(), Some(0));
        s.move_cursor(2, false, 5);
        assert_eq!(s.cursor(), Some(2));
        s.move_cursor(-10, false, 5);
        assert_eq!(s.cursor(), Some(0));
        s.move_cursor(2, true, 5);
        s.move_cursor(2, true, 5);
        assert_eq!(sel(&s), [0, 1, 2, 3, 4]);
        s.move_cursor(1, false, 0);
        assert_eq!(s.cursor(), Some(4));
    }

    #[test]
    fn move_cursor_down_from_empty_starts_at_zero() {
        let mut s = Selection::default();
        s.move_cursor(1, false, 3);
        assert_eq!(s.cursor(), Some(0));
    }

    #[test]
    fn select_all_sets_cursor_when_empty() {
        let mut s = Selection::default();
        s.select_all(4);
        assert_eq!(s.len(), 4);
        assert_eq!(s.cursor(), Some(0));
        s.clear();
        assert!(s.is_empty());
        assert_eq!(s.cursor(), None);
    }

    #[test]
    fn set_cursor_keeps_other_selection() {
        let mut s = Selection::default();
        s.select_only(0);
        s.set_cursor(2);
        assert_eq!(sel(&s), [0, 2]);
        assert_eq!(s.cursor(), Some(2));
        s.set_cursor(2);
        assert_eq!(sel(&s), [0, 2]);
    }

    #[test]
    fn insert_is_idempotent() {
        let mut s = Selection::default();
        s.select_only(1);
        s.insert(1);
        s.insert(3);
        s.insert(3);
        assert_eq!(sel(&s), [1, 3]);
    }

    #[test]
    fn first_and_last() {
        let mut s = Selection::default();
        s.move_cursor_to(true, false, 5);
        assert_eq!(s.cursor(), Some(4));
        s.move_cursor_to(false, true, 5);
        assert_eq!(sel(&s), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn single_only_when_exactly_one() {
        let mut s = Selection::default();
        assert_eq!(s.single(), None);
        s.click(1, mods(false, false), 5);
        assert_eq!(s.single(), Some(1));
        s.click(2, mods(true, false), 5);
        assert_eq!(s.single(), None);
    }
}
