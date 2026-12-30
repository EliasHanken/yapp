//! The walls have a number, [`WALLS`], and only what was attacked with that number counts
//! (ADR-0021, "When a system gets games"). Nobody may change them without thinking of it.
#![allow(clippy::unwrap_used)]

use yapp_web_game::held::WALLS;
use yapp_web_game::package::digest;

/// The files the walls round a game are in.
const FILES: [(&str, &[u8]); 14] = [
    (
        "apps/game-window/src/locks/mod.rs",
        include_bytes!("../src/locks/mod.rs"),
    ),
    (
        "apps/game-window/src/locks/windows.rs",
        include_bytes!("../src/locks/windows.rs"),
    ),
    (
        "apps/game-window/src/locks/windows/bar.rs",
        include_bytes!("../src/locks/windows/bar.rs"),
    ),
    (
        "apps/game-window/src/locks/windows/view.rs",
        include_bytes!("../src/locks/windows/view.rs"),
    ),
    (
        "apps/game-window/src/locks/keys.rs",
        include_bytes!("../src/locks/keys.rs"),
    ),
    (
        "apps/game-window/src/locks/settings.rs",
        include_bytes!("../src/locks/settings.rs"),
    ),
    (
        "apps/game-window/src/kept.rs",
        include_bytes!("../src/kept.rs"),
    ),
    (
        "apps/game-window/src/nowhere.rs",
        include_bytes!("../src/nowhere.rs"),
    ),
    (
        "apps/game-window/src/page.rs",
        include_bytes!("../src/page.rs"),
    ),
    (
        "apps/game-window/src/window.rs",
        include_bytes!("../src/window.rs"),
    ),
    (
        "apps/game-window/src/talk.rs",
        include_bytes!("../src/talk.rs"),
    ),
    (
        "apps/game-window/src/yapp.js",
        include_bytes!("../src/yapp.js"),
    ),
    (
        "crates/web-game/src/link/talk.rs",
        include_bytes!("../../../crates/web-game/src/link/talk.rs"),
    ),
    (
        "crates/web-game/src/page.rs",
        include_bytes!("../../../crates/web-game/src/page.rs"),
    ),
];

/// What puts walls up for us on Windows. Another version is another wall.
const LIBRARIES: [&str; 3] = ["webview2-com", "webview2-com-macros", "webview2-com-sys"];

/// A library's version and the digest of its source, as the lock file has them.
fn library(lock: &str, name: &str) -> String {
    let its = format!("\nname = \"{name}\"\n");
    let mut found = lock.split("[[package]]").filter(|part| part.contains(&its));
    let one = found.next().unwrap();
    assert!(found.next().is_none(), "two of {name}");
    let lines = one.lines();
    let lines = lines.filter(|l| {
        ["version = ", "checksum = "]
            .iter()
            .any(|w| l.starts_with(w))
    });
    let said: Vec<_> = lines.collect();
    assert_eq!(said.len(), 2, "{name}: {said:?}");
    said.join("\n")
}

/// Their number and what they were then.
const KNOWN: (u32, &str) = (
    3,
    "d130fb403ed3de6e6ef4d1267af06be1c3df5b75bc26fb2567e6040ad87de8e4",
);

#[test]
fn walls_that_change_have_a_new_number() {
    let mut all = Vec::new();
    for (name, file) in FILES {
        all.extend_from_slice(name.as_bytes());
        // Git on Windows may end lines in two letters.
        all.extend(file.iter().filter(|&&letter| letter != b'\r'));
    }
    let lock = include_str!("../../../Cargo.lock").replace('\r', "");
    for name in LIBRARIES {
        all.extend(library(&lock, name).bytes());
    }
    let now = digest(&all);
    assert_eq!(
        (WALLS, now.as_str()),
        KNOWN,
        "The files with a game's walls or their libraries changed. If a wall did, or something they rest on, raise \
         WALLS in crates/web-game/src/held.rs: games on Windows then wait until the new ones have \
         held. If none did, only write the new digest here."
    );
}
