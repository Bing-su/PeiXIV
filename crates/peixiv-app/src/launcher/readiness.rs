use super::{Bundle, Client, Launcher, Process, launch::LaunchState};
use crate::runtime::{dotnet::Compatibility, error::FailureKind};

pub(super) struct LaunchTarget<'a> {
    pub client: &'a Client,
    pub bundle: &'a Bundle,
    pub process: Process,
    pub previous_failure: Option<FailureKind>,
}

pub(super) enum Readiness<'a> {
    Starting(Process),
    Unsupported,
    RecoverSettings,
    Checking,
    BundleUnavailable,
    Runtime(Compatibility, &'a Bundle),
    FolderInvalid,
    Waiting { installed: bool },
    SelectClient,
    BuildMismatch { actual: &'a str, expected: &'a str },
    Completed,
    AlreadyLoaded,
    RestartRequired,
    Ready(LaunchTarget<'a>),
}

impl Launcher {
    pub(super) fn readiness(&self) -> Readiness<'_> {
        self.assess(super::CAN_LOAD)
    }

    pub(super) fn assess(&self, supported: bool) -> Readiness<'_> {
        use Readiness::*;
        if let Some(process) = self.launch.starting_process() {
            return Starting(process);
        }
        if !supported {
            return Unsupported;
        }
        if self.settings.read_error.is_some() {
            return RecoverSettings;
        }
        let bundle = match &self.bundle {
            None => return Checking,
            Some(Err(_)) => return BundleUnavailable,
            Some(Ok(bundle)) => bundle,
        };
        match self.dotnet.compatibility(&bundle.requirements) {
            Compatibility::Checking => return Checking,
            Compatibility::Compatible | Compatibility::HostCheck => {}
            problem => return Runtime(problem, bundle),
        }
        match &self.discovery {
            None => return Checking,
            Some(Err(_)) => return FolderInvalid,
            Some(Ok(clients)) if clients.is_empty() => return Waiting { installed: false },
            _ => {}
        }
        let Some(client) = self.target() else {
            return SelectClient;
        };
        if client.build != bundle.build() {
            return BuildMismatch {
                actual: &client.build,
                expected: bundle.build(),
            };
        }
        let Some(process) = client.process else {
            return Waiting { installed: true };
        };
        if self.launch.needs_restart(process) {
            return RestartRequired;
        }
        let previous_failure = match self.launch.state_for(process) {
            Some(LaunchState::Started) => return Completed,
            Some(LaunchState::AlreadyLoaded) => return AlreadyLoaded,
            Some(LaunchState::Failed { kind, .. }) => Some(*kind),
            _ => None,
        };
        Ready(LaunchTarget {
            client,
            bundle,
            process,
            previous_failure,
        })
    }
}

#[cfg(test)]
fn game(process: Option<Process>) -> Client {
    Client {
        process,
        build: "current".into(),
        executable: "game".into(),
    }
}

