//! `yapp-game`: the window of a web game (ADR-0021). One page, in the system's own web view, in
//! a process of its own. The app starts it and they talk over a pipe ([`link`]). It gets no
//! token, no session, no name of a person, and no folder but the games' own.
//!
//! Four walls stand round the page: the content policy ([`page`]), and in [`locks`] the web
//! view's block list, its engine's switches and a proxy that leads nowhere. If one can't be put
//! up, the game doesn't open.

#![cfg_attr(windows, windows_subsystem = "windows")]

// Its walls can be switched off, so it never ships.
#[cfg(all(feature = "trial", not(debug_assertions)))]
compile_error!("the `trial` feature is for debug builds alone");

#[cfg(any(target_os = "macos", windows, test))]
mod busy;
#[cfg(any(target_os = "macos", windows, test))]
mod hands;
#[cfg(any(target_os = "macos", windows))]
mod kept;
#[cfg(any(target_os = "macos", windows))]
mod locks;
#[cfg(any(target_os = "macos", windows, test))]
mod memory;
#[cfg(any(target_os = "macos", windows))]
mod nowhere;
#[cfg(any(target_os = "macos", windows))]
mod page;
#[cfg(any(target_os = "macos", windows, test))]
mod talk;
#[cfg(feature = "trial")]
mod trial;
#[cfg(any(target_os = "macos", windows))]
mod window;

use std::io::{BufRead as _, IsTerminal as _, Read as _, Write as _};

use yapp_web_game::link::{self, End, Start, Tell};

fn main() {
    #[cfg(feature = "trial")]
    if trial::packed() {
        return;
    }
    let mut from = std::io::stdin().lock();
    let mut line = String::new();
    let read = match from.is_terminal() {
        true => Ok(0),
        false => (&mut from).take(link::LONGEST_START).read_line(&mut line),
    };
    let Some(start) = read.ok().and_then(|_| Start::from_line(&line)) else {
        eprintln!("yapp-game is started by YAPP, to play a game.");
        std::process::exit(2);
    };
    #[cfg(any(target_os = "macos", windows))]
    match start {
        Start::Play(play) => window::play(play, from),
        Start::Forget { store, stores } => window::forget(store, &stores),
    }
    // Its web view is often missing, and its walls are untried.
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        drop(start);
        ended(End::OldSystem, "games don't open on this system yet");
    }
}

/// Tell the app.
fn say(tell: Tell) {
    let mut out = std::io::stdout().lock();
    // The app may be gone: the closed pipe ends us a moment later.
    let _ = out
        .write_all(tell.to_line().as_bytes())
        .and_then(|()| out.flush());
}

/// Say why there is no game, for the app and, in more words, for the log.
fn ended(end: End, why: &str) {
    if end != End::Closed {
        eprintln!("yapp-game: {end}: {why}");
    }
    say(Tell::Ended(end));
}
