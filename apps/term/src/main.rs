//! `yapp-term`: shares the terminal it runs in with a YAPP call
//! (docs/plans/2026-12-22-terminal-sharing.md).
//!
//! It starts the person's shell in a terminal of its own and passes everything both ways
//! untouched. Beside that it keeps a second copy of the screen and hands it to the app
//! ([`yapp_terminal::local`]), which shows it to nobody before the person says yes. It has
//! no network code, holds no token and writes nothing to disk.
//!
//! Two processes, so the terminal is put back whatever happens: [`guard`] remembers how the
//! terminal was and waits; [`inside`], its child, does the work. What differs between
//! systems is in [`system`].

mod grid;
mod guard;
mod hide;
mod inside;
mod panes;
mod queue;
#[cfg(any(windows, test))]
mod quote;
mod secrets;
mod share;
mod shell;
mod strings;
#[cfg(unix)]
#[path = "unix/mod.rs"]
mod system;
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod system;
mod title;
#[cfg(any(windows, test))]
mod utf16;

const HELP: &str = "Share this terminal in a YAPP call.

  yapp-term                 start your shell and offer it to YAPP
  yapp-term -- COMMAND ...  the same with a command, say: tmux attach

YAPP asks before anyone sees anything. Leave the shell to stop.
For a YAPP with a data folder of its own, set YAPP_DATA_DIR as it has it.
";

fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os().skip(1);
    match args.next().as_ref().map(|a| a.to_str()) {
        None => guard::run(&[]),
        Some(Some("--")) => guard::run(&args.collect::<Vec<_>>()),
        Some(Some(guard::INSIDE)) => inside::run(&args.collect::<Vec<_>>()),
        Some(Some("--version")) => {
            println!("yapp-term {}", env!("CARGO_PKG_VERSION"));
            std::process::ExitCode::SUCCESS
        }
        Some(Some("--help" | "-h")) => {
            print!("{HELP}");
            std::process::ExitCode::SUCCESS
        }
        Some(_) => {
            eprint!("{HELP}");
            std::process::ExitCode::from(2)
        }
    }
}
