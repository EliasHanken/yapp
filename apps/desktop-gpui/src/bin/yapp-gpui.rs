//! The YAPP desktop app: all of it is in the library.
// Same as yapp-tauri: no console window for Windows release builds (UX, launch parity).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    yapp_gpui::run()
}
