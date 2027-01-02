//! The real `yapp-agent` with a made-up Claude Code. Agents aren't set up on Windows itself.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod acp;
mod all_stop;
mod between;
mod channel;
mod check;
mod connect;
mod console;
mod doing;
mod how_it_ended;
mod job;
mod made_up_ai;
mod made_up_console;
#[path = "../../src/made_up_program.rs"]
mod made_up_program;
mod pages;
mod setup;
mod tab;
mod tab_made;
mod tab_steps;
mod together;
mod worker;
#[cfg(target_os = "macos")]
mod worker_builds;
#[cfg(target_os = "macos")]
mod worker_chosen;
#[cfg(target_os = "macos")]
mod worker_folder;
mod worker_pages;
#[cfg(target_os = "macos")]
mod worker_plans;
