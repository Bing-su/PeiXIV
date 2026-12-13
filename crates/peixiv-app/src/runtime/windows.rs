use std::{
    env,
    ffi::OsString,
    fs, io,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Component, Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    ptr, thread,
};

use miette::{IntoDiagnostic, Result, WrapErr, bail, miette};
use windows_registry::LOCAL_MACHINE;
use windows_sys::Win32::{
    Foundation::{
        ERROR_ALREADY_EXISTS, ERROR_BAD_LENGTH, ERROR_NO_MORE_FILES, ERROR_NOT_ALL_ASSIGNED,
        INVALID_HANDLE_VALUE, LUID,
    },
    Security::{
        AdjustTokenPrivileges, ImpersonateSelf, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
        SE_DEBUG_NAME, SE_PRIVILEGE_ENABLED, SecurityImpersonation, TOKEN_ADJUST_PRIVILEGES,
        TOKEN_PRIVILEGES,
    },
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW,
            TH32CS_SNAPMODULE,
        },
        Threading::{CREATE_NO_WINDOW, CreateMutexW, GetCurrentThread, OpenThreadToken},
    },
};

use super::{
    BOOT, Bundle, LOADER, LaunchOutcome, RUNTIME_CONFIG,
    error::FailureKind,
    storage::{self, Sessions},
};
use crate::{
    client::{self, Client},
    file_result,
};

const PROCESS_CHANGED: &str = "게임이 종료됐거나 프로세스가 바뀌었어요. 다시 감지해 주세요.";
const INSTALL_DESKTOP_RUNTIME: &str = "배포판에 맞는 .NET Desktop Runtime (x64)을 설치해 주세요.";
// .NET apphost exit codes for a missing host library or shared framework.
const CORE_HOST_LIB_MISSING: i32 = 0x80008083_u32 as i32;
const FRAMEWORK_MISSING: i32 = 0x80008096_u32 as i32;

pub(super) fn registered_dotnet_exe() -> Result<Option<PathBuf>> {
    // HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND) for an absent key or value.
    const NOT_FOUND: i32 = 0x80070002_u32 as i32;
    let root = match LOCAL_MACHINE
        .options()
        .read()
        .wow64_32()
        .open(r"SOFTWARE\dotnet\Setup\InstalledVersions\x64")
        .and_then(|key| key.get_string("InstallLocation"))
    {
        Ok(root) => root,
        Err(error) if error.code().0 == NOT_FOUND => return Ok(None),
        Err(error) => {
            return Err(error)
                .into_diagnostic()
                .wrap_err("등록된 .NET 위치를 읽지 못했어요.");
        }
    };
    super::dotnet::host_in(Path::new(&root))
}

pub(super) fn sessions() -> Result<Sessions> {
    let executable = env::current_exe()
        .into_diagnostic()
        .wrap_err("PeiXIV 실행 파일의 경로를 찾을 수 없어요.")?;
    Sessions::new(&executable)
}

