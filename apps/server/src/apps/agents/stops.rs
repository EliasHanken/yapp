//! Stopping agents, all at once (`agents.stop.v1`, ADR-0022, 20, threat T221): an owner all of theirs,
//! or who manages apps all in a workspace.
//!
//! - **The server holds to it by itself.** While a workspace's agents are stopped every route of theirs
//!   is shut but those that name [`EvenStopped`](crate::apps::bot::EvenStopped), and what writes asks
//!   again in its own transaction ([`hold`]). It holds the workspace's row, which the stop waits for: a
//!   write is done before the stop, or not at all.
//! - **The program gets it where it reads orders** ([`Reading`]): in place of any message, until it
//!   answered that very stop. What was written before is no order any more, also once it goes on.
//! - **Only its program says that it stopped** ([`answers`]). What the server knows besides is when it
//!   asked and when it last heard of it.
//! - **The last word:** while stopped, an agent may still say so where it wrote before ([`last_word`]).
//! - **A program that doesn't know of stops** has its reads refused, which ends its work, until it's
//!   started again. It never counts as one that answered.
//!
//! What came first is decided by the order the database commits in, never by a clock.

use sqlx::{FromRow, PgConnection};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;
use yapp_domain::{AgentStopId, ChannelId, MessageId, Power, Seq, UserId, WorkspaceId};
use yapp_protocol::agent_stops::{
    ANSWERS_WITHIN_S, AgentStopDto, AgentStopHow, AgentsStoppedDto, BotStopDto, LAST_WORD_CHARS,
    LAST_WORDS_FOR_S, MOST_LAST_WORDS, MyAgentDto, MyAgentsResponse,
};
use yapp_protocol::agents::AgentsResponse;
use yapp_protocol::http::AuditAction;

use crate::app::AppState;
use crate::apps::api;
use crate::apps::bot::BotPrincipal;
use crate::apps::developers::Developer;
use crate::apps::limits::Use;
use crate::apps::live::installation_live;
use crate::error::AppError;
use crate::messaging::Page;
use crate::moderation;
use crate::profiles::user_dto;
use crate::standing;

const NEWER: &str = "somebody stopped the agents again since: look at it once more";

/// The columns of a [`Took`], for a query with the agent as `g`, its installation as `i`, the app as
/// `a`, and the stop, if there's one, as `s`.
macro_rules! took {
    () => {
        concat!(
            "s.stop_id, s.asked_at, s.heard_at AS stop_heard_at, s.answered_at, ",
            "EXISTS (SELECT 1 FROM bot_tokens t WHERE t.installation_id = i.id) AS has_computer, ",
            $crate::apps::live::installation_live!(),
            " AS is_on"
        )
    };
}
pub(super) use took;

/// Whom a stop is for.
#[derive(Clone, Copy)]
enum For {
    AllOf(UserId),
    AllIn(WorkspaceId),
}

impl For {
    fn here(self) -> bool {
        matches!(self, For::AllIn(_))
    }

    /// The owner, and the workspace: one of them.
    fn ids(self) -> (Option<Uuid>, Option<Uuid>) {
        match self {
            For::AllOf(owner) => (Some(owner.as_uuid()), None),
            For::AllIn(workspace) => (None, Some(workspace.as_uuid())),
        }
    }
}

/// Ask all that it's `for_` to stop, as of `tx`.
async fn ask(
    tx: &mut PgConnection,
    for_: For,
    by: UserId,
    stop: AgentStopId,
) -> Result<(), AppError> {
    let (owner, workspace) = for_.ids();
    sqlx::query(
        "INSERT INTO agent_stops (bot_id, here, stop_id, by_id) \
         SELECT g.bot_id, $3, $4, $5 FROM agents g \
         JOIN app_installations i ON i.id = g.installation_id \
         WHERE g.owner_id = $1 OR i.workspace_id = $2 ORDER BY g.bot_id \
         ON CONFLICT (bot_id, here) DO UPDATE SET stop_id = excluded.stop_id, \
         number = excluded.number, by_id = excluded.by_id, asked_at = excluded.asked_at, \
         told_at = NULL, heard_at = NULL, answered_at = NULL, passed_at = NULL, last_words = '{}'",
    )
    .bind(owner)
    .bind(workspace)
    .bind(for_.here())
    .bind(stop.as_uuid())
    .bind(by.as_uuid())
    .execute(&mut *tx)
    .await?;
    // No computer is linked any more by a code from before it.
    sqlx::query(
        "DELETE FROM app_link_codes c USING agents g, app_installations i \
         WHERE c.installation_id = g.installation_id AND i.id = g.installation_id \
         AND (g.owner_id = $1 OR i.workspace_id = $2)",
    )
    .bind(owner)
    .bind(workspace)
    .execute(&mut *tx)
    .await?;
    leaves_what_was_said(tx, for_).await
}

