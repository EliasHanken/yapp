//! A trial, never shipped (issue #709): can a web page's picture, the pointer and the keys be in
//! another program's window on Windows, while the page stays in its own process?
//!
//! One file, two programs. The first stands in for YAPP: a window drawn as GPUI draws its own,
//! with a place for a game (`app.rs`). It starts the second, which has the page in WebView2 and
//! no window anybody sees (`page.rs`), and gets one thing from it: a handle to a picture that
//! Windows puts on the screen. `measure.rs` presses, looks at the screen, and says what held.
//!
//! ```text
//! cargo build -p yapp-game --example inside_windows
//! inside_windows.exe            measures for a minute, then stays open to be played with
//! inside_windows.exe --measure  measures and ends, with an error if something didn't hold
//! ```
//! The answers and the pictures go to a folder beside it, `game-trial`.

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod draw;
#[cfg(windows)]
mod measure;
#[cfg(windows)]
#[path = "../../src/nowhere.rs"]
mod nowhere;
#[cfg(windows)]
mod page;
#[cfg(windows)]
mod screen;
#[cfg(windows)]
#[path = "../../src/locks/settings.rs"]
mod settings;

/// `nowhere` tells the real trial of each caller. Here nobody listens.
#[cfg(all(windows, feature = "trial"))]
mod trial {
    pub fn line(_: &str) {}
}

#[cfg(windows)]
fn main() {
    let word = std::env::args().nth(1);
    let done = match word.as_deref() {
        Some("page") => page::run(),
        _ => app::run(word.as_deref() == Some("--measure")),
    };
    if let Err(why) = done {
        // The app reads this line from the page's program; a person reads it from the app's.
        println!("error {why}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    println!("This trial is for Windows.");
}
