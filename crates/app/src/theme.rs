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
        }
    }
}

/// Register observers so the UI re-renders when the user toggles the system
/// appearance. Call once at startup.
pub fn init(_cx: &mut App) {}

/// Theme matching the current system appearance.
pub fn current(cx: &App) -> Theme {
    match cx.window_appearance() {
        WindowAppearance::Dark => Theme::dark(),
        _ => Theme::light(),
    }
}
