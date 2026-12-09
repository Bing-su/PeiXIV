use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use crate::{client::Process, runtime::Session};

#[derive(Default)]
pub(super) enum Phase {
    #[default]
    Idle,
    Starting {
        process: Process,
        logs: Arc<OnceLock<PathBuf>>,
    },
    Session {
        process: Process,
        session: Session,
        read_error: Option<String>,
    },
    Failed {
        process: Process,
        report: miette::Report,
        logs: Option<PathBuf>,
    },
}

#[derive(Default)]
pub(super) struct Launch {
    phase: Phase,
}

impl Launch {
    pub(super) fn phase(&self) -> &Phase {
        &self.phase
    }

    pub(super) fn can_start(&self) -> bool {
        !matches!(self.phase, Phase::Starting { .. })
    }

    pub(super) fn begin(&mut self, process: Process) -> Option<Arc<OnceLock<PathBuf>>> {
        if !self.can_start() {
            return None;
        }
        let logs = Arc::new(OnceLock::new());
        self.phase = Phase::Starting {
            process,
            logs: Arc::clone(&logs),
        };
        Some(logs)
    }

    pub(super) fn finish(&mut self, result: miette::Result<Session>) {
        let Phase::Starting { process, logs } = &self.phase else {
            return;
        };
        self.phase = match result {
            Ok(session) => Phase::Session {
                process: *process,
                session,
                read_error: None,
            },
            Err(report) => Phase::Failed {
                process: *process,
                report,
                logs: logs.get().cloned(),
            },
        };
    }

    pub(super) fn logs(&self) -> Option<&Path> {
        match &self.phase {
            Phase::Starting { logs, .. } => logs.get().map(PathBuf::as_path),
            Phase::Session { session, .. } => Some(session.logs()),
            Phase::Failed { logs, .. } => logs.as_deref(),
            Phase::Idle => None,
        }
    }

    pub(super) fn session_to_poll(&self) -> Option<(Process, Session)> {
        match &self.phase {
            Phase::Session {
                process, session, ..
            } if session.status().is_active() => Some((*process, session.clone())),
            _ => None,
        }
    }

    pub(super) fn update_session(&mut self, observed: Session, error: Option<String>) {
        if let Phase::Session {
            session,
            read_error,
            ..
        } = &mut self.phase
            && session.logs() == observed.logs()
        {
            *session = observed;
            *read_error = error;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_belong_to_the_latest_launch() {
        let mut launch = Launch::default();
        let first = Process::new(1, 10);
        assert!(launch.begin(first).is_some());
        assert!(launch.begin(Process::new(2, 15)).is_none());
        launch.finish(Ok(Session::new("first-session".into())));
        assert_eq!(launch.logs(), Some(Path::new("first-session")));
        assert!(launch.can_start());

        let restarted = Process::new(1, 20);
        assert!(launch.begin(restarted).is_some());
        launch.finish(Err(miette::miette!("could not start the loader")));
        assert!(launch.logs().is_none());
        assert!(launch.can_start());
    }

    #[test]
    fn only_polls_the_current_session_until_it_unloads() {
        let mut launch = Launch::default();
        let logs = tempfile::tempdir().expect("create session logs");
        let mut current = Session::new(logs.path().to_owned());
        let process = Process::new(1, 10);
        assert!(launch.begin(process).is_some());
        launch.finish(Ok(current.clone()));

        launch.update_session(
            Session::new("older-session".into()),
            Some("stale error".into()),
        );
        assert!(launch.session_to_poll().is_some());
        std::fs::write(logs.path().join("dalamud.log"), "Session has ended.\n")
            .expect("write session end");
        current.poll(false).expect("poll session end");
        launch.update_session(current, None);
        assert!(launch.session_to_poll().is_none());
        assert!(launch.can_start());
        assert_eq!(launch.logs(), Some(logs.path()));
    }

    #[test]
    fn a_session_without_a_log_allows_retry_and_observes_game_exit() {
        let mut launch = Launch::default();
        let logs = tempfile::tempdir().expect("create session logs");
        let process = Process::new(1, 10);
        assert!(launch.begin(process).is_some());
        launch.finish(Ok(Session::new(logs.path().to_owned())));

        let (watched, mut session) = launch.session_to_poll().expect("watch current game");
        assert_eq!(watched, process);
        session.poll(false).expect("poll missing log");
        assert_eq!(
            session.status(),
            &crate::runtime::SessionStatus::Initializing
        );
        assert!(launch.can_start());
        session.poll(true).expect("poll after game exits");
        launch.update_session(session, None);

        assert!(matches!(
            launch.phase(),
            Phase::Session { session, .. }
                if session.status() == &crate::runtime::SessionStatus::GameExited
        ));
        assert!(launch.session_to_poll().is_none());
        assert_eq!(launch.logs(), Some(logs.path()));
        assert!(launch.begin(process).is_some());
    }
}
