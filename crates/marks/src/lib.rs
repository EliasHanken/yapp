//! Benchmark marks shared by every desktop prototype (docs/benchmarks/README.md).
//!
//! A mark is the line `YAPP_MARK <name> <ns>` on stdout, where `<ns>` is the time since
//! the process started as reported by the OS. Using the OS start time (not the first
//! line of `main`) includes exec, dynamic linking and runtime start-up, and gives every
//! toolkit the same clock.
//!
//! - macOS: `proc_pidinfo(PROC_PIDTBSDINFO)` start time (microseconds), against the wall
//!   clock.
//! - Linux: `/proc/self/stat` start time in clock ticks (usually 10 ms), against
//!   `/proc/uptime`.
//! - Elsewhere: time since the first call into this crate, which is later than the true
//!   start. Reports must say so.
//!
//! The OS start is read once, at the first call, and pinned to the monotonic clock:
//! later readings are that offset plus monotonic time, so they never go backwards, nor
//! come out as zero (the Linux clock ticks are coarser than the gap between two marks),
//! except for the very first where counting starts with it.

use std::io::Write as _;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// When the process started, on the monotonic clock.
static START: OnceLock<Instant> = OnceLock::new();

fn start() -> Instant {
    *START.get_or_init(|| {
        let now = Instant::now();
        os::since_start()
            .and_then(|since| now.checked_sub(since))
            .unwrap_or(now)
    })
}

/// Call first thing in `main` so the fallback clock starts as early as possible.
pub fn init() {
    start();
}

/// Time since the process started.
pub fn since_process_start() -> Duration {
    start().elapsed()
}

pub fn format_mark(name: &str, since_start: Duration) -> String {
    format!("YAPP_MARK {name} {}", since_start.as_nanos())
}

/// Print a mark and flush, so a harness reading the pipe sees it immediately.
pub fn mark(name: &str) {
    let line = format_mark(name, since_process_start());
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod os {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    pub(super) fn since_start() -> Option<Duration> {
        // SAFETY: `info` is a plain C struct that is valid when zeroed. We pass its exact
        // size, and proc_pidinfo writes at most that many bytes into it.
        let (n, info) = unsafe {
            let mut info: libc::proc_bsdinfo = std::mem::zeroed();
            let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
            let n = libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            );
            (n, info)
        };
        if n as usize != std::mem::size_of::<libc::proc_bsdinfo>() {
            return None;
        }
        let start =
            UNIX_EPOCH + Duration::new(info.pbi_start_tvsec, (info.pbi_start_tvusec as u32) * 1000);
        SystemTime::now().duration_since(start).ok()
    }
}

#[cfg(target_os = "linux")]
mod os {
    use std::time::Duration;

    /// Linux exposes the start time in clock ticks; USER_HZ is 100 on all mainstream
    /// architectures (reading it would need sysconf, i.e. libc).
    const TICKS_PER_SEC: f64 = 100.0;

    pub(super) fn since_start() -> Option<Duration> {
        let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
        // Field 2 (comm) may contain spaces; fields after the closing paren are fixed.
        let after = &stat[stat.rfind(')')? + 2..];
        let start_ticks: f64 = after.split_whitespace().nth(19)?.parse().ok()?;
        let uptime: f64 = std::fs::read_to_string("/proc/uptime")
            .ok()?
            .split_whitespace()
            .next()?
            .parse()
            .ok()?;
        // Both readings are cut to whole ticks, so the difference may be up to a tick
        // short; one tick more never reads earlier than the true start.
        let secs = uptime - start_ticks / TICKS_PER_SEC + 1.0 / TICKS_PER_SEC;
        (secs >= 0.0).then(|| Duration::from_secs_f64(secs))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod os {
    pub(super) fn since_start() -> Option<std::time::Duration> {
        None
    }
}
