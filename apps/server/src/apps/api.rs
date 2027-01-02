//! The bot API (ADR-0016 sections 3 and 6). Every request is checked in one order:
//!
//! 1. the installation is enabled and its app not switched off (by [`super::bot`], when
//!    the token is read);
//! 2. the installation's limits ([`super::limits`]): every request counts, a read
//!    against the read budget and a write against the write budget, before anything
//!    else is looked up, so a bot that is refused over and over still runs out;
//! 3. the scope for the action is approved;
//! 4. the rule in [`crate::authz`] holds for the bot's user, unchanged, as for a person
//!    doing the same (reading needs read access; posting, editing, deleting and
//!    reacting need what posting needs): a channel it can't read is the same `404` as
//!    one that doesn't exist;
//! 5. the action's own rule (only its own messages).
//!
//! The change itself then goes through [`crate::chat`], the path people's changes take.

use std::collections::HashSet;
use std::time::Instant;

use sqlx::PgConnection;
use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::{ChannelId, MessageBody, MessageId, ReactionEmoji, UserId};
use yapp_protocol::apps::BotSelfDto;
use yapp_protocol::bot::{
    BotAuthorDto, BotEditRequest, BotHistoryResponse, BotMemberDto, BotMembersResponse,
    BotMessageDto, BotPostRequest, BotReadersResponse, MAX_READERS_ASKED,
};
use yapp_protocol::http::MessageDto;
use yapp_protocol::interactions::ComponentDto;

use crate::app::AppState;
use crate::apps::agents::stops::{Read, Reading};
use crate::apps::agents::{offers, orders};
use crate::apps::bot::BotPrincipal;
use crate::apps::components::{self, Components};
use crate::apps::limits::Use;
use crate::apps::live::known_to;
use crate::apps::making::bots;
use crate::chat::{self, Sent};
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::messaging::{self, Content, Page, Revision};
use crate::{authz, workspaces};

/// Step 3: refuse unless `scope` is approved.
pub(crate) fn require(bot: &BotPrincipal, scope: Scope) -> Result<(), AppError> {
    if bot.scopes.contains(&scope) {
        Ok(())
    } else {
        Err(AppError::MissingScope(scope))
    }
}

/// Step 4, for reading a channel.
pub(super) async fn may_read(
    conn: &mut PgConnection,
    bot: &BotPrincipal,
    channel: ChannelId,
) -> Result<(), AppError> {
    if authz::can_read(conn, bot.user.id, channel).await? {
        Ok(())
    } else {
        Err(AppError::NotFound)
    }
}

/// Whether it may show anything to others: not while only its maker has it, nor once they may no
/// longer have it here.
async fn may_speak(conn: &mut PgConnection, bot: &BotPrincipal) -> Result<(), AppError> {
    if bot.trying {
        return Err(AppError::Conflict(
            "only its maker has this bot so far: it can answer them, and says nothing to others",
        ));
    }
    bots::ensure_had(conn, bot).await
}

/// Step 4, for writing in a channel: what people need to post or edit, and [`may_speak`].
pub(crate) async fn may_post(
    conn: &mut PgConnection,
    bot: &BotPrincipal,
    channel: ChannelId,
) -> Result<(), AppError> {
    may_speak(conn, bot).await?;
    authz::ensure_can_post(conn, bot.user.id, channel).await
}

/// Step 5 for edits and deletes: `message` is in `channel` (`404` if not) and the bot's
/// own (`403` if someone else's).
async fn own_message(
    conn: &mut PgConnection,
    bot: &BotPrincipal,
    channel: ChannelId,
    message: MessageId,
) -> Result<(), AppError> {
    let author: Option<Uuid> =
        sqlx::query_scalar("SELECT author_id FROM messages WHERE id = $1 AND channel_id = $2")
            .bind(message.as_uuid())
            .bind(channel.as_uuid())
            .fetch_optional(conn)
            .await?;
    match author {
        None => Err(AppError::NotFound),
        Some(a) if a == bot.user.id.as_uuid() => Ok(()),
        Some(_) => Err(AppError::Forbidden),
    }
}

/// Step 2.
pub(crate) fn count(state: &AppState, bot: &BotPrincipal, what: Use) -> Result<(), AppError> {
    let budget = state.config.bot_limits.lowered_by(bot.asked);
    state
        .bot_limiter
        .take(bot.installation, budget, what, Instant::now())
        .map_err(AppError::BotLimited)
}

/// `GET /v1/bot/me`.
pub fn me(state: &AppState, bot: &BotPrincipal) -> Result<BotSelfDto, AppError> {
    count(state, bot, Use::Read)?;
    Ok(bot.to_dto(state.config.asks))
}

