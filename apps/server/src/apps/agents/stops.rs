//! "Stop all my agents" (`agents.stop.v1`, ADR-0022, 6, threat T220): the owner's last Stop, kept until
//! the next one, and what each of their agents said of it.
//!
//! - **It's their own word, in every community at once.** So it asks for no right there, and isn't in
//!   any community's log: it's what "@atlas stop" in a channel does, for all of them.
//! - **Each is told with what it reads** ([`told_to`]), and again until it says that it has stopped. What
//!   was asked of it before the Stop doesn't begin, and the next order does.
//! - **Only the agent says that it stopped** ([`says`]). The server sees no computer, and here it never
//!   takes silence, or a page that was read, for an answer.
//! - **No computer is linked with a code from before it.**

use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::{AgentStopId, UserId, WorkspaceId};
use yapp_protocol::agent_stop::{AgentStopDto, AgentStopState, BotStopDto, SayAgentStopRequest};

use crate::app::AppState;
use crate::apps::api::{count, require};
use crate::apps::bot::BotPrincipal;
use crate::apps::developers::Developer;
use crate::apps::limits::Use;
use crate::apps::live::installation_live;
use crate::error::AppError;
use crate::profiles::user_dto;

/// `POST /v1/account/agents/stop`: all of `owner`'s agents are told to stop.
pub(super) async fn stop_all_of(
    state: &AppState,
    owner: UserId,
) -> Result<Vec<AgentStopDto>, AppError> {
    let mut tx = state.pool.begin().await?;
    // Before anything else, as where a code is used: one that's being used is done by then, and that
    // computer is told too, or it finds its code gone.
    Developer::lock(&mut tx, owner).await?;
    let theirs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT installation_id FROM agents WHERE owner_id = $1 \
         ORDER BY installation_id FOR UPDATE",
    )
    .bind(owner.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    let ids: Vec<Uuid> = (theirs.iter().map(|_| AgentStopId::new().as_uuid())).collect();
    sqlx::query("DELETE FROM app_link_codes WHERE installation_id = ANY($1)")
        .bind(&theirs)
        .execute(&mut *tx)
        .await?;
    // The time as it is now, not as the transaction began: it may have waited for a row.
    sqlx::query(
        "UPDATE agents g SET stop_id = s.id, stop_asked_at = clock_timestamp(), \
         stop_heard_at = NULL, stop_over_at = NULL \
         FROM unnest($1::uuid[], $2::uuid[]) AS s (installation_id, id) \
         WHERE g.installation_id = s.installation_id",
    )
    .bind(&theirs)
    .bind(&ids)
    .execute(&mut *tx)
    .await?;
    let agents = of(&mut tx, owner).await?;
    tx.commit().await?;
    Ok(agents)
}

/// How the last Stop of `owner` stands with each of their agents that was told of it, oldest first.
pub(super) async fn of(
    conn: &mut PgConnection,
    owner: UserId,
) -> Result<Vec<AgentStopDto>, AppError> {
    #[derive(FromRow)]
    struct Row {
        bot_id: Uuid,
        username: String,
        display_name: String,
        avatar_id: Option<Uuid>,
        workspace_id: Uuid,
        stop_asked_at: OffsetDateTime,
        heard: bool,
        is_over: bool,
        live: bool,
        has_computer: bool,
        heard_at: Option<OffsetDateTime>,
    }
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT g.bot_id, u.username, u.display_name, u.avatar_id, i.workspace_id, \
         g.stop_asked_at, g.stop_heard_at IS NOT NULL AS heard, \
         g.stop_over_at IS NOT NULL AS is_over, ",
        installation_live!(),
        " AS live, EXISTS (SELECT 1 FROM bot_tokens t WHERE t.installation_id = i.id) \
         AS has_computer, i.heard_at \
         FROM agents g JOIN app_installations i ON i.id = g.installation_id \
         JOIN apps a ON a.id = i.app_id JOIN users u ON u.id = g.bot_id \
         WHERE g.owner_id = $1 AND g.stop_id IS NOT NULL ORDER BY i.created_at, i.id",
    ))
    .bind(owner.as_uuid())
    .fetch_all(conn)
    .await?;
    let agent = |r: Row| AgentStopDto {
        workspace_id: WorkspaceId::from_uuid(r.workspace_id),
        asked_at: r.stop_asked_at,
        // What it said itself comes first: it stays true.
        state: match () {
            () if r.is_over => AgentStopState::Stopped,
            () if !r.has_computer => AgentStopState::NoComputer,
            () if !r.live => AgentStopState::Off,
            () if r.heard => AgentStopState::Stopping,
            () => AgentStopState::Asked,
        },
        heard_at: r.heard_at,
        bot: user_dto(r.bot_id, r.username, r.display_name, r.avatar_id, true),
    };
    Ok(rows.into_iter().map(agent).collect())
}

/// The Stop that `bot` is told with what it reads: its owner's last, until it said that it's over.
pub(in crate::apps) async fn told_to(
    conn: &mut PgConnection,
    bot: &BotPrincipal,
) -> Result<Option<BotStopDto>, AppError> {
    if bot.owner.is_none() {
        return Ok(None);
    }
    let stop: Option<(Uuid, OffsetDateTime)> = sqlx::query_as(
        "SELECT stop_id, stop_asked_at FROM agents \
         WHERE bot_id = $1 AND stop_id IS NOT NULL AND stop_over_at IS NULL",
    )
    .bind(bot.user.id.as_uuid())
    .fetch_optional(conn)
    .await?;
    Ok(stop.map(|(id, at)| BotStopDto {
        id: AgentStopId::from_uuid(id),
        at,
    }))
}

/// `PUT /v1/bot/stop`: `bot` heard its owner's last Stop, and maybe it's over.
pub(super) async fn says(
    state: &AppState,
    bot: &BotPrincipal,
    said: SayAgentStopRequest,
) -> Result<(), AppError> {
    count(state, bot, Use::Storage)?;
    if bot.owner.is_none() {
        return Err(AppError::NotFound);
    }
    require(bot, Scope::MessagesRead)?;
    let mut tx = state.pool.begin().await?;
    // So one whose token was taken back meanwhile, as by another computer, says nothing for that one.
    super::hold(state, &mut tx, bot).await?;
    let said = sqlx::query(
        "UPDATE agents SET stop_heard_at = coalesce(stop_heard_at, now()), \
         stop_over_at = coalesce(stop_over_at, CASE WHEN $3 THEN now() END) \
         WHERE bot_id = $1 AND stop_id = $2",
    )
    .bind(bot.user.id.as_uuid())
    .bind(said.id.as_uuid())
    .bind(said.over)
    .execute(&mut *tx)
    .await?;
    if said.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    tx.commit().await?;
    Ok(())
}
