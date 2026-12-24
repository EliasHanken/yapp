//! The processes this one was started by.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt as _;
use std::os::windows::io::{AsRawHandle as _, OwnedHandle};
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{FILETIME, WAIT_TIMEOUT};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
};

use super::{owned, worked};

/// A process that is held on to, so that its number stays its own.
struct Process {
    id: u32,
    handle: OwnedHandle,
}

/// The outer process, to wait for.
pub fn outer() -> io::Result<OwnedHandle> {
    Ok(Process::this()?.parent()?.handle)
}

/// The program from which the outer process was started.
pub fn started_from() -> Option<PathBuf> {
    let outer = Process::this().ok()?.parent().ok()?;
    outer.parent().ok()?.path().ok()
}

/// Whether `process` is over, without waiting for it.
pub fn has_ended(process: &OwnedHandle) -> bool {
    // SAFETY: the process is open.
    let came = unsafe { WaitForSingleObject(process.as_raw_handle(), 0) };
    came != WAIT_TIMEOUT
}

impl Process {
    fn this() -> io::Result<Process> {
        Process::open(std::process::id())
    }

    fn open(id: u32) -> io::Result<Process> {
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        // SAFETY: it takes only numbers, and what it returns is ours.
        let handle = unsafe { owned(OpenProcess(access, 0, id)) }?;
        Ok(Process { id, handle })
    }

    /// The one that started it. Its number may belong to another by now if it is gone, and
    /// that one is younger.
    fn parent(&self) -> io::Result<Process> {
        let parent = Process::open(parent_id(self.id)?)?;
        if parent.began()? > self.began()? {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(parent)
    }

    fn began(&self) -> io::Result<u64> {
        let [mut began, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the process is open, and all four places outlive the call.
        worked(unsafe {
            GetProcessTimes(
                self.handle.as_raw_handle(),
                &mut began,
                &mut ended,
                &mut kernel,
                &mut user,
            )
        })?;
        Ok(u64::from(began.dwHighDateTime) << 32 | u64::from(began.dwLowDateTime))
    }

    fn path(&self) -> io::Result<PathBuf> {
        let mut path = vec![0; 32 << 10];
        let mut len = path.len() as u32;
        // SAFETY: the process is open, and the buffer is as long as is said.
        worked(unsafe {
            QueryFullProcessImageNameW(
                self.handle.as_raw_handle(),
                PROCESS_NAME_WIN32,
                path.as_mut_ptr(),
                &mut len,
            )
        })?;
        Ok(OsString::from_wide(&path[..len as usize]).into())
    }
}

fn parent_id(id: u32) -> io::Result<u32> {
    // SAFETY: it takes only numbers, and what it returns is ours.
    let all = unsafe { owned(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)) }?;
    let mut one = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..PROCESSENTRY32W::default()
    };
    // SAFETY: the list is open, and the entry says how long it is.
    worked(unsafe { Process32FirstW(all.as_raw_handle(), &mut one) })?;
    while one.th32ProcessID != id {
        // SAFETY: as above.
        worked(unsafe { Process32NextW(all.as_raw_handle(), &mut one) })?;
    }
    Ok(one.th32ParentProcessID)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_process_knows_who_started_it() {
        let this = Process::this().unwrap();
        assert_eq!(this.path().unwrap(), std::env::current_exe().unwrap());
        // It waits for a key that never comes.
        let mut child = std::process::Command::new("cmd")
            .args(["/d", "/c", "pause"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let started = Process::open(child.id()).unwrap();
        assert_eq!(started.parent().unwrap().id, this.id);
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
