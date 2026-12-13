use super::*;
use crate::{
    client::{Client, Process},
    launcher::readiness::Readiness,
    runtime::{Bundle, dotnet::Compatibility, error::FailureKind},
};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Wait,
    Install { major: u64, minor: u64 },
    Recheck,
    Choose,
    Start(Process),
    Details,
    Location,
    Help,
}

struct Home {
    status: &'static str,
    title: &'static str,
    detail: String,
    action: Action,
    retry: Option<Process>,
}

impl Home {
    fn runtime_error() -> Self {
        Self::new(
            "확인 실패",
            ".NET 설치 상태를 확인할 수 없어요",
            "다시 확인하거나 진단에서 오류 내용을 확인해 주세요.",
            Action::Recheck,
        )
    }

    fn failure(kind: FailureKind) -> Self {
        use FailureKind::*;
        let (detail, action) = match kind {
            ProcessChanged => (
                "게임이 종료되거나 변경됐어요. 실행 대상을 다시 확인하세요.",
                Action::Details,
            ),
            GameVerification => (
                "게임 파일이 지원 대상과 일치하는지 설치 위치와 한국판 배포 버전을 확인하세요.",
                Action::Location,
            ),
            ProfileInUse => (
                "다른 창의 요청이 끝날 때까지 기다리거나 이 프로필을 사용 중인 게임을 종료하세요.",
                Action::Details,
            ),
            RuntimeCheck => return Self::runtime_error(),
            RuntimeMissing => (
                "로더에서 필요한 런타임을 찾지 못했어요. 설치 상태를 다시 확인해 주세요.",
                Action::Recheck,
            ),
            Storage => (
                "PeiXIV 폴더의 쓰기 권한과 세션 기록을 확인하세요.",
                Action::Details,
            ),
            Loader => (
                "최근 로그를 확인하세요. 로더 상태가 불분명하면 게임을 다시 시작하세요.",
                Action::Details,
            ),
            Initialization => (
                "게임을 완전히 종료한 뒤 다시 시작하세요. 진단에서 최근 로그를 확인할 수 있어요.",
                Action::Details,
            ),
            Unknown => ("진단에서 자세한 오류와 로그를 확인하세요.", Action::Details),
        };
        Self::new("실행 실패", "Dalamud를 실행하지 못했어요", detail, action)
    }

    fn new(
        status: &'static str,
        title: &'static str,
        detail: impl Into<String>,
        action: Action,
    ) -> Self {
        Self {
            status,
            title,
            detail: detail.into(),
            action,
            retry: None,
        }
    }

