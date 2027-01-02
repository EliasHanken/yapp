//! Crash reports (beta slice 8, docs/plans/2026-12-18-beta-slice8.md): what a report may
//! hold, and scrubbing text of anything personal before it's written or stored. The app
//! scrubs when it writes a report; the server scrubs again what it receives, so a
//! modified app can't store a secret in plain text through it.

pub mod dump;
pub mod last_step;
pub mod native;
pub mod panic_hook;
pub mod paths;
pub mod report;
pub mod scrub;
pub mod store;
mod thread;
