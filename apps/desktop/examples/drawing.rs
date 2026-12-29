//! `drawing <fixture>`: what a frame of the chat costs, without a window
//! (docs/benchmarks/README.md, "Drawing without a window"). `drawing lines` does only the
//! lines on a panel, and `drawing page` only writing in a doc, which need no fixture.

fn main() -> Result<(), String> {
    let fixture = std::env::args_os().nth(1).ok_or("which fixture?")?;
    match fixture.to_str() {
        Some("lines") => yapp_gpui::drawing_bench::lines::run(),
        Some("page") => yapp_gpui::drawing_bench::page::run(),
        _ => yapp_gpui::drawing_bench::run(fixture.as_ref()),
    }
}
