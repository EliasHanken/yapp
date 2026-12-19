//! With "never", a native crash writes no dump at all: a minidump holds the process's
//! memory, so it isn't made for someone who said no. Its own test process (the handler
//! is global).
#![cfg(all(feature = "native", target_os = "macos"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use yapp_crash::native::install;
use yapp_crash::store::{Consent, Store};

#[test]
fn no_dump_is_written_for_someone_who_said_never() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path());
    store.set_consent(Consent::Never).unwrap();
    let handler = install(&store).expect("installed");
    handler.simulate_bad_access();
    assert!(!store.dump_path().exists(), "never: no dump");
    // Choosing again while the app runs takes effect at once.
    store.set_consent(Consent::Ask).unwrap();
    handler.simulate_bad_access();
    assert!(store.dump_path().exists(), "ask: the dump is written");
    store.set_consent(Consent::Never).unwrap();
    assert!(
        !store.dump_path().exists(),
        "never deletes a dump left behind"
    );
}
