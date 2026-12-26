//! The walls have a number, [`WALLS`], and only what was attacked with that number counts
//! (ADR-0021, "When a system gets games"). Nobody may change them without thinking of it.
#![allow(clippy::unwrap_used)]

use yapp_web_game::held::WALLS;
use yapp_web_game::package::digest;

/// The files the walls round a game are in.
const FILES: [(&str, &[u8]); 7] = [
    (
        "apps/game-window/src/locks/mod.rs",
        include_bytes!("../src/locks/mod.rs"),
    ),
    (
        "apps/game-window/src/locks/windows.rs",
        include_bytes!("../src/locks/windows.rs"),
    ),
    (
        "apps/game-window/src/locks/settings.rs",
        include_bytes!("../src/locks/settings.rs"),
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
        "crates/web-game/src/page.rs",
        include_bytes!("../../../crates/web-game/src/page.rs"),
    ),
];

/// Their number and what they were then.
const KNOWN: (u32, &str) = (
    1,
    "831b94d28c89f4d752c656db2fed37983dac23bb771d922e2219e513139699ff",
);

#[test]
fn walls_that_change_have_a_new_number() {
    let mut all = Vec::new();
    for (name, file) in FILES {
        all.extend_from_slice(name.as_bytes());
        // Git on Windows may end lines in two letters.
        all.extend(file.iter().filter(|&&letter| letter != b'\r'));
    }
    let now = digest(&all);
    assert_eq!(
        (WALLS, now.as_str()),
        KNOWN,
        "The files with a game's walls changed. If a wall did, or something they rest on, raise \
         WALLS in crates/web-game/src/held.rs: games on Windows then wait until the new ones have \
         held. If none did, only write the new digest here."
    );
}
