//! Rust Finder — a clean, keyboard-friendly macOS file manager built with GPUI.
//!
//! Layout of the crate:
//! - `explorer` — the main view (state, navigation, selection, rendering)
//! - `selection` — selection-set logic (pure)
//! - `history`   — back/forward stack (pure)
//! - `theme`     — design tokens, follows system appearance

mod config;
mod explorer;
mod history;
mod i18n;
mod icons;
mod menus;
mod selection;
mod text_input;
mod theme;

use gpui::{prelude::*, px, size, App, Bounds, TitlebarOptions, WindowBounds, WindowOptions};

use crate::explorer::Explorer;

fn run() {
    gpui_platform::application().run(|cx: &mut App| {
        theme::init(cx);
        menus::bind_keys(cx);
        cx.on_action(|_: &menus::Quit, cx| cx.quit());
        cx.on_action(|_: &menus::Hide, cx| cx.hide());
        let bounds = Bounds::centered(None, size(px(1180.0), px(760.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Rust Finder".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Explorer::new(window, cx)),
        )
        .expect("failed to open window");
        cx.activate(true);
    });
}

fn main() {
    run();
}
