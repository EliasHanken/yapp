//! The server's tests, one module a file, in three binaries by the file's first letter (all.rs
//! has a to c): each binary is linked on its own, and 82 of them took most of the build and ran
//! one after the other, but a single one is compiled for the most part on one processor while
//! the others wait. Run one file's with `cargo test -p yapp-server --test 'server*' friends::`.
//!
//! A file that needs the whole process, as those that read everything it logs do, is a
//! binary of its own instead: a `[[test]]` in Cargo.toml.
#![allow(clippy::unwrap_used, clippy::expect_used)]
// Each file has its own copy of the helpers in support/, and adds its own methods to them.
#![allow(clippy::duplicate_mod)]

mod account;
mod account_deletion;
mod account_export;
mod agents;
mod agents_docs;
mod agents_pages;
mod agents_tabs;
mod ai_tokens;
mod app_directory;
mod apps;
mod apps_dev;
mod apps_developers;
mod aside;
mod ask;
mod attachments;
mod auth;
mod blocking;
mod bot_api;
mod bot_gateway;
mod bot_load;
mod bot_storage;
mod bot_voice;
mod call_answers;
mod calls;
mod camera;
mod channel_access;
mod channel_bans;
mod channel_events;
mod channel_repository;
mod company;
mod crash_reports;
mod custom_emoji;
mod custom_roles;

/// A test file missing above would never run, and nothing else would say so.
#[test]
fn every_test_file_runs() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let here = [
        include_str!("all.rs"),
        include_str!("all_d_to_n.rs"),
        include_str!("all_o_to_z.rs"),
    ];
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    for entry in std::fs::read_dir(dir.join("tests")).unwrap() {
        let file = entry.unwrap().file_name().into_string().unwrap();
        let Some(name) = file.strip_suffix(".rs") else {
            continue;
        };
        assert!(
            here.iter()
                .filter(|h| h.lines().any(|l| l == format!("mod {name};")))
                .count()
                == 1
                || manifest.contains(&format!("path = \"tests/{file}\"")),
            "tests/{file} never runs, or twice: add `mod {name};` to tests/all.rs or the one beside it for its first letter"
        );
    }
}
