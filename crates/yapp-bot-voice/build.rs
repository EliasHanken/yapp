//! Refuses to build against a libwebrtc that scripts/libwebrtc.sh didn't check, as
//! crates/media-livekit does: a bot is built without that crate.

#[path = "../media-livekit/build/checked.rs"]
mod checked;

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=../media-livekit/build/checked.rs");
    println!("cargo:rerun-if-changed=../../scripts/libwebrtc.sha256");
    println!("cargo:rerun-if-env-changed=LK_CUSTOM_WEBRTC");
    if let Err(why) = checked::check(Path::new("../../scripts/libwebrtc.sha256")) {
        // Shown by cargo as the build script's error.
        eprintln!(
            "libwebrtc isn't the checked copy: {why}.\n\
             Run scripts/libwebrtc.sh, then build again."
        );
        std::process::exit(1);
    }
}