    fn from_readiness(readiness: Readiness<'_>) -> Home {
        use Readiness::*;
        match readiness {
            Starting(process) => Home::new(
                "실행 중",
                "로더를 실행하고 있어요",
                format!("PID {} · 잠시 기다려 주세요.", process.pid),
                Action::Wait,
            ),
            Unsupported => Home::new(
                "실행 환경",
                "Windows x64에서 실행할 수 있어요",
                "이 환경에서는 게임 설치 폴더와 진단 정보를 확인할 수 있어요.",
                Action::Location,
            ),
            RecoverSettings => Home::new(
                "설정 복구 필요",
                "게임 위치를 다시 지정해 주세요",
                "저장된 설정을 읽을 수 없어요. 게임 폴더를 선택하거나 자동 감지를 사용하세요.",
                Action::Location,
            ),
            Checking => Home::new(
                "준비 중",
                "실행 환경을 확인하고 있어요",
                "게임과 배포판, .NET 설치 상태를 확인하고 있어요.",
                Action::Wait,
            ),
            BundleUnavailable => Home::new(
                "배포판 확인 필요",
                "Dalamud 파일을 확인할 수 없어요",
                "PeiXIV 배포 파일 전체를 같은 폴더에 풀어 주세요.",
                Action::Details,
            ),
            Runtime(Compatibility::Unavailable, _) => Home::runtime_error(),
            Runtime(issue, bundle) => Self::install_prompt(issue, bundle),
            FolderInvalid => Home::new(
                "게임 감지 실패",
                "설치 위치를 확인해 주세요",
                "게임 폴더를 다시 선택하거나 자동 감지로 전환하세요.",
                Action::Location,
            ),
            Waiting { installed: true } => Home::new(
                "게임 대기",
                "설치 폴더를 확인했어요",
                "한국판 공식 런처에서 이 폴더의 게임을 시작하세요.",
                Action::Wait,
            ),
            Waiting { installed: false } => Home::new(
                "게임 대기",
                "게임을 기다리고 있어요",
                "한국판 공식 런처에서 게임을 시작하세요. 실행되면 자동으로 감지해요.",
                Action::Wait,
            ),
            SelectClient => Home::new(
                "여러 게임 감지",
                "어느 게임에 실행할까요?",
                "이 폴더에서는 한 번에 게임 하나만 사용할 수 있어요.",
                Action::Choose,
            ),
            BuildMismatch { actual, expected } => Home::new(
                "빌드 불일치",
                "게임 버전이 맞지 않아요",
                format!(
                    "현재 {actual} · 지원 {expected}\n현재 게임 빌드를 지원하는 PeiXIV 배포판이 필요해요."
                ),
                Action::Details,
            ),
            Ready(target) if let Some(kind) = target.previous_failure => Home {
                status: "최근 요청 실패",
                title: "이전 실행 요청이 실패했어요",
                retry: Some(target.process),
                ..Home::failure(kind)
            },
            Ready(target) => Home::new(
                "실행 준비",
                "게임을 찾았어요",
                "실행하면 게임 파일을 확인한 뒤 Dalamud 로더를 시작해요.",
                Action::Start(target.process),
            ),
            Completed => Home::new(
                "로더 완료",
                "로더 실행이 끝났어요",
                "게임 안에서 Dalamud 메뉴가 보이는지 확인해 주세요.",
                Action::Help,
            ),
            AlreadyLoaded => Home::new(
                "이미 로드됨",
                "Dalamud Boot가 이미 로드됐어요",
                "초기화에 실패했다면 게임을 완전히 종료한 뒤 다시 시작하세요.",
                Action::Details,
            ),
            RestartRequired => Home::failure(FailureKind::Initialization),
        }
    }

    fn install_prompt(issue: Compatibility, bundle: &Bundle) -> Home {
        let Some(version) = bundle.requirements.download_version() else {
            return Home::runtime_error();
        };
        Home::new(
            issue.label(),
            ".NET Desktop Runtime이 필요해요",
            format!(
                "Microsoft 페이지에서 .NET 데스크톱 런타임 {}.{}의 Windows x64 설치 관리자를 선택하세요. 설치 후 다시 확인해 주세요.",
                version.major, version.minor
            ),
            Action::Install {
                major: version.major,
                minor: version.minor,
            },
        )
    }
}

impl Launcher {
    pub(super) fn home_view(&self, cx: &Context<Self>) -> Div {
        let home = Home::from_readiness(self.readiness());
        let warning = matches!(
            home.action,
            Action::Install { .. } | Action::Details | Action::Recheck | Action::Location
        );
        let actions = self
            .actions(&home, cx)
            .when_some(home.retry, |el, process| {
                el.child(start_button(process, "해결 후 다시 실행", cx))
            });
        column()
            .flex_grow(1.)
            .gap(px(12.))
            .child(
                div()
                    .text_color(rgb(if warning { AMBER } else { MINT }))
                    .child(format!("●   {}", home.status)),
            )
            .child(heading(home.title))
            .child(hint(home.detail))
            .child(div().flex_grow(1.))
            .child(actions)
    }

    fn target_row(&self, home: &Home, cx: &Context<Self>) -> Div {
        let mut actions = column();
        if !self.launch.is_starting()
            && !matches!(home.action, Action::Install { .. })
            && let Some(process) = self.target().and_then(|c| c.process)
        {
            let change = Button::new("change")
                .ghost()
                .label("대상 변경")
                .on_click(cx.listener(|view, _, _, cx| {
                    view.selected_process = None;
                    cx.notify();
                }));
            actions = actions.child(
                bar()
                    .child(format!("한국판 FFXIV   ·   PID {}", process.pid))
                    .when(self.clients().len() > 1, |el| el.child(change)),
            );
        }
        actions
    }

