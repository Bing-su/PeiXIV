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