pub(super) fn start(
    bundle: &Bundle,
    client: &Client,
    register_logs: impl FnOnce(&Path),
) -> Result<LaunchOutcome> {
    let changed = || miette!(PROCESS_CHANGED).wrap_err(FailureKind::ProcessChanged);
    let process = client.process.ok_or_else(changed)?;
    let storage = sessions().wrap_err(FailureKind::Storage)?;
    let _profile_lock = storage.lock()?;
    let _game_lock = lock_launch(process.pid)?;
    if !client::still_running(client) {
        return Err(changed());
    }
    let previous = storage.active().wrap_err(FailureKind::Storage)?;
    if boot_loaded(process.pid).wrap_err("게임에 Dalamud가 로드되어 있는지 확인할 수 없어요.")?
    {
        let previous_logs = previous
            .filter(|a| a.process == process && !a.released)
            .map(|session| storage.logs(&session));
        return Ok(LaunchOutcome::AlreadyLoaded { previous_logs });
    }
    if let Some(previous) = &previous {
        previous.ensure_available(process, client::is_running)?;
    }
    client
        .verify_audited_build(bundle.build())
        .wrap_err(FailureKind::GameVerification)?;
    let dotnet = registered_dotnet_exe()
        .wrap_err(FailureKind::RuntimeCheck)?
        .ok_or_else(|| miette!(INSTALL_DESKTOP_RUNTIME).wrap_err(FailureKind::RuntimeMissing))?;
    let runtime = bundle.root.join("runtime");
    let assets = bundle.root.join("assets");
    let assets = dalamud_asset_path(&assets)?;
    if !client::is_running(process)
        .into_diagnostic()
        .wrap_err("게임 프로세스를 확인할 수 없어요.")?
    {
        return Err(changed());
    }
    let (mut active, run) = storage
        .reserve(process)
        .wrap_err(storage::STORAGE_UNAVAILABLE)
        .wrap_err(FailureKind::Storage)?;
    let logs = storage.logs(&active);
    let child = spawn_loader(
        &dotnet,
        &runtime,
        &storage.profile(),
        assets,
        &logs,
        process.pid,
    )
    .or_else(|error| {
        storage
            .cancel_reservation(previous.as_ref())
            .wrap_err_with(|| format!("{error:#} · 이전 실행 기록을 복원하지 못했어요."))
            .wrap_err(FailureKind::Storage)?;
        Err(error.wrap_err(FailureKind::Loader))
    })?;
    let _run_dir = run.keep();
    register_logs(&logs);
    // An unknown exit or a failed loader with Boot still present keeps the reservation.
    let output = child
        .wait_with_output()
        .into_diagnostic()
        .wrap_err("Dalamud 로더의 종료 결과를 확인할 수 없어요.")
        .wrap_err(FailureKind::Loader)?;
    if let Err(error) = record_output(&logs, output) {
        if matches!(boot_loaded(process.pid), Ok(false)) {
            active.released = true;
            if let Err(release) = storage.save(&active) {
                return Err(super::error::with_release_failure(error, release));
            }
        }
        return Err(error);
    }
    Ok(LaunchOutcome::Started)
}

fn dalamud_asset_path(path: &Path) -> Result<&Path> {
    // Dalamud appends `..\local`, which is not normalized on a verbatim path.
    let path = dunce::simplified(path);
    if let Some(Component::Prefix(prefix)) = path.components().next()
        && prefix.kind().is_verbatim()
    {
        bail!(
            "Dalamud가 사용할 수 있는 일반 Windows 에셋 경로로 바꿀 수 없어요. PeiXIV를 일반 경로에 풀어 다시 실행해 주세요. {}",
            path.display()
        );
    }
    Ok(path)
}

fn spawn_loader(
    dotnet: &Path,
    runtime: &Path,
    profile: &Path,
    assets: &Path,
    logs: &Path,
    pid: u32,
) -> Result<Child> {
    Command::new(dotnet)
        .current_dir(runtime)
        .creation_flags(CREATE_NO_WINDOW)
        .args(["exec", "--runtimeconfig"])
        .arg(runtime.join(RUNTIME_CONFIG))
        .arg(runtime.join(LOADER))
        .arg("inject")
        .arg(pid.to_string())
        .arg(option(
            "--dalamud-configuration-path=",
            &profile.join(storage::CONFIG),
        ))
        .arg(option(
            "--dalamud-plugin-directory=",
            &profile.join(super::PLUGINS),
        ))
        .arg(option("--dalamud-asset-directory=", assets))
        .arg(option("--logpath=", logs))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .into_diagnostic()
        .wrap_err_with(|| format!("Dalamud 로더를 실행할 수 없어요. {}", dotnet.display()))
}

