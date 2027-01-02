//! The tabs that agents make for their jobs (`agents.tab.v1`, ADR-0022, 14, threat T214). A tab is a
//! panel that nobody added: it has its title and its job in its own row.
//!
//! - **Who may make one:** an agent, in a channel where somebody who manages it said yes to that agent
//!   ([`allow`]). Taking it back takes its tabs with it.
//! - **Asked at each word of the agent's, in the transaction that stores it** ([`hold`]): its token,
//!   that it may run at all, that it may post there, that its owner reads the channel, and that yes.
//!   Taking its token, switching it off, uninstalling it and taking back the yes wait for one that's
//!   under way, so nothing lands after they were answered. The yes ends when the agent leaves the
//!   channel ([`left`]).
//! - **Which tab:** its own alone, by the message that began the job. That has to be an order of its
//!   owner's, in that channel, since the yes ([`ensure_an_order`]). Once somebody took the tab out,
//!   there's none for that order any more.
//! - **What stands on it** the server writes ([`page`]). What an app is told beside it: [`more`].
//! - **How long:** once the job is over nothing changes any more. A week later the tab goes, or when
//!   another job needs the room, unless somebody kept it.

mod more;
mod page;

use std::time::Duration;

use sqlx::types::Json;
use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::{ChannelId, InstallationId, MessageId, UserId, mentions_bot};
use yapp_protocol::agent_tabs::{
    AllowTabsRequest, EndTabRequest, JobHow, JobPage, KeepTabRequest, MakeTabRequest, PanelJobDto,
    TabAgentDto, TabAgentsResponse,
};
use yapp_protocol::http::AuditAction;
use yapp_protocol::panels::{PanelDto, PanelGone, SetPanelResponse};
use yapp_protocol::widgets::WidgetNode;

use super::telling::{page_changed, tell, tell_gone};
use super::{
    Kept, MOST, OLD_JOBS, Place, Placed, Row, ensure_reads, in_channel, managed, placed, turn,
    unsigned,
};
use crate::app::AppState;
use crate::apps::agents::{self, Owned, doing, stops};
use crate::apps::api::{count, may_post, require};
use crate::apps::bot::BotPrincipal;
use crate::apps::limits::Use;
use crate::apps::live::app_live;
use crate::authz::{self, readable_predicate};
use crate::db;
use crate::error::AppError;
use crate::hub::AgentJob;
use crate::moderation::{self, BanLock, lock_bans};
use crate::profiles::user_dto;
pub(super) use more::More;
use page::Of;

/// Of the [`MOST`] panels in a channel, so many can be agents'.
const MOST_OF_AGENTS: usize = 3;
/// While others may have some there too, one agent has so many at most.
const MOST_OF_ONE: usize = 2;
/// How long one stays once its job is over, and how old an order may be that gets one.
pub(in crate::apps) const STAYS: time::Duration = time::Duration::days(7);
/// One that says nothing for so long doesn't hold up another job: its program is gone.
const GIVEN_UP: time::Duration = time::Duration::hours(1);
/// How long people have to read what another agent has finished, before a new job may take its place.
const TO_READ: time::Duration = time::Duration::hours(1);
const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);

const NO_ROOM: &str = "there's no room for another tab in this channel";
const IS_OVER: &str = "this job is over";
const TAKEN_OUT: &str = "this job's tab was taken out";

/// The job of a panel's `row`, if it's one.
pub(super) fn of(row: &Row) -> Option<PanelJobDto> {
    let goes_at = row.job_ended_at.filter(|_| !row.job_kept);
    Some(PanelJobDto {
        order: MessageId::from_uuid(row.job_order?),
        owner: UserId::from_uuid(row.job_owner?),
        over: row.job_ended_at.is_some(),
        kept: row.job_kept,
        goes_at: goes_at.map(|ended| ended + STAYS),
    })
}

/// A tab goes by the message that began its job. It's a panel's id, so without the dashes.
fn panel_id(order: MessageId) -> String {
    order.as_uuid().simple().to_string()
}

// ---- The agent ----

