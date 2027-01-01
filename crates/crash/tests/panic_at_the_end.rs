//! A panic while the app ends, on a thread whose own things are gone already: it's reported, as
//! the hook doesn't break over it. It ends its process, so this starts itself once more for it.
#![allow(unsafe_code)] // To be called by the system as the process ends.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::process::Command;
use std::time::SystemTime;

use yapp_crash::panic_hook::{Reporter, install};
use yapp_crash::report::App;
use yapp_crash::scrub::Machine;
use yapp_crash::store::Store;

const FOLDER: &str = "YAPP_TEST_PANIC_AT_THE_END";

unsafe extern "C" {
    fn atexit(then: extern "C" fn()) -> i32;
    fn exit(code: i32) -> !;
}

extern "C" fn breaks() {
    panic!("too late");
}

#[test]
fn a_panic_at_the_very_end_is_reported() {
    if let Some(folder) = std::env::var_os(FOLDER) {
        let store = Store::at(std::path::Path::new(&folder));
        install(Reporter::new(store, App::this("0.0.0"), Machine::none()));
        // SAFETY: a function of the right shape that stays for good, and the end that asks for
        // it, which Rust's own doesn't on Windows.
        unsafe {
            assert_eq!(atexit(breaks), 0);
            exit(0);
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let ended = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_panic_at_the_very_end_is_reported"])
        .arg("--nocapture")
        .env(FOLDER, dir.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&ended.stderr);
    assert!(!ended.status.success(), "it ends in a crash: {said}");
    assert!(said.contains("too late"), "{said}");
    let reports = Store::at(dir.path()).pending(SystemTime::now());
    // A second one says that it couldn't go any further from there.
    let told = reports.iter().any(|one| one.report.summary == "too late");
    assert!(told, "{said}");
}
