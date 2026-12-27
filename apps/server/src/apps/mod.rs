//! Apps (M3, ADR-0016): registered from a manifest by a developer, installed into a
//! workspace by its owner or an admin, who approves the scopes it asks for.
//!
//! An installation's bot is a user of kind `bot` with an ordinary `member` row, so the one
//! read rule in [`crate::authz`] applies to it unchanged. Scopes only ever narrow that
//! rule: they are checked in addition to it, never instead of it. A bot never signs in;
//! it uses its own token on the bot API ([`bot`]).

pub mod api;
pub mod app_log;
pub mod bot;
pub mod command_options;
pub mod commands;
pub mod components;
pub mod delivery;
pub mod developers;
pub mod directory;
pub mod gateway;
pub mod guard;
pub mod http;
pub mod installs;
pub mod interactions;
pub mod limits;
pub mod live;
pub mod making;
pub mod official;
pub mod outbox;
pub mod panels;
pub mod queue;
pub mod registry;
pub mod rules;
pub mod secrets;
pub mod signing;
pub mod storage;
pub mod widgets;

pub use installs::is_bot;

use crate::app::AppState;

/// What `whose` apps may do, or where, has changed: their games' programs are held to it before
/// this returns ([`crate::games::programs`]), and those who see their panels are told.
pub async fn changed(state: &AppState, whose: panels::Whose) {
    crate::games::programs::recheck(state, |program| match whose {
        panels::Whose::App(app) => program.served.app == app,
        // Few are connected, and each answer is its own.
        panels::Whose::Installation(_) | panels::Whose::Keeper(..) => true,
    })
    .await;
    panels::tell_of(state, whose).await;
}