fn job_of(bot: &BotPrincipal, channel: ChannelId, order: MessageId) -> AgentJob {
    AgentJob {
        installation: bot.installation,
        channel,
        order,
    }
}

/// Whether `job` has a tab that says it's over. It goes on saying what it says until `tx` ends.
pub(in crate::apps) async fn is_over(
    tx: &mut PgConnection,
    job: &AgentJob,
) -> Result<bool, AppError> {
    let over: Option<bool> = sqlx::query_scalar(
        "SELECT job_ended_at IS NOT NULL FROM app_panels \
         WHERE channel_id = $1 AND installation_id = $2 AND panel_id = $3 FOR SHARE",
    )
    .bind(job.channel.as_uuid())
    .bind(job.installation.as_uuid())
    .bind(panel_id(job.order))
    .fetch_optional(tx)
    .await?;
    Ok(over == Some(true))
}

/// What lets `bot` say something about its jobs in `channel` holds until `tx` ends. Whose it is.
async fn hold(
    state: &AppState,
    tx: &mut PgConnection,
    bot: &BotPrincipal,
    channel: ChannelId,
) -> Result<Owned, AppError> {
    stops::ensure_on(&mut *tx, bot.workspace).await?;
    hold_even_stopped(state, tx, bot, channel).await
}

/// [`hold`], also while the workspace's agents are stopped.
async fn hold_even_stopped(
    state: &AppState,
    tx: &mut PgConnection,
    bot: &BotPrincipal,
    channel: ChannelId,
) -> Result<Owned, AppError> {
    let owned = agents::hold_even_stopped(state, tx, bot).await?;
    may_post(tx, bot, channel).await?;
    if !authz::can_read(tx, owned.id, channel).await? {
        return Err(AppError::NotFound);
    }
    let allowed: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM agent_tab_channels WHERE installation_id = $1 AND channel_id = $2 FOR SHARE",
    )
    .bind(bot.installation.as_uuid())
    .bind(channel.as_uuid())
    .fetch_optional(tx)
    .await?;
    allowed.map(|_| owned).ok_or(AppError::Forbidden)
}

/// One more word about a job, whatever becomes of it.
fn ensure_agent(state: &AppState, bot: &BotPrincipal) -> Result<(), AppError> {
    count(state, bot, Use::Panel)?;
    if bot.owner.is_none() {
        return Err(AppError::NotFound);
    }
    require(bot, Scope::MessagesWrite)
}