fn record_output(logs: &Path, result: Output) -> Result<()> {
    let command_log = logs.join("loader-output.log");
    let mut diagnostics = result.stdout;
    diagnostics.extend_from_slice(&result.stderr);
    let failure = match result.status.code() {
        Some(CORE_HOST_LIB_MISSING | FRAMEWORK_MISSING) => Some((
            FailureKind::RuntimeMissing,
            INSTALL_DESKTOP_RUNTIME.to_owned(),
        )),
        Some(0) => String::from_utf8_lossy(&diagnostics)
            .lines()
            .find(|line| line.contains("Dalamud.Boot::Initialize returned"))
            .map(|line| (FailureKind::Initialization, line.to_owned())),
        _ => Some((FailureKind::Loader, result.status.to_string())),
    };
    if let Err(error) = file_result(&command_log, fs::write(&command_log, diagnostics)) {
        tracing::warn!(%error, "could not save loader output");
    }
    if let Some((kind, reason)) = failure {
        return Err(miette!("Dalamud 로더가 종료됐어요. {reason}").wrap_err(kind));
    }
    Ok(())
}

fn option(prefix: &str, path: &Path) -> OsString {
    let mut arg = OsString::from(prefix);
    arg.push(path);
    arg
}

fn lock_launch(pid: u32) -> Result<OwnedHandle> {
    // The game's PID identifies the launch across portable copies in this Windows session.
    let name: Vec<u16> = format!("Local\\PeiXIV-Launch-{pid}")
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: The name is NUL-terminated, and null attributes select the default ACL.
    let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
    let error = io::Error::last_os_error();
    if handle.is_null() {
        return Err(error)
            .into_diagnostic()
            .wrap_err("Dalamud 실행 잠금을 만들 수 없어요.");
    }
    // SAFETY: A non-null handle returned by CreateMutexW must be closed by this caller.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    if error.raw_os_error() == Some(ERROR_ALREADY_EXISTS as i32) {
        return Err(miette!("다른 PeiXIV 창에서 이 게임에 연결하고 있어요.")
            .wrap_err(FailureKind::ProfileInUse));
    }
    Ok(handle)
}

fn module_snapshot(pid: u32) -> io::Result<OwnedHandle> {
    let mut retries = 0;
    loop {
        // SAFETY: The flags request modules for the given PID without borrowing a buffer.
        let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid) };
        if handle != INVALID_HANDLE_VALUE {
            // SAFETY: A successful snapshot transfers ownership of the handle to the caller.
            return Ok(unsafe { OwnedHandle::from_raw_handle(handle) });
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_BAD_LENGTH as i32) || retries == 2 {
            return Err(error);
        }
        retries += 1;
    }
}

fn boot_loaded(pid: u32) -> Result<bool> {
    let snapshot = match module_snapshot(pid) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            // The thread exits after taking the snapshot, discarding its impersonation token.
            thread::Builder::new()
                .spawn(move || {
                    enable_thread_debug_privilege()?;
                    module_snapshot(pid)
                        .into_diagnostic()
                        .wrap_err("디버그 권한으로 게임 모듈 스냅샷을 만들지 못했어요.")
                })
                .into_diagnostic()?
                .join()
                .map_err(|_panic| miette!("게임 모듈 확인 작업이 중단됐어요."))?
        }
        result => result.into_diagnostic(),
    }?;
    scan_boot_modules(&snapshot).into_diagnostic()
}

