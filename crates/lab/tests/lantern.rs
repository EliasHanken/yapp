//! Lantern (examples/lantern): its rules, and that a server would take it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

fn lantern() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/lantern")
}

/// What lantern.mjs prints with the clocks of `zone`, or `None` without a node here.
fn rules(zone: &str) -> Option<String> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/lantern.mjs");
    let ran = Command::new("node").arg(script).env("TZ", zone).output();
    let Ok(ran) = ran else {
        eprintln!("skipped: there's no node here to run the game's rules");
        return None;
    };
    let why = String::from_utf8_lossy(&ran.stderr);
    assert!(ran.status.success(), "{zone}: {why}");
    Some(String::from_utf8(ran.stdout).unwrap())
}

#[test]
fn the_rules_hold_and_a_date_has_one_word_in_every_zone() {
    let words = ["Pacific/Kiritimati", "Europe/Oslo", "Pacific/Pago_Pago"].map(rules);
    assert!(words.iter().all(|word| *word == words[0]), "{words:?}");
}

/// The game window has no internet: a page that wants something from it would be broken.
#[test]
fn it_needs_nothing_from_elsewhere_and_borrows_no_name() {
    for file in std::fs::read_dir(lantern()).unwrap() {
        let path = file.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap().to_lowercase();
        for no in ["http:", "https:", "//cdn", "@import", "fetch(", "wordle"] {
            assert!(!text.contains(no), "{no} in {}", path.display());
        }
    }
}