/// `POST /v1/bot/channels/{id}/tabs`.
pub(crate) async fn make(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
    req: &MakeTabRequest,
) -> Result<SetPanelResponse, AppError> {
    ensure_agent(state, bot)?;
    page::check_title(&req.title)?;
    page::check(&req.page)?;
    let mut tx = state.pool.begin().await?;
    // As whoever adds a panel: two at once can't both take the last place.
    lock_bans(&mut tx, bot.workspace, BanLock::Change).await?;
    let owner = hold(state, &mut tx, bot, channel).await?;
    let id = panel_id(req.order);
    let there = in_channel(&mut tx, channel).await?;
    let is_there = |p: &Placed| p.to.installation == bot.installation && p.panel_id == id;
    // An answer that got lost.
    let is_new = !there.iter().any(is_there);
    let mut gone = Vec::new();
    if is_new {
        ensure_an_order(&mut tx, bot, &owner, channel, req.order).await?;
        gone = make_room(&mut tx, bot, channel, there).await?;
        sqlx::query(
            "INSERT INTO app_panels (installation_id, panel_id, channel_id, job_title, job_order) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(bot.installation.as_uuid())
        .bind(&id)
        .bind(channel.as_uuid())
        .bind(req.title.trim())
        .bind(req.order.as_uuid())
        .execute(&mut *tx)
        .await
        .map_err(db::not_found_if_gone)?;
        sqlx::query("INSERT INTO agent_tab_orders (installation_id, order_id) VALUES ($1, $2)")
            .bind(bot.installation.as_uuid())
            .bind(req.order.as_uuid())
            .execute(&mut *tx)
            .await?;
    }
    let answer = says(state, &mut tx, bot, (channel, &id), &owner, &req.page).await?;
    let placed = Placed::one(&mut tx, channel, bot.installation, &id).await?;
    tx.commit().await?;
    if req.page.how.is_over() {
        doing::ended(state, job_of(bot, channel, req.order));
    }
    tell_gone(state, gone, PanelGone::Removed);
    match placed.filter(|_| is_new) {
        Some(placed) => tell(state, &[placed]),
        None => tell_of(state, &Place::of(bot, channel, &id), &answer, &req.page).await?,
    }
    Ok(answer)
}

/// `order` begins a job of `bot`'s: its owner wrote it to the agent in the channel after somebody said
/// yes to its tabs there, not long ago, and it had no tab yet.
///
/// It's `yapp-agent`'s own rule for an order, but for one that was changed: it may well have been
/// after the job began.
async fn ensure_an_order(
    tx: &mut PgConnection,
    bot: &BotPrincipal,
    owner: &Owned,
    channel: ChannelId,
    order: MessageId,
) -> Result<(), AppError> {
    let had_one: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM agent_tab_orders \
         WHERE installation_id = $1 AND order_id = $2)",
    )
    .bind(bot.installation.as_uuid())
    .bind(order.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if had_one {
        return Err(AppError::Conflict(TAKEN_OUT));
    }
    #[derive(FromRow)]
    struct Order {
        body: String,
        answers_it: bool,
        username: String,
    }
    let order: Option<Order> = sqlx::query_as(
        "SELECT m.body, coalesce(r.author_id = b.id, false) AS answers_it, b.username \
         FROM messages m JOIN agent_tab_channels t ON t.channel_id = m.channel_id \
         JOIN agents g ON g.installation_id = t.installation_id JOIN users b ON b.id = g.bot_id \
         LEFT JOIN messages r ON r.id = m.reply_to \
         WHERE m.id = $1 AND m.channel_id = $2 AND m.author_id = $3 AND t.installation_id = $4 \
         AND m.deleted_at IS NULL AND m.forwarded IS NULL \
         AND m.created_at > t.allowed_at AND m.created_at > $5",
    )
    .bind(order.as_uuid())
    .bind(channel.as_uuid())
    .bind(owner.id.as_uuid())
    .bind(bot.installation.as_uuid())
    .bind(OffsetDateTime::now_utc() - STAYS)
    .fetch_optional(tx)
    .await?;
    let is_to_it = |o: &Order| o.answers_it || mentions_bot(&o.body, &o.username);
    order.filter(is_to_it).map(|_| ()).ok_or(AppError::NotFound)
}

