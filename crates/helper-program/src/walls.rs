//! What ends the helper and all it started, whatever ended YAPP. On Windows that's a job object:
//! the system closes it with the last program that has it open, which is YAPP alone. Elsewhere
//! the helper sees its input close and does it itself.

#[cfg(windows)]
pub use windows::Walls;

#[cfg(not(windows))]
pub struct Walls;

#[cfg(not(windows))]
impl Walls {
    pub fn around(_: &tokio::process::Child) -> std::io::Result<Walls> {
        Ok(Walls)
    }
}

#[cfg(windows)]
#[allow(unsafe_code)] // Win32; the block says why it is sound.
mod windows {
    use std::io;
    use std::os::windows::io::{FromRawHandle as _, OwnedHandle};

    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    /// Up until dropped, which ends what's inside.
    pub struct Walls {
        _job: OwnedHandle,
    }

    impl Walls {
        /// Around `child` and all it starts from now on.
        pub fn around(child: &tokio::process::Child) -> io::Result<Walls> {
            let ended = || io::Error::other("it ended at once");
            let process = child.raw_handle().ok_or_else(ended)?;
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: a new job without a name, which is ours alone and isn't inherited; the
            // limits are the structure this class of information asks for, with its size; and
            // the child's handle is open for as long as `child` is.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let walls = Walls {
                    _job: OwnedHandle::from_raw_handle(job),
                };
                let set = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                );
                if set == 0 || AssignProcessToJobObject(job, process) == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(walls)
            }
        }
    }
}
