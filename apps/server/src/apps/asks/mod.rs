//! A bot asks, a person says yes (`asks.v1`, ADR-0016's amendment of 2026-12-28). The server
//! freezes what the bot wrote, takes the first answer of somebody who may give one ([`answers`]),
//! and hands a yes out once, for exactly that, in its time ([`once`]). What stops the bot ends its
//! asks ([`ends`]), and the bot may take one back ([`own`]).
//!
//! **Locks, then questions.** Whatever changes an ask holds, in this order: the workspace (if
//! somebody's rights matter: a change of role, a removal, a ban and a time-out wait for it), the
//! channel, the app, the installation and the ask. Only then it asks who may, and by
//! `clock_timestamp()`: `now()` is when the transaction began, before it waited. What stops an app
//! holds that first, so it can't wait for a channel: it marks the ask, and [`ends`] tells people.
//!
//! Nothing here logs what's on a card.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::{
    AskId, ChannelId, ChannelMedium, ClientAskId, ClientMessageId, InstallationId, InteractionId,
    MessageId, UserId, WorkspaceId,
};
use yapp_protocol::asks::{
    ASK_FORMAT, AskAfter, AskAnswerers, AskCard, AskCardDto, AskCardError, AskDoer, AskMade,
    AskState, MAX_ASK_SAYS_CHARS, NewAsk, check_line,
};
use yapp_protocol::http::MessageDto;

use super::api;
use super::bot::BotPrincipal;
use super::limits::{Refused, Use};
use super::live::installation_live;
use super::outbox::AskNews;
use super::registry::stored;
use crate::app::AppState;
use crate::authz::readable_predicate;
use crate::chat;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};
use crate::messaging::{self, Content, PostOutcome};
use crate::moderation::{BanLock, lock_bans};
use crate::threads;

pub mod answers;
pub(crate) mod ends;
pub mod once;
pub mod own;

/// At most this many open asks of an app in one channel, and in its workspace, and this many a day
/// in one channel. Deleted ones count for the day.
const OPEN_IN_CHANNEL: i64 = 3;
const OPEN_IN_WORKSPACE: i64 = 10;
const A_DAY_IN_CHANNEL: i64 = 20;

/// How soon and how late an ask may end, and when it does if the bot doesn't say.
const SOONEST: Duration = Duration::minutes(1);
const LATEST: Duration = Duration::days(7);
const USUAL: Duration = Duration::hours(24);

/// SQL: the state of the ask `k` by the clock as it is now. A yes can be taken for an hour.
macro_rules! state_now {
    () => {
        "(CASE WHEN k.state = 'open' AND k.until <= clock_timestamp() THEN 'ran_out' \
          WHEN k.state = 'yes' AND k.answered_at <= clock_timestamp() - interval '1 hour' \
          THEN 'void' ELSE k.state END)"
    };
}

/// SQL: the person `$id` as a `UserDto`.
macro_rules! person {
    ($id:literal) => {
        concat!(
            "(SELECT json_build_object('id', p.id, 'username', p.username, 'display_name', \
             p.display_name, 'avatar', p.avatar_id) FROM users p WHERE p.id = ",
            $id,
            ")"
        )
    };
}

/// The `ask` column of `select_messages!`: the ask on the message `m` as an `AskDto`, or NULL.
macro_rules! ask_column {
    () => {
        concat!(
            "(SELECT json_build_object('card', k.card, 'state', ",
            $crate::apps::asks::state_now!(),
            ", 'used_by', ",
            $crate::apps::asks::person!("(k.card #>> '{after,user}')::uuid"),
            ", 'answer', CASE WHEN k.answer IS NOT NULL THEN json_build_object('answer', k.answer, \
             'by', ",
            $crate::apps::asks::person!("k.answered_by"),
            ", 'at', k.answered_at, 'says', k.answer_says) END, 'taken_at', k.taken_at, \
             'over_at', coalesce(k.over_at, CASE ",
            $crate::apps::asks::state_now!(),
            " WHEN 'ran_out' THEN k.until WHEN 'void' THEN k.answered_at + interval '1 hour' END), \
             'bot_says', k.bot_says) \
             FROM app_asks k WHERE k.message_id = m.id AND k.card IS NOT NULL) AS ask"
        )
    };
}
pub(crate) use {ask_column, person, state_now};

