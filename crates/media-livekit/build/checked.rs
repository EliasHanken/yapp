//! For the build scripts of what links libwebrtc: this crate's and `yapp-bot-voice`'s.

use std::path::Path;

/// Whether the libwebrtc in `LK_CUSTOM_WEBRTC` is the one `table` has the hash of.
pub fn check(table: &Path) -> Result<(), String> {
    let dir = std::env::var_os("LK_CUSTOM_WEBRTC")
        .ok_or("LK_CUSTOM_WEBRTC isn't set (.cargo/config.toml sets it)")?;
    let stamp = Path::new(&dir).join(".sha256");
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
