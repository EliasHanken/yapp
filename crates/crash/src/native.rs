//! Native crashes (beta slice 8): a crash the panic hook can't see (a bad access in
//! libwebrtc, GPUI's platform code or a driver) writes a minidump of this process to
//! `crash-reports/pending.dmp`. At the next launch [`take_dump`] reads it as a report
//! (only the exception and `module+offset` frames, [`crate::dump`]) and deletes it. The
//! dump never leaves the device.
//!
//! The handler is installed with the `native` feature on macOS and Windows; elsewhere
//! [`install`] does nothing and only panics are reported.

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use crate::dump;
use crate::report::{App, build};
use crate::scrub::Machine;
use crate::store::{Consent, Store};

/// A dump bigger than this isn't read (a normal one is a few MB): it's reported as
/// unreadable and deleted.
const MAX_DUMP_BYTES: u64 = 64 * 1024 * 1024;

/// If a native crash left a dump, keep it as a report (unless the person chose never)
/// and delete the dump. Returns whether there was one.
pub fn take_dump(store: &Store, app: &App, machine: &Machine, now: SystemTime) -> bool {
    let path = store.dump_path();
    let Ok(meta) = fs::metadata(&path) else {
        return false;
    };
    if store.consent() == Consent::Never {
        let _ = fs::remove_file(&path);
        return true;
    }
    let crash = (meta.len() <= MAX_DUMP_BYTES)
        .then(|| fs::read(&path).ok())
        .flatten()
        .and_then(|bytes| dump::summarize(&bytes))
        .unwrap_or_else(dump::unreadable);
    let _ = store.add(&build(app, &crash, machine), now);
    let _ = fs::remove_file(&path);
    true
}

/// The person said never: a crash writes no dump. A minidump holds the process's
/// memory (stacks that may hold message text or the session token), so it isn't made
/// at all for someone who said no. Read in the crash callback, so an atomic.
static NEVER: AtomicBool = AtomicBool::new(false);

/// The person's choice changed ([`Store::set_consent`] calls this): the handler follows
/// at once.
pub fn consent_changed(consent: Consent) {
    NEVER.store(consent == Consent::Never, Ordering::Relaxed);
}

/// Whether a crash now may write a dump: not for someone who said never, and not for
/// a panic already reported that is ending the process.
#[cfg_attr(
    not(all(feature = "native", any(target_os = "macos", target_os = "windows"))),
    allow(dead_code)
)]
fn may_write_dump() -> bool {
    !NEVER.load(Ordering::Relaxed) && !crate::panic_hook::panicked()
}

/// Keeps the native handler installed while it lives.
pub struct Handler {
    #[cfg(all(feature = "native", any(target_os = "macos", target_os = "windows")))]
    _inner: crash_handler::CrashHandler,
}

impl Handler {
    /// Report a bad access on this thread as the handler would see a real one, without
    /// ending the process: for tests of the whole path, dump to report.
    #[cfg(all(feature = "native", target_os = "macos"))]
    pub fn simulate_bad_access(&self) {
        // It answers whether the callback took the crash as handled, which ours never
        // does (the system's own handling runs after it): the dump says what happened.
        let _ =
            self._inner
                .simulate_exception(Some(minidump_writer::crash_context::ExceptionInfo {
                    kind: 1,
                    code: 1,
                    subcode: Some(0),
                }));
    }
}

/// Install the native handler, writing to `store`'s dump file. `None` where there's
/// none (Linux, or built without `native`) or it couldn't be installed.
pub fn install(store: &Store) -> Option<Handler> {
    consent_changed(store.consent());
    imp::install(store)
}

#[cfg(all(feature = "native", any(target_os = "macos", target_os = "windows")))]
mod imp {
    use std::fs::File;

    use crash_handler::{CrashContext, CrashEventResult, CrashHandler, make_crash_event};

    use super::Handler;
    use crate::store::Store;

    pub(super) fn install(store: &Store) -> Option<Handler> {
        std::fs::create_dir_all(store.dir()).ok()?;
        let path = store.dump_path();
        // SAFETY: the callback runs in a crashed process. On macOS it runs on the
        // handler's own thread, outside the faulting one; on Windows inside the
        // exception filter. It does only what writing a minidump needs: open one file
        // and let `minidump-writer` fill it. It never panics (errors are dropped) and
        // touches no state the crashing code could hold a lock on: the person's choice
        // and a panic already reported are atomics. The app's last step comes after the
        // dump and promises the same (`last_step::set`).
        #[allow(unsafe_code)]
        let event = unsafe {
            make_crash_event(move |context: &CrashContext| {
                if super::may_write_dump()
                    && let Ok(mut file) = create_private(&path)
                {
                    write(context, &mut file);
                }
                crate::last_step::take();
                // Not handled: the system's own crash handling (Crash Reporter, WER)
                // still runs, and the process ends as it would have.
                CrashEventResult::Handled(false)
            })
        };
        let inner = CrashHandler::attach(event).ok()?;
        Some(Handler { _inner: inner })
    }

    /// The dump file, readable by this user only.
    fn create_private(path: &std::path::Path) -> std::io::Result<File> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        options.open(path)
    }

    /// `minidump-writer` on macOS takes no options: it writes every thread's stack and
    /// registers, 256 bytes around the crashing instruction, the module list, and
    /// system and process information. No heap and no other memory.
    #[cfg(target_os = "macos")]
    fn write(context: &CrashContext, file: &mut File) {
        // The context isn't `Clone`; its parts are plain values.
        let context = CrashContext {
            task: context.task,
            thread: context.thread,
            handler_thread: context.handler_thread,
            exception: context.exception,
        };
        let mut writer =
            minidump_writer::minidump_writer::MinidumpWriter::with_crash_context(context);
        let _ = writer.dump(file);
    }

    /// On Windows the smallest dump: stacks filtered to the pointer values a stack
    /// trace needs, module names without their folders, and no optional data.
    #[cfg(target_os = "windows")]
    fn write(context: &CrashContext, file: &mut File) {
        use minidump_writer::MinidumpType;
        let smallest = MinidumpType::Normal
            | MinidumpType::FilterMemory
            | MinidumpType::FilterModulePaths
            | MinidumpType::WithoutOptionalData;
        let _ = minidump_writer::minidump_writer::MinidumpWriter::dump_crash_context(
            context,
            Some(smallest),
            file,
        );
    }
}

#[cfg(not(all(feature = "native", any(target_os = "macos", target_os = "windows"))))]
mod imp {
    use super::Handler;
    use crate::store::Store;

    pub(super) fn install(_store: &Store) -> Option<Handler> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn an_unreadable_dump_is_deleted_and_says_so() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::at(dir.path());
        let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let (app, machine) = (App::this("0.0.3"), Machine::none());
        assert!(!take_dump(&store, &app, &machine, now), "no dump, nothing");
        fs::write(store.dump_path(), b"MDMP but not really").unwrap_or_else(|e| panic!("{e}"));
        assert!(take_dump(&store, &app, &machine, now));
        assert!(!store.dump_path().exists(), "deleted");
        let pending = store.pending(now);
        assert_eq!(pending.len(), 1);
        assert_eq!(
            pending[0].report.summary,
            "a native crash whose dump couldn't be read"
        );
        assert!(pending[0].report.frames.is_empty());
    }
}
