//! The real `yapp-agent` with a made-up Claude Code. Agents aren't set up on Windows itself.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod channel;
mod check;
mod console;
mod made_up_console;
mod pages;
mod setup;
mod together;
