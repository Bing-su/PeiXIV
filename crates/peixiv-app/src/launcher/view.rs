mod diagnostics;
mod home;
mod settings;

use gpui_kit::component::{
    Disableable,
    button::{Button, ButtonVariants},
};
use gpui_kit::{
    Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, rgb,
};

use super::{Launcher, Page};

impl crate::runtime::dotnet::Compatibility {
    fn label(self) -> &'static str {
        match self {
            Self::Checking => "확인 중",
            Self::Unavailable => "확인 불가",
            Self::MissingHost => "x64 호스트 없음",
            Self::MissingFramework => "필수 런타임 누락",
            Self::Incompatible => "호환 버전 없음",
            Self::Compatible => "사전 검사 통과",
            Self::HostCheck => "실행 시 .NET 호스트에서 확인",
        }
    }
}

const BACKGROUND: u32 = 0x151b21;
const LINE: u32 = 0x30383e;
const MAIN: u32 = 0xf4f7fa;
const MUTED: u32 = 0xb8c4ce;
const MINT: u32 = 0x91e6c6;
const AMBER: u32 = 0xffbf85;

impl Launcher {
    fn navigate(id: &'static str, label: &'static str, page: Page, cx: &Context<Self>) -> Button {
        Button::new(id)
            .ghost()
            .label(label)
            .on_click(cx.listener(move |view, _, _, cx| {
                view.page = page;
                view.copy_feedback = None;
                cx.notify();
            }))
    }
}

fn recheck(cx: &Context<Launcher>, disabled: bool) -> Button {
    Button::new("recheck")
        .ghost()
        .label("다시 확인")
        .disabled(disabled)
        .on_click(cx.listener(|view, _, _, cx| view.check_dotnet(cx)))
}

fn open_folder(id: &'static str, label: &'static str, path: std::path::PathBuf) -> Button {
    Button::new(id)
        .label(label)
        .disabled(!path.is_dir())
        .on_click(move |_, _, cx| cx.open_with_system(&path))
}

fn column() -> Div {
    div().flex().flex_col().gap(px(10.)).flex_shrink_0()
}

fn bar() -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(6.))
        .text_size(px(14.))
        .text_color(rgb(MUTED))
}

fn heading(title: &'static str) -> Div {
    div()
        .text_size(px(24.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(title)
}

fn hint(text: impl Into<String>) -> Div {
    div()
        .text_color(rgb(MUTED))
        .text_size(px(14.))
        .child(text.into())
}

fn row(label: &'static str, value: impl Into<String>) -> Div {
    bar()
        .border_t_1()
        .border_color(rgb(LINE))
        .pt(px(9.))
        .child(label)
        .child(div().max_w_full().text_color(rgb(MAIN)).child(value.into()))
}

impl Render for Launcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, content) = match self.page {
            Page::Home => ("home", self.home_view(cx)),
            Page::Settings => ("settings", self.settings_view(cx)),
            Page::Diagnostics => ("diagnostics", self.diagnostics_view(cx)),
        };
        let version = match &self.bundle {
            Some(Ok(bundle)) => format!("Dalamud {}", bundle.version()),
            _ => format!("PeiXIV {}", env!("CARGO_PKG_VERSION")),
        };
        let nav = if self.page == Page::Home {
            Self::navigate(
                "settings-link",
                if self.settings.has_save_error() {
                    "저장 실패 · 설정 확인"
                } else if self.settings.read_error.is_some() {
                    "설정 복구"
                } else if self.settings.folder.is_some() {
                    "게임 위치 · 폴더 지정   /   설정"
                } else {
                    "게임 위치 · 자동 감지   /   설정"
                },
                Page::Settings,
                cx,
            )
            .disabled(self.launch.is_starting())
        } else {
            Self::navigate("back", "← 실행 화면", Page::Home, cx)
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(MAIN))
            .child(
                bar()
                    .flex_shrink_0()
                    .px(px(22.))
                    .py(px(10.))
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .child(
                        div()
                            .text_size(px(19.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(MINT))
                            .child("◇  PeiXIV"),
                    )
                    .child(nav),
            )
            .child(
                div()
                    .id(id)
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(28.))
                    .py(px(22.))
                    .child(content),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .bg(rgb(0x10161c))
                    .px(px(22.))
                    .py(px(8.))
                    .child(if self.page == Page::Diagnostics {
                        self.diagnostic_actions(cx)
                    } else {
                        bar().child(version).child(Self::navigate(
                            "diag",
                            "진단  ›",
                            Page::Diagnostics,
                            cx,
                        ))
                    }),
            )
    }
}
