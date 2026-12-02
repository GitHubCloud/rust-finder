//! Design tokens. Light/dark follows the system appearance and the accent
//! colour follows the user's system accent (System Settings › Appearance),
//! so selections match what Finder highlights with.

use std::{
    sync::{
        atomic::{AtomicU8, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

use gpui::{rgb, App, Rgba, SharedString, WindowAppearance};

/// System accent, refreshed at most once a second (NSColor is not free).
static ACCENT: Mutex<Option<(Instant, Rgba)>> = Mutex::new(None);

/// Pinned appearance: 0 = follow the system, 1 = light, 2 = dark.
static APPEARANCE_OVERRIDE: AtomicU8 = AtomicU8::new(0);

/// Pin the appearance (`None` follows the system again).
pub fn set_appearance_override(appearance: Option<WindowAppearance>) {
    let value = match appearance {
        None => 0,
        Some(WindowAppearance::Light | WindowAppearance::VibrantLight) => 1,
        Some(WindowAppearance::Dark | WindowAppearance::VibrantDark) => 2,
    };
    APPEARANCE_OVERRIDE.store(value, Ordering::Relaxed);
}

/// The appearance to render with: the pinned one, else the window's.
pub fn effective_appearance(cx: &App) -> WindowAppearance {
    match APPEARANCE_OVERRIDE.load(Ordering::Relaxed) {
        1 => WindowAppearance::Light,
        2 => WindowAppearance::Dark,
        _ => cx.window_appearance(),
    }
}

fn system_accent() -> Rgba {
    let mut slot = ACCENT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, color)) = *slot {
        if at.elapsed() < Duration::from_secs(1) {
            return color;
        }
    }
    let color = rust_finder_platform::accent_color()
        .map(|(r, g, b)| rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32))
        .unwrap_or(rgb(0x0a84ff));
    *slot = Some((Instant::now(), color));
    color
}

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
    /// System accent colour.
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
    fn light(accent: Rgba) -> Self {
        Self {
            ui_font: ".SystemUIFont".into(),
            background: rgb(0xffffff),
            sidebar: rgb(0xf5f5f7),
            border: rgb(0xe3e3e6),
            text: rgb(0x1d1d1f),
            secondary_text: rgb(0x86868b),
            accent,
            danger: rgb(0xd70015),
            selection: accent,
            on_selection: rgb(0xffffff),
            hover: rgb(0xf0f0f2),
            cursor_ring: rgb(0x86868b),
            disabled: rgb(0xc7c7cc),
            sidebar_active: rgb(0xe3e3e6),
            menu_bg: rgb(0xf7f7f9),
            menu_hover: accent,
            on_menu_hover: rgb(0xffffff),
        }
    }

    fn dark(accent: Rgba) -> Self {
        Self {
            ui_font: ".SystemUIFont".into(),
            background: rgb(0x1e1e20),
            sidebar: rgb(0x28282a),
            border: rgb(0x3a3a3c),
            text: rgb(0xf5f5f7),
            secondary_text: rgb(0x98989d),
            accent,
            danger: rgb(0xff453a),
            selection: accent,
            on_selection: rgb(0xffffff),
            hover: rgb(0x333336),
            cursor_ring: rgb(0x98989d),
            disabled: rgb(0x58585c),
            sidebar_active: rgb(0x3a3a3c),
            menu_bg: rgb(0x2f2f31),
            menu_hover: accent,
            on_menu_hover: rgb(0xffffff),
        }
    }
}

/// Marker for future use (e.g. registering a theme registry). Kept so call
/// sites don't need to change when appearance observers are added.
pub fn init(_cx: &mut App) {}

/// Theme matching the current system appearance and accent colour.
pub fn current(cx: &App) -> Theme {
    let accent = system_accent();
    match effective_appearance(cx) {
        WindowAppearance::Dark => Theme::dark(accent),
        _ => Theme::light(accent),
    }
}
