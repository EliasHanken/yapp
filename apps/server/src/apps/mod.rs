//! Apps (M3, ADR-0016): registered from a manifest by a developer, installed into a
//! workspace by its owner or an admin, who approves the scopes it asks for.
//!
//! An installation's bot is a user of kind `bot` with an ordinary `member` row, so the one
//! read rule in [`crate::authz`] applies to it unchanged. Scopes only ever narrow that
//! rule: they are checked in addition to it, never instead of it. A bot never signs in;
//! it uses its own token on the bot API ([`bot`]).

pub mod agents;
pub mod api;
pub mod app_log;
pub mod asks;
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
pub mod kept_answers;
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
pub mod speaking;
pub mod storage;
pub(crate) mod tokens;
pub mod widgets;

pub use installs::is_bot;

use crate::app::AppState;
use crate::games::{programs, seats};

/// What `whose` apps may do, or where, has changed: bots that play in voice rooms
/// ([`speaking`]), agents that say what they do ([`agents::doing`]), people at their games and the
/// games' programs ([`programs`]) are held to it before this returns, and those who see their panels
/// are told.
pub async fn changed(state: &AppState, whose: panels::Whose) {
    speaking::changed(state).await;
    agents::doing::recheck(state, |bot| match whose {
        panels::Whose::App(app) => bot.app == app,
        panels::Whose::Installation(id) => bot.installation == id,
        panels::Whose::Keeper(person, _) => crate::hub::is_agent_of(bot, person),
    })
    .await;
    if !matches!(whose, panels::Whose::Keeper(..)) {
        seats::leave_gone(state).await;
    }
    // Only those it's about: looking at one can take a while, and nobody waits for the others'.
    let kept = match whose {
        panels::Whose::Keeper(person, _) => programs::kept_by(state, person).await,
        panels::Whose::App(_) | panels::Whose::Installation(_) => Vec::new(),
    };
    programs::recheck(state, |program| match whose {
        panels::Whose::App(app) => program.served.app == app,
        panels::Whose::Installation(id) => program.installation == id,
        panels::Whose::Keeper(..) => kept.contains(&program.bot),
    })
    .await;
    panels::tell_of(state, whose).await;
    // Only its own asks: the upkeep tells of the others.
    let whose = match whose {
        panels::Whose::App(app) => asks::ends::Whose::App(app),
        panels::Whose::Installation(id) => asks::ends::Whose::Installation(id),
        // No ask ends by that.
        panels::Whose::Keeper(..) => return,
    };
    if let Err(e) = asks::ends::tell(state, Some(whose)).await {
        tracing::warn!(error = %e, "telling of asks that a change to an app ended");
    }
}
