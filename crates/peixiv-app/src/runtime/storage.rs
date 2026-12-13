use std::{
    fs::{self, File, TryLockError},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use miette::{IntoDiagnostic, Result, WrapErr, bail, miette};
use serde::{Deserialize, Serialize};

use super::{PLUGINS, error::FailureKind};
use crate::{client::Process, file_result};

pub(super) const CONFIG: &str = "dalamudConfig.json";
pub(super) const STORAGE_UNAVAILABLE: &str =
    "PeiXIV의 설정 및 로그 폴더를 준비할 수 없어요. 쓰기 가능한 폴더에 압축을 풀어 주세요.";

#[derive(Deserialize, Serialize)]
pub(super) struct ActiveSession {
    pub(super) process: Process,
    run: String,
    #[serde(default)]
    pub(super) released: bool,
}

impl ActiveSession {
    pub(super) fn ensure_available(
        &self,
        target: Process,
        is_running: impl FnOnce(Process) -> std::io::Result<bool>,
    ) -> Result<()> {
        if self.released {
            return Ok(());
        }
        // The original launcher may have exited while its loader was still starting.
        if self.process == target {
            return Err(miette!(
                "이전 로더 실행이 끝났는지 확인할 수 없어요. 잠시 후 다시 시도하거나 게임을 다시 실행해 주세요."
            ).wrap_err(FailureKind::ProfileInUse));
        }
        if is_running(self.process)
            .into_diagnostic()
            .wrap_err("이전에 연결한 게임의 실행 상태를 확인할 수 없어요.")?
        {
            return Err(miette!(
                "다른 게임이 이 폴더의 Dalamud 설정을 사용하고 있어요. 해당 게임을 종료한 뒤 다시 실행해 주세요."
            ).wrap_err(FailureKind::ProfileInUse));
        }
        Ok(())
    }
}

pub(super) struct Sessions {
    root: PathBuf,
}

pub(super) struct ProfileLock(File);

impl Drop for ProfileLock {
    fn drop(&mut self) {
        // A concurrently spawned child can briefly hold another copy of the file descriptor.
        if let Err(error) = self.0.unlock() {
            tracing::warn!(%error, "could not release profile lock before closing the file");
        }
    }
}

impl Sessions {
    pub(super) fn new(executable: &Path) -> Result<Self> {
        let root = executable
            .parent()
            .ok_or_else(|| miette!("PeiXIV 실행 파일의 폴더를 찾을 수 없어요."))?;
        Ok(Self {
            root: root.to_owned(),
        })
    }

    fn directory(&self) -> PathBuf {
        self.root.join("sessions")
    }

    fn active_path(&self) -> PathBuf {
        self.directory().join("active.json")
    }

    pub(super) fn lock(&self) -> Result<ProfileLock> {
        let sessions = self.directory();
        file_result(&sessions, fs::create_dir_all(&sessions))
            .wrap_err(STORAGE_UNAVAILABLE)
            .wrap_err(FailureKind::Storage)?;
        // Keep the same file for every lock, even when active.json is replaced.
        let path = sessions.join("launch.lock");
        let lock = file_result(
            &path,
            File::options()
                .write(true)
                .create(true)
                .truncate(false)
                .open(&path),
        )
        .wrap_err(STORAGE_UNAVAILABLE)
        .wrap_err(FailureKind::Storage)?;
        match lock.try_lock() {
            Ok(()) => Ok(ProfileLock(lock)),
            Err(TryLockError::WouldBlock) => Err(miette!(
                "다른 PeiXIV 창에서 이 폴더의 게임 연결을 준비하고 있어요."
            )
            .wrap_err(FailureKind::ProfileInUse)),
            Err(TryLockError::Error(error)) => {
                file_result(&path, Err(error)).wrap_err(FailureKind::Storage)
            }
        }
    }

    pub(super) fn active(&self) -> Result<Option<ActiveSession>> {
        let path = self.active_path();
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return file_result(&path, Err(error)),
        };
        let active: ActiveSession = serde_json::from_slice(&bytes)
            .into_diagnostic()
            .wrap_err_with(|| format!("게임 연결 기록을 읽을 수 없어요. {}", path.display()))?;
        if !active.run.strip_prefix("run-").is_some_and(|suffix| {
            !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
        }) {
            bail!(
                "이전 게임 연결 기록의 로그 폴더 이름이 올바르지 않아요. {}",
                path.display()
            );
        }
        Ok(Some(active))
    }

    pub(super) fn save(&self, active: &ActiveSession) -> Result<()> {
        let path = self.active_path();
        let file = file_result(&path, tempfile::NamedTempFile::new_in(self.directory()))?;
        serde_json::to_writer(file.as_file(), active)
            .into_diagnostic()
            .wrap_err_with(|| format!("게임 연결 기록을 저장할 수 없어요. {}", path.display()))?;
        file_result(&path, file.persist(&path).map_err(|error| error.error))?;
        Ok(())
    }

    pub(super) fn cancel_reservation(&self, previous: Option<&ActiveSession>) -> Result<()> {
        if let Some(previous) = previous {
            return self.save(previous);
        }
        let path = self.active_path();
        file_result(&path, fs::remove_file(&path))
    }

    pub(super) fn recent_logs(&self) -> Result<Option<(Process, PathBuf)>> {
        Ok(self
            .active()?
            .map(|active| (active.process, self.logs(&active))))
    }

    pub(super) fn logs(&self, active: &ActiveSession) -> PathBuf {
        self.directory().join(&active.run).join("logs")
    }

    pub(super) fn profile(&self) -> PathBuf {
        super::profile_path(&self.root)
    }

    // The caller holds launch.lock until the loader finishes. Publish the reservation
    // first so closing PeiXIV during startup cannot free a profile still in use.
    pub(super) fn reserve(&self, process: Process) -> Result<(ActiveSession, tempfile::TempDir)> {
        let plugins = self.profile().join(PLUGINS);
        file_result(&plugins, fs::create_dir_all(&plugins))?;
        let sessions = self.directory();
        let run = file_result(
            &sessions,
            tempfile::Builder::new()
                .prefix("run-")
                .tempdir_in(&sessions),
        )?;
        let name = run
            .path()
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| miette!("실행별 로그 폴더에 이름이 없어요."))?;
        let active = ActiveSession {
            process,
            run: name.to_owned(),
            released: false,
        };
        let logs = self.logs(&active);
        file_result(&logs, fs::create_dir(&logs))?;
        self.save(&active)?;
        Ok((active, run))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_is_exclusive_until_release_or_process_exit() {
        let owner = Process::new(1, 10);
        let other = Process::new(2, 11);
        let mut active = ActiveSession {
            process: owner,
            run: "run-a".into(),
            released: false,
        };
        active
            .ensure_available(owner, |_| panic!("same game"))
            .unwrap_err();
        active.ensure_available(other, |_| Ok(true)).unwrap_err();
        active
            .ensure_available(other, |_| Err(std::io::ErrorKind::PermissionDenied.into()))
            .unwrap_err();
        active
            .ensure_available(Process::new(1, 12), |expected| {
                assert_eq!(expected, owner);
                Ok(false)
            })
            .unwrap();
        active.released = true;
        active
            .ensure_available(owner, |_| panic!("released"))
            .unwrap();
        active
            .ensure_available(other, |_| panic!("reservation already released"))
            .unwrap();
    }

    #[test]
    fn cancelling_a_failed_spawn_restores_the_previous_log_reference() {
        let data = tempfile::tempdir().unwrap();
        let exe = data.path().join("peixiv.exe");
        let storage = Sessions::new(&exe).unwrap();
        let _lock = storage.lock().unwrap();
        let process = Process::new(1, 10);
        let (failed, run) = storage.reserve(process).unwrap();
        storage.cancel_reservation(None).unwrap();
        drop(run);
        assert!(!storage.logs(&failed).exists());
        assert!(storage.active().unwrap().is_none());

        let (mut previous, _previous_dir) = storage.reserve(process).unwrap();
        previous.released = true;
        storage.save(&previous).unwrap();
        let (_, run) = storage.reserve(process).unwrap();
        storage.cancel_reservation(Some(&previous)).unwrap();
        drop(run);
        let reopened = Sessions::new(&exe).unwrap();
        assert_eq!(
            reopened.recent_logs().unwrap(),
            Some((process, storage.logs(&previous)))
        );
        assert!(reopened.active().unwrap().unwrap().released);
    }

    #[test]
    fn portable_profile_keeps_user_settings_and_distinct_logs() {
        let data = tempfile::tempdir().unwrap();
        let storage = Sessions::new(&data.path().join("peixiv.exe")).unwrap();
        let lock = storage.lock().unwrap();
        assert!(storage.lock().is_err());
        let process = Process::new(1, 10);
        let (first, run) = storage.reserve(process).unwrap();
        let _first_dir = run.keep();
        let settings = storage.profile().join(CONFIG);
        let plugin = storage.profile().join(PLUGINS).join("example.dll");
        fs::write(&settings, b"custom settings").unwrap();
        fs::write(&plugin, b"plugin").unwrap();
        fs::write(storage.logs(&first).join("loader-output.log"), b"first").unwrap();
        drop(lock);
        let _lock = storage.lock().unwrap();
        let (mut next, _next_dir) = storage.reserve(process).unwrap();
        assert_ne!(storage.logs(&first), storage.logs(&next));
        next.released = true;
        storage.save(&next).unwrap();
        assert!(storage.active().unwrap().unwrap().released);
        assert_eq!(
            storage.recent_logs().unwrap(),
            Some((process, storage.logs(&next)))
        );
        assert_eq!(
            fs::read(storage.logs(&first).join("loader-output.log")).unwrap(),
            b"first"
        );
        assert_eq!(fs::read(&settings).unwrap(), b"custom settings");
        assert_eq!(fs::read(&plugin).unwrap(), b"plugin");
    }

    #[test]
    fn moving_the_folder_keeps_the_log_reference_relative() {
        let data = tempfile::tempdir().unwrap();
        let original = data.path().join("original");
        let moved = data.path().join("moved");
        let storage = Sessions::new(&original.join("peixiv.exe")).unwrap();
        let lock = storage.lock().unwrap();
        let (active, run) = storage.reserve(Process::new(42, 100)).unwrap();
        let _run_dir = run.keep();
        drop(lock);
        fs::rename(original, &moved).unwrap();
        let reopened = Sessions::new(&moved.join("peixiv.exe")).unwrap();
        let (_, logs) = reopened.recent_logs().unwrap().unwrap();
        assert_eq!(logs, moved.join("sessions").join(active.run).join("logs"));
        assert!(logs.is_dir());
    }

    #[test]
    fn rejects_invalid_log_paths() {
        let data = tempfile::tempdir().unwrap();
        let storage = Sessions::new(&data.path().join("peixiv.exe")).unwrap();
        let _lock = storage.lock().unwrap();
        assert!(storage.recent_logs().unwrap().is_none());
        let (mut active, _run) = storage.reserve(Process::new(1, 10)).unwrap();
        active.run = "run-foo/../../other".into();
        storage.save(&active).unwrap();
        storage.recent_logs().unwrap_err();
    }
}
