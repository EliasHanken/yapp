//! Crash reports in the app (beta slice 8): the panic hook and the native handler,
//! installed first thing, a native crash's dump read at the next launch, and the
//! device's `crash-reports/` folder. What a report holds, and the store, live in
//! `yapp-crash`; sending lives in client-core; the shell offers waiting reports
//! (`crash_offer`), and Settings › Privacy holds the choice.

use std::time::SystemTime;

use yapp_crash::native::{self, Handler};
use yapp_crash::panic_hook::{Reporter, install};
use yapp_crash::report::App;
use yapp_crash::scrub::Machine;
use yapp_crash::store::Store;
use yapp_media_livekit::soundboard::READING;

use crate::bridge;

/// The device's crash report folder, beside the rest of the app's data.
pub fn store() -> Option<Store> {
    bridge::data_dir()
        .ok()
        .map(|dir| Store::at(dir.join("crash-reports")))
}

/// Start crash reporting: keep a native crash's dump from the last run as a report
/// (deleting the dump), then install the panic hook and the native handler. The handler
/// stays while the returned value lives. Without a data folder there's nowhere to keep a
/// report, so crashes are only logged, as before.
pub fn start() -> Option<Handler> {
    let store = store()?;
    let (app, machine) = (App::this(env!("CARGO_PKG_VERSION")), Machine::this());
    native::take_dump(&store, &app, &machine, SystemTime::now());
    let handler = native::install(&store);
    install(Reporter::new(store, app, machine).leaving_out(&[READING]));
    handler
}

/// "Crash now (dev)": end the app the way a bug would, to try the reports out. Only in
/// development builds.
#[cfg(debug_assertions)]
pub mod dev {
    /// A Rust panic on the main thread.
    pub fn panic_now() -> ! {
        panic!("Crash now (dev): a test panic from Settings › Privacy");
    }

    /// A native crash: the process aborts, which the native handler writes a dump for.
    pub fn native_fault_now() -> ! {
        std::process::abort()
    }
}
