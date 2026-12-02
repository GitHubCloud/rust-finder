//! System file icons (`NSWorkspace`) loaded off the UI thread and cached.
//!
//! Icons are keyed by what determines them: folders share one icon, plain
//! files are keyed by extension, and app bundles / anything with a custom
//! icon are keyed by path. The pixel size is part of the key so the list
//! (16px) and the inspector (64px) can coexist.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

use gpui::{App, AppContext as _, RenderImage};
use image::{Frame, RgbaImage};
use rust_finder_core::{EntryKind, FileEntry};
use smallvec::smallvec;

/// Icon size in the list rows.
pub const ROW_ICON: u32 = 32;
/// Icon size in the inspector.
pub const INSPECTOR_ICON: u32 = 128;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IconKey {
    Folder,
    /// Lower-cased extension; empty for extensionless documents.
    Extension(String),
    /// App bundles and other path-specific icons.
    Path(PathBuf),
}

impl IconKey {
    pub fn for_entry(entry: &FileEntry) -> Self {
        if entry.kind == EntryKind::Directory {
            // Plain folders share one icon. Directories *with* an extension
            // (`.app`, `.photoslibrary`, `.bundle`, `.xcodeproj`, …) are
            // packages with their own icon, so key them by path — otherwise
            // the first such folder's icon would be cached for every folder.
            if entry.extension.is_empty() {
                return IconKey::Folder;
            }
            return IconKey::Path(entry.path.clone());
        }
        if entry.extension.is_empty() {
            IconKey::Extension(String::new())
        } else {
            IconKey::Extension(entry.extension.clone())
        }
    }
}

type IconMap = HashMap<(IconKey, u32), Option<Arc<RenderImage>>>;

pub struct IconCache {
    map: RefCell<IconMap>,
    loading: RefCell<HashSet<(IconKey, u32)>>,
}

impl Default for IconCache {
    fn default() -> Self {
        Self::new()
    }
}

impl IconCache {
    pub fn new() -> Self {
        Self {
            map: RefCell::new(HashMap::new()),
            loading: RefCell::new(HashSet::new()),
        }
    }

    /// The icon if it has been loaded; `None` means not (yet) available.
    pub fn get(&self, key: &IconKey, size: u32) -> Option<Arc<RenderImage>> {
        self.map
            .borrow()
            .get(&(key.clone(), size))
            .and_then(|o| o.clone())
    }

    /// Start loading the icon for `path` unless it is cached or in flight.
    pub fn ensure_loaded(self: &Rc<Self>, key: IconKey, size: u32, path: PathBuf, cx: &mut App) {
        let k = (key, size);
        if self.map.borrow().contains_key(&k) || self.loading.borrow().contains(&k) {
            return;
        }
        self.loading.borrow_mut().insert(k.clone());
        let cache = Rc::clone(self);
        cx.spawn(async move |cx| {
            let icon = cx
                .background_spawn(async move { rust_finder_platform::icon_for_path(&path, size) })
                .await;
            cache.loading.borrow_mut().remove(&k);
            let rendered = icon.and_then(|icon| {
                RgbaImage::from_raw(icon.size, icon.size, icon.rgba)
                    .map(|img| Arc::new(RenderImage::new(smallvec![Frame::new(img)])))
            });
            cache.map.borrow_mut().insert(k, rendered);
            // Repaint so rows pick up the new icon.
            cx.update(|cx| cx.refresh_windows());
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> FileEntry {
        FileEntry {
            name: name.into(),
            path: PathBuf::from("/x").join(name),
            kind: if name.contains(".txt") {
                EntryKind::File
            } else {
                EntryKind::Directory
            },
            size: 0,
            modified: None,
            hidden: false,
            extension: std::path::Path::new(name)
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default(),
            mode: 0o755,
        }
    }

    #[test]
    fn plain_folders_share_an_icon_packages_do_not() {
        assert_eq!(IconKey::for_entry(&dir("Documents")), IconKey::Folder);
        assert!(matches!(
            IconKey::for_entry(&dir("Photos Library.photoslibrary")),
            IconKey::Path(_)
        ));
        assert!(matches!(
            IconKey::for_entry(&dir("Safari.app")),
            IconKey::Path(_)
        ));
        assert_eq!(
            IconKey::for_entry(&dir("notes.txt")),
            IconKey::Extension("txt".into())
        );
    }
}
