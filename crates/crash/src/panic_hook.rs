//! The panic hook: a panic anywhere in the app becomes a report in the store, written
//! already scrubbed, once per bug per run. The previous hook still runs after it, so
//! the panic is logged as before.

use std::collections::HashSet;
use std::panic::PanicHookInfo;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use yapp_protocol::crash::CrashKind;

use crate::report::{App, Crash, build};
use crate::scrub::Machine;
use crate::store::Store;

/// Most frames a panic report keeps.
const MAX_FRAMES: usize = 48;

/// Writes reports for one run of the app.
#[derive(Debug)]
pub struct Reporter {
    store: Store,
    app: App,
    machine: Machine,
    /// Fingerprints already written this run: a panic in a loop is one report.
    seen: Mutex<HashSet<String>>,
}

impl Reporter {
    pub fn new(store: Store, app: App, machine: Machine) -> Reporter {
        Reporter {
            store,
            app,
            machine,
            seen: Mutex::default(),
        }
    }

    /// Write `crash` unless the same bug was written this run. Never panics: it runs
    /// inside the panic hook.
    pub fn record(&self, crash: &Crash, now: SystemTime) {
        let report = build(&self.app, crash, &self.machine);
        let mut seen = self.seen.lock().unwrap_or_else(|p| p.into_inner());
        if seen.insert(report.fingerprint.clone()) {
            let _ = self.store.add(&report, now);
        }
    }
}

/// When the last panic was reported, in seconds since 1970 (0: none yet).
static LAST_PANIC: AtomicU64 = AtomicU64::new(0);

/// How soon after a panic a native crash is taken to be that panic ending the process
/// (a panic that can't unwind aborts at once).
const PANIC_THEN_ABORT: Duration = Duration::from_secs(5);

/// Whether a panic was reported just now: the native handler then writes no dump, so
/// one bug is one report.
pub fn panicked() -> bool {
    let at = LAST_PANIC.load(Ordering::Relaxed);
    at != 0 && seconds_now().saturating_sub(at) <= PANIC_THEN_ABORT.as_secs()
}

fn seconds_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Install the hook for this process, in front of the one already installed.
pub fn install(reporter: Reporter) {
    let reporter = Arc::new(reporter);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        LAST_PANIC.store(seconds_now(), Ordering::Relaxed);
        reporter.record(&crash_of(info), SystemTime::now());
        previous(info);
    }));
}

/// What a panic says: its message, where, on which thread, and the functions it passed
/// through (names only, no addresses).
fn crash_of(info: &PanicHookInfo<'_>) -> Crash {
    let payload = info.payload();
    let summary = payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic without a message".into());
    Crash {
        kind: CrashKind::Panic,
        summary,
        location: info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())),
        thread: std::thread::current().name().map(str::to_owned),
        frames: frames(),
    }
}

/// The current stack's function names, innermost first, from where the panic began:
/// the hook's own frames and std's panic machinery are left out.
fn frames() -> Vec<String> {
    let mut names = Vec::new();
    backtrace::trace(|frame| {
        backtrace::resolve_frame(frame, |symbol| {
            if let Some(name) = symbol.name() {
                names.push(without_hash(&name.to_string()));
            }
        });
        names.len() < MAX_FRAMES * 2
    });
    let start = names
        .iter()
        .rposition(|n| is_panic_machinery(n))
        .map_or(0, |at| at + 1);
    names
        .into_iter()
        .skip(start)
        .filter(|n| !n.starts_with("std::rt::") && !n.starts_with("std::sys::"))
        .take(MAX_FRAMES)
        .collect()
}

fn is_panic_machinery(name: &str) -> bool {
    name.starts_with("std::panicking::")
        || name.starts_with("core::panicking::")
        || name.starts_with("std::panic::")
        || name.starts_with("core::panic::")
        || name.starts_with("rust_begin_unwind")
        || name.starts_with("__rustc::rust_begin_unwind")
        || name.starts_with("backtrace::")
        || name.starts_with("yapp_crash::")
        || (name.starts_with("std::") && name.contains("::{{closure}}"))
}

/// `yapp_gpui::shell::select::h1a2b3c4d5e6f7a8b` without its build hash.
fn without_hash(name: &str) -> String {
    match name.rsplit_once("::h") {
        Some((path, hash)) if hash.len() == 16 && hash.chars().all(|c| c.is_ascii_hexdigit()) => {
            path.to_owned()
        }
        _ => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn one_report_per_fingerprint_per_run() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::at(dir.path());
        let reporter = Reporter::new(store.clone(), App::this("0.0.3"), Machine::none());
        let crash = |at: &str| Crash {
            kind: CrashKind::Panic,
            summary: "boom".into(),
            location: Some(at.into()),
            thread: None,
            frames: Vec::new(),
        };
        let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        for n in 0..3 {
            reporter.record(&crash("apps/a.rs:1:1"), now + Duration::from_millis(n));
        }
        reporter.record(&crash("apps/b.rs:2:2"), now + Duration::from_millis(9));
        assert_eq!(store.pending(now).len(), 2);
    }

    #[test]
    fn build_hashes_are_dropped_from_names() {
        assert_eq!(
            without_hash("yapp_gpui::shell::select::h1a2b3c4d5e6f7a8b"),
            "yapp_gpui::shell::select"
        );
        assert_eq!(without_hash("main"), "main");
        assert_eq!(without_hash("a::hello"), "a::hello");
    }
}
