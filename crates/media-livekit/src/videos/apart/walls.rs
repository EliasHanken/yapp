//! What stands around the decoder on Windows: a job object. It's allowed so much memory and
//! no program of its own, and it's gone when YAPP is, whatever ended that.
#![allow(unsafe_code)] // Win32; each block says why it is sound.

use std::io;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::os::windows::process::CommandExt as _;
use std::process::{Child, Command};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::core::PCWSTR;

/// 4K in H.264 keeps up to sixteen pictures of 14 MB, beside those on their way.
const MEMORY: usize = 1 << 30;

/// A program with a console, as a debug build is, would open one.
pub(super) fn without_a_window(command: &mut Command) {
    command.creation_flags(CREATE_NO_WINDOW.0);
}

/// Up until dropped, which ends what's inside.
pub(super) struct Walls {
    _job: OwnedHandle,
}

impl Walls {
    pub(super) fn around(child: &Child) -> io::Result<Walls> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            // It just ends: no window about it, and nobody is asked to debug it.
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        limits.ProcessMemoryLimit = MEMORY;
        // SAFETY: a new job without a name, which is ours alone and isn't inherited; the
        // limits are the structure this class of information asks for, with its size; and the
        // child's handle is open for as long as `child` is.
        unsafe {
            let job = CreateJobObjectW(None, PCWSTR::null())?;
            let walls = Walls {
                _job: OwnedHandle::from_raw_handle(job.0),
            };
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )?;
            AssignProcessToJobObject(job, HANDLE(child.as_raw_handle()))?;
            Ok(walls)
        }
    }
}
