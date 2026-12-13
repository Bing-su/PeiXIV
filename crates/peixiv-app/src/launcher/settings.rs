use miette::{IntoDiagnostic, Result};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const FILE: &str = "peixiv-settings.json";
const LOCK_FILE: &str = "peixiv-settings.lock";

#[derive(Default, Debug, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Settings {
    pub folder: Option<PathBuf>,
    pub minimize: bool,
    #[serde(skip)]
    pub read_error: Option<String>,
    #[serde(skip)]
    recovering: bool,
    #[serde(skip)]
    folder_save: SaveState,
    #[serde(skip)]
    minimize_save: SaveState,
}

#[derive(Default, Debug)]
enum SaveState {
    #[default]
    Idle,
    Queued,
    Saving,
    Failed(String),
}

impl SaveState {
    fn busy(&self) -> bool {
        matches!(self, Self::Queued | Self::Saving)
    }
}

pub(super) struct Save {
    changes: Vec<Change>,
    recovering: bool,
}

pub(super) enum Change {
    Folder(Option<PathBuf>),
    Minimize(bool),
}

impl Change {
    fn status<'a>(&self, settings: &'a mut Settings) -> &'a mut SaveState {
        match self {
            Self::Folder(_) => &mut settings.folder_save,
            Self::Minimize(_) => &mut settings.minimize_save,
        }
    }

    fn apply(&self, settings: &mut Settings) {
        match self {
            Self::Folder(folder) => settings.folder.clone_from(folder),
            Self::Minimize(value) => settings.minimize = *value,
        }
    }
}

pub(super) fn directory() -> Result<PathBuf> {
    let mut path = env::current_exe().into_diagnostic()?;
    path.pop();
    Ok(path)
}

fn contents(dir: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(dir.join(FILE)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).into_diagnostic(),
    }
}

impl Settings {
    pub fn read(dir: Result<PathBuf>) -> Self {
        match dir.and_then(|dir| contents(&dir)).and_then(|bytes| {
            bytes
                .map(|b| serde_json::from_slice(&b).into_diagnostic())
                .transpose()
        }) {
            Ok(settings) => settings.unwrap_or_default(),
            Err(error) => Self {
                read_error: Some(format!("설정을 읽을 수 없어요. {error:#}")),
                ..Self::default()
            },
        }
    }

    pub fn can_choose_folder(&self) -> bool {
        !self.folder_save.busy()
    }

    pub fn can_toggle_minimize(&self) -> bool {
        self.read_error.is_none() && !self.minimize_save.busy()
    }

    pub fn can_discard(&self) -> bool {
        !self.busy() && self.has_save_error()
    }

    pub fn queue(&mut self, change: Change) {
        let allowed = match change {
            Change::Folder(_) => self.can_choose_folder(),
            Change::Minimize(_) => self.can_toggle_minimize(),
        };
        if !allowed {
            return;
        }
        self.recovering |= self.read_error.take().is_some();
        change.apply(self);
        *change.status(self) = SaveState::Queued;
    }

    pub fn retry(&mut self) {
        for status in [&mut self.folder_save, &mut self.minimize_save] {
            if matches!(status, SaveState::Failed(_)) {
                *status = SaveState::Queued;
            }
        }
    }

    pub fn busy(&self) -> bool {
        self.folder_save.busy() || self.minimize_save.busy()
    }

    // Recovery and any retried edits must share the same read and atomic replacement.
    pub fn take_save(&mut self) -> Option<Save> {
        if matches!(self.folder_save, SaveState::Saving)
            || matches!(self.minimize_save, SaveState::Saving)
        {
            return None;
        }
        let mut changes = Vec::new();
        let folder = matches!(self.folder_save, SaveState::Queued);
        if folder {
            changes.push(Change::Folder(self.folder.clone()));
        }
        if matches!(self.minimize_save, SaveState::Queued) {
            changes.push(Change::Minimize(self.minimize));
        }
        if changes.is_empty() {
            return None;
        }
        for change in &changes {
            *change.status(self) = SaveState::Saving;
        }
        Some(Save {
            changes,
            recovering: folder && self.recovering,
        })
    }

    pub fn finish(&mut self, save: Save, result: &Result<()>) {
        if save.recovering && result.is_ok() {
            self.recovering = false;
        }
        for change in save.changes {
            *change.status(self) = match result {
                Ok(()) => SaveState::Idle,
                Err(error) => SaveState::Failed(format!("{error:#}")),
            };
        }
    }

    fn failures(&self) -> impl Iterator<Item = (&'static str, &str)> {
        [
            ("게임 위치", &self.folder_save),
            ("최소화", &self.minimize_save),
        ]
        .into_iter()
        .filter_map(|(field, state)| match state {
            SaveState::Failed(error) => Some((field, error.as_str())),
            _ => None,
        })
    }