    fn actions(&self, home: &Home, cx: &Context<Self>) -> Div {
        let actions = self.target_row(home, cx);
        match home.action {
            Action::Wait => actions.child(
                Button::new("wait")
                    .w_full()
                    .disabled(true)
                    .label(home.status),
            ),
            Action::Start(process) => {
                actions.child(start_button(process, "Dalamud 실행", cx).primary())
            }
            Action::Recheck => actions.child(recheck(cx, false).primary().w_full()),
            Action::Install { major, minor } => actions
                .child(
                    Button::new("download")
                        .w_full()
                        .primary()
                        .label("Microsoft 다운로드 페이지 열기 ↗")
                        .on_click(move |_, _, cx| {
                            cx.open_url(&format!(
                                "https://dotnet.microsoft.com/ko-kr/download/dotnet/{major}.{minor}"
                            ))
                        }),
                )
                .child(recheck(cx, false).label("설치 후 다시 확인")),
            Action::Choose => actions.children(
                self.clients()
                    .iter()
                    .filter_map(|client| game_choice(client, cx)),
            ),
            Action::Location => actions.child(
                Self::navigate("location", "게임 위치 확인", Page::Settings, cx)
                    .primary()
                    .w_full(),
            ),
            Action::Details | Action::Help => actions.child(
                Self::navigate(
                    "details",
                    if home.action == Action::Help {
                        "메뉴가 보이지 않아요"
                    } else {
                        "진단 보기"
                    },
                    Page::Diagnostics,
                    cx,
                )
                .w_full(),
            ),
        }
    }
}

fn game_choice(client: &Client, cx: &Context<Launcher>) -> Option<Div> {
    let process = client.process?;
    let button = Button::new(("game-process", process.pid as usize))
        .w_full()
        .label(format!("PID {}   ·   {}", process.pid, client.build))
        .on_click(cx.listener(move |view, _, _, cx| {
            view.selected_process = Some(process);
            cx.notify();
        }));
    Some(
        column()
            .gap(px(2.))
            .child(button)
            .child(hint(client.executable.display().to_string())),
    )
}

fn start_button(process: Process, label: &'static str, cx: &Context<Launcher>) -> Button {
    Button::new("start")
        .w_full()
        .label(label)
        .on_click(cx.listener(move |view, _, window, cx| view.start(process, window, cx)))
}

#[test]
fn only_runtime_absence_offers_installation() {
    use crate::runtime::dotnet::Dotnet;
    let mut launcher = Launcher::ready_fixture();
    for (observation, expected) in [
        (Dotnet::Checking, Action::Wait),
        (
            Dotnet::Unavailable {
                error: "access denied".into(),
            },
            Action::Recheck,
        ),
        (
            Dotnet::MissingHost,
            Action::Install {
                major: 10,
                minor: 0,
            },
        ),
        (
            Dotnet::parse("dotnet".into(), "Microsoft.NETCore.App 10.0.1"),
            Action::Install {
                major: 10,
                minor: 0,
            },
        ),
    ] {
        launcher.dotnet = observation;
        assert_eq!(Home::from_readiness(launcher.assess(true)).action, expected);
    }
}

#[test]
fn only_recoverable_failures_allow_retry() {
    let mut launcher = Launcher::ready_fixture();
    let process = launcher.target().unwrap().process.unwrap();
    for (kind, action, retry) in [
        (
            FailureKind::GameVerification,
            Action::Location,
            Some(process),
        ),
        (FailureKind::Initialization, Action::Details, None),
    ] {
        launcher.launch.begin(process);
        launcher
            .launch
            .finish(Err(miette::miette!("failed").wrap_err(kind)));
        let home = Home::from_readiness(launcher.assess(true));
        assert_eq!((home.action, home.retry), (action, retry));
    }
}
