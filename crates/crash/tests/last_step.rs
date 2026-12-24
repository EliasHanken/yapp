//! The app's last step: it's taken after a panic on a thread that ends the app with it, and
//! not after one on another. Alone here, as a process has one last step and one panic hook.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::atomic::{AtomicU32, Ordering};

use yapp_crash::panic_hook::{Reporter, install};
use yapp_crash::report::App;
use yapp_crash::scrub::Machine;
use yapp_crash::store::Store;

static TAKEN: AtomicU32 = AtomicU32::new(0);

#[test]
fn only_a_panic_that_ends_the_app_takes_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path());
    install(Reporter::new(store, App::this("0.0.0"), Machine::none()));
    yapp_crash::last_step::set(|| {
        TAKEN.fetch_add(1, Ordering::SeqCst);
    });
    let panics_on = |name: &str| {
        let thread = std::thread::Builder::new().name(name.into());
        let ended = thread.spawn(|| panic!("for the test")).unwrap().join();
        assert!(ended.is_err());
        TAKEN.load(Ordering::SeqCst)
    };
    assert_eq!(panics_on("yapp-client"), 0);
    assert_eq!(panics_on("main"), 1);
    assert_eq!(panics_on(yapp_crash::last_step::ICON_THREAD), 2);
}