/// Take out what has to go so that another tab fits beside those that are `there`: first the agent's
/// own, then the oldest. Only what nobody kept, and what's over, another agent's for a while, or
/// silent for long.
async fn make_room(
    tx: &mut PgConnection,
    bot: &BotPrincipal,
    channel: ChannelId,
    there: Vec<Placed>,
) -> Result<Vec<Placed>, AppError> {
    #[derive(FromRow)]
    struct MayGo {
        installation_id: Uuid,
        panel_id: String,
        order: Uuid,
        is_over: bool,
    }
    let is_own = |installation: Uuid| installation == bot.installation.as_uuid();
    let jobs = there.iter().filter(|p| p.job.is_some());
    let agents = jobs.clone().count();
    let own = jobs.filter(|p| is_own(p.to.installation.as_uuid())).count();
    let has_others: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM agent_tab_channels \
         WHERE channel_id = $1 AND installation_id <> $2)",
    )
    .bind(channel.as_uuid())
    .bind(bot.installation.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    let most = usize::try_from(MOST).unwrap_or(0);
    let over = |have: usize, most: usize| (have + 1).saturating_sub(most);
    let of_its_own = if has_others {
        over(own, MOST_OF_ONE)
    } else {
        0
    };
    let needed = over(agents, MOST_OF_AGENTS)
        .max(over(there.len(), most))
        .max(of_its_own);
    if needed == 0 {
        return Ok(Vec::new());
    }
    let now = OffsetDateTime::now_utc();
    let may_go: Vec<MayGo> = sqlx::query_as(
        "SELECT installation_id, panel_id, job_order AS order, job_ended_at IS NOT NULL AS is_over \
         FROM app_panels WHERE channel_id = $1 AND job_order IS NOT NULL AND NOT job_kept \
         AND (sent_at < $3 OR job_ended_at < $4 \
              OR (job_ended_at IS NOT NULL AND installation_id = $2)) \
         ORDER BY installation_id <> $2, added_at LIMIT $5 FOR UPDATE",
    )
    .bind(channel.as_uuid())
    .bind(bot.installation.as_uuid())
    .bind(now - GIVEN_UP)
    .bind(now - TO_READ)
    .bind(i64::try_from(needed).unwrap_or(i64::MAX))
    .fetch_all(&mut *tx)
    .await?;
    let own_go = may_go.iter().filter(|m| is_own(m.installation_id)).count();
    if may_go.len() < needed || own_go < of_its_own {
        return Err(AppError::Conflict(NO_ROOM));
    }
    let goes = |p: &Placed| {
        (may_go.iter())
            .any(|m| m.installation_id == p.to.installation.as_uuid() && m.panel_id == p.panel_id)
    };
    let gone: Vec<_> = there.into_iter().filter(goes).collect();
    for one in &gone {
        take_out(tx, one).await?;
    }
    // Its computer may only have slept: nobody took that one out.
    for silent in may_go.iter().filter(|m| !m.is_over) {
        sqlx::query("DELETE FROM agent_tab_orders WHERE installation_id = $1 AND order_id = $2")
            .bind(silent.installation_id)
            .bind(silent.order)
            .execute(&mut *tx)
            .await?;
    }
    Ok(gone)
}

async fn take_out(tx: &mut PgConnection, tab: &Placed) -> Result<bool, AppError> {
    let gone = sqlx::query(
        "DELETE FROM app_panels WHERE channel_id = $1 AND installation_id = $2 AND panel_id = $3 \
         AND NOT job_kept",
    )
    .bind(tab.channel.as_uuid())
    .bind(tab.to.installation.as_uuid())
    .bind(&tab.panel_id)
    .execute(tx)
    .await?;
    Ok(gone.rows_affected() > 0)
}

/// `PUT /v1/bot/channels/{id}/tabs/{order}`.
pub(crate) async fn set(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
    order: MessageId,
    req: &JobPage,
) -> Result<SetPanelResponse, AppError> {
    ensure_agent(state, bot)?;
    page::check(req)?;
    let id = panel_id(order);
    let mut tx = state.pool.begin().await?;
    let owner = hold(state, &mut tx, bot, channel).await?;
    let answer = says(state, &mut tx, bot, (channel, &id), &owner, req).await?;
    tx.commit().await?;
    if req.how.is_over() {
        doing::ended(state, job_of(bot, channel, order));
    }
    tell_of(state, &Place::of(bot, channel, &id), &answer, req).await?;
    Ok(answer)
}

/// Tell of what the agent said of its job, if that changed something.
async fn tell_of(
    state: &AppState,
    at: &Place,
    answer: &SetPanelResponse,
    job: &JobPage,
) -> Result<(), AppError> {
    if !answer.changed {
        return Ok(());
    }
    page_changed(state, at.clone());
    match job.how.is_over() {
        true => tell_of_one(state, at).await,
        false => Ok(()),
    }
}

/// Its tab says that it's over, too, and that's read with the list.
async fn tell_of_one(state: &AppState, at: &Place) -> Result<(), AppError> {
    let mut conn = state.pool.acquire().await?;
    let tab = Placed::one(&mut conn, at.channel, at.installation, &at.panel).await?;
    drop(conn);
    tell(state, tab.as_slice());
    Ok(())
}

