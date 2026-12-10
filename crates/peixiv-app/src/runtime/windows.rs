use std::{
    ffi::OsString,
    fs::{self, File, TryLockError},
    io,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Component, Path, PathBuf},
    process::{Command, Output},
    ptr, thread,
};

use directories::BaseDirs;
use miette::{IntoDiagnostic, Result, WrapErr, bail, miette};
use windows_registry::LOCAL_MACHINE;
use windows_sys::Win32::{
    Foundation::{
        ERROR_BAD_LENGTH, ERROR_NO_MORE_FILES, ERROR_NOT_ALL_ASSIGNED, INVALID_HANDLE_VALUE, LUID,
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
        Threading::{GetCurrentThread, OpenThreadToken},
    },
};

use super::{BOOT, Bundle, LOADER, RUNTIME_CONFIG, Session};
use crate::{
    client::{self, Client},
    file_result,
};

const PROCESS_CHANGED: &str = "게임이 종료됐거나 프로세스가 바뀌었어요. 다시 감지해 주세요.";
const SESSION_CONFIG: &str = "dalamudConfig.json";
const INSTALL_DESKTOP_RUNTIME: &str =
    "Dalamud와 호환되는 .NET Desktop Runtime (x64)을 설치해 주세요.";
// .NET apphost exit codes for a missing host library or shared framework.
const CORE_HOST_LIB_MISSING: i32 = 0x80008083_u32 as i32;
const FRAMEWORK_MISSING: i32 = 0x80008096_u32 as i32;

fn create_dir(path: &Path) -> Result<()> {
    file_result(path, fs::create_dir_all(path))
}

fn registered_dotnet_exe() -> Result<PathBuf> {
    let root = LOCAL_MACHINE
        .options()
        .read()
        .wow64_32()
        .open(r"SOFTWARE\dotnet\Setup\InstalledVersions\x64")
        .and_then(|key| key.get_string("InstallLocation"))
        .into_diagnostic()
        .wrap_err(INSTALL_DESKTOP_RUNTIME)?;
    let dotnet = Path::new(&root).join("dotnet.exe");
    if !dotnet.is_absolute() || !dotnet.is_file() {
        bail!("{INSTALL_DESKTOP_RUNTIME} 등록된 .NET 경로가 올바르지 않아요. {root}");
    }
    Ok(dotnet)
}

