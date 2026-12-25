//! `yapp-look <steps> <folder>`: does what the steps file says in the app, without a window,
//! and leaves its pictures in the folder (docs/testing-on-screen.md).

#[cfg(not(debug_assertions))]
compile_error!("yapp-look needs a debug build: where things are is known only there");

#[cfg(debug_assertions)]
fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os().skip(1);
    let (Some(steps), Some(out), None) = (args.next(), args.next(), args.next()) else {
        eprintln!("yapp-look <steps file> <folder for the pictures>");
        return std::process::ExitCode::from(2);
    };
    match yapp_gpui::look::run(steps.as_ref(), out.as_ref()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("yapp-look: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
