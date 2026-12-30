//! The page of chess (games/chess): what it knows and says, and that a server would take it.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

fn page() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../games/chess")
}

#[test]
fn it_says_and_shows_what_it_should() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/chess_page.mjs");
    let Ok(ran) = Command::new("node").arg(script).output() else {
        eprintln!("skipped: there's no node here to run the page's own tests");
        return;
    };
    let said = [ran.stdout, ran.stderr].concat();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&said));
}

#[test]
fn a_server_would_take_it() {
    let packed = yapp_game_package::pack(&page(), &yapp_web_game::page::RULES).unwrap();
    assert!(packed.bytes.len() < 100 * 1024, "{}", packed.bytes.len());
    let package = yapp_game_package::Package::read(packed.bytes, &yapp_web_game::page::RULES);
    let package = package.unwrap();
    let index = package.file("index.html").unwrap();
    let index = std::str::from_utf8(index).unwrap();
    for part in index
        .split('"')
        .filter(|part| part.ends_with(".js") || part.ends_with(".css"))
    {
        assert!(package.file(part).is_some(), "{part}");
    }
}

/// What comes with the server is this folder, whole: a file that nobody named there would be
/// missing from the page.
#[test]
fn the_server_carries_all_of_it() {
    let rules = &yapp_web_game::page::RULES;
    let carried = yapp_official_bots::CHESS.page.unwrap();
    let held = yapp_game_package::pack_held(carried.files, rules).unwrap();
    let folder = yapp_game_package::pack(&page(), rules).unwrap();
    assert_eq!(folder.left_out, ["yapp-game.toml"]);
    assert_eq!((held.files, held.left_out.len()), (folder.files, 0));
    assert!(
        held.bytes == folder.bytes,
        "crates/official-bots/src/chess/page.rs"
    );
    let note = std::fs::read_to_string(page().join("yapp-game.toml")).unwrap();
    assert_eq!(carried.note, note);
}

/// The game's window has no internet: a page that wants something from it would be broken.
#[test]
fn it_needs_nothing_from_elsewhere() {
    for file in std::fs::read_dir(page()).unwrap() {
        let path = file.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap().to_lowercase();
        let text = text.replace("http://www.w3.org/2000/svg", "");
        for no in ["http:", "https:", "//cdn", "@import", "fetch("] {
            assert!(!text.contains(no), "{no} in {}", path.display());
        }
    }
}
