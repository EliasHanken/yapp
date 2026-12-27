//! Which tables a game's program may serve (`games.program.v1`,
//! docs/plans/2026-12-25-networked-games.md). It takes two yeses: whoever runs the server named
//! the app as the game's program ([`super::operator`]), and the community added that app, with
//! the right `games`. The answer is one function here ([`may_serve`]). It's asked as the program
//! comes, whenever a table opens, every second, and before whoever changes something is told
//! that it's done ([`recheck`]). A program it can't be read for is cut off.
//!
//! The program has its bot's eyes: a table in a channel the bot can't see isn't there for it. So
//! whoever is kept out of a channel doesn't hear through their program that people play there.

use std::collections::HashSet;

use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::ProgramTableId;

use super::players;
use super::tables::{Program, ProgramOver};
use crate::app::AppState;
use crate::apps::bot::{self, BotPrincipal};
use crate::authz;
use crate::error::AppError;

/// How many players a program is asked to forget before it has said so of any.
const FORGETS_AT_ONCE: usize = 100;

/// Hold `program` to what the database says now.
pub async fn look(state: &AppState, program: &std::sync::Arc<Program>) {
    let _one_at_a_time = program.looking.lock().await;
    match may_serve(state, program).await {
        Ok(Some((bot, tables))) => {
            program.serves(&tables);
            if let Err(e) = tell_to_forget(state, program, &bot).await {
                tracing::warn!(error = %e, "telling a game's program to forget somebody failed");
            }
        }
        Ok(None) => program.goes(ProgramOver::Revoked),
        Err(e) => {
            tracing::warn!(error = %e, "looking again at a game's program failed");
            program.goes(ProgramOver::TryAgain);
        }
    }
}

/// What the programs that are `whose` may do has changed: once this returns, none does more than
/// it may.
pub async fn recheck(state: &AppState, whose: impl Fn(&Program) -> bool) {
    for program in state.tables.programs() {
        if whose(&program) {
            look(state, &program).await;
        }
    }
}

/// The app `program` connected for, and the tables it may serve now. `None`: it may not be here.
async fn may_serve(
    state: &AppState,
    program: &Program,
) -> Result<Option<(BotPrincipal, HashSet<ProgramTableId>)>, AppError> {
    let bot = match bot::authenticate(&state.pool, program.token()).await {
        Ok(bot) if bot.scopes.contains(&Scope::Games) => bot,
        Ok(_) | Err(AppError::Unauthorized | AppError::AppDisabled) => return Ok(None),
        Err(e) => return Err(e),
    };
    let tables = program.could_serve();
    if tables.is_empty() {
        return Ok(Some((bot, HashSet::new())));
    }
    let mut conn = state.pool.acquire().await?;
    let sees: Vec<_> = (tables.iter())
        .map(|(_, channel, _)| (bot.user.id, *channel))
        .collect();
    let sees = authz::uses_of_each(&mut conn, &sees).await?;
    // The game's note may name another app by now, or games may be off there.
    let its: Vec<bool> = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM channels c JOIN workspaces w ON w.id = c.workspace_id \
             JOIN games g ON g.id = t.game AND g.app_id = $4 \
             WHERE c.id = t.channel AND w.id = $3 AND w.games) \
         FROM unnest($1::uuid[], $2::uuid[]) WITH ORDINALITY AS t(channel, game, n) ORDER BY t.n",
    )
    .bind(ids(&tables, |(_, channel, _)| channel.as_uuid()))
    .bind(ids(&tables, |(_, _, game)| game.as_uuid()))
    .bind(bot.workspace.as_uuid())
    .bind(bot.app.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    let may = tables.iter().zip(sees).zip(its);
    let may = may.filter(|((_, sees), its)| sees.is_some() && *its);
    let may = may.map(|(((table, ..), _), _)| *table).collect();
    Ok(Some((bot, may)))
}

fn ids<T>(of: &[T], id: impl Fn(&T) -> Uuid) -> Vec<Uuid> {
    of.iter().map(id).collect()
}

async fn tell_to_forget(
    state: &AppState,
    program: &Program,
    bot: &BotPrincipal,
) -> Result<(), AppError> {
    if program.still_to_forget() < FORGETS_AT_ONCE {
        let players = players::to_forget(&state.pool, bot.installation, FORGETS_AT_ONCE).await?;
        program.is_to_forget(players);
    }
    Ok(())
}
