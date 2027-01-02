//! What kind of work an agent does right now (`agents.doing.v1`, ADR-0022, 17, threat T217), for those
//! who may read the message that began the job. The hub alone holds it and decides who's told
//! ([`crate::hub::Hub::say_agent_doing`]). It's written nowhere else: not in the database or a log.
//!
//! - **Asked at each word** ([`may`], [`begins_a_job`]): the agent's token, that it may run and post
//!   there, that its owner reads the channel, and that the message is its owner's order to it. The word
//!   is taken while the transaction that asked holds the token, the message and the job's tab, so
//!   whoever takes one of them back ends the word after it, and never before it.
//! - **Ended as soon as one of them goes** ([`recheck`], [`ended`]), or when it isn't said again
//!   ([`spawn_clock`]), which is how an agent's program ends it that just stops. A refused word ends
//!   what was said before, too.
//!
//! No bot is ever in a conversation, so no block between two people has a say here, as with typing in
//! a channel. An app leaves out the agents its person blocked.

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;
use tokio::sync::{Mutex, OwnedMutexGuard};
use yapp_app_manifest::Scope;
use yapp_domain::{ChannelId, InstallationId, MessageId, UserId, mentions_bot};
use yapp_protocol::agent_doing::{SayAgentDoingRequest, helpers_of};

use crate::app::AppState;
use crate::apps::api::{count, may_post, require};
use crate::apps::bot::BotPrincipal;
use crate::apps::limits::Use;
use crate::apps::panels::jobs;
use crate::authz;
use crate::error::AppError;
use crate::hub::{AgentJob, AgentMaySay, AgentWordRefused};

/// How often at most a job's people are told that it does something else.
pub const TOLD_EVERY: Duration = Duration::from_secs(1);
/// How often it's looked whether something wasn't said again.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// How often it's asked again for a word that somebody's loss of a channel got in between.
const TRIES: usize = 3;

const TOO_MANY: &str = "this agent says what it does for as many jobs as it may";
const BUSY: &str = "who may be in this channel is changing: say it again";
const IS_OVER: &str = "this job is over";

/// What one agent says is taken in the order it came: a word that waits for the database doesn't land
/// after a newer one, or after that the job is over.
#[derive(Default)]
pub struct Turns(StdMutex<HashMap<InstallationId, Arc<Mutex<()>>>>);

impl Turns {
    async fn of(&self, agent: InstallationId) -> OwnedMutexGuard<()> {
        let turn = {
            let mut all = self.0.lock().unwrap_or_else(|p| p.into_inner());
            // Those that nobody has or waits for.
            all.retain(|_, turn| Arc::strong_count(turn) > 1);
            Arc::clone(all.entry(agent).or_default())
        };
        turn.lock_owned().await
    }
}

/// `PUT /v1/bot/channels/{id}/doing/{order}`: `bot` does `said` for the job that `order` began.
pub(super) async fn says(
    state: &AppState,
    bot: &BotPrincipal,
    (channel, order): (ChannelId, MessageId),
    said: Result<SayAgentDoingRequest, AppError>,
) -> Result<(), AppError> {
    ensure_agent(bot)?;
    let job = AgentJob {
        installation: bot.installation,
        channel,
        order,
    };
    let _turn = state.agent_doing_turns.of(bot.installation).await;
    let taken = match said {
        Ok(said) => take(state, bot, job, said).await,
        Err(e) => Err(e),
    };
    // If nobody could be asked, what was said stays for its time.
    if taken
        .as_ref()
        .is_err_and(|e| !matches!(e, AppError::Internal(_)))
    {
        ended(state, job);
    }
    taken
}

/// `DELETE` of the same: that job is over. Always taken.
pub(super) async fn is_over(
    state: &AppState,
    bot: &BotPrincipal,
    (channel, order): (ChannelId, MessageId),
) -> Result<(), AppError> {
    ensure_agent(bot)?;
    let _turn = state.agent_doing_turns.of(bot.installation).await;
    ended(
        state,
        AgentJob {
            installation: bot.installation,
            channel,
            order,
        },
    );
    Ok(())
}

fn ensure_agent(bot: &BotPrincipal) -> Result<(), AppError> {
    if bot.owner.is_none() {
        return Err(AppError::NotFound);
    }
    require(bot, Scope::MessagesWrite)
}

async fn take(
    state: &AppState,
    bot: &BotPrincipal,
    job: AgentJob,
    said: SayAgentDoingRequest,
) -> Result<(), AppError> {
    let word = (said.kind, helpers_of(said.kind, said.helpers));
    let every = state.config.agent_doing_told_every;
    if let Err(limited) = count(state, bot, Use::Doing) {
        let taken = state.hub.say_agent_doing_too_often(job, word, every);
        tell_later(state, job, taken.ok_or(limited)?);
        return Ok(());
    }
    for _ in 0..TRIES {
        let as_of = Instant::now();
        let mut tx = state.pool.begin().await?;
        let owner = may(state, &mut tx, bot, job.channel).await?;
        let only_in_thread = begins_a_job(state, &mut tx, bot, owner, &job).await?;
        let may = AgentMaySay {
            as_of,
            bot: bot.clone(),
            only_in_thread,
        };
        let taken = state.hub.say_agent_doing(job, word, may, every);
        // Only now: until then nobody takes back what let it.
        tx.commit().await?;
        match taken {
            Ok(wait) => {
                tell_later(state, job, wait);
                return Ok(());
            }
            Err(AgentWordRefused::AskAgain) => {}
            Err(AgentWordRefused::TooManyJobs) => return Err(AppError::Conflict(TOO_MANY)),
        }
    }
    Err(AppError::Conflict(BUSY))
}

