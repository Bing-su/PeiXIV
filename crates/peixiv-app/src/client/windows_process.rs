use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
};

use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, FILETIME},
    System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_LIMITED_INFORMATION,
    },
};

use super::Process;

pub(super) fn identity(pid: u32) -> io::Result<Option<Process>> {
    open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?
        .map(|handle| creation_time(&handle).map(|time| Process::new(pid, time)))
        .transpose()
}

fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> io::Result<Option<OwnedHandle>> {
    // SAFETY: OpenProcess takes a numeric PID and returns an independently owned handle.
    let handle = unsafe { OpenProcess(access, 0, pid) };
    if handle.is_null() {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            Ok(None)
        } else {
            Err(error)
        };
    }
    // SAFETY: The non-null result is a newly opened process handle.
    Ok(Some(unsafe { OwnedHandle::from_raw_handle(handle) }))
}

fn creation_time(handle: &OwnedHandle) -> io::Result<u64> {
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    // SAFETY: The handle is valid and each output points to a distinct FILETIME.
    if unsafe {
        GetProcessTimes(
            handle.as_raw_handle(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let FILETIME {
        dwLowDateTime,
        dwHighDateTime,
    } = created;
    Ok(u64::from(dwHighDateTime) << 32 | u64::from(dwLowDateTime))
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub(crate) fn is_running(expected: Process) -> io::Result<bool> {
    use windows_sys::Win32::{
        Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    let Some(handle) = open(
        expected.pid,
        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
    )?
    else {
        return Ok(false);
    };
    // SAFETY: This handle has synchronization rights and is valid for the call.
    match unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) } {
        WAIT_OBJECT_0 => Ok(false),
        WAIT_TIMEOUT if expected.creation_time == 0 => Err(io::Error::other(
            "이전 기록에 정확한 프로세스 생성 시각이 없어요.",
        )),
        WAIT_TIMEOUT => Ok(creation_time(&handle)? == expected.creation_time),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use std::{
        env,
        process::{Command, Stdio},
    };

    use super::*;

    const WATCH_CHILD: &str = "PEIXIV_TEST_WATCH_CHILD";

    #[test]
    fn wait_for_stdin() {
        if env::var_os(WATCH_CHILD).is_some() {
            io::copy(&mut io::stdin(), &mut io::sink()).unwrap();
        }
    }

    #[test]
    fn checks_identity_and_exit() {
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["--exact", "client::windows_process::tests::wait_for_stdin"])
            .env(WATCH_CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let process = identity(child.id()).unwrap().unwrap();
        assert!(is_running(process).unwrap());
        let different = Process::new(process.pid, process.creation_time + 1);
        assert!(!is_running(different).unwrap());

        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        assert!(!is_running(process).unwrap());
    }
}
