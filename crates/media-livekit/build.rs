//! Refuses to build against a libwebrtc that scripts/libwebrtc.sh didn't check.
//!
//! The `livekit` crate links the prebuilt libwebrtc in `LK_CUSTOM_WEBRTC`
//! (.cargo/config.toml). When that folder is missing, its build script downloads the zip
//! into it without checking a hash. scripts/libwebrtc.sh downloads it, checks it against
//! scripts/libwebrtc.sha256 and leaves a `.sha256` stamp; without a stamp that matches the
//! table, this fails the build, so nothing unchecked is ever linked into the app.

use std::path::PathBuf;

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
