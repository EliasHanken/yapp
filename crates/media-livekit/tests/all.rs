//! The call engine's tests, one module a file, in one binary: each binary is linked on its own,
//! and LiveKit's library with it. Run one file's with
//! `cargo test -p yapp-media-livekit --test media_livekit time_out::`.
//!
//! A file that needs the whole process is a binary of its own instead: a `[[test]]` in
//! Cargo.toml, which says why.
#![allow(clippy::unwrap_used, clippy::expect_used)]
// Two have a copy of the server's helpers or of some of these.
#![allow(clippy::duplicate_mod)]

mod support;

mod audio_source;
mod bot_speaks;
mod calls;
mod camera;
mod echo_of_two_sides;
mod meter_cost;
mod multi_user;
mod mute_cost;
mod opus_codec;
mod over_servers;
mod own_webrtc;
mod person_volume;
mod share_bench;
mod share_grant;
mod sharing;
mod speaking;
mod stats_report;
mod stereo;
mod switch_share;
mod terminal;
mod terminal_apps;
mod time_out;
mod tone;
mod voice_bitrate;
mod windows_call;

/// One test with a call at a time: each test's server takes out everyone in the LiveKit who has
/// no seat with it, the other tests' people too. So each test stops its server before it ends:
/// what a test leaves running goes on until its database is deleted, beside the next test.
async fn one_call() -> tokio::sync::MutexGuard<'static, ()> {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    ONE.lock().await
}

/// A test file missing above would never run, and nothing else would say so.
#[test]
fn every_test_file_runs() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let here = include_str!("all.rs");
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    for entry in std::fs::read_dir(dir.join("tests")).unwrap() {
        let file = entry.unwrap().file_name().into_string().unwrap();
        let Some(name) = file.strip_suffix(".rs") else {
            continue;
        };
        assert!(
            name == "all"
                || here.lines().any(|l| l == format!("mod {name};"))
                || manifest.lines().any(|l| l == format!("name = \"{name}\"")),
            "tests/{file} never runs: add `mod {name};` to tests/all.rs"
        );
    }
}
