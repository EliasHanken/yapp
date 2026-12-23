//! Refuses to build against a libwebrtc that scripts/libwebrtc.sh didn't check.
//!
//! The `livekit` crate links the prebuilt libwebrtc in `LK_CUSTOM_WEBRTC`
//! (.cargo/config.toml). Upstream's build script downloads a missing one without checking a
//! hash; ours stops instead (third_party/README.md). scripts/libwebrtc.sh downloads it,
//! checks it against scripts/libwebrtc.sha256 and leaves a `.sha256` stamp; without a stamp that matches the
//! table, this fails the build, so nothing unchecked is ever linked into the app.
//!
//! It also looks for the Opus functions that voice messages call in there
//! (third_party/webrtc-sys/src/opus_codec.cpp). libwebrtc makes no promise about them,
//! and a linker would say it at the very end, at length.

#[path = "build/archive.rs"]
mod archive;

use std::path::PathBuf;

/// The libopus functions our bridge calls.
const OPUS: &[&str] = &[
    "opus_encoder_create",
    "opus_encoder_ctl",
    "opus_encoder_destroy",
    "opus_encode",
    "opus_decoder_create",
    "opus_decoder_ctl",
    "opus_decoder_destroy",
    "opus_decode",
    "opus_packet_get_nb_samples",
    "opus_strerror",
];

fn main() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let table = manifest.join("../../scripts/libwebrtc.sha256");
    println!("cargo:rerun-if-changed={}", table.display());
    println!("cargo:rerun-if-env-changed=LK_CUSTOM_WEBRTC");
    if let Err(why) = check(&table) {
        // Shown by cargo as the build script's error.
        eprintln!(
            "libwebrtc isn't the checked copy: {why}.\n\
             Run scripts/libwebrtc.sh (it downloads, checks and unpacks it, and replaces a \
             copy cargo fetched by itself), then build again."
        );
        std::process::exit(1);
    }
    println!("cargo:rerun-if-changed=build/archive.rs");
    if let Err(why) = check_opus() {
        eprintln!(
            "libwebrtc's own Opus can't be used here: {why}.\n\
             Voice messages encode and decode with it (\"Format\" in \
             docs/plans/2026-12-22-voice-messages.md says what the other way is)."
        );
        std::process::exit(1);
    }
}

/// Whether the library we link has every function of [`OPUS`].
fn check_opus() -> Result<(), String> {
    let dir = std::env::var_os("LK_CUSTOM_WEBRTC").ok_or("LK_CUSTOM_WEBRTC isn't set")?;
    let windows = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    let name = if windows { "webrtc.lib" } else { "libwebrtc.a" };
    let path = PathBuf::from(dir).join("lib").join(name);
    let said = |e: std::io::Error| format!("reading {}: {e}", path.display());
    let mut library = std::fs::File::open(&path).map_err(said)?;
    match archive::missing(&mut library, OPUS).map_err(said)? {
        Some(missing) if missing.is_empty() => Ok(()),
        Some(missing) => Err(format!(
            "{} doesn't have {}",
            path.display(),
            missing.join(", ")
        )),
        // The linker reads the library's files themselves, so this may still work.
        None => {
            println!(
                "cargo:warning={} has no list of its functions: whether it has Opus shows \
                 when linking",
                path.display()
            );
            Ok(())
        }
    }
}

fn check(table: &std::path::Path) -> Result<(), String> {
    let dir = std::env::var_os("LK_CUSTOM_WEBRTC")
        .ok_or("LK_CUSTOM_WEBRTC isn't set (.cargo/config.toml sets it)")?;
    let stamp = PathBuf::from(dir).join(".sha256");
    println!("cargo:rerun-if-changed={}", stamp.display());

    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let triple = match (os.as_str(), arch.as_str()) {
        ("macos", "aarch64") => "mac-arm64-release",
        ("macos", "x86_64") => "mac-x64-release",
        ("linux", "x86_64") => "linux-x64-release",
        ("linux", "aarch64") => "linux-arm64-release",
        ("windows", "x86_64") => "win-x64-release",
        _ => return Err(format!("no prebuilt libwebrtc is pinned for {os} {arch}")),
    };
    let zip = format!("webrtc-{triple}.zip");
    let table = std::fs::read_to_string(table).map_err(|e| format!("reading the table: {e}"))?;
    let expected = table
        .lines()
        .filter_map(|line| line.split_once("  "))
        .find(|(_, name)| name.trim() == zip)
        .map(|(sha, _)| sha.trim())
        .ok_or_else(|| format!("scripts/libwebrtc.sha256 has no line for {zip}"))?;
    let stamped =
        std::fs::read_to_string(&stamp).map_err(|_| format!("{} is missing", stamp.display()))?;
    if stamped.trim() != expected {
        return Err(format!(
            "{} doesn't match {zip}'s pinned SHA-256",
            stamp.display()
        ));
    }
    Ok(())
}
