//! Back / forward navigation history, like a browser or Finder's Go menu.
//!
//! Pure logic, no UI dependencies, unit tested.

use std::path::PathBuf;

#[derive(Debug, Default, Clone)]
pub struct History {
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    current: Option<PathBuf>,
}

impl History {
    pub fn new(start: impl Into<PathBuf>) -> Self {
        Self {
            back: Vec::new(),
            forward: Vec::new(),
            current: Some(start.into()),
        }
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// Record a fresh navigation to `path`. Navigating to where we already
    /// are is a no-op so the history never fills with duplicates.
    pub fn push(&mut self, path: impl Into<PathBuf>) {
        let path = path.into();
        if self.current.as_ref() == Some(&path) {
            return;
        }
        if let Some(current) = self.current.take() {
            self.back.push(current);
        }
        self.forward.clear();
        self.current = Some(path);
    }

    /// Step back one entry. Returns the directory to load, if any.
    pub fn go_back(&mut self) -> Option<PathBuf> {
        let previous = self.back.pop()?;
        if let Some(current) = self.current.take() {
            self.forward.push(current);
        }
        self.current = Some(previous.clone());
        Some(previous)
    }

    /// Step forward one entry. Returns the directory to load, if any.
    pub fn go_forward(&mut self) -> Option<PathBuf> {
        let next = self.forward.pop()?;
        if let Some(current) = self.current.take() {
            self.back.push(current);
        }
        self.current = Some(next.clone());
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn push_moves_forward_and_clears_forward_stack() {
        let mut h = History::new(p("/a"));
        h.push(p("/a/b"));
        h.push(p("/a/b/c"));
        assert_eq!(h.back.len(), 2);
        assert!(!h.forward.iter().any(|_| true));

        assert_eq!(h.go_back(), Some(p("/a/b")));
        assert_eq!(h.go_back(), Some(p("/a")));
        assert!(!h.can_go_back());
        assert_eq!(h.go_back(), None);

        assert_eq!(h.go_forward(), Some(p("/a/b")));
        assert!(h.can_go_forward());

        h.push(p("/x"));
        assert!(!h.can_go_forward());
        assert_eq!(h.go_back(), Some(p("/a/b")));
    }

    #[test]
    fn push_same_path_is_noop() {
        let mut h = History::new(p("/a"));
        h.push(p("/a"));
        assert!(!h.can_go_back());
        assert_eq!(h.go_forward(), None);
    }

    #[test]
    fn roundtrip_preserves_order() {
        let mut h = History::new(p("/"));
        for d in ["/1", "/2", "/3"] {
            h.push(p(d));
        }
        assert_eq!(h.go_back(), Some(p("/2")));
        assert_eq!(h.go_back(), Some(p("/1")));
        assert_eq!(h.go_forward(), Some(p("/2")));
        assert_eq!(h.go_forward(), Some(p("/3")));
        assert_eq!(h.go_forward(), None);
    }
}