/// SQL: whoever has the `memberships` row `r` may answer, by their built-in role alone: the owner,
/// or an admin for a day. Whoever comes to own the workspace later waits the day too.
macro_rules! long_enough {
    () => {
        "(r.role IN ('owner', 'admin') \
          AND r.role_since <= clock_timestamp() - interval '24 hours')"
    };
}
use long_enough;

/// A card that can't be shown as it is, said to whoever sent it.
fn refused(why: AskCardError) -> AppError {
    AppError::InvalidRequest(why.to_string())
}

/// An optional line with an answer, or from the bot about how it went.
fn checked(says: Option<&String>) -> Result<(), AppError> {
    says.map_or(Ok(()), |says| check_line("says", says, MAX_ASK_SAYS_CHARS))
        .map_err(refused)
}

/// An ask to post: frozen, with its fingerprint.
pub(crate) struct CheckedAsk {
    card: AskCardDto,
    fingerprint: [u8; 32],
    asked: Vec<u8>,
    req: NewAsk,
    bot: BotPrincipal,
}

/// Store `ask` for the new `message`, in the post's transaction.
pub(crate) async fn create(
    tx: &mut PgConnection,
    message: MessageId,
    ask: &CheckedAsk,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO app_asks (id, message_id, channel_id, workspace_id, app_id, installation_id, \
         client_ask_id, action, action_title, asked, card, fingerprint, interaction_id, until) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
    )
    .bind(ask.card.ask_id.as_uuid())
    .bind(message.as_uuid())
    .bind(ask.card.channel_id.as_uuid())
    .bind(ask.bot.workspace.as_uuid())
    .bind(ask.bot.app.as_uuid())
    .bind(ask.bot.installation.as_uuid())
    .bind(ask.req.client_ask_id.as_uuid())
    .bind(&ask.card.action)
    .bind(&ask.card.action_title)
    .bind(&ask.asked)
    .bind(sqlx::types::Json(&ask.card))
    .bind(ask.fingerprint.as_slice())
    .bind(ask.req.interaction_id.map(|id| id.as_uuid()))
    .bind(ask.card.until)
    .execute(tx)
    .await?;
    Ok(())
}

/// Nobody changes what an ask says, its bot included.
pub(crate) async fn refuse_edit(tx: &mut PgConnection, message: MessageId) -> Result<(), AppError> {
    match on_message(tx, message).await? {
        Some(_) => Err(AppError::Conflict(
            "this message asks for a yes, and what it asks never changes: take it back and ask \
             again",
        )),
        None => Ok(()),
    }
}

/// Whoever wrote `message` deletes it. A bot that asked and got an answer can't: it could ask,
/// act and wipe the card.
pub(crate) async fn refuse_own_delete(
    tx: &mut PgConnection,
    message: MessageId,
) -> Result<(), AppError> {
    match on_message(tx, message).await? {
        Some(true) => Err(AppError::Conflict(
            "somebody answered this, so only a moderator can delete it",
        )),
        _ => Ok(()),
    }
}

/// Whether `message` asks for a yes, and if so, whether somebody answered.
async fn on_message(tx: &mut PgConnection, message: MessageId) -> sqlx::Result<Option<bool>> {
    sqlx::query_scalar("SELECT answer IS NOT NULL FROM app_asks WHERE message_id = $1")
        .bind(message.as_uuid())
        .fetch_optional(tx)
        .await
}

/// `message` is deleted: its ask is over, and everything it said goes, waiting events included.
/// The row stays, so that it still counts for the day.
///
/// The ask's app is held first: storing the event of this delete needs it, and whoever stops the
/// app or gives it a new version holds it and then wants its asks. The other way round, the two
/// would wait for each other.
pub(crate) async fn forget(tx: &mut PgConnection, message: MessageId) -> sqlx::Result<()> {
    sqlx::query(
        "SELECT 1 FROM apps WHERE id = (SELECT app_id FROM app_asks WHERE message_id = $1) \
         FOR KEY SHARE",
    )
    .bind(message.as_uuid())
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE app_asks SET asked = NULL, card = NULL, fingerprint = NULL, answer_says = NULL, \
         bot_says = NULL, untold = false, over_at = coalesce(over_at, clock_timestamp()), \
         state = CASE state WHEN 'open' THEN 'stopped' WHEN 'yes' THEN 'void' ELSE state END \
         WHERE message_id = $1",
    )
    .bind(message.as_uuid())
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM app_events WHERE message_id = $1 AND type IN ('ask.answered', 'ask.over')",
    )
    .bind(message.as_uuid())
    .execute(tx)
    .await?;
    Ok(())
}

