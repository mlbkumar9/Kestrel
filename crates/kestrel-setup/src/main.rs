#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! The Kestrel setup program: a window in the look of the app around the Kestrel MSI.

#[path = "../../kestrel-gpui/src/assets.rs"]
#[allow(dead_code)]
mod assets;
mod engine;
#[cfg(windows)]
mod msi;
mod package;
mod pages;
#[path = "../../kestrel-gpui/src/theme.rs"]
#[allow(dead_code)]
mod theme;
mod view;
#[path = "../../kestrel-gpui/src/widgets/mod.rs"]
#[allow(dead_code, unused_imports)]
mod widgets;

use std::borrow::Cow;

use gpui::{
    App, Application, AssetSource, Bounds, SharedString, TitlebarOptions, WindowBounds,
    WindowOptions, prelude::*, px, size,
};

use crate::package::Package;

/// The app's logo at the size it has here. Drawn from the full-size picture it would look jagged.
pub const LOGO: &str = "setup-logo.svg";
pub const LOGO_SIZE: f32 = 64.0;

struct SetupAssets;

impl AssetSource for SetupAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if path != LOGO {
            return assets::Assets.load(path);
        }
        let logo = assets::Assets.load(assets::LOGO)?.unwrap_or_default();
        let size = format!("<svg width=\"{LOGO_SIZE}\" height=\"{LOGO_SIZE}\" ");
        let logo = String::from_utf8_lossy(&logo).replacen("<svg ", &size, 1);
        Ok(Some(Cow::Owned(logo.into_bytes())))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        assets::Assets.list(path)
    }
}

fn main() {
    let package = std::env::current_exe().and_then(Package::open);
    #[cfg(not(windows))]
    let package = package.or_else(|_| std::io::Result::Ok(Package::sample()));
    let package = package.ok();
    #[cfg(windows)]
    if let Some(code) = msi::run_silent(package.as_ref(), std::env::args_os().skip(1)) {
        std::process::exit(code);
    }
    Application::new()
        .with_assets(SetupAssets)
        .run(move |cx: &mut App| {
            let fonts = assets::INTER.iter().copied().map(Cow::Borrowed).collect();
            if let Err(error) = cx.text_system().add_fonts(fonts) {
                eprintln!("Could not load the bundled fonts; using system fonts: {error}");
            }
            widgets::input::bind_keys(cx);
            let bounds = Bounds::centered(None, size(px(view::WIDTH), px(view::HEIGHT)), cx);
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(bounds.size),
                    is_resizable: false,
                    titlebar: Some(TitlebarOptions {
                        title: Some("Kestrel Setup".into()),
                        appears_transparent: true,
                        traffic_light_position: None,
                    }),
                    show: false,
                    focus: false,
                    ..Default::default()
                },
                move |window, cx| cx.new(|cx| view::Setup::new(package, window, cx)),
            );
            let shown = opened
                .and_then(|handle| handle.update(cx, |_, window, _| window.activate_window()));
            if let Err(error) = shown {
                eprintln!("Could not open the setup window: {error}");
                cx.quit();
                return;
            }
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
}
