//! The real panic hook, in its own test process (it's global).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::SystemTime;

use yapp_crash::panic_hook::{Reporter, install, panicked};
use yapp_crash::report::App;
use yapp_crash::scrub::Machine;
use yapp_crash::store::Store;
use yapp_protocol::crash::CrashKind;

#[inline(never)]
fn open_channel(secret: &str) {
    panic!("could not open \"{secret}\" for alice at 10.0.0.7");
}

#[test]
fn a_panic_report_holds_location_message_and_function_names_only() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path());
    let machine = Machine {
        home: None,
        user: Some("alice".into()),
        host: None,
    };
    let reporter = Reporter::new(store.clone(), App::this("0.0.3"), machine);
    install(reporter.leaving_out(&["reading"]));
    // Whoever started this one catches its panics: nothing closed.
    let caught = std::thread::Builder::new()
        .name("reading".into())
        .spawn(|| open_channel("a file"))
        .unwrap();
    assert!(caught.join().is_err());
    assert_eq!(store.pending(SystemTime::now()).len(), 0);
    assert!(!panicked(), "a crash after it is one of its own");
    let thread = std::thread::Builder::new()
        .name("sync".into())
        .spawn(|| open_channel("my secret message"))
        .unwrap();
    assert!(thread.join().is_err());
    assert!(panicked());
    let pending = store.pending(SystemTime::now());
    assert_eq!(pending.len(), 1);
    let report = &pending[0].report;
    assert_eq!(report.kind, CrashKind::Panic);
    assert_eq!(report.summary, "could not open \"…\" for <user> at <ip>");
    assert_eq!(report.thread.as_deref(), Some("sync"));
    let location = report.location.as_deref().unwrap();
    assert!(
        location.starts_with("crates/crash/tests/panic_hook.rs:"),
        "{location}"
    );
    assert!(
        report.frames.iter().any(|f| f.ends_with("open_channel")),
        "{:?}",
        report.frames
    );
    for frame in &report.frames {
        assert!(!frame.contains("0x"), "an address in {frame}");
        assert!(!frame.starts_with("std::panicking"), "{frame}");
    }
    let text = String::from_utf8(pending[0].bytes.clone()).unwrap();
    assert!(
        !text.contains("secret") && !text.contains("alice"),
        "{text}"
    );
}
