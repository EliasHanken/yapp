//! Linking the app small on Linux, and with its icon on Windows.
//!
//! Identical functions are kept once (`--icf=all`). Windows' linker does that already, and
//! so does macOS's; on Linux it has to be asked. It is worth about 1.5 MB
//! (docs/research/app-size.md). Only where rustc links with its own LLD: GNU ld doesn't
//! know the option.
//!
//! On Windows the icon is part of the program (`assets/app-icon/`): the taskbar, the Start
//! menu and Explorer read it there. The tests get it too, so one can check it's in.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target = |key, value: &str| std::env::var(key).is_ok_and(|v| v == value);
    if target("CARGO_CFG_TARGET_OS", "linux")
        && target("CARGO_CFG_TARGET_ARCH", "x86_64")
        && target("CARGO_CFG_TARGET_ENV", "gnu")
    {
        println!("cargo:rustc-link-arg-bins=-Wl,--icf=all");
    }
    if target("CARGO_CFG_TARGET_OS", "windows") {
        println!("cargo:rerun-if-changed=assets/app-icon/yapp.rc");
        println!("cargo:rerun-if-changed=assets/app-icon/yapp.ico");
        embed_resource::compile_for_everything("assets/app-icon/yapp.rc", embed_resource::NONE)
            .manifest_required()
            .expect("the app's icon builds");
    }
}
