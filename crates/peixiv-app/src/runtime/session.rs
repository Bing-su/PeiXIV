use std::{
    fs::File,
    io::{self, BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub(crate) struct Session {
    logs: PathBuf,
    offset: u64,
    status: SessionStatus,
    initialization_observed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SessionStatus {
    Initializing,
    Initialized,
    GameExited,
    Unloaded,
    Failed(String),
}

impl SessionStatus {
    pub(crate) fn is_active(&self) -> bool {
        matches!(self, Self::Initializing | Self::Initialized)
    }
}

impl Session {
    #[cfg(any(test, all(windows, target_arch = "x86_64")))]
    pub(crate) fn new(logs: PathBuf) -> Self {
        Self {
            logs,
            offset: 0,
            status: SessionStatus::Initializing,
            initialization_observed: false,
        }
    }

    pub(crate) fn logs(&self) -> &Path {
        &self.logs
    }

    pub(crate) fn status(&self) -> &SessionStatus {
        &self.status
    }

    pub(crate) fn initialization_observed(&self) -> bool {
        self.initialization_observed
    }

    pub(crate) fn poll(&mut self, game_exited: bool) -> io::Result<()> {
        let result = self.read_log();
        if game_exited {
            if self.status.is_active() {
                self.status = SessionStatus::GameExited;
            }
            return Ok(());
        }
        result
    }

    fn read_log(&mut self) -> io::Result<()> {
        let file = match File::open(self.logs.join("dalamud.log")) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        if file.metadata()?.len() < self.offset {
            self.offset = 0;
        }
        let mut reader = BufReader::new(file);
        reader.seek(SeekFrom::Start(self.offset))?;
        let mut line = Vec::new();
        loop {
            line.clear();
            let bytes = reader.read_until(b'\n', &mut line)?;
            if !line.ends_with(b"\n") {
                // Leave an incomplete line for the next poll.
                break;
            }
            self.offset += bytes as u64;
            self.update(&String::from_utf8_lossy(&line));
        }
        Ok(())
    }

    fn update(&mut self, line: &str) {
        if matches!(self.status, SessionStatus::Failed(_)) {
            return;
        }
        if [
            "Service initialization failure",
            "Failed resolving blocking services",
            "Failed resolving services",
            "Unhandled exception on main thread.",
        ]
        .iter()
        .any(|marker| line.contains(marker))
        {
            self.status = SessionStatus::Failed(line.trim_end().to_owned());
        } else if line.contains("UNLOADING ALL SERVICES") || line.contains("Session has ended.") {
            self.status = SessionStatus::Unloaded;
        } else if self.status == SessionStatus::Initializing
            && line.contains("BLOCKINGSERVICES & TASKS INITIALIZED")
        {
            self.status = SessionStatus::Initialized;
            self.initialization_observed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, io::Write};

    use super::*;

    #[test]
    fn polls_complete_log_lines_and_preserves_initialization() {
        let logs = tempfile::tempdir().expect("create session logs");
        let path = logs.path().join("dalamud.log");
        let mut session = Session::new(logs.path().to_owned());
        session.poll(false).expect("poll missing log file");
        assert_eq!(session.status(), &SessionStatus::Initializing);

        fs::write(&path, "start\nBLOCKINGSERVICES & TASKS INITIAL").expect("write partial log");
        session.poll(false).expect("poll partial log");
        assert_eq!(session.status(), &SessionStatus::Initializing);
        let mut log = File::options()
            .append(true)
            .open(&path)
            .expect("open log for appending");
        writeln!(log, "IZED").expect("finish log line");
        session.poll(false).expect("poll completed line");
        assert_eq!(session.status(), &SessionStatus::Initialized);

        writeln!(log, "ordinary log entry").expect("append ordinary log line");
        session.poll(false).expect("poll ordinary log line");
        assert_eq!(session.status(), &SessionStatus::Initialized);

        drop(log);
        fs::write(&path, "Session has ended.\n").expect("replace log with a shorter one");
        session.poll(false).expect("poll truncated log");
        assert_eq!(session.status(), &SessionStatus::Unloaded);
        assert!(session.initialization_observed());
    }

    #[test]
    fn keeps_failure_when_the_game_exits() {
        let logs = tempfile::tempdir().expect("create session logs");
        fs::write(
            logs.path().join("dalamud.log"),
            "Unhandled exception on main thread.\nSession has ended.\n",
        )
        .expect("write failure and session end");
        let mut session = Session::new(logs.path().to_owned());
        session.poll(true).expect("poll failure log");
        assert_eq!(
            session.status(),
            &SessionStatus::Failed("Unhandled exception on main thread.".into())
        );
        assert!(!session.initialization_observed());
    }
}