#[cfg(test)]
impl Launcher {
    pub(super) fn ready_fixture() -> Self {
        Launcher {
            bundle: Some(Ok(Bundle::fixture())),
            dotnet: super::Dotnet::parse(
                "dotnet.exe".into(),
                "Microsoft.NETCore.App 10.0.1 [C:]\nMicrosoft.WindowsDesktop.App 10.0.2 [C:]",
            ),
            discovery: Some(Ok(vec![game(Some(Process::new(42, 1)))])),
            ..Launcher::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Readiness::*, *};
    use crate::runtime::{LaunchOutcome, dotnet::Dotnet};

    #[test]
    fn recheck_requires_both_frameworks_and_preserves_detected_versions() {
        let mut view = Launcher::ready_fixture();
        let installed = std::mem::take(&mut view.dotnet);
        assert!(matches!(view.assess(true), Checking));
        view.dotnet = Dotnet::Unavailable {
            error: "access denied".into(),
        };
        assert!(matches!(
            view.assess(true),
            Runtime(Compatibility::Unavailable, _)
        ));
        view.dotnet = Dotnet::MissingHost;
        assert!(matches!(
            view.assess(true),
            Runtime(Compatibility::MissingHost, _)
        ));
        view.dotnet = Dotnet::parse("dotnet".into(), "Microsoft.NETCore.App 10.0.1");
        assert!(matches!(
            view.assess(true),
            Runtime(Compatibility::MissingFramework, _)
        ));
        view.dotnet = installed;
        assert!(matches!(view.assess(true), Ready(_)));
        let summary: serde_json::Value = serde_json::from_str(&view.diagnostic_summary()).unwrap();
        assert_eq!(summary["dotnet"]["frameworks"][1]["version"], "10.0.2");
        assert_eq!(summary["dotnet"]["compatibility"], "compatible");
    }

    #[test]
    fn recovery_keeps_diagnostics_and_initialization_requires_a_new_process() {
        let mut view = Launcher::ready_fixture();
        let process = Process::new(42, 1);
        for kind in [FailureKind::ProfileInUse, FailureKind::Initialization] {
            view.launch.begin(process);
            view.launch
                .finish(Err(miette::miette!("detail").wrap_err(kind)));
            assert!(
                matches!(view.launch.state_for(process), Some(LaunchState::Failed {kind: actual,..}) if *actual == kind)
            );
            assert_eq!(
                matches!(view.assess(true), Ready(_)),
                kind == FailureKind::ProfileInUse
            );
            assert!(
                matches!(view.launch.state(),Some(LaunchState::Failed{error,..}) if error.contains("detail"))
            );
        }
        view.discovery = Some(Ok(vec![game(Some(Process::new(42, 2)))]));
        assert!(matches!(view.assess(true), Ready(_)));
    }

    #[test]
    fn cleanup_error_preserves_restart_and_both_diagnostics() {
        let mut view = Launcher::ready_fixture();
        let process = Process::new(42, 1);
        view.launch.begin(process);
        view.launch
            .finish(Err(crate::runtime::error::with_release_failure(
                miette::miette!("init failed").wrap_err(FailureKind::Initialization),
                miette::miette!("disk full").wrap_err(FailureKind::Storage),
            )));
        assert!(matches!(view.assess(true), RestartRequired));
        let report: serde_json::Value = serde_json::from_str(&view.diagnostic_summary()).unwrap();
        assert_eq!(report["failure_kind"], "initialization");
        let Some(LaunchState::Failed { error: message, .. }) = view.launch.state() else {
            panic!("missing launch failure");
        };
        assert!(message.contains("init failed") && message.contains("disk full"));
    }

    #[test]
    fn initialization_failure_survives_another_games_request() {
        let mut view = Launcher::ready_fixture();
        let a = Process::new(42, 1);
        let b = Process::new(43, 1);
        view.discovery = Some(Ok(vec![game(Some(a)), game(Some(b))]));
        for (target, kind) in [
            (a, FailureKind::Initialization),
            (b, FailureKind::ProfileInUse),
        ] {
            view.selected_process = Some(target);
            assert!(matches!(view.assess(true), Ready(_)));
            view.launch.begin(target);
            view.launch
                .finish(Err(miette::miette!("detail").wrap_err(kind)));
        }
        view.selected_process = Some(a);
        assert!(matches!(view.assess(true), RestartRequired));
        let report: serde_json::Value = serde_json::from_str(&view.diagnostic_summary()).unwrap();
        assert_eq!(report["last_launch"]["pid"], b.pid);
        assert_eq!(report["game"]["clients"][0]["restart_required"], true);
        assert_eq!(report["game"]["clients"][1]["restart_required"], false);
        view.discovery = Some(Ok(vec![game(Some(Process::new(a.pid, 2)))]));
        assert!(matches!(view.assess(true), Ready(_)));
    }

    #[test]
    fn broken_settings_block_selection_but_save_errors_do_not() {
        let mut view = Launcher::ready_fixture();
        view.settings.read_error = Some("broken".into());
        assert!(matches!(view.assess(false), Unsupported));
        assert!(matches!(view.assess(true), RecoverSettings));
        assert!(view.target().is_none());
        view.settings
            .update(
                Err(miette::miette!("read only")),
                super::super::Change::Folder(None),
            )
            .unwrap_err();
        assert!(view.settings.save_error().is_some());
        assert!(matches!(view.assess(true), Ready(_)));
    }

    #[test]
    fn launch_result_is_scoped_to_the_selected_process_lifetime() {
        let first = Process::new(42, 1);
        let second = Process::new(43, 1);
        let mut view = Launcher::ready_fixture();
        let mut old = game(Some(first));
        old.build = "older".into();
        view.discovery = Some(Ok(vec![old]));
        assert!(matches!(view.assess(true), BuildMismatch { .. }));
        view.discovery = Some(Ok(vec![game(Some(first)), game(Some(second))]));
        assert!(matches!(view.assess(true), SelectClient));
        view.selected_process = Some(first);
        assert!(matches!(view.assess(true),Ready(target) if target.process==first));
        view.launch.begin(first);
        assert!(matches!(view.assess(true),Starting(p) if p==first));
        view.launch.finish(Ok(LaunchOutcome::Started));
        assert!(matches!(view.assess(true), Completed));
        view.selected_process = Some(second);
        assert!(matches!(view.assess(true),Ready(target) if target.process==second));
        view.discovery = Some(Ok(vec![game(Some(Process::new(first.pid, 2)))]));
        assert!(matches!(view.assess(true), Ready(_)));
        view.discovery = Some(Ok(vec![game(None)]));
        assert!(matches!(view.assess(true), Waiting { installed: true }));
    }
}
