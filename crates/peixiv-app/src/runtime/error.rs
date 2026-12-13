use serde::Serialize;
use std::fmt;

#[cfg(any(test, all(windows, target_arch = "x86_64")))]
pub(crate) fn with_release_failure(
    primary: miette::Report,
    release: miette::Report,
) -> miette::Report {
    // Keep the launch failure typed so cleanup cannot change the retry decision.
    primary.wrap_err(format!("프로필 점유 해제에도 실패했어요. {release:#}"))
}

// These typed contexts survive additional miette context without parsing messages.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    not(all(windows, target_arch = "x86_64")),
    expect(dead_code, reason = "launch failures originate on Windows x64")
)]
pub(crate) enum FailureKind {
    ProcessChanged,
    GameVerification,
    ProfileInUse,
    RuntimeMissing,
    RuntimeCheck,
    Storage,
    Loader,
    Initialization,
    Unknown,
}

impl fmt::Display for FailureKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ProcessChanged => "게임 프로세스 변경",
            Self::GameVerification => "게임 파일 검증 실패",
            Self::ProfileInUse => "게임 또는 프로필 사용 중",
            Self::RuntimeMissing => ".NET 런타임 필요",
            Self::RuntimeCheck => ".NET 확인 실패",
            Self::Storage => "설정 및 로그 폴더 오류",
            Self::Loader => "로더 실행 실패",
            Self::Initialization => "Dalamud 초기화 실패",
            Self::Unknown => "실행 실패",
        })
    }
}
