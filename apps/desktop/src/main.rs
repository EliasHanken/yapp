//! The YAPP desktop app, as it's released: all of it is in the library.
// No console window beside it on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    yapp_gpui::run()
}
