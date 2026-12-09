use std::{
    env,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use directories::UserDirs;
use gpui_kit::{AppContext, Context, TaskExt};
use miette::{IntoDiagnostic, Result};
use serde::Serialize;
use serde_json::{Value, json};

use super::{CAN_LOAD, Launcher, launch::Phase};
use crate::{file_result, runtime::SessionStatus};

const FILE_NAME: &str = "peixiv-diagnostics.json";
const LOG_TAIL_BYTES: u64 = 64 * 1024;
const SESSION_LOGS: [&str; 4] = [
    "loader-output.log",
    "dalamud.injector.log",
    "dalamud.boot.log",
    "dalamud.log",
];

#[derive(Default)]
pub(super) enum Export {
    #[default]
    Idle,
    Saving,
    Saved(PathBuf),
    Failed(String),
}

impl Export {
    pub(super) fn is_pending(&self) -> bool {
        matches!(self, Self::Saving)
    }

    pub(super) fn message(&self) -> Option<String> {
        match self {
            Self::Idle => None,
            Self::Saving => Some("진단을 내보내는 중".into()),
            Self::Saved(path) => Some(format!("진단 파일을 저장했어요. {}", path.display())),
            Self::Failed(error) => Some(format!("진단을 내보내지 못했어요. {error}")),
        }
    }

    async fn save(report: Report, path: PathBuf) -> Self {
        match report.save(&path) {
            Ok(()) => Self::Saved(path),
            Err(error) => Self::Failed(format!("{error:#}")),
        }
    }
}

impl Launcher {
    pub(super) fn export_diagnostics(&mut self, cx: &mut Context<Self>) {
        if self.diagnostic_export.is_pending() {
            return;
        }
        let directory = UserDirs::new()
            .map(|dirs| {
                dirs.document_dir()
                    .filter(|directory| directory.is_dir())
                    .unwrap_or_else(|| dirs.home_dir())
                    .to_owned()
            })
            .or_else(|| env::current_dir().ok())
            .unwrap_or_default();
        let destination = cx.prompt_for_new_path(&directory, Some(FILE_NAME));
        self.diagnostic_export = Export::Saving;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let export = match destination.await {
                Ok(Ok(Some(path))) => {
                    let report = this.update(cx, |view, _| view.diagnostic_report())?;
                    cx.background_spawn(Export::save(report, path)).await
                }
                Ok(Ok(None)) => Export::Idle,
                Ok(Err(error)) => Export::Failed(error.to_string()),
                Err(error) => Export::Failed(error.to_string()),
            };
            this.update(cx, |view, cx| {
                view.diagnostic_export = export;
                cx.notify();
            })
        })
        .detach_and_log_err(cx);
    }

    fn diagnostic_report(&self) -> Report {
        let (discovery_status, discovery_error) = match &self.discovery {
            None => ("scanning", None),
            Some(Err(error)) => ("failed", Some(format!("{error:#}"))),
            Some(Ok(clients)) if clients.is_empty() => ("not_detected", None),
            Some(Ok(_)) => ("detected", None),
        };
        let clients: Vec<_> = self
            .clients()
            .iter()
            .map(|client| {
                json!({
                    "executable": client.executable.to_string_lossy(),
                    "build": client.build,
                    "pid": client.process.map(|process| process.pid),
                })
            })
            .collect();
        let game = json!({
            "status": discovery_status,
            "error": discovery_error,
            "selected_folder": self.selected_dir.as_ref().map(|path| path.to_string_lossy()),
            "target_pid": self.target().and_then(|client| client.process).map(|process| process.pid),
            "clients": clients,
        });
        let dalamud = match &self.bundle {
            None => json!({ "status": "checking" }),
            Some(Err(error)) => json!({ "status": "unavailable", "error": format!("{error:#}") }),
            Some(Ok(bundle)) => json!({
                "status": "available",
                "version": bundle.version(),
                "korean_game_build": bundle.build(),
                "target_build_matches": self.target().map(|client| client.build == bundle.build()),
            }),
        };
        Report {
            app_version: env!("CARGO_PKG_VERSION"),
            captured_at_unix_seconds: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|elapsed| elapsed.as_secs()),
            os: env::consts::OS,
            arch: env::consts::ARCH,
            launch_supported: CAN_LOAD,
            game,
            dalamud,
            last_launch: launch_status(self.launch.phase()),
            logs_dir: self.launch.logs().map(Path::to_owned),
            logs: Vec::new(),
        }
    }
}

fn launch_status(phase: &Phase) -> Value {
    match phase {
        Phase::Idle => json!({ "status": "idle" }),
        Phase::Starting { process, .. } => json!({ "status": "starting", "pid": process.pid }),
        Phase::Failed {
            process, report, ..
        } => json!({
            "status": "loader_failed",
            "pid": process.pid,
            "error": format!("{report:#}"),
        }),
        Phase::Session {
            process,
            session,
            read_error,
        } => {
            let (status, error) = match session.status() {
                SessionStatus::Initializing => ("initializing", None),
                SessionStatus::Initialized => ("initialized", None),
                SessionStatus::GameExited => ("game_exited", None),
                SessionStatus::Unloaded => ("unloaded", None),
                SessionStatus::Failed(error) => ("initialization_failed", Some(error)),
            };
            json!({
                "status": status,
                "pid": process.pid,
                "initialization_observed": session.initialization_observed(),
                "error": error,
                "log_read_error": read_error,
            })
        }
    }
}

