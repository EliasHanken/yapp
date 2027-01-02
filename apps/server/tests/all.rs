//! The server's tests, one module a file, in one binary: each binary is linked on its own,
//! and 82 of them took most of the build and ran one after the other. Run one file's with
//! `cargo test -p yapp-server --test server friends::`.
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
mod agents_doing;
mod agents_pages;
mod agents_tabs;
mod agents_ways;
mod ai_tokens;
mod app_directory;
mod apps;
mod apps_dev;
mod apps_developers;
mod arranging;
mod aside;
mod ask;
mod asks;
mod asks_answers;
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
mod db;
mod direct_calls;
mod directory;
mod dm_requests;
mod dms;
mod doc_pictures;
mod docs;
mod docs_access;
mod docs_account;
mod docs_comments;
mod docs_crowd;
mod docs_everyone;
mod docs_live;
mod docs_search;
mod docs_tree;
mod doing;
mod editing;
mod events;
mod files_and_links;
mod forums;
mod forwards;
mod friends;
mod friends_grants;
mod game_seats;
mod game_tables;
mod games;
mod gateway;
mod gifs;
mod gifs_klipy;
mod http_api;
mod inbox;
mod interactions;
mod invite_page;
mod invites;
mod joining;
mod keys;
mod link_cards;
mod lockdown;
mod looks;
mod making;
mod making_bots;
mod manifest_fuzz;
mod media;
mod media_livekit;
mod members;
mod message_cards;
mod messaging;
mod migration_numbers;
mod moderation;
mod most_accounts;
mod mutes;
mod official_apps;
mod old_sign_ins;
mod onboarding;
mod panels;
mod picture_notes;
mod pins;
mod play_cards;
mod polls;
mod presence;
mod profile_extras;
mod profiles;
mod reactions;
mod reading;
mod reminders;
mod renames;
mod replies;
mod reports;
mod roles;
mod roles_matrix;
mod rooms;
mod saved;
mod scheduled;
mod search;
mod second_share;
mod sections;
mod shipped_games;
mod slow_mode;
mod soundboard;
mod stickers;
mod stopping;
mod terminal;
mod thread_follows;
mod threads;
mod thrown;
mod timeouts;
mod tls;
mod tokens;
mod tone;
mod topics;
mod trusted_proxy;
mod typing;
mod videos;
mod voice;
mod voice_host;
mod voice_messages;
mod voice_pings;
mod voice_restart;
mod voice_rights;
mod webhook_attacks;
mod welcome;
mod widgets;
mod word_filter;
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
