//! `drawing <fixture>`: what a frame of the chat costs, without a window
//! (docs/benchmarks/README.md, "Drawing without a window").

fn main() -> Result<(), String> {
    let fixture = std::env::args_os().nth(1).ok_or("which fixture?")?;
    yapp_gpui::drawing_bench::run(fixture.as_ref())
}