/// [`Config::asks`](crate::app::Config::asks) is off.
const SWITCHED_OFF: AppError = AppError::Unavailable(
    "bots can't ask people for a yes on this server yet: `asks.v1` isn't in `features` of \
     GET /v1/bot/me",
);

/// `POST /v1/bot/channels/{id}/asks`.
pub async fn ask(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path(channel): Path<String>,
    body: Result<Json<NewAsk>, JsonRejection>,
) -> Result<(StatusCode, Json<AskMade>), AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    api::count(&state, &bot, Use::Write(channel))?;
    api::require(&bot, Scope::Asks)?;
    api::require(&bot, Scope::MessagesWrite)?;
    let (status, made) = to_the_end(async move { make(&state, bot, channel, req).await }).await?;
    Ok((status, Json(made)))
}

async fn make(
    state: &AppState,
    bot: BotPrincipal,
    channel: ChannelId,
    req: NewAsk,
) -> Result<(StatusCode, AskMade), AppError> {
    let everything = serde_json::to_vec(&(channel, &req)).map_err(anyhow::Error::from)?;
    let asked = Sha256::digest(everything).to_vec();
    let mut tx = state.pool.begin().await?;
    // Before anything is held, so that a bot that may not holds nobody up; and again by `post_in`.
    api::may_post(&mut tx, &bot, channel).await?;
    lock_bans(&mut tx, bot.workspace, BanLock::Check).await?;
    let medium: Option<String> =
        sqlx::query_scalar("SELECT medium FROM channels WHERE id = $1 FOR UPDATE")
            .bind(channel.as_uuid())
            .fetch_optional(&mut *tx)
            .await?;
    if medium.ok_or(AppError::NotFound)? == ChannelMedium::Forum.as_str() {
        return Err(AppError::InvalidRequest(
            "a bot can't ask in a forum: ask in a channel".into(),
        ));
    }
    let running = hold_app(&mut tx, bot.installation, &bot).await?;
    if let Some(before) = asked_before(&mut tx, &bot, &req, &asked).await? {
        return Ok((StatusCode::OK, before));
    }
    // Only now, as whoever asked before it was turned off has an ask to hear of.
    if !state.config.asks {
        return Err(SWITCHED_OFF);
    }
    let title = (running.actions.iter().find(|(id, _)| *id == req.action))
        .map(|(_, title)| title.clone())
        .ok_or_else(|| {
            AppError::InvalidRequest(
                "action: not one of those in the manifest that an admin approved".into(),
            )
        })?;
    ensure_room(&mut tx, &bot, channel).await?;
    ensure_answerable(&mut tx, channel).await?;
    let after = match req.interaction_id {
        Some(used) => Some(used_before(&mut tx, bot.installation, channel, used).await?),
        None => None,
    };
    let card = AskCardDto {
        format: ASK_FORMAT,
        ask_id: AskId::new(),
        channel_id: channel,
        bot: bot.user.id,
        bot_name: running.name,
        does: AskDoer::Bot,
        action: req.action.clone(),
        action_title: title,
        title: req.title.clone(),
        to: req.to.clone(),
        exactly: req.exactly.clone(),
        yes: req.yes.clone(),
        undo: req.undo.clone(),
        why: req.why.clone(),
        until: ends_at(&mut tx, req.until).await?,
        answered_by: AskAnswerers::Admins,
        yeses: 1,
        after,
    };
    let content = Content::ask(CheckedAsk {
        fingerprint: *card.fingerprint().map_err(refused)?.as_bytes(),
        card: card.clone(),
        asked,
        req,
        bot: bot.clone(),
    });
    let key = ClientMessageId::from_uuid(card.ask_id.as_uuid());
    let posted = match messaging::post_in(&mut tx, bot.user.id, channel, key, &content).await? {
        PostOutcome::Created(posted) | PostOutcome::Replayed(posted) => posted,
        PostOutcome::Held(held) => return Err(AppError::Held(held)),
    };
    tx.commit().await?;
    state.events_queued();
    chat::publish_post(state, channel, &posted);
    let made = AskMade {
        message_id: posted.message.id,
        card: AskCard::Known(Box::new(card)),
    };
    Ok((StatusCode::CREATED, made))
}