    pub fn has_save_error(&self) -> bool {
        self.failures().next().is_some()
    }

    pub fn save_error(&self) -> Option<String> {
        let messages = self
            .failures()
            .map(|(field, error)| format!("{field} · {error}"))
            .collect::<Vec<_>>();
        (!messages.is_empty()).then(|| messages.join("\n"))
    }

    #[cfg(test)]
    pub fn update(&mut self, dir: Result<PathBuf>, change: Change) -> Result<()> {
        self.queue(change);
        self.flush(dir)
    }

    #[cfg(test)]
    pub(super) fn flush(&mut self, dir: Result<PathBuf>) -> Result<()> {
        let Some(save) = self.take_save() else {
            return Ok(());
        };
        let result = save.persist(dir);
        self.finish(save, &result);
        result
    }
}

fn lock_settings(dir: &Path) -> Result<fs::File> {
    // Lock a stable sibling: persisting a temporary file replaces the JSON itself.
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))
        .into_diagnostic()?;
    let start = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(fs::TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(1) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(fs::TryLockError::WouldBlock) => {
                miette::bail!("다른 창이 설정 파일을 사용 중이에요.");
            }
            Err(fs::TryLockError::Error(error)) => return Err(error).into_diagnostic(),
        }
    }
}

fn backup_settings(dir: &Path, bytes: &[u8]) -> Result<()> {
    let mut backup = tempfile::Builder::new()
        .prefix("peixiv-settings-")
        .suffix(".bak")
        .tempfile_in(dir)
        .into_diagnostic()?;
    backup.write_all(bytes).into_diagnostic()?;
    backup.keep().into_diagnostic()?;
    Ok(())
}

impl Save {
    fn load_latest(&self, dir: &Path) -> Result<Settings> {
        let Some(bytes) = contents(dir)? else {
            return Ok(Settings::default());
        };
        let parsed = serde_json::from_slice(&bytes);
        let choosing_folder = self.changes.iter().any(|c| matches!(c, Change::Folder(_)));
        if self.recovering || (choosing_folder && parsed.is_err()) {
            backup_settings(dir, &bytes)?;
            return Ok(parsed.unwrap_or_default());
        }
        parsed.into_diagnostic()
    }

    pub fn persist(&self, dir: Result<PathBuf>) -> Result<()> {
        let dir = dir?;
        let _lock = lock_settings(&dir)?;
        let mut latest = self.load_latest(&dir)?;
        for change in &self.changes {
            change.apply(&mut latest);
        }
        let mut file = tempfile::NamedTempFile::new_in(&dir).into_diagnostic()?;
        serde_json::to_writer_pretty(file.as_file_mut(), &latest).into_diagnostic()?;
        file.persist(dir.join(FILE)).into_diagnostic()?;
        Ok(())
    }
}

#[test]
fn remembers_folder_and_returns_to_automatic_detection() {
    let dir = tempfile::tempdir().unwrap();
    let path = || Ok(dir.path().to_owned());
    let mut state = Settings::read(path());
    assert!(!dir.path().join(FILE).exists());
    assert!(state.read_error.is_none());
    state
        .update(path(), Change::Folder(Some("게임".into())))
        .unwrap();
    state.update(path(), Change::Minimize(true)).unwrap();
    assert_eq!(Settings::read(path()).folder, state.folder);
    state.update(path(), Change::Folder(None)).unwrap();
    let saved = Settings::read(path());
    assert!(saved.folder.is_none() && saved.minimize);
}

#[test]
fn stale_window_cannot_undo_another_windows_folder_choice() {
    let dir = tempfile::tempdir().unwrap();
    let path = || Ok(dir.path().to_owned());
    let mut a = Settings::read(path());
    let mut b = Settings::read(path());
    a.update(path(), Change::Folder(Some("chosen".into())))
        .unwrap();
    b.update(path(), Change::Minimize(true)).unwrap();
    let saved = Settings::read(path());
    assert_eq!(saved.folder.as_deref(), Some(Path::new("chosen")));
    assert!(saved.minimize);
    a.update(path(), Change::Folder(None)).unwrap();
    assert!(Settings::read(path()).minimize);
}

#[test]
fn simultaneous_changes_are_merged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for change in [
            Change::Folder(Some("client".into())),
            Change::Minimize(true),
        ] {
            let gate = &barrier;
            scope.spawn(move || {
                let mut window = Settings::read(Ok(path.into()));
                gate.wait();
                window.update(Ok(path.into()), change).unwrap();
            });
        }
    });
    let saved = Settings::read(Ok(path.into()));
    assert_eq!(saved.folder.as_deref(), Some(Path::new("client")));
    assert!(saved.minimize);
}

