//! Test support: small programs of the tests' own, in the place of one the app starts.

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::Command;

use yapp_box_game::link::{Tell, packed};

/// A program that does what `script` says, for as long as its folder is kept.
pub fn program(script: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("a folder");
    let (text, path) = (dir.path().join("text"), dir.path().join("program"));
    std::fs::write(&text, format!("#!/bin/sh\n{script}\n")).expect("written");
    // Another program writes it. While we have it open for writing, a test beside this one may
    // start a program, which then has it open too, and Linux won't run it ("Text file busy").
    let copied = Command::new("/bin/cp").args([&text, &path]).status();
    assert!(copied.expect("cp").success());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).expect("ours");
    (dir, path)
}

/// A Play box that says `says`, one file of bytes, and then does what `script` says.
pub fn play_box(says: &[Tell], script: &str) -> (tempfile::TempDir, PathBuf) {
    let bytes: Vec<u8> = says.iter().flat_map(packed).collect();
    let (dir, path) = program(&format!("/bin/cat \"${{0%/*}}/said\"\n{script}"));
    std::fs::write(dir.path().join("said"), bytes).expect("written");
    (dir, path)
}