/// What an installation runs on, held until the transaction ends.
struct Running {
    /// The bot's name.
    name: String,
    /// What it may ask a yes for: each action's id and title.
    actions: Vec<(String, String)>,
}

/// Hold the app of `installation` and the installation, in that order, so that stopping it, a new
/// version and a new token come before this or after. Asks at once are counted one after another.
async fn hold_rows(tx: &mut PgConnection, installation: InstallationId) -> sqlx::Result<()> {
    for sql in [
        "SELECT 1 FROM apps WHERE id = (SELECT app_id FROM app_installations WHERE id = $1) \
         FOR SHARE",
        // Not `FOR UPDATE`, which an event for this bot in another channel would wait for.
        "SELECT 1 FROM app_installations WHERE id = $1 FOR NO KEY UPDATE",
    ] {
        sqlx::query(sql)
            .bind(installation.as_uuid())
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

/// [`hold_rows`], for `bot`, which asked for something: it still runs, with the token it came with,
/// and may still ask.
async fn hold_app(
    tx: &mut PgConnection,
    installation: InstallationId,
    bot: &BotPrincipal,
) -> Result<Running, AppError> {
    hold_rows(tx, installation).await?;
    let row: Option<(String, String)> = sqlx::query_as(concat!(
        "SELECT u.display_name, v.manifest FROM app_installations i JOIN apps a ON a.id = i.app_id \
         JOIN app_versions v ON v.id = i.version_id JOIN users u ON u.id = i.bot_id \
         JOIN bot_tokens t ON t.installation_id = i.id AND t.token_hash = $2 \
         WHERE i.id = $1 AND 'asks' = ANY(v.scopes) AND ",
        installation_live!()
    ))
    .bind(installation.as_uuid())
    .bind(bot.token.as_bytes())
    .fetch_optional(&mut *tx)
    .await?;
    let (name, manifest) = row.ok_or(AppError::AppDisabled)?;
    let actions = (stored(&manifest)?.actions().iter())
        .map(|action| (action.id.clone(), action.title.clone()))
        .collect();
    Ok(Running { name, actions })
}

/// The ask that `req` made before, if it did. A bot must not believe that new words were asked.
async fn asked_before(
    tx: &mut PgConnection,
    bot: &BotPrincipal,
    req: &NewAsk,
    asked: &[u8],
) -> Result<Option<AskMade>, AppError> {
    type Row = (Uuid, Option<Vec<u8>>, Option<sqlx::types::Json<AskCard>>);
    let row: Option<Row> = sqlx::query_as(
        "SELECT message_id, asked, card FROM app_asks \
         WHERE installation_id = $1 AND client_ask_id = $2",
    )
    .bind(bot.installation.as_uuid())
    .bind(req.client_ask_id.as_uuid())
    .fetch_optional(tx)
    .await?;
    match row {
        None => Ok(None),
        Some((message, Some(was), Some(card))) if was == asked => Ok(Some(AskMade {
            message_id: MessageId::from_uuid(message),
            card: card.0,
        })),
        Some((_, Some(_), _)) => Err(AppError::Conflict(
            "this client_ask_id asked something else before: use a new one",
        )),
        Some(_) => Err(AppError::Conflict("this ask was deleted")),
    }
}

/// Few enough are open, and were asked today. The caller holds the installation.
async fn ensure_room(
    tx: &mut PgConnection,
    bot: &BotPrincipal,
    channel: ChannelId,
) -> Result<(), AppError> {
    let (here, everywhere, today, wait): (i64, i64, i64, Option<f64>) = sqlx::query_as(concat!(
        "SELECT count(*) FILTER (WHERE s.open AND s.here), count(*) FILTER (WHERE s.open), \
         count(*) FILTER (WHERE s.today AND s.here), \
         extract(epoch FROM min(s.created_at) FILTER (WHERE s.today AND s.here) \
             + interval '1 day' - clock_timestamp())::float8 \
         FROM (SELECT ",
        state_now!(),
        " = 'open' AS open, k.channel_id = $3 AS here, k.created_at, \
         k.created_at > clock_timestamp() - interval '1 day' AS today FROM app_asks k \
         WHERE k.app_id = $1 AND k.workspace_id = $2 \
         AND k.created_at > clock_timestamp() - interval '8 days') s"
    ))
    .bind(bot.app.as_uuid())
    .bind(bot.workspace.as_uuid())
    .bind(channel.as_uuid())
    .fetch_one(tx)
    .await?;
    if here >= OPEN_IN_CHANNEL {
        return Err(AppError::Conflict(
            "3 asks of this app are open in this channel: wait for an answer, or take one back",
        ));
    }
    if everywhere >= OPEN_IN_WORKSPACE {
        return Err(AppError::Conflict(
            "10 asks of this app are open here: wait for an answer, or take one back",
        ));
    }
    if today >= A_DAY_IN_CHANNEL {
        return Err(AppError::BotLimited(Refused {
            retry_after_s: wait.unwrap_or_default().max(1.0).ceil() as u64,
            limit: "20 asks a day in one channel",
        }));
    }
    Ok(())
}

/// Somebody who may answer reads the channel: otherwise it would wait for nobody.
async fn ensure_answerable(tx: &mut PgConnection, channel: ChannelId) -> Result<(), AppError> {
    let somebody: bool = sqlx::query_scalar(concat!(
        "SELECT EXISTS (SELECT 1 FROM channels c JOIN memberships r \
         ON r.workspace_id = c.workspace_id JOIN users u ON u.id = r.user_id \
         WHERE c.id = $1 AND u.kind <> 'bot' AND ",
        long_enough!(),
        " AND ",
        readable_predicate!("r.user_id"),
        ")"
    ))
    .bind(channel.as_uuid())
    .fetch_one(tx)
    .await?;
    match somebody {
        true => Ok(()),
        false => Err(AppError::Conflict(
            "nobody who may answer reads this channel: that's the owner, and whoever has been an \
             admin for a day",
        )),
    }
}

/// Who used the bot, if they did so here in the last 15 minutes and still read the channel. A use
/// starts one ask, and one of a panel that somebody only tries is nobody else's to know of.
async fn used_before(
    tx: &mut PgConnection,
    installation: InstallationId,
    channel: ChannelId,
    used: InteractionId,
) -> Result<AskAfter, AppError> {
    let row: Option<(Uuid, Option<String>)> = sqlx::query_as(concat!(
        "SELECT x.user_id, x.command FROM app_interactions x JOIN channels c ON c.id = x.channel_id \
         WHERE x.id = $1 AND x.installation_id = $2 AND x.channel_id = $3 AND NOT x.from_trial \
         AND x.used_at > clock_timestamp() - interval '15 minutes' \
         AND NOT EXISTS (SELECT 1 FROM app_asks k WHERE k.interaction_id = x.id) AND ",
        readable_predicate!("x.user_id")
    ))
    .bind(used.as_uuid())
    .bind(installation.as_uuid())
    .bind(channel.as_uuid())
    .fetch_optional(tx)
    .await?;
    let (user, command) = row.ok_or(AppError::Conflict(
        "interaction_id: not a use of this bot in this channel in the last 15 minutes, or one that \
         an ask came of already",
    ))?;
    let user = UserId::from_uuid(user);
    Ok(match command {
        Some(name) => AskAfter::Command { user, name },
        None => AskAfter::Press { user },
    })
}

/// When an ask ends for which the bot wants `until`.
async fn ends_at(
    tx: &mut PgConnection,
    until: Option<OffsetDateTime>,
) -> Result<OffsetDateTime, AppError> {
    let now: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(tx)
        .await?;
    let whole = |at: OffsetDateTime| at.replace_nanosecond(0).unwrap_or(at);
    match until {
        None => Ok(whole(now + USUAL)),
        Some(at) if (now + SOONEST..=now + LATEST).contains(&at) => Ok(at),
        Some(_) => Err(AppError::InvalidRequest(
            "until: from a minute to seven days from now".into(),
        )),
    }
}

/// Where an ask is, which never changes: what has to be held before the ask itself.
#[derive(FromRow)]
struct Place {
    channel_id: Uuid,
    workspace_id: Uuid,
    installation_id: Uuid,
}

impl Place {
    async fn of(conn: &mut PgConnection, ask: AskId) -> Result<Self, AppError> {
        sqlx::query_as(
            "SELECT channel_id, workspace_id, installation_id FROM app_asks \
             WHERE id = $1 AND card IS NOT NULL",
        )
        .bind(ask.as_uuid())
        .fetch_optional(conn)
        .await?
        .ok_or(AppError::NotFound)
    }

    fn channel(&self) -> ChannelId {
        ChannelId::from_uuid(self.channel_id)
    }

    fn installation(&self) -> InstallationId {
        InstallationId::from_uuid(self.installation_id)
    }
}

/// An ask, held with all that decides about it, and as it is now.
#[derive(FromRow)]
struct Held {
    id: Uuid,
    client_ask_id: Uuid,
    message_id: Uuid,
    channel_id: Uuid,
    workspace_id: Uuid,
    installation_id: Uuid,
    /// [`state_now`].
    state: String,
    card: sqlx::types::Json<AskCard>,
    fingerprint: Vec<u8>,
    action_title: String,
    answer: Option<String>,
    answered_by: Option<Uuid>,
    run: Option<Uuid>,
    /// It was taken in the last minute.
    just_taken: bool,
    /// The revision that a change to its message takes.
    #[sqlx(skip)]
    rev: i64,
}

impl Held {
    /// The ask, held after everything before it in the order of locks.
    async fn hold(tx: &mut PgConnection, ask: AskId, place: &Place) -> Result<Self, AppError> {
        let workspace = WorkspaceId::from_uuid(place.workspace_id);
        lock_bans(&mut *tx, workspace, BanLock::Check).await?;
        let rev = messaging::next_rev(&mut *tx, place.channel()).await?;
        hold_rows(&mut *tx, place.installation()).await?;
        sqlx::query("SELECT 1 FROM app_asks WHERE id = $1 FOR UPDATE")
            .bind(ask.as_uuid())
            .execute(&mut *tx)
            .await?;
        // By itself: with the lock, the clock would be read before the wait for it.
        let held: Option<Self> = sqlx::query_as(concat!(
            "SELECT k.id, k.client_ask_id, k.message_id, k.channel_id, k.workspace_id, \
             k.installation_id, ",
            state_now!(),
            " AS state, k.card, k.fingerprint, k.action_title, k.answer, k.answered_by, \
             k.run, coalesce(k.taken_at > clock_timestamp() - interval '1 minute', false) \
             AS just_taken FROM app_asks k WHERE k.id = $1 AND k.card IS NOT NULL"
        ))
        .bind(ask.as_uuid())
        .fetch_optional(tx)
        .await?;
        let held = held.ok_or(AppError::NotFound)?;
        Ok(Self { rev, ..held })
    }

    fn channel(&self) -> ChannelId {
        ChannelId::from_uuid(self.channel_id)
    }

    fn message(&self) -> MessageId {
        MessageId::from_uuid(self.message_id)
    }

    fn news(&self) -> AskNews {
        AskNews {
            ask: AskId::from_uuid(self.id),
            client: ClientAskId::from_uuid(self.client_ask_id),
            installation: InstallationId::from_uuid(self.installation_id),
            channel: self.channel(),
            message: self.message(),
        }
    }

    /// Its message, as it is after a change that takes the next revision.
    async fn changed(&self, tx: &mut PgConnection) -> Result<MessageDto, AppError> {
        messaging::take_rev(&mut *tx, self.channel(), self.message(), self.rev).await?;
        let mut messages = messaging::by_ids(&mut *tx, &[self.message_id]).await?;
        let mut message = messages.remove(&self.message()).ok_or(AppError::NotFound)?;
        threads::attach(tx, std::slice::from_mut(&mut message)).await?;
        Ok(message)
    }
}

/// The state called `name` in the database.
fn state_called(name: &str) -> AskState {
    serde_json::from_value(name.into()).unwrap_or(AskState::Unknown)
}