#[test]
fn saving_minimize_does_not_hide_or_overwrite_an_unsaved_folder() {
    let dir = tempfile::tempdir().unwrap();
    let path = || Ok(dir.path().to_owned());
    let mut state = Settings::default();
    state
        .update(path(), Change::Folder(Some("A".into())))
        .unwrap();
    state
        .update(Err(miette::miette!("read only")), Change::Folder(None))
        .unwrap_err();
    state.update(path(), Change::Minimize(true)).unwrap();
    assert!(state.save_error().unwrap().contains("read only"));
    assert!(state.folder.is_none());
    assert_eq!(
        Settings::read(path()).folder.as_deref(),
        Some(Path::new("A"))
    );
    state.retry();
    state.flush(path()).unwrap();
    let saved = Settings::read(path());
    assert!(saved.folder.is_none() && saved.minimize);
    assert!(state.save_error().is_none());
}

#[test]
fn edits_during_a_write_wait_for_the_same_writer() {
    let mut state = Settings::default();
    state.queue(Change::Folder(None));
    let first = state.take_save().unwrap();
    state.queue(Change::Minimize(true));
    assert!(state.take_save().is_none());
    state.finish(first, &Ok(()));
    let second = state.take_save().unwrap();
    assert!(matches!(
        second.changes.as_slice(),
        [Change::Minimize(true)]
    ));
    state.finish(second, &Ok(()));
    assert!(!state.busy());
}

#[test]
fn one_retry_recovers_the_file_and_saves_both_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = || Ok(dir.path().to_owned());
    fs::write(dir.path().join(FILE), b"{broken").unwrap();
    let mut state = Settings::read(path());
    for change in [Change::Folder(None), Change::Minimize(true)] {
        state
            .update(Err(miette::miette!("locked")), change)
            .unwrap_err();
    }
    state.retry();
    state.flush(path()).unwrap();
    assert!(!state.busy() && state.save_error().is_none());
    let disk = Settings::read(path());
    assert!(disk.read_error.is_none() && disk.folder.is_none() && disk.minimize);
    assert_eq!(
        fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|ext| ext == "bak"))
            .count(),
        1
    );
}

#[test]
fn busy_lock_reports_failure_and_allows_retry() {
    let dir = tempfile::tempdir().unwrap();
    let path = || Ok(dir.path().to_owned());
    let lock = fs::File::create(dir.path().join(LOCK_FILE)).unwrap();
    lock.lock().unwrap();
    let mut state = Settings::default();
    state.update(path(), Change::Minimize(true)).unwrap_err();
    assert!(state.minimize && state.save_error().is_some());
    drop(lock);
    state.retry();
    state.flush(path()).unwrap();
    assert!(Settings::read(path()).minimize);
    assert!(state.save_error().is_none());
}

#[test]
fn recovery_can_be_retried_in_the_same_window() {
    let dir = tempfile::tempdir().unwrap();
    let path = || Ok(dir.path().to_owned());
    fs::write(dir.path().join(FILE), b"{broken").unwrap();
    let mut state = Settings::read(path());
    assert!(
        state
            .update(Err(miette::miette!("read only")), Change::Folder(None))
            .is_err()
    );
    assert!(state.read_error.is_none());
    state.retry();
    state.flush(path()).unwrap();
    assert!(Settings::read(path()).read_error.is_none());
}

#[test]
fn broken_settings_require_a_choice_and_are_preserved() {
    for original in [b"{broken".as_slice(), br#"{"minimize":true}"#] {
        let dir = tempfile::tempdir().unwrap();
        let path = || Ok(dir.path().to_owned());
        let file = dir.path().join(FILE);
        fs::write(&file, b"{broken").unwrap();
        let mut state = Settings::read(path());
        state.update(path(), Change::Minimize(true)).unwrap();
        assert!(state.read_error.is_some());
        assert_eq!(fs::read(&file).unwrap(), b"{broken");
        state
            .update(Err(miette::miette!("read only")), Change::Folder(None))
            .unwrap_err();
        fs::write(&file, original).unwrap();
        state.update(path(), Change::Folder(None)).unwrap();
        let saved = Settings::read(path());
        assert!(saved.read_error.is_none() && saved.folder.is_none());
        assert_eq!(saved.minimize, original != b"{broken");
        assert!(
            fs::read_dir(dir.path()).unwrap().flatten().any(|e| e
                .path()
                .extension()
                .is_some_and(|ext| ext == "bak")
                && fs::read(e.path()).unwrap() == original)
        );
    }
}