/// A page of `channel`'s history, so many messages at most, for a program that knows these `features`.
/// An agent that's stopped gets that, and no messages ([`crate::apps::agents::stops`]).
pub async fn history(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
    (page, limit): (Page, u16),
    features: &ClientFeatures,
) -> Result<BotHistoryResponse, AppError> {
    count(state, bot, Use::Read)?;
    require(bot, Scope::MessagesRead)?;
    let mut conn = state.pool.acquire().await?;
    may_read(&mut conn, bot, channel).await?;
    let knows_ways = features.agents_ways;
    offers::reads(&mut conn, bot, knows_ways).await?;
    let (mut page, mut reading) = (page, None);
    if bot.owner.is_some() {
        let knows = features.agents_stop;
        let begun = Reading::begins(&mut conn, bot, channel, (page, limit), knows).await?;
        (reading, page) = (Some(begun.0), begun.1);
    }
    drop(conn);
    let (messages, has_more) =
        messaging::history(&state.pool, bot.user.id, channel, page, limit).await?;
    let mut conn = state.pool.acquire().await?;
    let mut messages = bot_messages(&mut conn, &messages).await?;
    orders::on(&mut conn, bot, knows_ways, &mut messages).await?;
    let mut stop = None;
    // Last: a stop that came while it was read holds for it.
    if let Some(reading) = reading {
        match reading.ends(&mut conn, bot, channel).await? {
            Read::After(up_to) => messages.retain(|m| m.seq.is_none_or(|seq| seq > up_to)),
            Read::Stopped(held) => {
                messages.clear();
                stop = Some(held);
            }
        }
    }
    Ok(BotHistoryResponse {
        messages,
        has_more: has_more && stop.is_none(),
        stop,
    })
}

/// Show an agent as typing, as a person is. Any other bot has no use for it: it answers at once,
/// or says that it takes longer.
pub async fn typing(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
) -> Result<(), AppError> {
    // It writes nothing, so it takes none of what its messages may use.
    count(state, bot, Use::Read)?;
    if bot.owner.is_none() {
        return Err(AppError::Forbidden);
    }
    require(bot, Scope::MessagesWrite)?;
    crate::typing::started(state, bot.user.id, channel).await
}

/// Post a plain-text message, maybe with buttons, a select, a note and a card.
pub async fn post(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
    req: BotPostRequest,
) -> Result<(axum::http::StatusCode, BotMessageDto), AppError> {
    count(state, bot, Use::Write(channel))?;
    require(bot, Scope::MessagesWrite)?;
    let components = components(bot, req.components)?;
    may_post(&mut *state.pool.acquire().await?, bot, channel).await?;
    let content = Content::new(&req.body, Vec::new())?
        .replying_to(req.reply_to)
        .in_thread(req.thread_root)
        .with_components(components)
        .by_agent_in(bot.owner.as_ref().map(|_| bot.workspace));
    let sent: Sent =
        chat::post(state, bot.user.id, channel, req.client_message_id, content).await?;
    Ok((sent.status(), one(state, sent.message).await?))
}

/// Components a bot sends, checked; any but a card need `commands`, since clicks come to
/// it as interactions.
pub(crate) fn components(
    bot: &BotPrincipal,
    sent: Vec<ComponentDto>,
) -> Result<Components, AppError> {
    if components::any_clicks(&sent) {
        require(bot, Scope::Commands)?;
    }
    Components::parse(sent)
}

/// New text for one of its own messages, and new components if it sends them.
pub async fn edit(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
    message: MessageId,
    req: BotEditRequest,
) -> Result<BotMessageDto, AppError> {
    count(state, bot, Use::Write(channel))?;
    require(bot, Scope::MessagesWrite)?;
    let new_components = req
        .components
        .map(|sent| components(bot, sent))
        .transpose()?;
    {
        let mut conn = state.pool.acquire().await?;
        may_post(&mut conn, bot, channel).await?;
        own_message(&mut conn, bot, channel, message).await?;
    }
    let text = MessageBody::parse_optional(&req.body)
        .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    let revision = Revision {
        components: new_components,
        // An agent changes a message every few seconds while it works. People hear of one when
        // it's posted.
        notifies: bot.owner.is_none(),
        by_agent_in: bot.owner.as_ref().map(|_| bot.workspace),
        ..Revision::text(text)
    };
    let edited = chat::edit(state, bot.user.id, channel, message, revision).await?;
    one(state, edited).await
}

