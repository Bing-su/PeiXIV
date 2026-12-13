use std::{
    fs,
    path::{Path, PathBuf},
};

use miette::{Result, bail};
use serde::{Deserialize, Serialize};
#[cfg(windows)]
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use crate::file_result;

#[cfg(windows)]
mod windows_process;

const GAME_EXE: &str = "ffxiv_dx11.exe";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash, Serialize)]
pub struct Process {
    pub pid: u32,
    // An earlier development build stored only second-resolution `started_at`.
    #[serde(default)]
    creation_time: u64,
}

#[cfg(any(windows, test))]
impl Process {
    pub(crate) fn new(pid: u32, creation_time: u64) -> Self {
        Self { pid, creation_time }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Client {
    pub executable: PathBuf,
    pub build: String,
    pub process: Option<Process>,
}

impl Client {
    fn from_folder(folder: &Path) -> Result<Self> {
        let game = if folder.join(GAME_EXE).is_file() {
            folder.to_owned()
        } else {
            folder.join("game")
        };
        let executable = game.join(GAME_EXE);
        if !executable.is_file() {
            bail!("게임 데이터 폴더에서 {GAME_EXE} 파일을 찾을 수 없어요.");
        }
        let version = game.join("ffxivgame.ver");
        let build = file_result(&version, fs::read_to_string(&version))?;
        Ok(Self {
            executable: file_result(&executable, executable.canonicalize())?,
            build: build.trim().to_owned(),
            process: None,
        })
    }

    #[cfg(any(test, all(windows, target_arch = "x86_64")))]
    pub(crate) fn verify_audited_build(&self, expected: &str) -> Result<()> {
        if self.build != expected {
            bail!(
                "검증 대상 게임 빌드는 {expected}이고, 감지된 빌드는 {}이에요.",
                self.build
            );
        }
        let bytes = file_result(&self.executable, fs::read(&self.executable))?;
        if crate::sha256(&bytes) != peixiv_client::ko::EXE_SHA256 {
            bail!("실행 파일이 검증된 한국판 클라이언트와 일치하지 않아요.");
        }
        Ok(())
    }
}

pub fn discover(selected: Option<&Path>, mut running: Vec<Client>) -> Result<Vec<Client>> {
    let selected = selected.map(Client::from_folder).transpose()?;
    if let Some(selected) = selected {
        running.retain(|item| item.executable == selected.executable);
        if running.is_empty() {
            running.push(selected);
        }
    }
    Ok(running)
}

#[cfg(windows)]
fn refresh_processes(targets: ProcessesToUpdate<'_>) -> Option<System> {
    let mut system = match System::new() {
        Ok(system) => system,
        Err(error) => {
            tracing::warn!(%error, "could not enumerate game processes");
            return None;
        }
    };
    system.refresh_processes_specifics(
        targets,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    Some(system)
}

#[cfg(windows)]
fn client_from_process(process: &sysinfo::Process) -> Option<Client> {
    let executable = process.exe()?;
    if !executable.file_name()?.eq_ignore_ascii_case(GAME_EXE) {
        return None;
    }
    let mut client = Client::from_folder(executable.parent()?).ok()?;
    client.process = Some(
        windows_process::identity(process.pid().as_u32())
            .ok()
            .flatten()?,
    );
    Some(client)
}

#[cfg(windows)]
pub(crate) fn running_clients(watched: Option<Process>) -> (Vec<Client>, bool) {
    let Some(system) = refresh_processes(ProcessesToUpdate::All) else {
        return (Vec::new(), false);
    };
    let game_exited = !system.processes().is_empty()
        && watched.is_some_and(|process| {
            windows_process::identity(process.pid).is_ok_and(|current| current != Some(process))
        });
    let mut clients: Vec<_> = system
        .processes()
        .values()
        .filter_map(client_from_process)
        .collect();
    clients.sort_by_key(|client| client.process.as_ref().map(|process| process.pid));
    (clients, game_exited)
}

#[cfg(not(windows))]
pub(crate) fn running_clients(_: Option<Process>) -> (Vec<Client>, bool) {
    (Vec::new(), false)
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub(crate) fn still_running(client: &Client) -> bool {
    let Some(process) = &client.process else {
        return false;
    };
    let pid = sysinfo::Pid::from_u32(process.pid);
    refresh_processes(ProcessesToUpdate::Some(&[pid]))
        .and_then(|system| system.process(pid).and_then(client_from_process))
        .as_ref()
        == Some(client)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_process_records_do_not_claim_an_exact_identity() {
        let process: Process = serde_json::from_str(r#"{"pid":42,"started_at":10}"#).unwrap();
        assert_eq!(process, Process::new(42, 0));
    }

    #[test]
    fn reports_the_version_file_and_its_read_error() {
        let directory = tempfile::tempdir().expect("create game fixture");
        fs::write(directory.path().join(GAME_EXE), []).expect("write test executable");

        let report = discover(Some(directory.path()), Vec::new())
            .expect_err("expected missing version file");
        assert!(format!("{report:#}").contains("ffxivgame.ver"));
        assert!(report.chain().count() > 1);
    }

    #[test]
    fn matching_build_with_a_different_executable_is_unverified() {
        let directory = tempfile::tempdir().expect("create game fixture");
        let game = directory.path().join("game");
        fs::create_dir(&game).expect("create game directory");
        fs::write(game.join(GAME_EXE), "different binary").expect("write test executable");
        fs::write(game.join("ffxivgame.ver"), peixiv_client::ko::GAME_BUILD)
            .expect("write game version");
        let clients = discover(Some(directory.path()), Vec::new())
            .expect("detect selected game installation");
        assert_eq!(clients.len(), 1);
        let client = clients.first().expect("selected game client");
        assert!(client.process.is_none());
        assert_eq!(client.build, peixiv_client::ko::GAME_BUILD);
        let error = client
            .verify_audited_build(peixiv_client::ko::GAME_BUILD)
            .expect_err("reject an unaudited executable");
        assert_eq!(
            error.to_string(),
            "실행 파일이 검증된 한국판 클라이언트와 일치하지 않아요."
        );
    }
}
