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

use super::{CAN_LOAD, LaunchState, Launcher};
use crate::{
    file_result,
    runtime::{
        dotnet::{Compatibility, Requirements},
        error::FailureKind,
    },
};

const FILE_NAME: &str = "peixiv-diagnostics.json";
const LOG_TAIL_BYTES: u64 = 64 * 1024;
const SESSION_LOGS: [&str; 4] = [
    "loader-output.log",
    "dalamud.injector.log",
    "dalamud.boot.log",
    "dalamud.log",
];

enum Destination {
    Clipboard,
    File,
}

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
                    let report =
                        this.update(cx, |view, _| view.diagnostic_report(Destination::File))?;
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

    pub(super) fn diagnostic_summary(&self) -> String {
        serde_json::to_string_pretty(&self.diagnostic_report(Destination::Clipboard))
            .unwrap_or_else(|error| error.to_string())
    }

    fn last_request(&self, destination: Destination) -> (Value, Option<FailureKind>) {
        let Some(attempt) = &self.launch.last else {
            return (json!({"status": "idle"}), None);
        };
        let pid = attempt.target.pid;
        let status = match &attempt.state {
            LaunchState::Starting => "starting",
            LaunchState::Started => "started",
            LaunchState::AlreadyLoaded => "already_loaded",
            LaunchState::Failed { kind, error } => {
                // Loader output can appear in the full error, even without attached logs.
                let message = match destination {
                    Destination::Clipboard => kind.to_string(),
                    Destination::File => error.clone(),
                };
                return (
                    json!({"status": "failed", "pid": pid, "error": message}),
                    Some(*kind),
                );
            }
        };
        (json!({"status": status, "pid": pid}), None)
    }

    fn game_report(&self) -> Value {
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
                    "restart_required": client.process.is_some_and(|p| self.launch.needs_restart(p)),
                })
            })
            .collect();
        json!({
            "status": discovery_status,
            "error": discovery_error,
            "selected_folder": self.settings.folder.as_deref().map(|path| path.to_string_lossy()),
            "target_pid": self.target().and_then(|client| client.process).map(|process| process.pid),
            "clients": clients,
        })
    }

    fn dalamud_report(&self) -> Value {
        match &self.bundle {
            None => json!({ "status": "checking" }),
            Some(Err(error)) => json!({ "status": "unavailable", "error": format!("{error:#}") }),
            Some(Ok(bundle)) => json!({
                "status": "available",
                "version": bundle.version(),
                "korean_game_build": bundle.build(),
                "target_build_matches": self.target().map(|client| client.build == bundle.build()),
            }),
        }
    }

    fn dotnet_report(&self) -> Value {
        #[derive(Serialize)]
        struct RuntimeReport<'a> {
            #[serde(flatten)]
            observation: &'a super::Dotnet,
            requirements: Option<&'a Requirements>,
            compatibility: Option<Compatibility>,
        }
        let requirements = self
            .bundle
            .as_ref()
            .and_then(|b| b.as_ref().ok())
            .map(|b| &b.requirements);
        json!(RuntimeReport {
            observation: &self.dotnet,
            requirements,
            compatibility: requirements.map(|r| self.dotnet.compatibility(r))
        })
    }

    fn diagnostic_report(&self, destination: Destination) -> Report {
        let (last_launch, failure_kind) = self.last_request(destination);
        let log_source = self.launch.logs();
        Report {
            app_version: env!("CARGO_PKG_VERSION"),
            captured_at_unix_seconds: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|elapsed| elapsed.as_secs()),
            os: env::consts::OS,
            arch: env::consts::ARCH,
            launch_supported: CAN_LOAD,
            game: self.game_report(),
            dalamud: self.dalamud_report(),
            dotnet: self.dotnet_report(),
            last_launch,
            failure_kind,
            settings_read_error: self.settings.read_error.clone(),
            settings_save_error: self.settings.save_error(),
            logs_from_last_request: log_source.as_ref().map(|s| s.current),
            logs_source: log_source
                .as_ref()
                .map(|s| json!({ "pid": s.process.pid, "run": s.run() })),
            logs_dir: log_source.map(|s| s.path.to_owned()),
            logs: Vec::new(),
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
    dotnet: Value,
    last_launch: Value,
    failure_kind: Option<FailureKind>,
    settings_read_error: Option<String>,
    settings_save_error: Option<String>,
    logs_from_last_request: Option<bool>,
    logs_source: Option<Value>,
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
    use crate::runtime::LaunchOutcome;

    #[test]
    fn clipboard_uses_the_failure_label_and_only_export_includes_raw_output() {
        let mut launcher = Launcher::default();
        launcher.launch.begin(crate::client::Process::new(2, 11));
        let raw = "Dalamud.Boot::Initialize returned 1 (private detail)";
        launcher.launch.finish(Err(
            miette::miette!("{raw}").wrap_err(FailureKind::Initialization)
        ));
        let summary = launcher.diagnostic_summary();
        assert!(!summary.contains("private detail"));
        let copy: Value = serde_json::from_str(&summary).unwrap();
        assert_eq!(
            copy["last_launch"]["error"],
            FailureKind::Initialization.to_string()
        );
        let directory = tempfile::tempdir().unwrap();
        let report = export(&launcher, directory.path());
        assert!(
            report["last_launch"]["error"]
                .as_str()
                .unwrap()
                .contains(raw)
        );
    }

    #[test]
    fn already_loaded_and_early_failures_preserve_previous_logs() {
        let directory = tempfile::tempdir().unwrap();
        let logs = directory.path().join("run-first/logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(logs.join("dalamud.log"), "previous log").unwrap();
        let mut launcher = Launcher::default();
        launcher
            .launch
            .begin(crate::client::Process::new(1, 10))
            .set(logs)
            .unwrap();
        launcher.launch.finish(Ok(LaunchOutcome::Started));
        assert_eq!(
            export(&launcher, directory.path())["last_launch"]["status"],
            "started"
        );
        launcher.launch.begin(crate::client::Process::new(1, 10));
        launcher.launch.finish(Ok(LaunchOutcome::AlreadyLoaded {
            previous_logs: None,
        }));
        let report = export(&launcher, directory.path());
        assert_eq!(
            report["last_launch"],
            json!({"status":"already_loaded","pid":1})
        );
        assert_eq!(report["logs"][3]["text"], "previous log");
        assert_eq!(report["logs_from_last_request"], false);
        launcher.launch.begin(crate::client::Process::new(2, 11));
        launcher
            .launch
            .finish(Err(miette::miette!("profile in use")));
        let report = export(&launcher, directory.path());
        assert_eq!(
            report["last_launch"],
            json!({"status":"failed","pid":2,"error":"profile in use"})
        );
        assert_eq!(report["logs_source"], json!({"pid":1,"run":"run-first"}));
    }

    #[test]
    fn current_logs_are_available_during_startup_and_after_failure() {
        let directory = tempfile::tempdir().unwrap();
        let logs = directory.path().join("run-new/logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(
            logs.join("dalamud.log"),
            "x".repeat(LOG_TAIL_BYTES as usize) + "end",
        )
        .unwrap();
        let mut launcher = Launcher::default();
        assert_eq!(
            export(&launcher, directory.path())["last_launch"]["status"],
            "idle"
        );
        launcher
            .launch
            .begin(crate::client::Process::new(2, 11))
            .set(logs)
            .unwrap();
        assert!(launcher.launch.is_starting());
        let report = export(&launcher, directory.path());
        assert_eq!(report["last_launch"], json!({"status":"starting","pid":2}));
        assert_eq!(report["logs_source"]["run"], "run-new");
        assert_eq!(report["logs_from_last_request"], true);
        launcher.launch.finish(Err(miette::miette!("failed")));
        assert!(!launcher.launch.is_starting());
        let report = export(&launcher, directory.path());
        assert_eq!(report["logs"][0]["status"], "missing");
        let tail = &report["logs"][3];
        assert_eq!(tail["truncated"], true);
        assert_eq!(
            tail["text"].as_str().unwrap().len(),
            LOG_TAIL_BYTES as usize
        );
        assert!(tail["text"].as_str().unwrap().ends_with("end"));
    }

    fn export(launcher: &Launcher, directory: &Path) -> Value {
        let destination = directory.join(FILE_NAME);
        launcher
            .diagnostic_report(Destination::File)
            .save(&destination)
            .unwrap();
        serde_json::from_slice(&fs::read(destination).unwrap()).unwrap()
    }
}
