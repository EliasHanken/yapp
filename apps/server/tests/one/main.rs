//! Not tests of its own: a few of the files in tests/, picked by scripts/one-test.sh, as a
//! small program that's built in seconds. The program with all of them (tests/all.rs) is what
//! counts. `test = false` in Cargo.toml keeps this one out of `cargo test` and of CI.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(clippy::duplicate_mod)]

#[path = "../support/shared.rs"]
mod shared;

// The script writes the list of files and names it here.
include!(env!(
    "YAPP_ONE_TEST",
    "this program is built by scripts/one-test.sh, which says which files go in it"
));
