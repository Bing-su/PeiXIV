#![cfg_attr(windows, windows_subsystem = "windows")]

mod client;
mod launcher;
mod runtime;

use std::{io, path::Path};

use gpui_kit::{
    App, AppContext, Bounds, TaskExt, TitlebarOptions, WindowBounds, WindowOptions,
    component::{Theme, ThemeMode},
    px, rgb, size,
};
use miette::{IntoDiagnostic, WrapErr};
#[cfg(any(test, all(windows, target_arch = "x86_64")))]
use sha2::{Digest, Sha256};

use launcher::Launcher;

fn main() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    gpui_kit::application().run(|cx: &mut App| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        Theme::update(cx, |theme| {
            theme.button_primary = rgb(0x91e6c6).into();
            theme.button_primary_foreground = rgb(0x102c24).into();
            theme.button_primary_hover = rgb(0xb5f7e0).into();
            theme.button_primary_active = rgb(0x70cfad).into();
        });
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(560.), px(440.)),
                    cx,
                ))),
                window_min_size: Some(size(px(460.), px(400.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("PeiXIV".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            cx,
            |window, cx| cx.new(|cx| Launcher::new(window, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

fn file_result<T>(path: &Path, result: io::Result<T>) -> miette::Result<T> {
    result
        .into_diagnostic()
        .wrap_err_with(|| format!("파일을 읽거나 쓸 수 없어요. {}", path.display()))
}

#[cfg(any(test, all(windows, target_arch = "x86_64")))]
fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
