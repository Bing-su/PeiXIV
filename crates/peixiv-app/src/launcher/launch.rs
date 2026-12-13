use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use serde::Serialize;

use crate::runtime::LaunchOutcome;

#[derive(Default, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(super) enum LaunchState {
    #[default]
    Idle,
    Starting {
        pid: u32,
        #[serde(skip)]
        logs: Arc<OnceLock<PathBuf>>,
    },
    Started {
        pid: u32,
    },
    AlreadyLoaded {
        pid: u32,
    },
    Failed {
        pid: u32,
        error: String,
    },
}

#[derive(Default)]
pub(super) struct Launch {
    pub(super) state: LaunchState,
    pub(super) recent: Option<(u32, PathBuf)>,
}

impl Launch {
    pub(super) fn is_starting(&self) -> bool {
        matches!(self.state, LaunchState::Starting { .. })
    }

    pub(super) fn begin(&mut self, pid: u32) -> Arc<OnceLock<PathBuf>> {
        let logs = Arc::new(OnceLock::new());
        self.state = LaunchState::Starting {
            pid,
            logs: logs.clone(),
        };
        logs
    }

    pub(super) fn finish(&mut self, result: miette::Result<LaunchOutcome>) {
        let LaunchState::Starting { pid, ref logs } = self.state else {
            return;
        };
        if let Some(path) = logs.get() {
            self.recent = Some((pid, path.clone()));
        }
        self.state = match result {
            Ok(LaunchOutcome::Started) => LaunchState::Started { pid },
            Ok(LaunchOutcome::AlreadyLoaded) => LaunchState::AlreadyLoaded { pid },
            Err(error) => LaunchState::Failed {
                pid,
                error: format!("{error:#}"),
            },
        };
    }

    pub(super) fn logs(&self) -> Option<(u32, &Path)> {
        if let LaunchState::Starting { pid, logs } = &self.state
            && let Some(path) = logs.get()
        {
            return Some((*pid, path));
        }
        self.recent
            .as_ref()
            .map(|(pid, path)| (*pid, path.as_path()))
    }
}
