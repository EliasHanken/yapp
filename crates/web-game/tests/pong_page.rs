//! Pong for two (games/pong-for-two): a page that plays at a table without a program, and the
//! example to copy. What it does there is in pong_page.mjs.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use yapp_game_package::{Package, pack};
use yapp_web_game::page::{RULES, START};

fn page() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../games/pong-for-two")
}

#[test]
fn friends_play_watch_lose_their_line_and_come_back() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pong_page.mjs");
    let Ok(ran) = Command::new("node").arg(script).output() else {
        eprintln!("skipped: there's no node here to run the page's own tests");
        return;
    };
    let said = [ran.stdout, ran.stderr].concat();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&said));
}

#[test]
fn a_server_would_take_it_with_all_it_loads() {
    let packed = pack(&page(), &RULES).unwrap();
    assert_eq!(packed.left_out, ["yapp-game.toml"]);
    let package = Package::read(packed.bytes, &RULES).unwrap();
    let index = std::str::from_utf8(package.file(START).unwrap()).unwrap();
    let loads = index.split('"');
    let loads = loads.filter(|part| part.ends_with(".js") || part.ends_with(".css"));
    let missing: Vec<_> = loads.filter(|file| package.file(file).is_none()).collect();
    assert!(missing.is_empty(), "{missing:?}");
}

/// The game's window has no internet: a page that wants something from it would be broken.
#[test]
fn it_needs_nothing_from_elsewhere() {
    for file in std::fs::read_dir(page()).unwrap() {
        let path = file.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap().to_lowercase();
        for no in ["http:", "https:", "//cdn", "@import", "url(", "fetch("] {
            assert!(!text.contains(no), "{no} in {}", path.display());
        }
    }
}