#[derive(Serialize)]
struct Report {
    app_version: &'static str,
    captured_at_unix_seconds: Option<u64>,
    os: &'static str,
    arch: &'static str,
    launch_supported: bool,
    game: Value,
    dalamud: Value,
    last_launch: Value,
    #[serde(skip)]
    logs_dir: Option<PathBuf>,
    logs: Vec<Value>,
}

impl Report {
    fn save(mut self, path: &Path) -> Result<()> {
        if let Some(directory) = &self.logs_dir {
            self.logs = SESSION_LOGS
                .into_iter()
                .map(|name| log_excerpt(directory, name))
                .collect();
        }
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut file = file_result(path, tempfile::NamedTempFile::new_in(parent))?;
        serde_json::to_writer_pretty(file.as_file_mut(), &self).into_diagnostic()?;
        file_result(path, file.persist(path).map_err(|error| error.error))?;
        Ok(())
    }
}

fn log_excerpt(directory: &Path, name: &str) -> Value {
    match read_log_tail(&directory.join(name)) {
        Ok((text, truncated)) => {
            json!({ "file": name, "status": "included", "truncated": truncated, "text": text })
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            json!({ "file": name, "status": "missing" })
        }
        Err(error) => json!({ "file": name, "status": "unreadable", "error": error.to_string() }),
    }
}

fn read_log_tail(path: &Path) -> io::Result<(String, bool)> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let offset = size.saturating_sub(LOG_TAIL_BYTES);
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    file.take(size - offset).read_to_end(&mut bytes)?;
    Ok((String::from_utf8_lossy(&bytes).into_owned(), offset != 0))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::{client::Process, runtime::Session};

    #[test]
    fn exports_loader_logs_while_starting_and_after_an_error() {
        let directory = tempfile::tempdir().expect("create export fixture");
        let logs = directory.path().join("logs");
        fs::create_dir(&logs).expect("create log directory");
        let mut launcher = Launcher::default();
        let launch_logs = launcher
            .launch
            .begin(Process::new(1, 10))
            .expect("begin launch");
        launch_logs
            .set(logs.clone())
            .expect("publish log directory");
        fs::write(logs.join("dalamud.injector.log"), "loader started\n")
            .expect("write injector log");

        let destination = directory.path().join(FILE_NAME);
        let starting = export(&launcher, &destination);
        assert_eq!(
            starting.pointer("/last_launch/status"),
            Some(&json!("starting"))
        );
        assert_eq!(
            starting.pointer("/logs/1/text"),
            Some(&json!("loader started\n"))
        );

        launcher
            .launch
            .finish(Err(miette::miette!("could not write loader output")));
        let failed = export(&launcher, &destination);
        assert_eq!(
            failed.pointer("/last_launch/status"),
            Some(&json!("loader_failed"))
        );
        assert_eq!(failed.get("logs"), starting.get("logs"));
    }

    #[test]
    fn exports_initialization_after_exit_with_bounded_latest_logs() {
        let directory = tempfile::tempdir().expect("create export fixture");
        let latest = directory.path().join("latest");
        fs::create_dir(&latest).expect("create log directory");
        let old = directory.path().join("old");
        fs::create_dir(&old).expect("create older log directory");
        fs::write(old.join("dalamud.log"), "older launch").expect("write old log");
        fs::write(latest.join("unrelated.log"), "not a session log").expect("write unrelated file");
        let ready_line = "BLOCKINGSERVICES & TASKS INITIALIZED";
        let mut log = format!("{ready_line}\n").into_bytes();
        log.resize(log.len() + LOG_TAIL_BYTES as usize, b'x');
        log.extend_from_slice(b"\nlatest launch\n");
        fs::write(latest.join("dalamud.log"), log).expect("write last managed log");

        let mut launcher = Launcher::default();
        assert!(launcher.launch.begin(Process::new(1, 10)).is_some());
        launcher.launch.finish(Ok(Session::new(old)));
        assert!(launcher.launch.begin(Process::new(2, 20)).is_some());
        let mut session = Session::new(latest);
        session.poll(true).expect("read log after game exit");
        launcher.launch.finish(Ok(session));
        let destination = directory.path().join(FILE_NAME);

        let report = export(&launcher, &destination);
        assert_eq!(report.pointer("/last_launch/pid"), Some(&json!(2)));
        assert_eq!(
            report.pointer("/last_launch/status"),
            Some(&json!("game_exited"))
        );
        assert_eq!(
            report.pointer("/last_launch/initialization_observed"),
            Some(&json!(true))
        );
        assert_eq!(report.pointer("/logs/0/status"), Some(&json!("missing")));
        let managed = report.pointer("/logs/3").expect("managed log excerpt");
        assert_eq!(managed.get("truncated"), Some(&json!(true)));
        let tail = managed
            .get("text")
            .and_then(Value::as_str)
            .expect("read excerpt");
        assert_eq!(tail.len(), LOG_TAIL_BYTES as usize);
        assert!(tail.ends_with("latest launch\n"));
        assert!(!tail.contains(ready_line));
        let json = report.to_string();
        assert!(!json.contains("older launch"));
        assert!(!json.contains("not a session log"));
    }

    fn export(launcher: &Launcher, destination: &Path) -> Value {
        launcher
            .diagnostic_report()
            .save(destination)
            .expect("save export");
        serde_json::from_slice(&fs::read(destination).expect("read saved JSON"))
            .expect("parse saved JSON")
    }
}
