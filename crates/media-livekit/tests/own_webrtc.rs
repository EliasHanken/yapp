//! Who may build YAPP with a libwebrtc of their own (build/checked.rs), and that no release is.
#![allow(clippy::unwrap_used)]

#[allow(dead_code, reason = "the build scripts use the rest")]
#[path = "../build/checked.rs"]
mod checked;

use std::ffi::OsStr;
use std::path::Path;

fn own(switch: &str, out_dir: &str) -> Result<bool, String> {
    checked::is_own(Some(OsStr::new(switch)), Path::new(out_dir))
}

#[test]
fn only_who_says_so_builds_with_their_own() {
    for profile in ["debug", "release", "dist"] {
        let out = format!("/yapp/target/{profile}/build/yapp-media-livekit/0a1b/out");
        assert_eq!(checked::is_own(None, Path::new(&out)), Ok(false));
        assert_eq!(own("", &out), Ok(false));
    }
    for out in [
        "/yapp/target/debug/build/yapp-media-livekit/0a1b/out",
        "/yapp/target/release/build/yapp-media-livekit-0a1b/out",
        "/dist/build/yapp/target/aarch64-apple-darwin/release/build/yapp-bot-voice/0a1b/out",
    ] {
        assert_eq!(own("1", out), Ok(true), "{out}");
    }
}

#[test]
fn a_release_never_is() {
    for out in [
        "/yapp/target/dist/build/yapp-media-livekit/0a1b/out",
        "/yapp/target/dist/build/yapp-media-livekit-0a1b/out",
        "/yapp/target/x86_64-pc-windows-msvc/dist/build/yapp-media-livekit/0a1b/out",
        "/yapp/target/dist-small/build/yapp-media-livekit/0a1b/out",
    ] {
        let why = own("1", out).unwrap_err();
        assert!(why.contains("YAPP_OWN_WEBRTC"), "{why}");
    }
    // Cargo puts its files elsewhere one day: better no build than a release with it.
    assert!(own("1", "/yapp/target/out/0a1b").is_err());
}

#[test]
fn a_value_that_says_nothing_clear_is_refused() {
    for switch in ["0", "no", "true", " 1"] {
        let why = own(
            switch,
            "/yapp/target/debug/build/yapp-media-livekit/0a1b/out",
        )
        .unwrap_err();
        assert!(why.contains("YAPP_OWN_WEBRTC"), "{why}");
    }
}