pub(super) fn start(
    bundle: &Bundle,
    client: &Client,
    register_logs: impl FnOnce(&Path),
) -> Result<Session> {
    let process = client.process.ok_or_else(|| miette!(PROCESS_CHANGED))?;
    client.verify_audited_build(bundle.build())?;
    let dotnet = registered_dotnet_exe()?;
    let runtime = bundle.root.join("runtime");
    let assets = bundle.root.join("assets");
    let assets = dalamud_asset_path(&assets)?;
    let data = BaseDirs::new()
        .ok_or_else(|| miette!("Windows의 로컬 앱 데이터 폴더를 찾을 수 없어요."))?
        .data_local_dir()
        .join("PeiXIV");
    let _lock = lock_launch(&data, process.pid)?;
    let sessions = data.join("sessions");
    create_dir(&sessions)?;
    let directory = file_result(
        &sessions,
        tempfile::Builder::new()
            .prefix("run-")
            .tempdir_in(&sessions),
    )?;
    let session = file_result(directory.path(), directory.path().canonicalize())?;
    let logs = session.join("logs");
    create_dir(&logs)?;
    create_dir(&session.join("plugins"))?;
    let config = session.join(SESSION_CONFIG);
    file_result(&config, fs::write(&config, br#"{"LogLevel":"Verbose"}"#))?;

    if !client::still_running(client) {
        return Err(miette!(PROCESS_CHANGED));
    }
    if boot_loaded(process.pid).wrap_err("게임에 Dalamud가 로드되어 있는지 확인할 수 없어요.")?
    {
        return Err(miette!(
            "이 게임에 {BOOT}이 이미 로드되어 있어요. 이전에 Dalamud 초기화가 실패했다면 게임을 종료하고 다시 실행한 뒤 재시도해 주세요."
        ));
    }
    let _session_path = directory.keep();
    register_logs(&logs);
    let output = run_loader(&dotnet, &runtime, &session, assets, &logs, process.pid)?;
    record_output(logs, output)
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

fn run_loader(
    dotnet: &Path,
    runtime: &Path,
    session: &Path,
    assets: &Path,
    logs: &Path,
    pid: u32,
) -> Result<Output> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new(dotnet)
        .current_dir(runtime)
        .creation_flags(CREATE_NO_WINDOW)
        .args(["exec", "--runtimeconfig"])
        .arg(runtime.join(RUNTIME_CONFIG))
        .arg(runtime.join(LOADER))
        .arg("inject")
        .arg(pid.to_string())
        .arg("--no-plugin")
        .arg(option(
            "--dalamud-configuration-path=",
            &session.join(SESSION_CONFIG),
        ))
        .arg(option(
            "--dalamud-plugin-directory=",
            &session.join("plugins"),
        ))
        .arg(option("--dalamud-asset-directory=", assets))
        .arg(option("--logpath=", logs))
        .output()
        .into_diagnostic()
        .wrap_err_with(|| format!("Dalamud 로더를 실행할 수 없어요. {}", dotnet.display()))
}

fn record_output(logs: PathBuf, result: Output) -> Result<Session> {
    let command_log = logs.join("loader-output.log");
    let mut diagnostics = result.stdout;
    diagnostics.extend_from_slice(&result.stderr);
    let failure = if result.status.success() {
        String::from_utf8_lossy(&diagnostics)
            .lines()
            .find(|line| line.contains("Dalamud.Boot::Initialize returned"))
            .map(str::to_owned)
    } else {
        Some(match result.status.code() {
            Some(CORE_HOST_LIB_MISSING | FRAMEWORK_MISSING) => INSTALL_DESKTOP_RUNTIME.to_owned(),
            _ => result.status.to_string(),
        })
    };
    file_result(&command_log, fs::write(&command_log, diagnostics))?;
    match failure {
        Some(status) => Err(miette!(
            "Dalamud 로더가 종료됐어요. {status} · 로그 {}",
            logs.display()
        )),
        None => Ok(Session::new(logs)),
    }
}

fn option(prefix: &str, path: &Path) -> OsString {
    let mut arg = OsString::from(prefix);
    arg.push(path);
    arg
}

fn lock_launch(data: &Path, pid: u32) -> Result<File> {
    let locks = data.join("locks");
    create_dir(&locks)?;
    let path = locks.join(format!("{pid}.lock"));
    let file = file_result(
        &path,
        File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path),
    )?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => {
            Err(miette!("다른 PeiXIV 창에서 이 게임에 연결하고 있어요."))
        }
        Err(TryLockError::Error(error)) => file_result(&path, Err(error)),
    }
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
                .map_err(|_| miette!("게임 모듈 확인 작업이 중단됐어요."))?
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
    use super::dalamud_asset_path;
    use miette::Result;
    use std::path::Path;

    #[test]
    fn dalamud_assets_use_normal_windows_paths() -> Result<()> {
        let normal = Path::new(r"C:\PeiXIV 폴더\assets");
        let verbatim = Path::new(r"\\?\C:\PeiXIV 폴더\assets");
        let unc = Path::new(r"\\server\share\PeiXIV\assets");
        assert_eq!(dalamud_asset_path(normal)?, normal);
        assert_eq!(dalamud_asset_path(verbatim)?, normal);
        assert_eq!(dalamud_asset_path(unc)?, unc);
        Ok(())
    }

    #[test]
    fn dalamud_assets_reject_paths_requiring_a_verbatim_prefix() {
        let path = Path::new(r"\\?\C:\PeiXIV.\assets");
        assert!(dalamud_asset_path(path).is_err());
    }
}
