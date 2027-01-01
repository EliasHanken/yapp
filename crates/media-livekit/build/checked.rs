//! For the build scripts of what links libwebrtc: this crate's and `yapp-bot-voice`'s.

use std::ffi::OsStr;
use std::path::Path;

/// "I built this libwebrtc myself": a person sets it to 1 by hand (docs/development.md). Nothing in
/// the repository sets it, which packaging/check.sh looks after.
const OWN: &str = "YAPP_OWN_WEBRTC";

/// Whether the person says that the libwebrtc is their own. Never for what we release, which is
/// built with the profile `dist`. Cargo tells a build script's profile only by the folder that
/// `out_dir` is in, `<profile>/build/…`.
pub fn is_own(switch: Option<&OsStr>, out_dir: &Path) -> Result<bool, String> {
    let Some(switch) = switch.filter(|switch| !switch.is_empty()) else {
        return Ok(false);
    };
    if switch != "1" {
        return Err(format!("{OWN} is 1 or isn't set"));
    }
    let folders: Vec<_> = out_dir.iter().collect();
    let profile = folders
        .iter()
        .rposition(|folder| *folder == "build")
        .and_then(|build| folders.get(build.checked_sub(1)?))
        .ok_or_else(|| format!("{OWN} is set, and {} names no profile", out_dir.display()))?;
    if profile.to_string_lossy().starts_with("dist") {
        return Err(format!(
            "{OWN} is set, and a release is never built with somebody's own. Leave it out, or \
             build for yourself with --release"
        ));
    }
    Ok(true)
}

/// Whether the libwebrtc in `LK_CUSTOM_WEBRTC` is the one `table` has the hash of, or the
/// person's own.
pub fn check(table: &Path) -> Result<(), String> {
    let dir = std::env::var_os("LK_CUSTOM_WEBRTC")
        .ok_or("LK_CUSTOM_WEBRTC isn't set (.cargo/config.toml sets it)")?;
    println!("cargo:rerun-if-env-changed={OWN}");
    let out_dir = std::env::var_os("OUT_DIR").unwrap_or_default();
    if is_own(std::env::var_os(OWN).as_deref(), Path::new(&out_dir))? {
        println!(
            "cargo:warning={OWN}: built with {}, which nobody checked",
            Path::new(&dir).display()
        );
        return Ok(());
    }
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
