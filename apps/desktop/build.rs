//! Linking the app small on Linux.
//!
//! Identical functions are kept once (`--icf=all`). Windows' linker does that already, and
//! so does macOS's; on Linux it has to be asked. It is worth about 1.5 MB
//! (docs/research/app-size.md). Only where rustc links with its own LLD: GNU ld doesn't
//! know the option.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target = |key, value: &str| std::env::var(key).is_ok_and(|v| v == value);
    if target("CARGO_CFG_TARGET_OS", "linux")
        && target("CARGO_CFG_TARGET_ARCH", "x86_64")
        && target("CARGO_CFG_TARGET_ENV", "gnu")
    {
        println!("cargo:rustc-link-arg-bins=-Wl,--icf=all");
    }
}