/// Delete one of its own messages.
pub async fn delete(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
    message: MessageId,
) -> Result<BotMessageDto, AppError> {
    count(state, bot, Use::Write(channel))?;
    require(bot, Scope::MessagesWrite)?;
    {
        let mut conn = state.pool.acquire().await?;
        may_read(&mut conn, bot, channel).await?;
        own_message(&mut conn, bot, channel, message).await?;
    }
    let tombstone = chat::delete(state, bot.user.id, channel, message).await?;
    one(state, tombstone).await
}

/// Add (`on`) or remove its own `emoji` on `message`.
pub async fn react(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
    message: MessageId,
    emoji: &str,
    on: bool,
) -> Result<(), AppError> {
    count(state, bot, Use::Write(channel))?;
    require(bot, Scope::ReactionsWrite)?;
    {
        let mut conn = state.pool.acquire().await?;
        may_speak(&mut conn, bot).await?;
        may_read(&mut conn, bot, channel).await?;
    }
    let emoji = ReactionEmoji::parse(emoji).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    chat::react(state, bot.user.id, channel, message, emoji, on).await?;
    Ok(())
}

/// Everyone in its workspace, and whether each is a bot.
pub async fn members(state: &AppState, bot: &BotPrincipal) -> Result<BotMembersResponse, AppError> {
    count(state, bot, Use::Read)?;
    require(bot, Scope::MembersRead)?;
    let mut conn = state.pool.acquire().await?;
    if workspaces::role_of(&mut conn, bot.user.id, bot.workspace)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound);
    }
    let rows: Vec<(Uuid, String, String, Option<Uuid>, bool)> = sqlx::query_as(concat!(
        "SELECT u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' \
         FROM memberships m JOIN users u ON u.id = m.user_id \
         WHERE m.workspace_id = $1 AND (u.id = $2 OR ",
        known_to!("u.id", "NULL"),
        ") ORDER BY lower(u.username)",
    ))
    .bind(bot.workspace.as_uuid())
    .bind(bot.user.id.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    Ok(BotMembersResponse {
        members: rows
            .into_iter()
            .map(|(id, username, display_name, avatar, bot)| BotMemberDto {
                id: UserId::from_uuid(id),
                username,
                display_name,
                avatar: avatar.map(yapp_domain::ProfileImageId::from_uuid),
                bot,
            })
            .collect(),
    })
}

/// Which of `people` can read `channel`, for a bot people reach by its commands and
/// buttons: it knows them from those, and hears nothing when one leaves.
pub async fn readers(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
    people: Vec<UserId>,
) -> Result<BotReadersResponse, AppError> {
    count(state, bot, Use::Read)?;
    require(bot, Scope::Commands)?;
    if people.len() > MAX_READERS_ASKED {
        return Err(AppError::InvalidRequest(format!(
            "at most {MAX_READERS_ASKED} people"
        )));
    }
    let mut conn = state.pool.acquire().await?;
    may_read(&mut conn, bot, channel).await?;
    Ok(BotReadersResponse {
        ids: authz::readers_among(&mut conn, channel, &people).await?,
    })
}

/// `message` as bots see it.
async fn one(state: &AppState, message: MessageDto) -> Result<BotMessageDto, AppError> {
    let mut conn = state.pool.acquire().await?;
    let mut shown = bot_messages(&mut conn, std::slice::from_ref(&message)).await?;
    shown.pop().ok_or(AppError::NotFound)
}

/// `messages` as bots see them.
pub(crate) async fn bot_messages(
    conn: &mut PgConnection,
    messages: &[MessageDto],
) -> Result<Vec<BotMessageDto>, AppError> {
    let authors: Vec<Uuid> = messages.iter().map(|m| m.author.id.as_uuid()).collect();
    let bots: HashSet<Uuid> =
        sqlx::query_scalar("SELECT id FROM users WHERE id = ANY($1) AND kind = 'bot'")
            .bind(&authors)
            .fetch_all(conn)
            .await?
            .into_iter()
            .collect();
    Ok(messages
        .iter()
        .map(|m| bot_message(m, bots.contains(&m.author.id.as_uuid())))
        .collect())
}

/// `m` as bots see it, its author a bot or not.
pub(crate) fn bot_message(m: &MessageDto, author_is_bot: bool) -> BotMessageDto {
    BotMessageDto {
        id: m.id,
        channel_id: m.channel_id,
        seq: m.seq,
        thread_root: m.thread_root,
        reply_to: m.reply_to.as_ref().map(|r| r.id),
        author: BotAuthorDto {
            id: m.author.id,
            bot: author_is_bot,
        },
        body: m.body.clone(),
        created_at: m.created_at,
        edited_at: m.edited_at,
        deleted: m.deleted,
        forwarded: m.forwarded.is_some(),
        way: None,
        model: None,
        effort: None,
        components: m.components.clone(),
    }
}
