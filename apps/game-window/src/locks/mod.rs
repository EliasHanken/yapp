//! Each system's web view and its locks. One file for each system, with the same functions.

use std::net::SocketAddr;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::event_loop::EventLoopProxy;
use winit::window::Window;
use yapp_web_game::package::Package;

use crate::window::{Event, Limits};

#[cfg(target_os = "macos")]
mod mac;
#[cfg(any(windows, test))]
mod settings;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(windows)]
pub use windows::*;

#[cfg(any(windows, test))]
mod keys;

pub type TellWindow = Rc<dyn Fn(Event)>;

/// What a game's web view is made with.
pub struct Opening<'a> {
    pub window: &'a Window,
    pub store: &'a Store,
    pub package: &'a Arc<Package>,
    /// The proxy that leads nowhere, unless the walls are down.
    pub nowhere: Option<SocketAddr>,
    pub limits: Limits,
    /// It takes the keys as it opens.
    pub focused: bool,
    pub to_loop: &'a EventLoopProxy<Event>,
}

/// What somebody can answer about a page that doesn't.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Wait,
    Close,
}

impl Answer {
    pub fn other(self) -> Answer {
        match self {
            Answer::Wait => Answer::Close,
            Answer::Close => Answer::Wait,
        }
    }
}

/// Takes what a page posted through `yapp`: its text, or why there is none to read.
pub type Posts = Rc<dyn Fn(Result<String, yapp_web_game::link::talk::Refused>)>;

/// How long the browser of a window just closed may keep a game's folder. Until it's gone
/// WebView2 opens no other there, as each window's proxy, and so its settings, differ. On a
/// Mac nothing is in the way.
pub const CLOSING: Duration = Duration::from_secs(if cfg!(windows) { 5 } else { 0 });

/// Done once the page knows it's hidden, which is when many a game saves, and all it saved
/// before has reached the process that keeps it: a look into each
/// of its databases waits for everything written there earlier, and those looks go the same
/// way as its other saves.
const SAVED: &str = "
    const done = (asked) => new Promise((go) => {
        asked.onsuccess = asked.oncomplete = asked.onerror = asked.onabort = () => go(asked.result);
        asked.onupgradeneeded = () => asked.transaction.abort();
    });
    if (!document.hidden) {
        await new Promise((go) => document.addEventListener('visibilitychange', go, { once: true }));
    }
    for (const { name } of await indexedDB.databases()) {
        const database = await done(indexedDB.open(name));
        if (database?.objectStoreNames.length) {
            await done(database.transaction(database.objectStoreNames));
        }
        database?.close();
    }";

/// How long one [`turn`] of the system's own events lasts at most.
const TURN: Duration = Duration::from_millis(20);

/// Try `go` again until it works, for `most`; then its last error counts.
pub fn patiently<T, E>(most: Duration, mut go: impl FnMut() -> Result<T, E>) -> Result<T, E> {
    let end = Instant::now() + most;
    loop {
        match go() {
            Err(_) if Instant::now() < end => std::thread::sleep(Duration::from_millis(100)),
            done => return done,
        }
    }
}

/// The memory this window and its web view take, all their processes together.
pub fn size(locks: &Locks) -> u64 {
    locks.size() + footprint(std::process::id()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_tries_again_only_for_so_long() {
        let tries = |most, works_at| {
            let mut tried = 0;
            let done = patiently(most, || {
                tried += 1;
                if tried == works_at {
                    Ok(tried)
                } else {
                    Err(tried)
                }
            });
            (done, tried)
        };
        assert_eq!(tries(Duration::from_secs(60), 3), (Ok(3), 3));
        assert_eq!(tries(Duration::ZERO, 3), (Err(1), 1));
        let (done, tried) = tries(Duration::from_millis(250), 1000);
        assert_eq!(done, Err(tried));
        assert!((2..=4).contains(&tried), "{tried}");
    }
}
