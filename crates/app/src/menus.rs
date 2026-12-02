//! The native macOS menu bar. Besides giving the app a real menu, this is
//! what makes ⌘Q, ⌘H, ⌘W and ⌘M work: macOS routes those key equivalents
//! through the main menu.
//!
//! Menu items dispatch GPUI actions; the Explorer view handles the ones
//! that need its state, the app handles Quit/Hide. Key equivalents shown
//! next to items come from the key bindings registered in [`bind_keys`].

use gpui::{actions, App, KeyBinding, Menu, MenuItem};

use crate::config::{AppearanceSetting, LangSetting};
use rust_finder_core::{SortKey, SortOrder};

/// Everything the menus display as state (check marks).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuState {
    pub appearance: AppearanceSetting,
    pub language: LangSetting,
    pub view_mode: ViewModeAction,
    pub sort: (SortKey, SortOrder),
    pub show_hidden: bool,
    pub debug: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
}

impl Default for MenuState {
    fn default() -> Self {
        Self {
            appearance: AppearanceSetting::System,
            language: LangSetting::System,
            view_mode: ViewModeAction::List,
            sort: (SortKey::Name, SortOrder::Ascending),
            show_hidden: false,
            debug: false,
            can_go_back: false,
            can_go_forward: false,
        }
    }
}

actions!(
    explorer,
    [
        Quit,
        Hide,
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
    ]
);

/// Which view the menu marks as current.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewModeAction {
    List,
    Icon,
    Column,
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-shift-n", NewFolder, None),
        KeyBinding::new("cmd-backspace", MoveToTrash, None),
        KeyBinding::new("cmd-x", Cut, None),
        KeyBinding::new("cmd-c", Copy, None),
        KeyBinding::new("cmd-v", Paste, None),
        KeyBinding::new("cmd-a", SelectAll, None),
        KeyBinding::new("cmd-shift-.", ToggleHidden, None),
        KeyBinding::new("cmd-1", ListView, None),
        KeyBinding::new("cmd-2", IconView, None),
        KeyBinding::new("cmd-3", ColumnView, None),
        KeyBinding::new("cmd-[", GoBack, None),
        KeyBinding::new("cmd-]", GoForward, None),
        KeyBinding::new("cmd-up", GoUp, None),
        KeyBinding::new("cmd-f", Search, None),
        KeyBinding::new("cmd-/", ShowShortcuts, None),
        KeyBinding::new("cmd-+", ZoomIn, None),
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
    ]);
}

