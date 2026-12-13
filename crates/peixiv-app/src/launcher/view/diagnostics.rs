use super::*;
use crate::launcher::{CAN_LOAD, Dotnet, launch::LaunchState};
use gpui_kit::ClipboardItem;
use std::time::Duration;

impl Launcher {
    fn copy_diagnostics(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.diagnostic_summary()));
        self.copy_feedback = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let Some(view) = this.upgrade() else { return };
            view.update(cx, |view, cx| {
                view.copy_feedback = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn game_diagnostics(&self) -> Div {
        let mut content = column().child(heading("진단"));
        let clients = match &self.discovery {
            None => return content.child(row("게임", "감지 중")),
            Some(Err(e)) => return content.child(row("게임 감지 실패", format!("{e:#}"))),
            Some(Ok(clients)) if clients.is_empty() => {
                return content.child(row("게임", "실행 대기 중"));
            }
            Some(Ok(clients)) => clients,
        };
        for client in clients {
            let state = match client.process {
                None => "설치됨".to_string(),
                Some(p) if self.launch.needs_restart(p) => {
                    format!("PID {} · 재시작 필요", p.pid)
                }
                Some(p) => format!("PID {}", p.pid),
            };
            content = content
                .child(row("게임", format!("{state} · {}", client.build)))
                .child(hint(client.executable.display().to_string()));
        }
        content
    }

    pub(super) fn diagnostics_view(&self, cx: &Context<Self>) -> Div {
        let content = self.game_diagnostics();
        let mut content = match &self.bundle {
            Some(Ok(bundle)) => content
                .child(row("Dalamud", bundle.version().to_owned()))
                .child(row("지원 빌드", bundle.build().to_owned()))
                .when_some(self.target(), |el, c| {
                    el.child(row(
                        "빌드 비교",
                        if c.build == bundle.build() {
                            "일치"
                        } else {
                            "불일치"
                        },
                    ))
                }),
            Some(Err(error)) => content.child(row("배포판 오류", format!("{error:#}"))),
            None => content.child(row("배포판", "확인 중")),
        };
        let request = self.launch.last.as_ref().map_or_else(
            || "없음".to_owned(),
            |attempt| {
                let pid = attempt.target.pid;
                match &attempt.state {
                    LaunchState::Starting => format!("실행 중 · PID {pid}"),
                    LaunchState::Started => format!("로더 완료 · PID {pid}"),
                    LaunchState::AlreadyLoaded => format!("이미 로드됨 · PID {pid}"),
                    LaunchState::Failed { error, .. } => format!("실행 실패 · PID {pid}\n{error}"),
                }
            },
        );
        if let Some(Ok(bundle)) = &self.bundle {
            content = content
                .child(row(".NET 요구 버전", bundle.requirements.description()))
                .child(row(
                    ".NET 호환성",
                    self.dotnet.compatibility(&bundle.requirements).label(),
                ));
        }
        let help =
            "메뉴가 나타나지 않으면 로그를 확인하세요. 초기화에 실패했다면 게임을 다시 시작하세요.";
        content = content
            .when_some(self.settings.read_error.as_deref(), |el, msg| {
                el.child(row("설정 읽기 실패", msg))
            })
            .when_some(self.settings.save_error(), |el, msg| {
                el.child(row("설정 저장 실패", msg))
            })
            .child(row(".NET 설치 정보 (x64)", self.dotnet.description()))
            .when(CAN_LOAD, |el| {
                el.child(recheck(
                    cx,
                    matches!(self.dotnet, Dotnet::Checking) || self.launch.is_starting(),
                ))
            })
            .child(row("이번 창의 최근 요청", request))
            .when(
                matches!(self.launch.state(), Some(LaunchState::Started)),
                |el| el.child(hint(help)),
            );
        if let Some(source) = self.launch.logs() {
            content = content
                .child(row(
                    "최근 로그",
                    format!(
                        "{} · PID {} · {}",
                        if source.current {
                            "이번 요청"
                        } else {
                            "이전 세션"
                        },
                        source.process.pid,
                        source.run().unwrap_or("기록 없음")
                    ),
                ))
                .child(open_folder(
                    "logs",
                    "최근 로그 열기",
                    source.path.to_owned(),
                ));
        } else {
            content = content.child(row("최근 로그", "없음"));
        }
        content
    }

    pub(super) fn diagnostic_actions(&self, cx: &Context<Self>) -> Div {
        column()
            .gap(px(5.))
            .child(hint(
                "내보낸 파일에는 게임 경로와 최근 로그 일부가 포함돼요.",
            ))
            .child(
                bar()
                    .child(
                        Button::new("copy")
                            .label(if self.copy_feedback.is_some() {
                                "복사했어요"
                            } else {
                                "진단 정보 복사"
                            })
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.copy_diagnostics(cx);
                            })),
                    )
                    .child(
                        Button::new("export")
                            .primary()
                            .label("진단 내보내기…")
                            .disabled(self.diagnostic_export.is_pending())
                            .on_click(cx.listener(|view, _, _, cx| view.export_diagnostics(cx))),
                    ),
            )
            .when_some(self.diagnostic_export.message(), |el, msg| {
                el.child(hint(msg))
            })
    }
}
