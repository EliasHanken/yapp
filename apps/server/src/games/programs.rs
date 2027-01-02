//! Which tables a game's program may serve (`games.program.v1`,
//! docs/plans/2026-12-25-networked-games.md). It takes two yeses: whoever runs the server named
//! the app as the game's program ([`super::operator`]), and the community added that app, with
//! the right `games`. The answer is one function here ([`may_serve`]). It's asked as the program
//! comes, whenever a table opens, every second while there's one (else every ten or more), and before whoever changes something is told
//! that it's done ([`recheck`]). A program it can't be read for is cut off, and so is one that
//! no game names any more.
//!
//! The program has its bot's eyes: a table in a channel the bot can't see isn't there for it. So
//! whoever is kept out of a channel doesn't hear through their program that people play there.

use std::collections::HashSet;
use std::sync::Arc;

use sqlx::{PgExecutor, PgPool};
use tokio::time::Instant;
use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::{AppId, GameId, ProgramTableId, UserId};

use super::players;
use super::tables::{Program, ProgramOver, Whose};
use crate::app::AppState;
use crate::apps::bot::{self, BotPrincipal};
use crate::authz;
use crate::error::AppError;

/// How many players a program is asked to forget before it has said so of any: those it was to
/// forget first.
const FORGETS_AT_ONCE: usize = 100;

/// The games that whoever runs the server gave `app` as their program, by id.
pub(crate) async fn games_of(db: impl PgExecutor<'_>, app: AppId) -> Result<Vec<GameId>, AppError> {
    let named = sqlx::query_scalar("SELECT id FROM games WHERE app_id = $1 ORDER BY id");
    let named: Vec<Uuid> = named.bind(app.as_uuid()).fetch_all(db).await?;
    Ok(named.into_iter().map(GameId::from_uuid).collect())
}

/// Whether whoever runs the server named `app` as the program of any game.
async fn has_a_game(pool: &PgPool, app: AppId) -> Result<bool, AppError> {
    let named = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM games WHERE app_id = $1)");
    Ok(named.bind(app.as_uuid()).fetch_one(pool).await?)
}

/// Whose places the program of `bot`'s app takes. `None`: no game names it.
pub async fn whose(pool: &PgPool, bot: &BotPrincipal) -> Result<Option<Whose>, AppError> {
    let whose: Option<(bool, Uuid)> = sqlx::query_as(
        "SELECT a.official, m.user_id FROM apps a \
         JOIN memberships m ON m.workspace_id = $2 AND m.role = 'owner' \
         WHERE a.id = $1 AND EXISTS (SELECT 1 FROM games g WHERE g.app_id = a.id) LIMIT 1",
    )
    .bind(bot.app.as_uuid())
    .bind(bot.workspace.as_uuid())
    .fetch_optional(pool)
    .await?;
    Ok(whose.map(|(official, owner)| Whose {
        official,
        owner: UserId::from_uuid(owner),
    }))
}

/// Whether `program`, which has just connected, may be here at all. If not it goes, and whoever
/// was in its place stays there.
pub async fn may_come(state: &AppState, program: &Arc<Program>) -> bool {
    let why = match its_bot(state, program).await {
        Ok(Some(_)) => return true,
        Ok(None) => ProgramOver::Revoked,
        Err(e) => {
            tracing::warn!(error = %e, "looking at a game's program that comes failed");
            ProgramOver::TryAgain
        }
    };
    program.goes(why);
    false
}

/// Hold `program` to what the database says now.
pub async fn look(state: &AppState, program: &Arc<Program>) {
    let _one_at_a_time = program.looking.lock().await;
    match may_serve(state, program).await {
        Ok(Some((bot, tables))) => {
            program.serves(&tables);
            program.waits_no_longer(Instant::now());
            if let Err(e) = tell_to_forget(state, program, &bot).await {
                tracing::warn!(error = %e, "telling a game's program to forget somebody failed");
            }
        }
        Ok(None) => {
            program.goes(ProgramOver::Revoked);
            players::recheck_names(state).await;
        }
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

/// Those of the programs that are connected whose bots `person` keeps: they hold its token, or
/// develop its app. Where that can't be read, all of them.
pub async fn kept_by(state: &AppState, person: UserId) -> Vec<UserId> {
    let bots: Vec<_> = state.tables.programs().iter().map(|p| p.bot).collect();
    if bots.is_empty() {
        return bots;
    }
    let kept = sqlx::query_scalar(
        "SELECT DISTINCT bot_id FROM bot_keepers WHERE user_id = $1 AND bot_id = ANY($2)",
    )
    .bind(person.as_uuid())
    .bind(ids(&bots, |bot| bot.as_uuid()))
    .fetch_all(&state.pool)
    .await;
    match kept {
        Ok(kept) => kept.into_iter().map(UserId::from_uuid).collect(),
        Err(e) => {
            tracing::warn!(error = %e, "reading whose games' programs somebody keeps failed");
            bots
        }
    }
}

/// The app `program` connected for, and the tables it may serve now. `None`: it may not be here.
async fn may_serve(
    state: &AppState,
    program: &Program,
) -> Result<Option<(BotPrincipal, HashSet<ProgramTableId>)>, AppError> {
    let Some(bot) = its_bot(state, program).await? else {
        return Ok(None);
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

/// The app `program` connected for, if it's still any game's program.
async fn its_bot(state: &AppState, program: &Program) -> Result<Option<BotPrincipal>, AppError> {
    let bot = match bot::authenticate(state, program.token()).await {
        Ok(bot) if bot.scopes.contains(&Scope::Games) => bot,
        Ok(_) | Err(AppError::Unauthorized | AppError::AppDisabled) => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok(has_a_game(&state.pool, bot.app).await?.then_some(bot))
}

fn ids<T>(of: &[T], id: impl Fn(&T) -> Uuid) -> Vec<Uuid> {
    of.iter().map(id).collect()
}

async fn tell_to_forget(
    state: &AppState,
    program: &Program,
    bot: &BotPrincipal,
) -> Result<(), AppError> {
    // Whoever had such a number has got up by now, and nobody comes with it any more.
    let _nobody_takes_theirs_back = state.tables.numbers.read().await;
    let players = players::to_forget(&state.pool, bot.installation, FORGETS_AT_ONCE).await?;
    program.is_to_forget(players);
    Ok(())
}
