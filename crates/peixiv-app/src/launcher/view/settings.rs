use super::*;
use crate::launcher::settings::{Change, directory};

impl Launcher {
    fn settings_header(&self, cx: &Context<Self>) -> Div {
        let content = column().child(
            bar()
                .child(heading("게임 위치 및 설정").text_color(rgb(MAIN)))
                .when(self.settings.busy(), |el| el.child("저장 중…")),
        );
        let Some(error) = self.settings.save_error() else {
            return content.child(hint(if self.settings.read_error.is_some() {
                "설정을 읽지 못했어요. 게임 위치를 다시 선택하면 기존 파일을 .bak으로 보관한 뒤 새 설정을 저장해요."
            } else {
                "폴더를 지정하면 해당 위치에서 실행한 게임만 찾아요. 게임이 꺼져 있어도 설치 버전을 확인할 수 있어요."
            }));
        };
        let retry = Button::new("retry-save")
            .primary()
            .label("다시 저장")
            .on_click(cx.listener(|view, _, _, cx| {
                view.settings.retry();
                view.flush_settings(cx);
            }));
        let discard = Button::new("discard-and-close")
            .ghost()
            .label("저장하지 않고 종료")
            .disabled(!self.settings.can_discard())
            .on_click(cx.listener(|view, _, window, _| {
                if view.settings.can_discard() {
                    window.remove_window();
                }
            }));
        content
            .child(
                hint(format!("다음 변경사항을 저장하지 못했어요.\n{error}")).text_color(rgb(AMBER)),
            )
            .child(bar().child(retry).child(discard))
    }

    fn folder_controls(&self, cx: &Context<Self>) -> Div {
        let disabled = !self.settings.can_choose_folder();
        let choose = Button::new("choose")
            .disabled(disabled)
            .label("게임 폴더 선택")
            .on_click(cx.listener(|view, _, _, cx| view.choose_folder(cx)));
        let controls = bar().child(choose);
        if self.settings.folder.is_none() && self.settings.read_error.is_none() {
            return controls;
        }
        controls.child(
            Button::new("automatic")
                .disabled(disabled)
                .ghost()
                .label("자동 감지로 전환")
                .on_click(cx.listener(|view, _, _, cx| view.set_folder(None, cx))),
        )
    }

    fn minimize_toggle(&self, cx: &Context<Self>) -> Div {
        let toggle = Button::new("minimize")
            .disabled(!self.settings.can_toggle_minimize())
            .label(if self.settings.minimize {
                "켜짐"
            } else {
                "꺼짐"
            })
            .on_click(cx.listener(|view, _, _, cx| {
                view.update_settings(Change::Minimize(!view.settings.minimize), cx);
            }));
        bar().child("로더 실행 완료 후 최소화").child(toggle)
    }

    pub(super) fn settings_view(&self, cx: &Context<Self>) -> Div {
        let folder = match &self.settings.folder {
            Some(path) => path.display().to_string(),
            None if self.settings.read_error.is_some() => "선택 필요".into(),
            None => "자동 감지".into(),
        };
        let mut content = self
            .settings_header(cx)
            .child(row("게임 위치", folder))
            .when_some(self.target(), |el, client| {
                el.child(row("게임 빌드", client.build.clone()))
            })
            .when_some(
                self.discovery.as_ref().and_then(|r| r.as_ref().err()),
                |el, error| el.child(hint(format!("{error:#}"))),
            )
            .child(self.folder_controls(cx))
            .child(self.minimize_toggle(cx));
        if let Ok(dir) = directory() {
            let profile = crate::runtime::profile_path(&dir);
            content = content
                .child(
                    bar()
                        .child(open_folder("profile", "설정 폴더 열기", profile.clone()))
                        .child(open_folder(
                            "plugins",
                            "플러그인 폴더 열기",
                            profile.join(crate::runtime::PLUGINS),
                        )),
                )
                .when(!profile.is_dir(), |el| {
                    el.child(hint("Dalamud 폴더는 처음 실행할 때 만들어져요."))
                });
        }
        content.when(self.picker_failed, |el| {
            el.child(hint("폴더 선택기를 열 수 없어요."))
        })
    }
}