fn enable_thread_debug_privilege() -> Result<()> {
    // SAFETY: The caller is a dedicated thread with no existing impersonation token.
    if unsafe { ImpersonateSelf(SecurityImpersonation) } == 0 {
        return Err(io::Error::last_os_error())
            .into_diagnostic()
            .wrap_err("ImpersonateSelf");
    }

    let mut token = ptr::null_mut();
    // SAFETY: The pseudo-handle refers to the calling thread and does not need closing.
    let current_thread = unsafe { GetCurrentThread() };
    // SAFETY: The output is writable and the thread is impersonating its own process token.
    if unsafe { OpenThreadToken(current_thread, TOKEN_ADJUST_PRIVILEGES, 1, &mut token) } == 0 {
        return Err(io::Error::last_os_error())
            .into_diagnostic()
            .wrap_err("OpenThreadToken");
    }
    // SAFETY: OpenThreadToken transferred ownership of the returned real handle.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };

    let mut luid = LUID::default();
    // SAFETY: The privilege name is NUL-terminated and the LUID output is writable.
    if unsafe { LookupPrivilegeValueW(ptr::null(), SE_DEBUG_NAME, &mut luid) } == 0 {
        return Err(io::Error::last_os_error())
            .into_diagnostic()
            .wrap_err("LookupPrivilegeValueW");
    }
    let privileges = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    // SAFETY: The token has adjustment access and the input holds exactly one privilege.
    let adjusted = unsafe {
        AdjustTokenPrivileges(
            token.as_raw_handle(),
            0,
            &privileges,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_NOT_ALL_ASSIGNED as i32) {
        return Err(error).into_diagnostic().wrap_err(
            "Windows 토큰에 게임 모듈을 읽을 디버그 권한이 없어요. PeiXIV를 관리자 권한으로 실행해 주세요.",
        );
    }
    if adjusted == 0 {
        return Err(error)
            .into_diagnostic()
            .wrap_err("AdjustTokenPrivileges");
    }
    Ok(())
}

fn scan_boot_modules(snapshot: &OwnedHandle) -> io::Result<bool> {
    let mut module = MODULEENTRY32W {
        dwSize: size_of::<MODULEENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: The snapshot is live and the writable structure declares its size.
    if unsafe { Module32FirstW(snapshot.as_raw_handle(), &mut module) } == 0 {
        return Err(io::Error::last_os_error());
    }
    loop {
        let name = String::from_utf16_lossy(&module.szModule);
        if name
            .split('\0')
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case(BOOT))
        {
            return Ok(true);
        }
        // SAFETY: The owned snapshot remains live and the same structure is valid for iteration.
        if unsafe { Module32NextW(snapshot.as_raw_handle(), &mut module) } == 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                Ok(false)
            } else {
                Err(error)
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{dalamud_asset_path, lock_launch, record_output, spawn_loader};
    use std::{
        os::windows::process::ExitStatusExt,
        path::Path,
        process::{ExitStatus, Output},
    };

    #[test]
    fn dalamud_assets_use_normal_windows_paths() {
        let normal = Path::new(r"C:\PeiXIV 폴더\assets");
        let verbatim = Path::new(r"\\?\C:\PeiXIV 폴더\assets");
        let unc = Path::new(r"\\server\share\PeiXIV\assets");
        assert_eq!(dalamud_asset_path(normal).unwrap(), normal);
        assert_eq!(dalamud_asset_path(verbatim).unwrap(), normal);
        assert_eq!(dalamud_asset_path(unc).unwrap(), unc);
    }

    #[test]
    fn dalamud_assets_reject_paths_requiring_a_verbatim_prefix() {
        let path = Path::new(r"\\?\C:\PeiXIV.\assets");
        dalamud_asset_path(path).expect_err("reject an unsupported asset path");
    }

    #[test]
    fn launch_lock_is_shared_and_released_when_closed() {
        let pid = std::process::id();
        let lock = lock_launch(pid).expect("open launch lock");
        lock_launch(pid).expect_err("prevent duplicate launch");
        drop(lock);
        let _lock = lock_launch(pid).expect("release the launch lock");
    }

    #[test]
    fn writing_output_does_not_change_the_loader_result() {
        let directory = tempfile::tempdir().expect("prepare session directory");
        std::fs::create_dir(directory.path().join("loader-output.log"))
            .expect("prevent log creation");
        let result = record_output(
            directory.path(),
            Output {
                status: ExitStatus::from_raw(0),
                stdout: b"Done\n".to_vec(),
                stderr: Vec::new(),
            },
        );
        result.unwrap();

        let result = record_output(
            directory.path(),
            Output {
                status: ExitStatus::from_raw(0),
                stdout: Vec::new(),
                stderr: b"Dalamud.Boot::Initialize returned 1\n".to_vec(),
            },
        );
        let error = result.unwrap_err();
        assert!(format!("{error:#}").contains("Dalamud.Boot::Initialize returned 1"));
        assert_eq!(
            error.downcast_ref::<super::FailureKind>(),
            Some(&super::FailureKind::Initialization)
        );
    }

    #[test]
    fn a_spawn_failure_is_reported() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        let result = spawn_loader(&path.join("missing-dotnet.exe"), path, path, path, path, 1);
        result.unwrap_err();
    }
}
