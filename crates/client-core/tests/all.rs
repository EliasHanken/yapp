//! The client's tests, one module a file, in one binary (see apps/server/tests/all.rs).
//! Run one file's with `cargo test -p yapp-client-core --test client_core friends::`.
#![allow(clippy::unwrap_used, clippy::expect_used)]
// Two have a copy of the server's helpers.
#![allow(clippy::duplicate_mod)]

// The one copy of the helpers: one in each file was compiled 87 times.
mod support;

mod account;
mod agents;
mod ai_tokens;
mod alone;
mod apps;
mod attachments;
mod backlog;
mod cache;
mod call_answers;
mod calls;
mod camera;
mod channel_access;
mod channel_bans;
mod channel_events;
mod closing;
mod crash_reports;
mod custom_emoji;
mod developer;
mod direct;
mod direct_calls;
mod directory;
mod dm_requests;
mod doc_pictures;
mod docs;
mod doing;
mod e2e;
mod editing;
mod files_and_links;
mod forum_list;
mod forums;
mod forwards;
mod friends;
mod games;
mod games_word;
mod gifs;
mod images;
mod inbox;
mod interactions;
mod invites;
mod link_cards;
mod live_docs;
mod live_lines;
mod looks;
mod mentions_inbox;
mod moderation;
mod mutes;
mod newer_server;
mod official_apps;
mod onboarding;
mod panels;
mod passkeys;
mod peace;
mod picture_notes;
mod pictures;
mod pins;
mod polls;
mod presence;
mod profile_extras;
mod profiles;
mod reactions;
mod reading;
mod recent_picks;
mod recovery;
mod reminders;
mod renewing;
mod replies;
mod reports;
mod role_rules;
mod roles;
mod rooms;
mod saved;
mod scheduled;
mod search;
mod sections;
mod sharing;
mod stickers;
mod terminals;
mod threads;
mod tls;
mod tone;
mod topics;
mod trying_out;
mod two_factor;
mod typing;
mod undo_send;
mod update_check;
mod update_download;
mod update_service;
mod update_swap;
mod video_notes;
mod voice;
mod voice_messages;
mod webhooks;
mod workspaces;

/// A test file missing above would never run, and nothing else would say so.
#[test]
fn every_test_file_runs() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let here = include_str!("all.rs");
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    for entry in std::fs::read_dir(dir.join("tests")).unwrap() {
        let file = entry.unwrap().file_name().into_string().unwrap();
        let Some(name) = file.strip_suffix(".rs") else {
            continue;
        };
        assert!(
            here.lines().any(|l| l == format!("mod {name};"))
                || manifest.contains(&format!("path = \"tests/{file}\"")),
            "tests/{file} never runs: add `mod {name};` to tests/all.rs"
        );
    }
}
