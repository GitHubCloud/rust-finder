//! macOS bridges for the Explorer app.
//!
//! Everything that talks to AppKit lives here so the UI code only deals with
//! plain Rust types. Currently: file icons via `NSWorkspace`.

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::{accent_color, icon_for_path};

/// An RGBA8 (premultiplied alpha) icon bitmap, `size × size` pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    pub size: u32,
    pub rgba: Vec<u8>,
}

/// Fallback for platforms without a bridge: no icons.
#[cfg(not(target_os = "macos"))]
pub fn icon_for_path(_path: &std::path::Path, _size: u32) -> Option<Icon> {
    None
}

/// The user's system accent colour (System Settings › Appearance) as sRGB.
#[cfg(not(target_os = "macos"))]
pub fn accent_color() -> Option<(u8, u8, u8)> {
    None
}