/// Store how `job` stands on the agent's own tab `id`.
async fn says(
    state: &AppState,
    tx: &mut PgConnection,
    bot: &BotPrincipal,
    (channel, id): (ChannelId, &str),
    owner: &Owned,
    job: &JobPage,
) -> Result<SetPanelResponse, AppError> {
    let (tab, kept) = Kept::hold(state, tx, bot, channel, id).await?;
    // Read once it's this word's turn: a Stop may have come first.
    let is_over = ended_at(tx, &tab).await?.is_some();
    let by = match job.how {
        JobHow::Stopped => stops::stopped_by(tx, bot).await?,
        _ => None,
    };
    let of = Of {
        title: &tab.title,
        owner: &owner.name,
        stopped_by: by.as_ref().unwrap_or(&owner.name),
    };
    let page = page::page(of, job)?;
    let more = More::of(job);
    if is_over {
        // An answer that got lost. It doesn't count as news, or the tab would never go.
        return match kept.has(&page, &more)? {
            true => Ok(SetPanelResponse {
                rev: unsigned(kept.rev),
                changed: false,
                mended: page.mended,
            }),
            false => Err(AppError::Conflict(IS_OVER)),
        };
    }
    more::ensure_may_name(
        state,
        tx,
        bot,
        &job.made,
        kept.job.as_ref().map(|job| &job.0),
    )
    .await?;
    let (rev, changed) = kept
        .takes(state, tx, bot, (channel, id), &page, Some(&more))
        .await?;
    if job.how.is_over() {
        end(tx, &tab).await?;
    }
    Ok(SetPanelResponse {
        rev: unsigned(rev),
        changed,
        mended: page.mended,
    })
}

async fn ended_at(tx: &mut PgConnection, tab: &Placed) -> Result<Option<OffsetDateTime>, AppError> {
    let ended = sqlx::query_scalar(
        "SELECT job_ended_at FROM app_panels \
         WHERE channel_id = $1 AND installation_id = $2 AND panel_id = $3",
    )
    .bind(tab.channel.as_uuid())
    .bind(tab.to.installation.as_uuid())
    .bind(&tab.panel_id);
    Ok(ended.fetch_optional(tx).await?.flatten())
}

async fn end(tx: &mut PgConnection, tab: &Placed) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE app_panels SET job_ended_at = now(), fresh_for_s = NULL \
         WHERE channel_id = $1 AND installation_id = $2 AND panel_id = $3",
    )
    .bind(tab.channel.as_uuid())
    .bind(tab.to.installation.as_uuid())
    .bind(&tab.panel_id)
    .execute(tx)
    .await?;
    Ok(())
}

/// `POST /v1/bot/channels/{id}/tabs/{order}/end`. One that's over already stays as it is. Who stopped it
/// is for the server to say: the workspace's agents may have been, and not by the owner.
pub(crate) async fn end_by_agent(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
    order: MessageId,
    req: &EndTabRequest,
) -> Result<(), AppError> {
    ensure_agent(state, bot)?;
    let why = match req.how {
        JobHow::Stopped => None,
        JobHow::CutOff => Some(page::PROGRAM_ENDED),
        JobHow::Unfinished => Some(""),
        JobHow::Working | JobHow::Waiting | JobHow::Done | JobHow::Unknown => {
            return Err(AppError::InvalidRequest(
                "how: stopped, cut_off or unfinished".into(),
            ));
        }
    };
    let id = panel_id(order);
    let mut tx = state.pool.begin().await?;
    // The words below are the server's own, so this is let through while all agents are stopped, if it's
    // that it was.
    let is_stopped = stops::hold(&mut tx, bot.workspace).await?;
    if is_stopped && !matches!(req.how, JobHow::Stopped | JobHow::CutOff) {
        return Err(AppError::AgentsStopped);
    }
    let owner = hold_even_stopped(state, &mut tx, bot, channel).await?;
    let (tab, _) = Kept::hold(state, &mut tx, bot, channel, &id).await?;
    let by = stops::stopped_by(&mut tx, bot).await?;
    let stopped = format!("{} stopped it", by.as_ref().unwrap_or(&owner.name));
    let why = why.unwrap_or(&stopped);
    let is_new = ends(&mut tx, &tab, &owner.name, req.how, why).await?;
    tx.commit().await?;
    doing::ended(state, job_of(bot, channel, order));
    if !is_new {
        return Ok(());
    }
    let at = Place::of(bot, channel, &id);
    page_changed(state, at.clone());
    tell_of_one(state, &at).await
}

