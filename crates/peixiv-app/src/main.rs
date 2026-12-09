#![cfg_attr(windows, windows_subsystem = "windows")]

mod client;
mod launcher;
mod runtime;

use std::{io, path::Path};

use gpui_kit::{
    App, AppContext, Bounds, TaskExt, TitlebarOptions, WindowBounds, WindowOptions,
    component::{Theme, ThemeMode},
    px, size,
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
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(700.), px(590.)),
                    cx,
                ))),
                window_min_size: Some(size(px(480.), px(460.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("PeiXIV".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            cx,
            |_, cx| cx.new(Launcher::new),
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