/// Nothing that was written so far is an order to them any more.
async fn leaves_what_was_said(tx: &mut PgConnection, for_: For) -> Result<(), AppError> {
    let (owner, workspace) = for_.ids();
    sqlx::query(
        "INSERT INTO agent_reads_from (bot_id, channel_id, up_to) \
         SELECT g.bot_id, c.id, c.last_seq FROM agents g \
         JOIN app_installations i ON i.id = g.installation_id \
         JOIN channels c ON c.workspace_id = i.workspace_id \
         WHERE (g.owner_id = $1 OR i.workspace_id = $2) AND c.last_seq > 0 \
         ORDER BY g.bot_id, c.id \
         ON CONFLICT (bot_id, channel_id) DO UPDATE \
         SET up_to = greatest(agent_reads_from.up_to, excluded.up_to)",
    )
    .bind(owner)
    .bind(workspace)
    .execute(tx)
    .await?;
    Ok(())
}

/// `POST /v1/agents/stop`, by `owner`: also where they may have none any more.
pub(super) async fn stop_mine(
    state: &AppState,
    owner: UserId,
) -> Result<MyAgentsResponse, AppError> {
    let stop = AgentStopId::new();
    let mut tx = state.pool.begin().await?;
    // As where a code is used: one that's being used is done by then, and that computer gets the stop.
    Developer::lock(&mut tx, owner).await?;
    ask(&mut tx, For::AllOf(owner), owner, stop).await?;
    tx.commit().await?;
    tracing::info!(%owner, %stop, "all agents of one owner were told to stop");
    mine(state, owner).await
}

/// `GET /v1/agents/stop`.
pub(super) async fn mine(state: &AppState, owner: UserId) -> Result<MyAgentsResponse, AppError> {
    #[derive(FromRow)]
    struct Mine {
        workspace_id: Uuid,
        bot_id: Uuid,
        username: String,
        display_name: String,
        avatar_id: Option<Uuid>,
        connected: bool,
        heard_at: Option<OffsetDateTime>,
        #[sqlx(flatten)]
        took: Took,
    }
    let rows: Vec<Mine> = sqlx::query_as(concat!(
        "SELECT i.workspace_id, b.id AS bot_id, b.username, b.display_name, b.avatar_id, ",
        installation_live!(),
        " AND coalesce(i.heard_at > now() - interval '2 minutes', false) AS connected, \
         i.heard_at, ",
        took!(),
        " \
         FROM agents g JOIN app_installations i ON i.id = g.installation_id \
         JOIN apps a ON a.id = i.app_id JOIN users b ON b.id = g.bot_id \
         LEFT JOIN agent_stops s ON s.bot_id = g.bot_id AND NOT s.here \
         WHERE g.owner_id = $1 ORDER BY i.created_at, i.id"
    ))
    .bind(owner.as_uuid())
    .fetch_all(&state.pool)
    .await?;
    let agents = rows.into_iter().map(|r| MyAgentDto {
        workspace_id: WorkspaceId::from_uuid(r.workspace_id),
        bot: user_dto(r.bot_id, r.username, r.display_name, r.avatar_id, true),
        connected: r.connected,
        heard_at: r.heard_at,
        stop: r.took.stands(),
    });
    Ok(MyAgentsResponse {
        agents: agents.collect(),
    })
}

/// What an agent made of a stop, if there was one.
#[derive(FromRow)]
pub(super) struct Took {
    stop_id: Option<Uuid>,
    asked_at: Option<OffsetDateTime>,
    stop_heard_at: Option<OffsetDateTime>,
    answered_at: Option<OffsetDateTime>,
    has_computer: bool,
    is_on: bool,
}

impl Took {
    /// How it stands, without a guess: it stopped only if its program said so, and that stays true
    /// whatever became of it since.
    pub(super) fn stands(&self) -> Option<AgentStopDto> {
        let (id, asked_at) = self.stop_id.zip(self.asked_at)?;
        let just_now = |at: OffsetDateTime| {
            OffsetDateTime::now_utc() - at < Duration::seconds(ANSWERS_WITHIN_S.into())
        };
        let how = match () {
            () if self.answered_at.is_some() => AgentStopHow::SaysStopped,
            () if !self.has_computer => AgentStopHow::NoComputer,
            () if !self.is_on => AgentStopHow::Off,
            () if self.stop_heard_at.is_some_and(just_now) => AgentStopHow::Stopping,
            () if self.stop_heard_at.is_none() && just_now(asked_at) => AgentStopHow::Asked,
            () => AgentStopHow::NoAnswer,
        };
        Some(AgentStopDto {
            id: AgentStopId::from_uuid(id),
            how,
            asked_at,
            answered_at: self.answered_at,
        })
    }
}

