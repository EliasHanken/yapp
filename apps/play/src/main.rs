//! `yapp-play`, the Play box (ADR-0019, docs/plans/2026-12-24-play-box.md). The app starts it
//! to play one game, and tells it when to draw; what the game wants drawn goes back. What
//! they say to each other is in `yapp_box_game::link`.
//!
//! A game is a stranger's code, and two walls stand around it:
//!
//! - [`half`]: Wasmtime. A game is WebAssembly: it reaches its own memory and the one
//!   function we give it, and has only so much memory and so much time.
//! - [`system`]: the system's own sandbox, up before the first byte of a game is read. If a
//!   game got out of the first wall, this program can't open a file, a connection or another
//!   program either, and has nothing the app had open.
//!
//! [`guard`] watches the whole from a thread of its own, for what Wasmtime doesn't limit.
//! [`round`] plays: it runs the game's rules on time and lets its screen draw.

mod drawn;
mod guard;
mod half;
mod round;
#[cfg(target_os = "macos")]
#[path = "system/mac.rs"]
mod system;
#[cfg(not(target_os = "macos"))]
#[path = "system/other.rs"]
mod system;

use std::io::{self, Write as _};

use yapp_box_game::link::{Ask, End, MAX_TELL, Tell, VERSION, packed};

use half::Fault;
use round::Round;

fn main() {
    let end = match play() {
        Ok(end) => end,
        Err(fault) => {
            explain(&fault.why);
            fault.end
        }
    };
    system::leave(end)
}

/// Tell whoever made the game why it ended. The app takes only the beginning, and cleans it.
fn explain(why: &str) {
    // The app may have stopped listening.
    let _ = writeln!(io::stderr(), "{why}");
}

fn play() -> Result<End, Fault> {
    // First of all, before there is a thread or anything open that is our own.
    if let Err(why) = system::wall() {
        return Err(Fault::new(End::NoWall, why));
    }
    guard::stand();
    let mut from = io::stdin().lock();
    if !tell(&Tell::Ready { version: VERSION })? {
        return Ok(End::Closed);
    }
    let mut round = match asked(&mut from)? {
        Some(Ask::Open(open)) => Round::open(open)?,
        Some(Ask::Draw(_)) => return Err(Fault::new(End::Crashed, "no game to draw")),
        None => return Ok(End::Closed),
    };
    if !tell(&Tell::Opened)? {
        return Ok(End::Closed);
    }
    loop {
        let picture = match asked(&mut from)? {
            Some(Ask::Draw(draw)) => round.draw(draw)?,
            Some(Ask::Open(_)) => return Err(Fault::new(End::Crashed, "a second game")),
            None => return Ok(End::Closed),
        };
        if !tell(&Tell::Picture(picture))? {
            return Ok(End::Closed);
        }
    }
}

fn asked(from: &mut impl io::Read) -> Result<Option<Ask>, Fault> {
    Ask::read(from).map_err(|e| Fault::new(End::Crashed, format!("reading from the app: {e}")))
}

/// Say it to the app. False when it's gone.
fn tell(what: &Tell) -> Result<bool, Fault> {
    let message = packed(what);
    if message.len() > MAX_TELL + 4 {
        return Err(Fault::new(End::TooMuch, "a picture of more than 256 KiB"));
    }
    let mut to = io::stdout().lock();
    let sent = to.write_all(&message).and_then(|()| to.flush());
    Ok(sent.is_ok())
}
