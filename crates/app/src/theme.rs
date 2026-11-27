//! Minimal design-token theme. Light/dark follows the system appearance.
//!
//! Kept deliberately tiny for M1; tokens will grow into a proper palette
//! (accent, danger, hover, etc.) as views get built out.

use gpui::{rgb, App, Rgba, SharedString, WindowAppearance};

#[derive(Clone)]
pub struct Theme {
    pub ui_font: SharedString,
    /// Main content background.
    pub background: Rgba,
    /// Sidebar / toolbar / status bar background.
    pub sidebar: Rgba,
    pub border: Rgba,
    pub text: Rgba,
    pub secondary_text: Rgba,
    pub accent: Rgba,
    pub danger: Rgba,
    pub selection: Rgba,
    pub on_selection: Rgba,
    /// Row background while the mouse is over it.
    pub hover: Rgba,
    /// Ring around the keyboard cursor when it is not part of the selection.
    pub cursor_ring: Rgba,
    /// Disabled toolbar buttons.
    pub disabled: Rgba,
    /// Sidebar item for the directory currently shown.
    pub sidebar_active: Rgba,
    /// Context menu background, hovered row, and text on the hovered row.
    pub menu_bg: Rgba,
    pub menu_hover: Rgba,
    pub on_menu_hover: Rgba,
}

impl Theme {
    fn light() -> Self {
        Self {
            ui_font: ".SystemUIFont".into(),
            background: rgb(0xffffff),
            sidebar: rgb(0xf5f5f7),
            border: rgb(0xe3e3e6),
            text: rgb(0x1d1d1f),
            secondary_text: rgb(0x86868b),
            accent: rgb(0x0a84ff),
            danger: rgb(0xd70015),
            selection: rgb(0x0a84ff),
            on_selection: rgb(0xffffff),
            hover: rgb(0xf0f0f2),
            cursor_ring: rgb(0x86868b),
            disabled: rgb(0xc7c7cc),
            sidebar_active: rgb(0xe3e3e6),
            menu_bg: rgb(0xf7f7f9),
            menu_hover: rgb(0x0a84ff),
            on_menu_hover: rgb(0xffffff),
        }
    }

    fn dark() -> Self {
        Self {
            ui_font: ".SystemUIFont".into(),
            background: rgb(0x1e1e20),
            sidebar: rgb(0x28282a),
            border: rgb(0x3a3a3c),
            text: rgb(0xf5f5f7),
            secondary_text: rgb(0x98989d),
            accent: rgb(0x0a84ff),
            danger: rgb(0xff453a),
            selection: rgb(0x0a84ff),
            on_selection: rgb(0xffffff),
            hover: rgb(0x333336),
            cursor_ring: rgb(0x98989d),
            disabled: rgb(0x58585c),
            sidebar_active: rgb(0x3a3a3c),
            menu_bg: rgb(0x2f2f31),
            menu_hover: rgb(0x0a84ff),
            on_menu_hover: rgb(0xffffff),
        }
    }
}

/// Marker for future use (e.g. registering a theme registry). Kept so call
/// sites don't need to change when appearance observers are added.
pub fn init(_cx: &mut App) {}

/// Theme matching the current system appearance.
pub fn current(cx: &App) -> Theme {
    match cx.window_appearance() {
        WindowAppearance::Dark => Theme::dark(),
        _ => Theme::light(),
    }
}
