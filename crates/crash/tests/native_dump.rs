//! The native path end to end on macOS: the real handler writes a minidump of this
//! process, and the report read from it holds nothing from its memory.
#![cfg(all(feature = "native", target_os = "macos"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::SystemTime;

use yapp_crash::native::{install, take_dump};
use yapp_crash::report::App;
use yapp_crash::scrub::Machine;
use yapp_crash::store::Store;
use yapp_protocol::crash::CrashKind;

const MARKER: &[u8] = b"a-message-only-on-this-stack-7f3a";

#[inline(never)]
fn crash_with_marker_on_the_stack(handler: &yapp_crash::native::Handler) {
    let mut on_stack = [0u8; 64];
    on_stack[..MARKER.len()].copy_from_slice(MARKER);
    let on_stack = std::hint::black_box(on_stack);
    handler.simulate_bad_access();
    std::hint::black_box(on_stack);
}

#[test]
fn a_native_summary_holds_no_memory() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path());
    let handler = install(&store).expect("installed");
    crash_with_marker_on_the_stack(&handler);
    drop(handler);
    let dump = std::fs::read(store.dump_path()).expect("a dump was written");
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(store.dump_path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "only this user reads the dump");
    }
    assert!(
        dump.windows(MARKER.len()).any(|w| w == MARKER),
        "the dump holds the stack, so the check below means something"
    );
    let now = SystemTime::now();
    assert!(take_dump(
        &store,
        &App::this("0.0.3"),
        &Machine::this(),
        now
    ));
    assert!(!store.dump_path().exists(), "the dump is deleted");
    let pending = store.pending(now);
    assert_eq!(pending.len(), 1);
    let report = &pending[0].report;
    assert_eq!(report.kind, CrashKind::Native);
    assert_eq!(report.summary, "EXC_BAD_ACCESS (KERN_INVALID_ADDRESS)");
    assert!(!report.frames.is_empty());
    for frame in &report.frames {
        let module_offset = frame
            .split_once("+0x")
            .is_some_and(|(m, off)| !m.is_empty() && off.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(module_offset || frame == "?", "{frame}");
    }
    let bytes = &pending[0].bytes;
    assert!(!bytes.windows(MARKER.len()).any(|w| w == MARKER));
    let home = std::env::var("HOME").unwrap();
    assert!(!String::from_utf8_lossy(bytes).contains(&home));
}
