//! How much the program that draws may take. The system ends it then, or it ends itself: whoever
//! asked for the picture is told that there's too much in it.
#![allow(unsafe_code)] // Calls to the system; each block says why it is sound.

/// A drawing takes 10 MB for each of its layers, and the fonts it needs.
pub const MOST_MEMORY: u64 = 512 * 1024 * 1024;
/// In seconds.
pub const MOST_COMPUTING: u64 = 10;

/// Hold this program to so many bytes, and so many `seconds` of computing.
#[cfg(unix)]
pub fn hold(bytes: u64, seconds: u64) -> Result<(), String> {
    limit(libc::RLIMIT_CPU, seconds)?;
    // What it had in memory stays off the disk.
    #[cfg(target_os = "linux")]
    limit(libc::RLIMIT_CORE, 0)?;
    #[cfg(not(target_os = "macos"))]
    limit(libc::RLIMIT_AS, bytes)?;
    // macOS refuses to limit that. So it looks itself, often enough: what's too much here takes
    // longer to fill.
    #[cfg(target_os = "macos")]
    std::thread::spawn(move || {
        loop {
            if most_memory() > bytes {
                // Not `abort`: macOS would write a report of that, and show it.
                // SAFETY: it ends this program, and nothing of it runs after that.
                unsafe { libc::_exit(1) };
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    });
    Ok(())
}

#[cfg(all(unix, not(all(target_os = "linux", target_env = "gnu"))))]
type Resource = libc::c_int;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
type Resource = libc::__rlimit_resource_t;

#[cfg(unix)]
fn limit(what: Resource, most: u64) -> Result<(), String> {
    let most = libc::rlimit {
        rlim_cur: most,
        rlim_max: most,
    };
    // SAFETY: it reads one `rlimit`.
    match unsafe { libc::setrlimit(what, &most) } {
        0 => Ok(()),
        _ => Err("yapp-agent can't draw here: the system sets no limits.".to_owned()),
    }
}

/// The most memory this program has had, in bytes.
#[cfg(target_os = "macos")]
fn most_memory() -> u64 {
    // SAFETY: all zeros is a `rusage`, and the call fills it in.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        usage
    };
    u64::try_from(usage.ru_maxrss).unwrap_or(u64::MAX)
}

/// Hold this program to so many bytes, and so many `seconds` of computing.
#[cfg(windows)]
pub fn hold(bytes: u64, seconds: u64) -> Result<(), String> {
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
        JOB_OBJECT_LIMIT_PROCESS_TIME, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY
        | JOB_OBJECT_LIMIT_PROCESS_TIME
        // It just ends: no window about it.
        | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    // In steps of 100 nanoseconds.
    limits.BasicLimitInformation.PerProcessUserTimeLimit =
        i64::try_from(seconds * 10_000_000).unwrap_or(i64::MAX);
    limits.ProcessMemoryLimit = usize::try_from(bytes).unwrap_or(usize::MAX);
    // SAFETY: a new job without a name, which stays open until this program ends; the limits are
    // the structure that this class of information asks for, with its size; and the handle of
    // the program itself is always good.
    let is_held = unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        !job.is_null()
            && SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            ) != 0
            && AssignProcessToJobObject(job, GetCurrentProcess()) != 0
    };
    match is_held {
        true => Ok(()),
        false => Err("yapp-agent can't draw here: the system sets no limits.".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::*;

    const INSIDE: &str = "YAPP_TEST_HELD";

    /// This program once more, held, with `what` to do.
    fn held(what: &str) -> bool {
        let mut inside = Command::new(std::env::current_exe().unwrap());
        inside.args([
            "--exact",
            "draw::limits::tests::what_takes_too_much_is_ended",
        ]);
        inside.env(INSIDE, what).output().unwrap().status.success()
    }

    #[test]
    fn what_takes_too_much_is_ended() {
        let Ok(what) = std::env::var(INSIDE) else {
            assert!(held("little"));
            assert!(!held("memory"));
            let began = Instant::now();
            assert!(!held("time") && began.elapsed() < Duration::from_secs(20));
            return;
        };
        hold(MOST_MEMORY, 1).unwrap();
        match &*what {
            "memory" => {
                let much = vec![1_u8; 2 * usize::try_from(MOST_MEMORY).unwrap()];
                std::hint::black_box(&much);
                std::thread::sleep(Duration::from_millis(500));
            }
            "time" => {
                let began = Instant::now();
                while began.elapsed() < Duration::from_secs(30) {
                    std::hint::black_box(began);
                }
            }
            _ => {}
        }
    }
}
