use gpui_kit::component::{
    Disableable,
    button::{Button, ButtonVariants},
};
use gpui_kit::{
    Context, Div, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, rgb,
};

use super::{CAN_LOAD, Launcher, launch::Phase};
use crate::runtime::SessionStatus;

const PANEL: u32 = 0x1c2828;
const BACKGROUND: u32 = 0x111a1a;
const LINE: u32 = 0x334747;
const MAIN: u32 = 0xf3f8f3;
const MUTED: u32 = 0xb0c3c1;
const MINT: u32 = 0xa6e7c7;
const AMBER: u32 = 0xffd19a;

impl Launcher {
    fn controls(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .items_center()
            .child(
                Button::new("start")
                    .primary()
                    .label("Dalamud 실행")
                    .disabled(self.start_target().is_none() || !self.launch.can_start())
                    .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
            )
            .child(
                Button::new("choose")
                    .label("게임 폴더 선택")
                    .on_click(cx.listener(|this, _, _, cx| this.choose_folder(cx))),
            )
            .when(self.selected_dir.is_some(), |el| {
                el.child(
                    Button::new("automatic")
                        .label("자동 감지")
                        .on_click(cx.listener(|this, _, _, cx| this.set_folder(None, cx))),
                )
            })
            .when_some(
                self.launch.logs().map(std::path::Path::to_owned),
                |el, logs| {
                    el.child(
                        Button::new("logs")
                            .label("로그 폴더 열기")
                            .on_click(move |_, _, cx| cx.reveal_path(&logs)),
                    )
                },
            )
            .child(
                Button::new("export-diagnostics")
                    .label("진단 내보내기")
                    .disabled(self.diagnostic_export.is_pending())
                    .on_click(cx.listener(|this, _, _, cx| this.export_diagnostics(cx))),
            )
    }

    fn game_details(&self) -> (String, String) {
        if let Some(client) = self.target() {
            let state = match &client.process {
                Some(process) => format!("실행 중 · PID {}", process.pid),
                None => "설치됨 · 게임 대기 중".to_owned(),
            };
            return (
                state,
                format!("{}\n{}", client.build, client.executable.display()),
            );
        }
        match &self.discovery {
            None => (
                "찾는 중".into(),
                "게임 클라이언트를 확인하고 있어요.".into(),
            ),
            Some(Err(error)) => ("게임 대기 중".into(), format!("{error:#}")),
            Some(Ok(clients)) if clients.is_empty() => (
                "게임 대기 중".into(),
                "한국판 공식 런처에서 게임을 시작하거나 설치 폴더를 선택하세요.".into(),
            ),
            Some(Ok(clients)) => (
                format!("클라이언트 {}개 발견", clients.len()),
                "Dalamud를 연결할 게임을 선택하세요.".into(),
            ),
        }
    }

    fn process_choices(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .children(self.clients().iter().filter_map(|client| {
                let process = client.process?;
                Some(
                    Button::new(("game-process", process.pid as usize))
                        .label(format!("PID {}", process.pid))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.selected_process = Some(process);
                            cx.notify();
                        })),
                )
            }))
    }

    fn runtime_details(&self) -> (String, String) {
        match &self.bundle {
            None => ("배포판 확인 중".into(), String::new()),
            Some(Err(error)) => ("확인 필요".into(), format!("{error:#}")),
            Some(Ok(bundle)) => {
                let status = match self.target() {
                    Some(client) if client.build != bundle.build() => "게임 빌드가 달라요",
                    _ => "배포판 확인됨",
                };
                (
                    status.into(),
                    format!(
                        "Dalamud {} · 대상 빌드 {}",
                        bundle.version(),
                        bundle.build()
                    ),
                )
            }
        }
    }

    fn log_details(&self) -> (String, String) {
        match self.launch.phase() {
            Phase::Idle if !CAN_LOAD => ("Windows x64에서 실행 가능".into(), String::new()),
            Phase::Idle => ("실행 기록 없음".into(), String::new()),
            Phase::Starting { .. } => ("로더 실행 중".into(), String::new()),
            Phase::Failed { report, .. } => ("실행 실패".into(), format!("{report:#}")),
            Phase::Session {
                read_error: Some(error),
                ..
            } => ("로그 읽기 실패".into(), error.clone()),
            Phase::Session { session, .. } => match session.status() {
                SessionStatus::Initializing => ("초기화 확인 중".into(), String::new()),
                SessionStatus::Initialized => ("초기 서비스 준비됨".into(), String::new()),
                SessionStatus::GameExited => ("게임 프로세스 종료".into(), String::new()),
                SessionStatus::Unloaded => ("서비스 종료 기록".into(), String::new()),
                SessionStatus::Failed(error) => ("초기화 오류".into(), error.clone()),
            },
        }
    }
}

fn row(label: &'static str, (state, detail): (String, String)) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .py(px(15.))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(label))
        .child(
            div()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .child(state),
        )
        .when(!detail.is_empty(), |el| {
            el.child(
                div()
                    .text_size(px(13.))
                    .text_color(rgb(MUTED))
                    .child(detail),
            )
        })
}

impl Render for Launcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let game = self.game_details();
        let runtime = self.runtime_details();
        let logs = self.log_details();
        div()
            .id("launcher")
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(MAIN))
            .px(px(32.))
            .py(px(26.))
            .gap(px(20.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(30.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(rgb(MINT))
                            .child("PeiXIV"),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(rgb(MUTED))
                            .child("한국판 Dalamud 실행기"),
                    ),
            )
            .child(
                div()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(LINE))
                    .rounded(px(12.))
                    .px(px(20.))
                    .child(row("게임 클라이언트", game))
                    .child(row("Dalamud 배포판", runtime))
                    .child(row("최근 실행", logs)),
            )
            .when(self.clients().len() > 1, |el| {
                el.child(self.process_choices(cx))
            })
            .child(self.controls(cx))
            .when_some(self.diagnostic_export.message(), |el, message| {
                el.child(
                    div()
                        .text_size(px(13.))
                        .text_color(rgb(MUTED))
                        .child(message),
                )
            })
            .when(self.picker_failed, |el| {
                el.child(
                    div().text_size(px(13.)).text_color(rgb(AMBER)).child(
                        "폴더 선택기를 열 수 없어요. 게임을 실행하면 자동으로 다시 감지해요.",
                    ),
                )
            })
    }
}