/// (Re)build the menu bar. Call whenever [`MenuState`] changes so the check
/// marks stay in sync.
pub fn install(cx: &mut App, s: &MenuState) {
    let t = crate::i18n::Tr::default();
    let sort_item = |key: SortKey, name: &'static str, zh: &'static str| {
        let action: Box<dyn gpui::Action> = match key {
            SortKey::Name => Box::new(SortByName),
            SortKey::Size => Box::new(SortBySize),
            SortKey::Kind => Box::new(SortByKind),
            SortKey::Modified => Box::new(SortByModified),
        };
        MenuItem::Action {
            name: t.pick(name, zh).into(),
            action,
            os_action: None,
            checked: s.sort.0 == key,
            disabled: false,
        }
    };

    cx.set_menus([
        // App menu
        Menu::new("Rust Finder").items([
            MenuItem::os_submenu("Services", gpui::SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action(t.pick("Hide Rust Finder", "隐藏 Rust Finder"), Hide),
            MenuItem::separator(),
            MenuItem::action(t.pick("Quit Rust Finder", "退出 Rust Finder"), Quit),
        ]),
        // File
        Menu::new(t.pick("File", "文件")).items([
            MenuItem::action(t.pick("New Folder", "新建文件夹"), NewFolder),
            MenuItem::separator(),
            MenuItem::action(t.pick("Rename…", "重新命名…"), Rename),
            MenuItem::action(t.pick("Move to Trash", "移到废纸篓"), MoveToTrash),
            MenuItem::separator(),
            MenuItem::action(t.pick("Close Window", "关闭窗口"), CloseWindow),
        ]),
        // Edit
        Menu::new(t.pick("Edit", "编辑")).items([
            MenuItem::action(t.pick("Cut", "剪切"), Cut),
            MenuItem::action(t.pick("Copy", "拷贝"), Copy),
            MenuItem::action(t.pick("Paste", "粘贴"), Paste),
            MenuItem::action(t.pick("Select All", "全选"), SelectAll),
        ]),
        // View
        Menu::new(t.pick("View", "视图")).items([
            MenuItem::action(t.pick("as List", "以列表显示"), ListView)
                .checked(s.view_mode == ViewModeAction::List),
            MenuItem::action(t.pick("as Icons", "以图标显示"), IconView)
                .checked(s.view_mode == ViewModeAction::Icon),
            MenuItem::action(t.pick("as Columns", "以分栏显示"), ColumnView)
                .checked(s.view_mode == ViewModeAction::Column),
            MenuItem::separator(),
            MenuItem::action(t.pick("Show Hidden Files", "显示隐藏文件"), ToggleHidden)
                .checked(s.show_hidden),
            MenuItem::separator(),
            MenuItem::submenu(Menu::new(t.pick("Sort By", "排序方式")).items([
                sort_item(SortKey::Name, "Name", "名称"),
                sort_item(SortKey::Size, "Size", "大小"),
                sort_item(SortKey::Kind, "Kind", "种类"),
                sort_item(SortKey::Modified, "Date Modified", "修改时间"),
            ])),
            MenuItem::separator(),
            MenuItem::action(t.pick("Bigger Icons", "放大图标"), ZoomIn),
            MenuItem::action(t.pick("Smaller Icons", "缩小图标"), ZoomOut),
        ]),
        // Go
        Menu::new(t.pick("Go", "前往")).items([
            MenuItem::action(t.pick("Back", "后退"), GoBack).disabled(!s.can_go_back),
            MenuItem::action(t.pick("Forward", "前进"), GoForward).disabled(!s.can_go_forward),
            MenuItem::action(t.pick("Enclosing Folder", "上一层文件夹"), GoUp),
            MenuItem::separator(),
            MenuItem::action(t.pick("Search…", "搜索…"), Search),
        ]),
        // Window
        Menu::new(t.pick("Window", "窗口")).items([
            MenuItem::action(t.pick("Minimize", "最小化"), Minimize),
            MenuItem::action(t.pick("Zoom", "缩放"), Zoom),
        ]),
        // Explorer-specific settings live under "Explorer" in Help-like place
        Menu::new(t.pick("Settings", "设置")).items([
            MenuItem::action(t.pick("AI Search…", "AI 搜索设置…"), LlmSettings),
            MenuItem::action(t.pick("Debug Mode", "调试模式"), ToggleDebug).checked(s.debug),
            MenuItem::separator(),
            MenuItem::submenu(
                Menu::new(t.pick("Appearance", "外观")).items([
                    MenuItem::action(t.pick("System", "跟随系统"), AppearanceSystem)
                        .checked(s.appearance == AppearanceSetting::System),
                    MenuItem::action(t.pick("Light", "浅色"), AppearanceLight)
                        .checked(s.appearance == AppearanceSetting::Light),
                    MenuItem::action(t.pick("Dark", "深色"), AppearanceDark)
                        .checked(s.appearance == AppearanceSetting::Dark),
                ]),
            ),
            MenuItem::submenu(
                Menu::new(t.pick("Language", "语言")).items([
                    MenuItem::action(t.pick("System", "跟随系统"), LangSystem)
                        .checked(s.language == LangSetting::System),
                    MenuItem::action("English", LangEnglish).checked(s.language == LangSetting::En),
                    MenuItem::action("简体中文", LangChinese)
                        .checked(s.language == LangSetting::ZhHans),
                ]),
            ),
        ]),
        Menu::new(t.pick("Help", "帮助")).items([MenuItem::action(
            t.pick("Keyboard Shortcuts", "键盘快捷键"),
            ShowShortcuts,
        )]),
    ]);
}
