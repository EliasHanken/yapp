//! The text for people's own AIs about a web game, and the example in it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use yapp_app_content::game_guide;
use yapp_protocol::game_tables::MOST_AT_A_TABLE;
use yapp_web_game::package::{Package, pack};
use yapp_web_game::page::{RULES, kind_of};

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/last-match")
}

#[test]
fn the_text_is_whole() {
    let text = game_guide::text();
    for part in text.split('{').skip(1) {
        let name = part.split('}').next().unwrap();
        let is_ours =
            name.contains('_') && name.chars().all(|c| c.is_ascii_lowercase() || c == '_');
        assert!(!is_ours, "{{{name}}} is still there");
    }
    let players = format!("up to {MOST_AT_A_TABLE} at one table");
    for said in [
        &players,
        "`say` takes 16 KB at most, `now` 1 KB",
        "30 things and 32 KB a second",
        "has 60 characters at most",
        "name = \"Last Match\"",
        "<title>Last Match</title>",
    ] {
        assert!(text.contains(said), "{said}");
    }
}

#[test]
fn a_page_can_use_every_kind_of_file_it_names() {
    let text = game_guide::text();
    let line = text.split("These kinds of files work: ").nth(1).unwrap();
    let kinds = line.split(". Others").next().unwrap();
    for end in kinds.split(", ") {
        let name = format!("a{}", end.trim_matches('`'));
        assert!(kind_of(&name).is_some(), "{name}");
    }
}

#[test]
fn the_example_is_a_game_that_needs_nothing_from_elsewhere() {
    let packed = pack(&example(), &RULES).unwrap();
    let game = Package::read(packed.bytes, &RULES).unwrap();
    let page = String::from_utf8(game.file("index.html").unwrap().to_vec()).unwrap();
    for no in [
        "http:",
        "https:",
        "//cdn",
        "@import",
        "fetch(",
        "innerHTML =",
    ] {
        assert!(!page.contains(no), "{no}");
    }
}

#[test]
fn the_example_goes_on_when_whoever_leads_is_gone() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/last_match.mjs");
    let Ok(ran) = Command::new("node").arg(script).output() else {
        eprintln!("skipped: there's no node here to run the game");
        return;
    };
    let why = String::from_utf8_lossy(&ran.stderr);
    assert!(ran.status.success(), "{why}");
}
