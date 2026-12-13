use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use crate::{
    client::Process,
    runtime::{LaunchOutcome, error::FailureKind},
};

pub(super) enum LaunchState {
    Starting,
    Started,
    AlreadyLoaded,
    Failed { kind: FailureKind, error: String },
}

pub(super) struct Attempt {
    pub target: Process,
    pub state: LaunchState,
    logs: Arc<OnceLock<PathBuf>>,
}

#[derive(Default)]
pub(super) struct Launch {
    // A rejected request for B must not erase A's restart requirement.
    restart_required: HashSet<Process>,
    pub last: Option<Attempt>,
    pub recent: Option<(Process, PathBuf)>,
}

pub(super) struct LogSource<'a> {
    pub process: Process,
    pub path: &'a Path,
    pub current: bool,
}

impl LogSource<'_> {
    pub fn run(&self) -> Option<&str> {
        self.path.parent()?.file_name()?.to_str()
    }
}

impl Launch {
    pub fn needs_restart(&self, process: Process) -> bool {
        self.restart_required.contains(&process)
    }

    pub fn state(&self) -> Option<&LaunchState> {
        self.last.as_ref().map(|attempt| &attempt.state)
    }

    pub fn is_starting(&self) -> bool {
        self.starting_process().is_some()
    }

    pub fn starting_process(&self) -> Option<Process> {
        let attempt = self.last.as_ref()?;
        matches!(attempt.state, LaunchState::Starting).then_some(attempt.target)
    }

    pub fn begin(&mut self, target: Process) -> Arc<OnceLock<PathBuf>> {
        let logs = Arc::new(OnceLock::new());
        if let Some(previous) = self.last.take()
            && let Some(path) = previous.logs.get()
        {
            self.recent = Some((previous.target, path.clone()));
        }
        self.last = Some(Attempt {
            target,
            state: LaunchState::Starting,
            logs: logs.clone(),
        });
        logs
    }

    pub fn state_for(&self, process: Process) -> Option<&LaunchState> {
        self.last
            .as_ref()
            .filter(|a| a.target == process)
            .map(|a| &a.state)
    }

    pub fn finish(&mut self, result: miette::Result<LaunchOutcome>) {
        let Some(Attempt {
            state: state @ LaunchState::Starting,
            target,
            ..
        }) = &mut self.last
        else {
            return;
        };
        *state = match result {
            Ok(LaunchOutcome::Started) => LaunchState::Started,
            Ok(LaunchOutcome::AlreadyLoaded { previous_logs }) => {
                if let Some(path) = previous_logs {
                    self.recent = Some((*target, path));
                }
                LaunchState::AlreadyLoaded
            }
            Err(error) => {
                let kind = error
                    .downcast_ref::<FailureKind>()
                    .copied()
                    .unwrap_or(FailureKind::Unknown);
                if kind == FailureKind::Initialization {
                    self.restart_required.insert(*target);
                }
                LaunchState::Failed {
                    kind,
                    error: format!("{error:#}"),
                }
            }
        };
    }

    pub fn logs(&self) -> Option<LogSource<'_>> {
        if let Some(attempt) = &self.last
            && let Some(path) = attempt.logs.get()
        {
            return Some(LogSource {
                process: attempt.target,
                path,
                current: true,
            });
        }
        self.recent.as_ref().map(|(process, path)| LogSource {
            process: *process,
            path,
            current: false,
        })
    }
}

#[test]
fn same_process_rejection_does_not_claim_old_logs() {
    let process = Process::new(1, 2);
    let mut launch = Launch::default();
    launch.begin(process).set("run-1/logs".into()).unwrap();
    launch.finish(Ok(LaunchOutcome::Started));
    assert!(launch.logs().unwrap().current);
    launch.begin(process);
    assert!(!launch.logs().unwrap().current);
    let error = miette::miette!("detail")
        .wrap_err(FailureKind::GameVerification)
        .wrap_err("context");
    launch.finish(Err(error));
    assert!(matches!(
        launch.state(),
        Some(LaunchState::Failed {
            kind: FailureKind::GameVerification,
            ..
        })
    ));
    assert!(!launch.logs().unwrap().current);
    assert_eq!(launch.logs().unwrap().run(), Some("run-1"));
}