/// `POST /v1/workspaces/{id}/agents/stop`, by `actor`. Where they're stopped already it's a new stop:
/// one that's turning them on right then ends the one before, and not this.
pub(super) async fn stop_here(
    state: &AppState,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<AgentsResponse, AppError> {
    let stop = AgentStopId::new();
    let mut tx = state.pool.begin().await?;
    standing::take_turn(&mut tx, actor, workspace, Power::ManageApps).await?;
    // Since when, and by whom, stays what it was: nothing began in between.
    sqlx::query(
        "UPDATE workspaces SET agents_stop_id = $2, \
         agents_stopped_by = CASE WHEN agents_stop_id IS NULL THEN $3 ELSE agents_stopped_by END, \
         agents_stopped_at = coalesce(agents_stopped_at, now()) WHERE id = $1",
    )
    .bind(workspace.as_uuid())
    .bind(stop.as_uuid())
    .bind(actor.as_uuid())
    .execute(&mut *tx)
    .await?;
    ask(&mut tx, For::AllIn(workspace), actor, stop).await?;
    let action = AuditAction::AgentsStopped;
    moderation::record(&mut tx, workspace, actor, action, None, "").await?;
    tx.commit().await?;
    tracing::info!(%workspace, %actor, %stop, "all agents of a workspace were stopped");
    // Their connections close, and what they said that they do is gone.
    state.agents_look_again(|_, place| place == workspace).await;
    state.members_changed(workspace);
    super::list(state, actor, workspace).await
}

/// `POST /v1/workspaces/{id}/agents/go-on`, by `actor`, who saw them stopped by `stop`.
pub(super) async fn go_on(
    state: &AppState,
    actor: UserId,
    workspace: WorkspaceId,
    stop: AgentStopId,
) -> Result<AgentsResponse, AppError> {
    let mut tx = state.pool.begin().await?;
    standing::take_turn(&mut tx, actor, workspace, Power::ManageApps).await?;
    let holds: Option<Uuid> =
        sqlx::query_scalar("SELECT agents_stop_id FROM workspaces WHERE id = $1")
            .bind(workspace.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    match holds {
        Some(holds) if holds == stop.as_uuid() => {}
        Some(_) => return Err(AppError::Conflict(NEWER)),
        // Somebody else was first, or the answer got lost.
        None => {
            drop(tx);
            return super::list(state, actor, workspace).await;
        }
    }
    sqlx::query(
        "UPDATE workspaces SET agents_stop_id = NULL, agents_stopped_at = NULL, \
         agents_stopped_by = NULL WHERE id = $1",
    )
    .bind(workspace.as_uuid())
    .execute(&mut *tx)
    .await?;
    // What was written to them meanwhile would all begin at once, when nobody thinks of it any more.
    leaves_what_was_said(&mut tx, For::AllIn(workspace)).await?;
    let action = AuditAction::AgentsTurnedOn;
    moderation::record(&mut tx, workspace, actor, action, None, "").await?;
    tx.commit().await?;
    tracing::info!(%workspace, %actor, %stop, "a workspace's agents were turned on again");
    state.members_changed(workspace);
    super::list(state, actor, workspace).await
}

/// That the agents of `workspace` are stopped, since when and by whom.
pub(super) async fn stopped(
    conn: &mut PgConnection,
    workspace: WorkspaceId,
) -> Result<Option<AgentsStoppedDto>, AppError> {
    type Row = (
        Uuid,
        OffsetDateTime,
        Option<Uuid>,
        Option<String>,
        Option<String>,
        Option<Uuid>,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT w.agents_stop_id, w.agents_stopped_at, u.id, u.username, u.display_name, u.avatar_id \
         FROM workspaces w LEFT JOIN users u ON u.id = w.agents_stopped_by \
         WHERE w.id = $1 AND w.agents_stop_id IS NOT NULL",
    )
    .bind(workspace.as_uuid())
    .fetch_optional(conn)
    .await?;
    Ok(row.map(
        |(stop, since, id, username, name, avatar)| AgentsStoppedDto {
            stop: AgentStopId::from_uuid(stop),
            since,
            by: match (id, username, name) {
                (Some(id), Some(username), Some(name)) => {
                    Some(user_dto(id, username, name, avatar, false))
                }
                _ => None,
            },
        },
    ))
}

/// `bot` is new in `workspace`, which whoever makes it holds: if the agents there are stopped, so is
/// this one.
pub(super) async fn comes_in(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    bot: UserId,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO agent_stops (bot_id, here, stop_id, by_id) \
         SELECT $2, true, agents_stop_id, agents_stopped_by FROM workspaces \
         WHERE id = $1 AND agents_stop_id IS NOT NULL",
    )
    .bind(workspace.as_uuid())
    .bind(bot.as_uuid())
    .execute(tx)
    .await?;
    Ok(())
}

// ---- What an agent may do ----

/// Whether the agents of `workspace` are stopped. That stays so until `tx` ends: stopping them, and
/// turning them on, wait for it. Before anything else is locked, as everywhere.
pub(crate) async fn hold(tx: &mut PgConnection, workspace: WorkspaceId) -> Result<bool, AppError> {
    let stopped: Option<bool> = sqlx::query_scalar(
        "SELECT agents_stop_id IS NOT NULL FROM workspaces WHERE id = $1 FOR SHARE",
    )
    .bind(workspace.as_uuid())
    .fetch_optional(tx)
    .await?;
    // Gone, and its agents with it.
    Ok(stopped.unwrap_or(true))
}

/// [`hold`], refused while they're stopped.
pub(crate) async fn ensure_on(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
) -> Result<(), AppError> {
    match hold(tx, workspace).await? {
        true => Err(AppError::AgentsStopped),
        false => Ok(()),
    }
}

/// The stopped agent `bot` changes `message`, its own in `channel`, to `text` once more: to say that
/// it was stopped. One that was there before the stop, soon after its program got that, and only a few.
/// The caller holds that it's stopped ([`hold`]), and the channel.
pub(crate) async fn last_word(
    tx: &mut PgConnection,
    bot: UserId,
    (channel, message): (ChannelId, MessageId),
    text: &str,
) -> Result<(), AppError> {
    if text.chars().count() > LAST_WORD_CHARS {
        return Err(AppError::AgentsStopped);
    }
    let taken = sqlx::query(
        "UPDATE agent_stops s SET last_words = array_append(s.last_words, $3) \
         WHERE s.bot_id = $1 AND s.here AND s.told_at > now() - make_interval(secs => $4) \
         AND cardinality(s.last_words) < $5 AND $3 <> ALL (s.last_words) \
         AND EXISTS (SELECT 1 FROM messages m JOIN agent_reads_from r \
          ON r.channel_id = m.channel_id AND r.bot_id = s.bot_id \
          WHERE m.id = $3 AND m.channel_id = $2 AND m.seq <= r.up_to)",
    )
    .bind(bot.as_uuid())
    .bind(channel.as_uuid())
    .bind(message.as_uuid())
    .bind(f64::from(LAST_WORDS_FOR_S))
    .bind(i32::try_from(MOST_LAST_WORDS).unwrap_or(i32::MAX))
    .execute(tx)
    .await?;
    match taken.rows_affected() {
        0 => Err(AppError::AgentsStopped),
        _ => Ok(()),
    }
}

/// Who stopped `bot`, if that was somebody for the whole workspace: what people read of a job that
/// ended by it. Its program says so before it answers.
pub(crate) async fn stopped_by(
    tx: &mut PgConnection,
    bot: &BotPrincipal,
) -> Result<Option<String>, AppError> {
    let by: Option<Option<String>> = sqlx::query_scalar(
        "SELECT u.display_name FROM agent_stops s JOIN workspaces w ON w.id = $2 \
         LEFT JOIN users u ON u.id = s.by_id WHERE s.bot_id = $1 AND s.here \
         AND s.told_at IS NOT NULL AND (s.answered_at IS NULL OR w.agents_stop_id IS NOT NULL)",
    )
    .bind(bot.user.id.as_uuid())
    .bind(bot.workspace.as_uuid())
    .fetch_optional(tx)
    .await?;
    Ok(by.map(|name| name.unwrap_or_else(|| "Somebody who manages this community".to_owned())))
}

/// A page of a channel that an agent's program reads.
pub(in crate::apps) struct Reading {
    /// Its program knows of stops.
    pub(in crate::apps) knows: bool,
    /// It reads what's new, as it does for orders.
    only_new: bool,
}

/// What a page is, once it was read.
pub(in crate::apps) enum Read {
    /// What's new begins after this.
    After(Seq),
    /// It's stopped, and gets that in place of any message.
    Stopped(BotStopDto),
}

#[derive(FromRow)]
struct Holds {
    stop_id: Uuid,
    here: bool,
    asked_at: OffsetDateTime,
    by: Option<String>,
    lasts: bool,
}

impl Reading {
    /// Before it's read: whether it may be, and from where on.
    pub(in crate::apps) async fn begins(
        conn: &mut PgConnection,
        bot: &BotPrincipal,
        channel: ChannelId,
        (page, limit): (Page, u16),
        knows: bool,
    ) -> Result<(Reading, Page), AppError> {
        let reading = Reading {
            knows,
            only_new: matches!(page, Page::After(_)),
        };
        // `yapp-agent` from before stops reads its newest message alone as it starts, and never again.
        // What the program before it did is over then.
        if !knows && page == Page::Latest && limit == 1 && !bot.stopped {
            sqlx::query(
                "UPDATE agent_stops SET passed_at = now() \
                 WHERE bot_id = $1 AND answered_at IS NULL AND passed_at IS NULL",
            )
            .bind(bot.user.id.as_uuid())
            .execute(&mut *conn)
            .await?;
        }
        let up_to = up_to(conn, bot.user.id, channel).await?;
        let page = match page {
            Page::After(seq) => Page::After(seq.max(up_to)),
            page => page,
        };
        Ok((reading, page))
    }

    /// Once it was read: a stop that came meanwhile counts, and so does all that came before it.
    pub(in crate::apps) async fn ends(
        &self,
        conn: &mut PgConnection,
        bot: &BotPrincipal,
        channel: ChannelId,
    ) -> Result<Read, AppError> {
        // The older of those that it didn't answer, or else the one that lasts.
        let holds: Option<Holds> = sqlx::query_as(
            "SELECT s.stop_id, s.here, s.asked_at, u.display_name AS by, \
             s.here AND w.agents_stop_id IS NOT NULL AS lasts \
             FROM agent_stops s JOIN workspaces w ON w.id = $2 \
             LEFT JOIN users u ON u.id = s.by_id WHERE s.bot_id = $1 \
             AND ((s.answered_at IS NULL AND s.passed_at IS NULL) \
                  OR (s.here AND w.agents_stop_id IS NOT NULL)) \
             ORDER BY s.answered_at IS NOT NULL, s.number LIMIT 1",
        )
        .bind(bot.user.id.as_uuid())
        .bind(bot.workspace.as_uuid())
        .fetch_optional(&mut *conn)
        .await?;
        // After it: whatever was turned on again by then left these behind.
        let up_to = up_to(conn, bot.user.id, channel).await?;
        let Some(holds) = holds else {
            return Ok(Read::After(if self.only_new { up_to } else { Seq::ZERO }));
        };
        if !self.knows {
            return Err(AppError::AgentsStopped);
        }
        sqlx::query(
            "UPDATE agent_stops SET told_at = now() \
             WHERE bot_id = $1 AND stop_id = $2 AND told_at IS NULL",
        )
        .bind(bot.user.id.as_uuid())
        .bind(holds.stop_id)
        .execute(conn)
        .await?;
        Ok(Read::Stopped(BotStopDto {
            id: AgentStopId::from_uuid(holds.stop_id),
            at: holds.asked_at,
            by_owner: !holds.here,
            by: holds.by.filter(|_| holds.here),
            lasts: holds.lasts,
            up_to,
        }))
    }
}

async fn up_to(conn: &mut PgConnection, bot: UserId, channel: ChannelId) -> Result<Seq, AppError> {
    let up_to: Option<i64> = sqlx::query_scalar(
        "SELECT up_to FROM agent_reads_from WHERE bot_id = $1 AND channel_id = $2",
    )
    .bind(bot.as_uuid())
    .bind(channel.as_uuid())
    .fetch_optional(conn)
    .await?;
    Ok(up_to
        .and_then(|seq| Seq::try_from(seq).ok())
        .unwrap_or(Seq::ZERO))
}

/// `POST /v1/bot/stops/{id}`: `bot`'s program heard that very stop, which it got, and maybe everything
/// ended.
pub(super) async fn answers(
    state: &AppState,
    bot: &BotPrincipal,
    stop: AgentStopId,
    over: bool,
) -> Result<(), AppError> {
    api::count(state, bot, Use::Read)?;
    let answered = sqlx::query(
        "UPDATE agent_stops SET heard_at = now(), \
         answered_at = coalesce(answered_at, CASE WHEN $3 THEN now() END) \
         WHERE bot_id = $1 AND stop_id = $2 AND told_at IS NOT NULL",
    )
    .bind(bot.user.id.as_uuid())
    .bind(stop.as_uuid())
    .bind(over)
    .execute(&state.pool)
    .await?;
    match answered.rows_affected() {
        0 => Err(AppError::NotFound),
        _ => Ok(()),
    }
}