/// `tab`'s job ended `how`, if it hadn't: its page says so, and nothing else on it changes. Whether it
/// hadn't.
async fn ends(
    tx: &mut PgConnection,
    tab: &Placed,
    owner: &str,
    how: JobHow,
    why: &str,
) -> Result<bool, AppError> {
    type Stored = (Option<Json<Vec<WidgetNode>>>, Option<Json<More>>);
    let stored: Option<Stored> = sqlx::query_as(
        "SELECT content, job FROM app_panels WHERE channel_id = $1 AND installation_id = $2 \
         AND panel_id = $3 AND job_ended_at IS NULL FOR UPDATE",
    )
    .bind(tab.channel.as_uuid())
    .bind(tab.to.installation.as_uuid())
    .bind(&tab.panel_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((content, mut job)) = stored else {
        return Ok(false);
    };
    let mut content = content.map(|content| content.0).unwrap_or_default();
    let title = &tab.title;
    let of = Of {
        title,
        owner,
        stopped_by: owner,
    };
    page::ended(&mut content, of, how, why);
    if let Some(job) = &mut job {
        job.0.ended();
    }
    // Without its hash: that's only of what an agent sent.
    sqlx::query(concat!(
        "UPDATE app_panels SET content = $4, job = $5, content_hash = NULL, changed_at = now(), rev = ",
        next_rev!(),
        " WHERE channel_id = $1 AND installation_id = $2 AND panel_id = $3",
    ))
    .bind(tab.channel.as_uuid())
    .bind(tab.to.installation.as_uuid())
    .bind(&tab.panel_id)
    .bind(Json(content))
    .bind(job)
    .execute(&mut *tx)
    .await?;
    end(tx, tab).await?;
    Ok(true)
}

/// `installation` was switched off, in this `tx`: if it's an agent, its jobs are stopped. Its program
/// can't say so any more. The caller tells of its panels.
pub(in crate::apps) async fn stop_all(
    tx: &mut PgConnection,
    installation: InstallationId,
) -> Result<(), AppError> {
    let owner: Option<String> = sqlx::query_scalar(
        "SELECT u.display_name FROM agents g JOIN users u ON u.id = g.owner_id \
         WHERE g.installation_id = $1",
    )
    .bind(installation.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(owner) = owner else {
        return Ok(());
    };
    for tab in super::of_installation(tx, installation).await? {
        if tab.job.is_some() {
            ends(
                tx,
                &tab,
                &owner,
                JobHow::Stopped,
                "The agent was switched off",
            )
            .await?;
        }
    }
    Ok(())
}

// ---- People ----

/// The agents that are in `channel` and may run, by name, and whether each may make tabs there. Or
/// `only` that one: also if it's outside or switched off, but was allowed to.
async fn agents_in(
    conn: &mut PgConnection,
    channel: ChannelId,
    only: Option<InstallationId>,
) -> Result<Vec<TabAgentDto>, AppError> {
    #[derive(FromRow)]
    struct Agent {
        installation_id: Uuid,
        bot_id: Uuid,
        username: String,
        display_name: String,
        avatar_id: Option<Uuid>,
        owner_id: Uuid,
        owner_username: String,
        owner_name: String,
        owner_avatar: Option<Uuid>,
        allowed: bool,
    }
    let agents: Vec<Agent> = sqlx::query_as(concat!(
        "SELECT i.id AS installation_id, u.id AS bot_id, u.username, u.display_name, u.avatar_id, \
         o.id AS owner_id, o.username AS owner_username, o.display_name AS owner_name, \
         o.avatar_id AS owner_avatar, EXISTS (SELECT 1 FROM agent_tab_channels t \
         WHERE t.installation_id = i.id AND t.channel_id = c.id) AS allowed \
         FROM channels c JOIN app_installations i ON i.workspace_id = c.workspace_id \
         JOIN agents g ON g.installation_id = i.id JOIN apps a ON a.id = i.app_id \
         JOIN users u ON u.id = g.bot_id JOIN users o ON o.id = g.owner_id \
         WHERE c.id = $1 AND ($2::uuid IS NULL OR i.id = $2) AND ((",
        app_live!(),
        " AND ",
        readable_predicate!("i.bot_id"),
        ") OR ($2 IS NOT NULL AND EXISTS (SELECT 1 FROM agent_tab_channels t \
         WHERE t.installation_id = i.id AND t.channel_id = c.id))) ORDER BY lower(u.display_name), i.id"
    ))
    .bind(channel.as_uuid())
    .bind(only.map(|installation| installation.as_uuid()))
    .fetch_all(conn)
    .await?;
    let agent = |a: Agent| TabAgentDto {
        installation_id: InstallationId::from_uuid(a.installation_id),
        bot: user_dto(a.bot_id, a.username, a.display_name, a.avatar_id, true),
        owner: user_dto(
            a.owner_id,
            a.owner_username,
            a.owner_name,
            a.owner_avatar,
            false,
        ),
        allowed: a.allowed,
    };
    Ok(agents.into_iter().map(agent).collect())
}

/// `GET /v1/channels/{id}/agent-tabs`.
pub(crate) async fn list(
    state: &AppState,
    actor: UserId,
    channel: ChannelId,
) -> Result<TabAgentsResponse, AppError> {
    let mut conn = state.pool.acquire().await?;
    managed(&mut conn, actor, channel).await?;
    let agents = agents_in(&mut conn, channel, None).await?;
    Ok(TabAgentsResponse { agents })
}

/// `PUT /v1/channels/{id}/agent-tabs/{installation}`: `actor` says yes to an agent's tabs there, or
/// takes that back, and the tabs with it.
pub(crate) async fn allow(
    state: &AppState,
    actor: UserId,
    channel: ChannelId,
    installation: InstallationId,
    req: &AllowTabsRequest,
) -> Result<TabAgentDto, AppError> {
    let mut tx = state.pool.begin().await?;
    let workspace = turn(&mut tx, actor, channel).await?;
    let agent = agents_in(&mut tx, channel, Some(installation)).await?.pop();
    let agent = agent.ok_or(AppError::NotFound)?;
    if agent.allowed == req.allowed {
        return Ok(agent);
    }
    let mut gone = Vec::new();
    let action = if req.allowed {
        let medium: String = sqlx::query_scalar("SELECT medium FROM channels WHERE id = $1")
            .bind(channel.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
        if medium != "text" {
            return Err(AppError::InvalidRequest("tabs go in text channels".into()));
        }
        sqlx::query(
            "INSERT INTO agent_tab_channels (installation_id, channel_id, allowed_by) \
             VALUES ($1, $2, $3)",
        )
        .bind(installation.as_uuid())
        .bind(channel.as_uuid())
        .bind(actor.as_uuid())
        .execute(&mut *tx)
        .await
        .map_err(db::not_found_if_gone)?;
        AuditAction::PanelAdded
    } else {
        // First: a word that's under way holds this.
        sqlx::query(
            "DELETE FROM agent_tab_channels WHERE installation_id = $1 AND channel_id = $2",
        )
        .bind(installation.as_uuid())
        .bind(channel.as_uuid())
        .execute(&mut *tx)
        .await?;
        gone = in_channel(&mut tx, channel).await?;
        gone.retain(|p| p.to.installation == installation && p.job.is_some());
        sqlx::query(
            "DELETE FROM app_panels WHERE installation_id = $1 AND channel_id = $2 \
             AND job_order IS NOT NULL",
        )
        .bind(installation.as_uuid())
        .bind(channel.as_uuid())
        .execute(&mut *tx)
        .await?;
        AuditAction::PanelRemoved
    };
    let name = moderation::name_in_log(&mut tx, channel).await?;
    let (bot, detail) = (Some(agent.bot.id), format!("tabs in {name}"));
    moderation::record_in_channel(&mut tx, workspace, actor, action, bot, &detail, channel).await?;
    tx.commit().await?;
    tell_gone(state, gone, PanelGone::Removed);
    Ok(TabAgentDto {
        allowed: req.allowed,
        ..agent
    })
}

/// These `people` can't read these `channels` any more, in this `tx`: the yes to those of them that are
/// agents ends, and to the agents of the others, or it would hold again when somebody lets them back
/// in. Their tabs stay, as other panels do.
pub(crate) async fn left(
    tx: &mut PgConnection,
    people: &[UserId],
    channels: &[ChannelId],
) -> Result<(), AppError> {
    let people: Vec<Uuid> = people.iter().map(|p| p.as_uuid()).collect();
    let channels: Vec<Uuid> = channels.iter().map(|c| c.as_uuid()).collect();
    sqlx::query(
        "DELETE FROM agent_tab_channels t USING agents g WHERE g.installation_id = t.installation_id \
         AND t.channel_id = ANY($2) AND (g.bot_id = ANY($1) \
         OR g.bot_id IN (SELECT k.bot_id FROM bot_keepers k WHERE k.user_id = ANY($1)))",
    )
    .bind(&people)
    .bind(&channels)
    .execute(tx)
    .await?;
    Ok(())
}

/// `PUT /v1/channels/{id}/panels/{installation}/{panel_id}/kept`: for the agent's owner, and who may
/// manage the channel.
pub(crate) async fn keep(
    state: &AppState,
    actor: UserId,
    channel: ChannelId,
    (installation, panel): (InstallationId, &str),
    req: &KeepTabRequest,
) -> Result<PanelDto, AppError> {
    let mut tx = state.pool.begin().await?;
    ensure_reads(&mut tx, actor, channel).await?;
    let tab = Placed::one(&mut tx, channel, installation, panel).await?;
    let tab = tab.filter(|tab| tab.job.is_some() && tab.open_to(actor));
    let tab = tab.ok_or(AppError::NotFound)?;
    if !tab.is_job_of(actor) {
        managed(&mut tx, actor, channel).await?;
    }
    sqlx::query(
        "UPDATE app_panels SET job_kept = $4 \
         WHERE channel_id = $1 AND installation_id = $2 AND panel_id = $3",
    )
    .bind(channel.as_uuid())
    .bind(installation.as_uuid())
    .bind(panel)
    .bind(req.kept)
    .execute(&mut *tx)
    .await?;
    let tab = Placed::one(&mut tx, channel, installation, panel).await?;
    let tab = tab.ok_or(AppError::NotFound)?;
    tx.commit().await?;
    tell(state, std::slice::from_ref(&tab));
    Ok(tab.dto())
}

// ---- By themselves ----

/// Take out the tabs whose time is over at `now`, and forget orders that old. How many tabs.
pub async fn sweep(state: &AppState, now: OffsetDateTime) -> Result<usize, AppError> {
    let mut conn = state.pool.acquire().await?;
    let rows: Vec<Row> = sqlx::query_as(OLD_JOBS)
        .bind(now - STAYS)
        .fetch_all(&mut *conn)
        .await?;
    let mut gone = Vec::new();
    for tab in placed(&mut conn, rows).await? {
        // One at a time, so it waits for nobody with a row in hand. Somebody may have kept it a
        // moment ago.
        if take_out(&mut conn, &tab).await? {
            gone.push(tab);
        }
    }
    // Those orders are too old for a tab by now.
    sqlx::query("DELETE FROM agent_tab_orders WHERE made_at < $1")
        .bind(now - STAYS)
        .execute(&mut *conn)
        .await?;
    drop(conn);
    let how_many = gone.len();
    tell_gone(state, gone, PanelGone::Removed);
    Ok(how_many)
}

pub fn spawn_sweeper(state: AppState) {
    // Detached on purpose: it ends with the server.
    tokio::spawn(async move {
        let mut every = tokio::time::interval(SWEEP_EVERY);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            match sweep(&state, OffsetDateTime::now_utc()).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(swept = n, "took out tabs of jobs that are long over"),
                Err(e) => tracing::warn!(error = %e, "taking out old tabs failed"),
            }
        }
    });
}