/// What lets `bot` say anything about its jobs in `channel`, held until `tx` ends. Whose it is.
async fn may(
    state: &AppState,
    tx: &mut PgConnection,
    bot: &BotPrincipal,
    channel: ChannelId,
) -> Result<UserId, AppError> {
    let owner = super::hold(state, tx, bot).await?.id;
    may_post(tx, bot, channel).await?;
    match authz::can_read(tx, owner, channel).await? {
        true => Ok(owner),
        false => Err(AppError::NotFound),
    }
}

/// `job` began with a message that its `owner` wrote to `bot` in that channel, not long ago, and it
/// isn't over. Whether that message is a reply only in a thread. The message stays as it is until `tx`
/// ends, and so does the job's tab.
///
/// It's the rule for a job's tab ([`jobs`]), less that somebody allowed those. What a job under way
/// began with may be older by now, or changed.
async fn begins_a_job(
    state: &AppState,
    tx: &mut PgConnection,
    bot: &BotPrincipal,
    owner: UserId,
    job: &AgentJob,
) -> Result<bool, AppError> {
    #[derive(FromRow)]
    struct Order {
        body: String,
        answers_it: bool,
        is_recent: bool,
        only_in_thread: bool,
    }
    let order: Option<Order> = sqlx::query_as(
        "SELECT m.body, coalesce(r.author_id = $4, false) AS answers_it, \
         m.created_at > $5 AS is_recent, m.seq IS NULL AS only_in_thread \
         FROM messages m LEFT JOIN messages r ON r.id = m.reply_to \
         WHERE m.id = $1 AND m.channel_id = $2 AND m.author_id = $3 \
         AND m.deleted_at IS NULL AND m.forwarded IS NULL FOR SHARE OF m",
    )
    .bind(job.order.as_uuid())
    .bind(job.channel.as_uuid())
    .bind(owner.as_uuid())
    .bind(bot.user.id.as_uuid())
    .bind(OffsetDateTime::now_utc() - jobs::STAYS)
    .fetch_optional(&mut *tx)
    .await?;
    let order = order.ok_or(AppError::NotFound)?;
    let is_to_it = || order.answers_it || mentions_bot(&order.body, &bot.user.username);
    if !(state.hub.has_agent_doing(job) || order.is_recent && is_to_it()) {
        return Err(AppError::NotFound);
    }
    if jobs::is_over(tx, job).await? {
        return Err(AppError::Conflict(IS_OVER));
    }
    Ok(order.only_in_thread)
}

/// Tell of `job` after `wait`, if it's to be told later.
fn tell_later(state: &AppState, job: AgentJob, wait: Option<Duration>) {
    let Some(wait) = wait else {
        return;
    };
    let hub = state.hub.clone();
    // Detached on purpose: it's over in a moment, and there's one for each job at most.
    tokio::spawn(async move {
        tokio::time::sleep(wait).await;
        hub.tell_agent_doing(job);
    });
}

/// `job` is over, if it was under way.
pub(crate) fn ended(state: &AppState, job: AgentJob) {
    state.hub.end_agent_doings(|held| *held == job);
}

/// The message `order` in `channel` was deleted: no job goes on that it began.
pub(crate) fn order_deleted(state: &AppState, channel: ChannelId, order: MessageId) {
    (state.hub).end_agent_doings(|job| job.order == order && job.channel == channel);
}

/// What the agents that `whose` picks may do, or where, has changed: what they may no longer say is
/// over before this returns.
pub(crate) async fn recheck(state: &AppState, whose: impl Fn(&BotPrincipal) -> bool) {
    for (job, bot) in state.hub.agent_jobs(whose) {
        let asked = async {
            let mut tx = state.pool.begin().await?;
            may(state, &mut tx, &bot, job.channel).await
        };
        match asked.await {
            Ok(_) => {}
            // It's asked again when the agent says it again, which it has to soon.
            Err(AppError::Internal(e)) => {
                tracing::warn!(error = %e, "looking at what an agent may say failed");
            }
            Err(_) => ended(state, job),
        }
    }
}

/// Until shutdown, end what wasn't said again.
pub fn spawn_clock(state: AppState) {
    // Detached on purpose: it ends with the server.
    tokio::spawn(async move {
        let mut look = tokio::time::interval(LOOK_EVERY);
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = state.shutdown.cancelled() => return,
                _ = look.tick() => {}
            }
            let config = &state.config;
            (state.hub)
                .expire_agent_doings(config.agent_doing_holds, config.agent_doing_told_every);
        }
    });
}
