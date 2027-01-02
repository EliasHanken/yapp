//! Interactions (M3 slice 5, ADR-0016 section 7): a person uses an app's slash command,
//! or clicks a button or chooses in a select on its bot's message; the bot gets an
//! `interaction` event (through the outbox, by webhook or the bot gateway) and answers it
//! once, before it expires: in the channel, or only to that person.
//!
//! - **Who may interact**: someone who may post in the channel, with an app installed in
//!   its workspace, enabled, not switched off, approved for the scope (`commands`, or
//!   `widgets` for a widget's buttons, M3 slice 6), and
//!   whose bot can read the channel. A command must be in the approved version; a click
//!   must name a component the bot's message carries. Each person's interactions count
//!   against their own limit.
//! - **A panel's buttons** come as a widget's do, with the panel's id and the row. Whoever
//!   sees the page may press them ([`panels::pressable`]).
//! - **What a widget's or panel's button has the bot say in the channel** needs the right to
//!   use commands there, as `/quiz` would: the bot hears at the press whether the person has
//!   it, and it's asked again when the answer comes. Not a message's button: whoever posted
//!   it put it before everyone who reads there.
//! - **Who may answer**: only that installation's bot, with the scope still approved,
//!   once, before the interaction expires. A bot that needs longer says `later` first: that
//!   gives it two minutes from the use, once, and tells the person that it's at work. An answer in the channel needs what posting
//!   needs; an answer only to the person is sent to their connections alone and never
//!   stored: it's held in memory for a few minutes ([`super::kept_answers`]). So is any
//!   answer to a press on a panel someone is trying, or to the command of a bot they are: nobody
//!   else knows of it.
//! - **Who may ask what became of a use** ([`outcome`]): whoever used the app, while they
//!   can read the channel. To anyone else it's as if it never was.

use std::time::Instant;

use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::{
    ChannelId, ChannelUse, ClientMessageId, InteractionId, MessageBody, MessageId, UserId,
    mentioning_only,
};
use yapp_protocol::bot::{BotMemberDto, BotMessageDto};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{MessageDto, RateLimitKind, UserDto};
use yapp_protocol::interactions::{
    BotAnswerRequest, BotAnswerResponse, CommandsResponse, ComponentDto, EphemeralMessage,
    InteractRequest, InteractResponse, InteractionAction, InteractionData, InteractionOutcome,
    OptionValue, OptionValueDto,
};

use crate::app::AppState;
use crate::apps::bot::BotPrincipal;
use crate::apps::command_options;
use crate::apps::commands::{self, Reachable};
use crate::apps::components::Components;
use crate::apps::kept_answers::Held;
use crate::apps::limits::Use;
use crate::apps::making::bots;
use crate::apps::outbox;
use crate::apps::panels;
use crate::apps::widgets;
use crate::authz;
use crate::chat;
use crate::error::AppError;
use crate::hub::Audience;
use crate::messaging::Content;

/// `GET /v1/channels/{id}/commands`: the commands `person` may use in `channel`.
pub async fn commands(
    state: &AppState,
    person: UserId,
    channel: ChannelId,
) -> Result<CommandsResponse, AppError> {
    let mut conn = state.pool.acquire().await?;
    if !authz::can_read(&mut conn, person, channel).await? {
        return Err(AppError::NotFound);
    }
    let may = authz::uses(&mut conn, person, channel).await?;
    if !may.is_some_and(|may| may.has(ChannelUse::Commands)) {
        return Ok(CommandsResponse {
            commands: Vec::new(),
        });
    }
    let reachable = commands::reachable(&mut conn, person, channel, Scope::Commands).await?;
    let reachable = commands::that_may_answer(&mut conn, channel, reachable).await?;
    Ok(CommandsResponse {
        commands: commands::commands_of(&reachable),
    })
}

/// `POST /v1/channels/{id}/interactions`: `person` uses a command or a component.
pub async fn interact(
    state: &AppState,
    person: &UserDto,
    channel: ChannelId,
    req: InteractRequest,
) -> Result<InteractResponse, AppError> {
    state.limit(RateLimitKind::Interactions, person.id)?;
    let mut tx = state.pool.begin().await?;
    // A button or a widget is there for whoever sees it; a command is something said.
    match &req {
        InteractRequest::Command { .. } => {
            authz::ensure_may_use(&mut tx, person.id, channel, ChannelUse::Commands).await?;
        }
        _ => authz::ensure_can_read(&mut tx, person.id, channel).await?,
    }
    crate::peace::ensure_may_act(&mut tx, person.id, channel).await?;
    let (mut from_panel, mut from_trial) = (false, false);
    let mut command = None;
    let (target, action, scope) = match req {
        InteractRequest::Command {
            installation_id,
            name,
            text,
            options,
            utc_offset_minutes,
        } => {
            let text = MessageBody::parse_optional(text.trim())
                .map_err(|e| AppError::InvalidRequest(e.to_string()))?
                .map(MessageBody::into_string)
                .unwrap_or_default();
            let from = (person.id, channel);
            let target = to_ask(&mut tx, from, installation_id).await?;
            let target = target.into_iter().collect();
            let mut answers = commands::that_may_answer(&mut tx, channel, target).await?;
            let target = answers.pop().ok_or(AppError::NotFound)?;
            from_trial = target.trying;
            command = Some(name.clone());
            let command = (target.manifest.commands().iter())
                .find(|c| c.name == name)
                .ok_or(AppError::NotFound)?;
            let used = command_options::Used {
                person: person.id,
                workspace: target.to.workspace,
                now: OffsetDateTime::now_utc(),
                offset_minutes: utc_offset_minutes,
            };
            let options = command_options::resolve(&mut tx, &used, command, &text, options).await?;
            screen(&mut tx, person.id, channel, &text, &options).await?;
            let action = InteractionAction::Command {
                name,
                text,
                options,
            };
            (target.to, action, Scope::Commands)
        }
        InteractRequest::Button {
            message_id,
            custom_id,
        } => {
            let target = on_message(
                &mut tx,
                (person.id, channel),
                message_id,
                |c| matches!(c, ComponentDto::Button(b) if b.custom_id == custom_id),
            )
            .await?;
            let action = InteractionAction::Button {
                message_id,
                custom_id,
            };
            (target.to, action, Scope::Commands)
        }
        InteractRequest::Select {
            message_id,
            custom_id,
            value,
        } => {
            let target = on_message(&mut tx, (person.id, channel), message_id, |c| {
                matches!(c, ComponentDto::Select(s)
                    if s.custom_id == custom_id && s.options.iter().any(|o| o.value == value))
            })
            .await?;
            let action = InteractionAction::Select {
                message_id,
                custom_id,
                value,
            };
            (target.to, action, Scope::Commands)
        }
        InteractRequest::WidgetButton {
            installation_id,
            widget_id,
            custom_id,
            row,
        } => {
            let panel = (installation_id, widget_id.as_str());
            let pressed = panels::pressable(
                &mut tx,
                person.id,
                channel,
                panel,
                &custom_id,
                row.as_deref(),
            )
            .await?;
            from_panel = pressed.is_some();
            from_trial = pressed.as_ref().is_some_and(|pressed| pressed.trying);
            let target = match pressed {
                Some(pressed) => pressed.to,
                // Only panels have rows.
                None if row.is_some() => return Err(AppError::NotFound),
                None => {
                    widgets::pressable(
                        &mut tx,
                        person.id,
                        channel,
                        installation_id,
                        &widget_id,
                        &custom_id,
                    )
                    .await?
                    .to
                }
            };
            let private_only = !may_start(&mut tx, person.id, channel).await?;
            let action = InteractionAction::WidgetButton {
                widget_id,
                custom_id,
                row,
                private_only,
            };
            (target, action, Scope::Widgets)
        }
    };
    outbox::hold_app(&mut tx, target.installation).await?;
    let id = InteractionId::new();
    let expires_at: OffsetDateTime = sqlx::query_scalar(
        "INSERT INTO app_interactions \
         (id, installation_id, user_id, channel_id, scope, from_panel, from_trial, command, \
          expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $9, now() + make_interval(secs => $8)) \
         RETURNING expires_at",
    )
    .bind(id.as_uuid())
    .bind(target.installation.as_uuid())
    .bind(person.id.as_uuid())
    .bind(channel.as_uuid())
    .bind(scope.as_str())
    .bind(from_panel)
    .bind(from_trial)
    .bind(state.config.delivery.interaction_timeout.as_secs_f64())
    .bind(command)
    .fetch_one(&mut *tx)
    .await?;
    let data = InteractionData {
        interaction_id: id,
        channel_id: channel,
        user: BotMemberDto {
            id: person.id,
            username: person.username.clone(),
            display_name: person.display_name.clone(),
            avatar: person.avatar,
            bot: false,
        },
        expires_at,
        action,
    };
    outbox::interaction(&mut tx, target, &data).await?;
    tx.commit().await?;
    state.events_queued();
    Ok(InteractResponse {
        interaction_id: id,
        expires_at,
    })
}

/// `installation`, if `person` may use its commands in `channel`.
async fn to_ask(
    conn: &mut PgConnection,
    (person, channel): (UserId, ChannelId),
    installation: yapp_domain::InstallationId,
) -> Result<Option<Reachable>, AppError> {
    commands::reachable_one(conn, person, channel, Scope::Commands, installation).await
}

/// The installation whose bot wrote `message` in `channel`, if `person` may interact
/// with it there and the message carries a component `wanted` takes.
async fn on_message(
    conn: &mut PgConnection,
    (person, channel): (UserId, ChannelId),
    message: MessageId,
    wanted: impl Fn(&ComponentDto) -> bool,
) -> Result<Reachable, AppError> {
    let found: Option<(Uuid, Option<sqlx::types::Json<Vec<ComponentDto>>>)> = sqlx::query_as(
        "SELECT i.id, m.components FROM messages m \
         JOIN app_installations i ON i.bot_id = m.author_id \
         WHERE m.id = $1 AND m.channel_id = $2 AND m.deleted_at IS NULL",
    )
    .bind(message.as_uuid())
    .bind(channel.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    let Some((installation, Some(components))) = found else {
        return Err(AppError::NotFound);
    };
    if !components.0.iter().any(wanted) {
        return Err(AppError::NotFound);
    }
    let installation = yapp_domain::InstallationId::from_uuid(installation);
    to_ask(conn, (person, channel), installation)
        .await?
        .ok_or(AppError::NotFound)
}

/// An interaction as its bot finds it.
#[derive(sqlx::FromRow)]
struct Pending {
    user_id: Uuid,
    channel_id: Uuid,
    scope: String,
    /// It was a press on a panel, which may take the person to the answer.
    from_panel: bool,
    /// By someone trying that panel or bot, the only one who knows of it.
    from_trial: bool,
}

/// `POST /v1/bot/interactions/{id}/answer`, checked in the bot API's order: the limit,
/// the scope, the read rule, then the interaction's own rule (its bot's, once, in time).
pub async fn answer(
    state: &AppState,
    bot: &BotPrincipal,
    id: InteractionId,
    req: BotAnswerRequest,
) -> Result<BotAnswerResponse, AppError> {
    let counted = if req.is_bare() || req.later {
        Use::Acknowledge
    } else {
        Use::Answer
    };
    crate::apps::api::count(state, bot, counted)?;
    // Another installation's interaction is the same 404 as none at all.
    let pending: Pending = sqlx::query_as(
        "SELECT user_id, channel_id, scope, from_panel, from_trial FROM app_interactions \
         WHERE id = $1 AND installation_id = $2",
    )
    .bind(id.as_uuid())
    .bind(bot.installation.as_uuid())
    .fetch_optional(&state.pool)
    .await?
    .ok_or(AppError::NotFound)?;
    let scope = Scope::parse(&pending.scope).ok_or(AppError::NotFound)?;
    if !bot.scopes.contains(&scope) {
        return Err(AppError::MissingScope(scope));
    }
    if req.take_there && !pending.from_panel {
        return Err(AppError::InvalidRequest(
            "take_there: only for a press on a panel".into(),
        ));
    }
    let take_there = req.take_there;
    // Asked again, for its maker may have lost it since someone used it. A page's own answers to
    // who pressed there aren't its command's.
    if scope == Scope::Commands {
        bots::ensure_had(&mut *state.pool.acquire().await?, bot).await?;
    }
    let reply = match Said::parse(bot, req)? {
        Said::Later => return later(state, bot, id, UserId::from_uuid(pending.user_id)).await,
        Said::Answer(reply) => reply,
    };
    // Posting is posting: an answer in the channel needs `messages:write`, whatever the
    // interaction came under. Only to the person, or a bare acknowledgement, needs only
    // the interaction's scope.
    if matches!(reply, Reply::InChannel { .. }) && !bot.scopes.contains(&Scope::MessagesWrite) {
        return Err(AppError::MissingScope(Scope::MessagesWrite));
    }
    let channel = ChannelId::from_uuid(pending.channel_id);
    let person = UserId::from_uuid(pending.user_id);
    if matches!(reply, Reply::InChannel { .. }) {
        let mut conn = state.pool.acquire().await?;
        bots::ensure_had(&mut conn, bot).await?;
        authz::ensure_can_post(&mut conn, bot.user.id, channel).await?;
        // Only widgets and panels come under this scope.
        let may_say = scope != Scope::Widgets || may_start(&mut conn, person, channel).await?;
        if !may_say || !may_act_still(&mut conn, person, channel).await? {
            return Err(AppError::PrivateOnly);
        }
    }
    // Refused as it would be once everyone has it, so trying it finds what's missing.
    let reply = match pending.from_trial || bot.trying {
        true => reply.only_to_the_person(),
        false if bot.made && scope == Scope::Commands => reply.calling_only(state, person).await?,
        false => reply,
    };
    if let Reply::OnlyTo(_) = reply {
        let both =
            reads(state, bot.user.id, channel).await? && reads(state, person, channel).await?;
        if !both {
            return Err(AppError::NotFound);
        }
    }
    // Until it's sent: whoever asks what became of it isn't told too early.
    let _taking = state.kept_answers.taking(id);
    let claimed: Option<bool> = sqlx::query_scalar(
        "UPDATE app_interactions SET answered_at = now() \
         WHERE id = $1 AND installation_id = $2 AND answered_at IS NULL AND expires_at > now() \
         RETURNING true",
    )
    .bind(id.as_uuid())
    .bind(bot.installation.as_uuid())
    .fetch_optional(&state.pool)
    .await?;
    if claimed.is_none() {
        return Err(AppError::InteractionExpired);
    }
    let mut frames = Vec::new();
    let posted = match reply {
        Reply::InChannel { body, components } => {
            let content = Content::from(body).with_components(components);
            // The interaction's id makes a retried answer post once.
            let key = ClientMessageId::from_uuid(id.as_uuid());
            match chat::post(state, bot.user.id, channel, key, content).await {
                Ok(sent) => Some(sent.message),
                Err(e) => {
                    // Not posted: give the claim back, so the bot may try again while
                    // the interaction lasts (a post that did land is found by its key).
                    release(state, bot, id).await;
                    return Err(e);
                }
            }
        }
        Reply::OnlyTo(body) => {
            let message = ephemeral(bot, channel, id, body);
            // Before it's sent: an app that connects just now asks.
            (state.kept_answers).keep(id, person, message.clone(), Instant::now());
            frames.push(ServerFrame::EphemeralMessage(EphemeralMessage {
                interaction_id: id,
                message,
            }));
            None
        }
        Reply::Acknowledge => {
            state.bot_limiter.acknowledged(bot.installation);
            None
        }
    };
    // Only to a message they may read. It's posted by now: not knowing is no.
    let take_there = match posted.as_ref().filter(|_| take_there) {
        Some(message) if reads(state, person, channel).await.unwrap_or(false) => Some(message.id),
        _ => None,
    };
    frames.push(ServerFrame::InteractionAnswered {
        interaction_id: id,
        take_there,
    });
    state.hub.send_all_to_user(person, &frames);
    let message: Option<BotMessageDto> = posted.map(|m| crate::apps::api::bot_message(&m, true));
    Ok(BotAnswerResponse {
        message,
        expires_at: None,
    })
}

/// `GET /v1/channels/{id}/interactions/{interaction_id}`: what became of `id`, which `person`
/// used in `channel`. One that isn't theirs or isn't there, and any in a channel they can't
/// read, get the same [`InteractionOutcome::Unknown`].
pub async fn outcome(
    state: &AppState,
    person: UserId,
    channel: ChannelId,
    id: InteractionId,
) -> Result<InteractionOutcome, AppError> {
    state.limit_outcomes(person)?;
    let mut conn = state.pool.acquire().await?;
    let used: Option<(bool, bool, i32)> = sqlx::query_as(
        "SELECT answered_at IS NOT NULL, later, ceil(extract(epoch FROM expires_at - now()))::int4 \
         FROM app_interactions WHERE id = $1 AND user_id = $2 AND channel_id = $3",
    )
    .bind(id.as_uuid())
    .bind(person.as_uuid())
    .bind(channel.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    let Some((answered, at_work, left)) = used else {
        return Ok(InteractionOutcome::Unknown);
    };
    if !authz::can_read(&mut conn, person, channel).await? {
        return Ok(InteractionOutcome::Unknown);
    }
    let seconds = u32::try_from(left).unwrap_or(0);
    if !answered {
        return Ok(match seconds {
            0 => InteractionOutcome::NotAnswered,
            _ => InteractionOutcome::Waiting { seconds, at_work },
        });
    }
    // Looked at after the database, where an answer is noted first.
    Ok(match state.kept_answers.held(id, person, Instant::now()) {
        Held::Words(message) => InteractionOutcome::Answered {
            message: Some(message),
        },
        Held::Nothing => InteractionOutcome::Answered { message: None },
        Held::UnderWay => InteractionOutcome::Waiting { seconds, at_work },
    })
}

/// The bot needs longer than the first few seconds. Said again, it changes nothing: the time
/// counts from the use, so nobody waits for ever.
async fn later(
    state: &AppState,
    bot: &BotPrincipal,
    id: InteractionId,
    person: UserId,
) -> Result<BotAnswerResponse, AppError> {
    let delivery = &state.config.delivery;
    let more = (delivery.later_timeout).saturating_sub(delivery.interaction_timeout);
    let given: Option<(OffsetDateTime, i32)> = sqlx::query_as(
        "UPDATE app_interactions \
         SET later = true, expires_at = expires_at + make_interval(secs => $3) \
         WHERE id = $1 AND installation_id = $2 AND answered_at IS NULL AND expires_at > now() \
         AND NOT later \
         RETURNING expires_at, ceil(extract(epoch FROM expires_at - now()))::int4",
    )
    .bind(id.as_uuid())
    .bind(bot.installation.as_uuid())
    .bind(more.as_secs_f64())
    .fetch_optional(&state.pool)
    .await?;
    if let Some((expires_at, left)) = given {
        state.bot_limiter.acknowledged(bot.installation);
        let waiting = ServerFrame::InteractionWaiting {
            interaction_id: id,
            seconds: u32::try_from(left).unwrap_or(0),
        };
        (state.hub).send_to_user_as(person, &waiting, Audience::Later);
        return Ok(until(expires_at));
    }
    let before: Option<OffsetDateTime> = sqlx::query_scalar(
        "SELECT expires_at FROM app_interactions WHERE id = $1 AND installation_id = $2 \
         AND later AND answered_at IS NULL AND expires_at > now()",
    )
    .bind(id.as_uuid())
    .bind(bot.installation.as_uuid())
    .fetch_optional(&state.pool)
    .await?;
    before.map(until).ok_or(AppError::InteractionExpired)
}

/// To `later`: the answer has to be there by then.
fn until(expires_at: OffsetDateTime) -> BotAnswerResponse {
    BotAnswerResponse {
        message: None,
        expires_at: Some(expires_at),
    }
}

/// Whether `person` may have an app say something in `channel`: use its commands there.
async fn may_start(
    conn: &mut PgConnection,
    person: UserId,
    channel: ChannelId,
) -> Result<bool, AppError> {
    let may = authz::uses(conn, person, channel).await?;
    Ok(may.is_some_and(|may| may.has(ChannelUse::Commands)))
}

/// Whether `person` may still do in `channel` what they could when they used the app: an
/// answer can come two minutes later. Removed, banned or timed out since, they may not.
async fn may_act_still(
    conn: &mut PgConnection,
    person: UserId,
    channel: ChannelId,
) -> Result<bool, AppError> {
    if !authz::can_read(conn, person, channel).await? {
        return Ok(false);
    }
    match crate::peace::ensure_may_act(conn, person, channel).await {
        Ok(()) => Ok(true),
        Err(AppError::TimedOut(_) | AppError::Forbidden | AppError::RulesNotAccepted) => Ok(false),
        Err(e) => Err(e),
    }
}

async fn reads(state: &AppState, person: UserId, channel: ChannelId) -> Result<bool, AppError> {
    let mut conn = state.pool.acquire().await?;
    Ok(authz::can_read(&mut conn, person, channel).await?)
}

/// Undo the claim on interaction `id` after its answer failed to post.
async fn release(state: &AppState, bot: &BotPrincipal, id: InteractionId) {
    let released = sqlx::query(
        "UPDATE app_interactions SET answered_at = NULL WHERE id = $1 AND installation_id = $2",
    )
    .bind(id.as_uuid())
    .bind(bot.installation.as_uuid())
    .execute(&state.pool)
    .await;
    if let Err(e) = released {
        tracing::warn!(error = %e, "releasing an interaction whose answer failed");
    }
}

/// What a bot says to an interaction.
enum Said {
    /// It needs longer.
    Later,
    Answer(Reply),
}

impl Said {
    fn parse(bot: &BotPrincipal, req: BotAnswerRequest) -> Result<Said, AppError> {
        if !req.later {
            return Reply::parse(bot, req).map(Said::Answer);
        }
        let alone = BotAnswerRequest {
            later: true,
            ..BotAnswerRequest::default()
        };
        if req != alone {
            return Err(AppError::InvalidRequest(
                "later: nothing else with it; send the answer when it's ready".into(),
            ));
        }
        Ok(Said::Later)
    }
}

/// How a bot answers.
enum Reply {
    /// A message in the channel, maybe with components.
    InChannel {
        body: MessageBody,
        components: Components,
    },
    /// Text only the person sees.
    OnlyTo(MessageBody),
    /// No message: the click is taken.
    Acknowledge,
}

impl Reply {
    /// The same words, for the person alone. Such an answer has no components.
    fn only_to_the_person(self) -> Reply {
        match self {
            Reply::InChannel { body, .. } => Reply::OnlyTo(body),
            other => other,
        }
    }

    /// The same words, in which nobody is mentioned but `person`, who asked: what a made bot
    /// says often has what somebody typed in it.
    async fn calling_only(self, state: &AppState, person: UserId) -> Result<Reply, AppError> {
        let (body, components) = match self {
            Reply::InChannel { body, components } if body.as_str().contains('@') => {
                (body, components)
            }
            other => return Ok(other),
        };
        let username: String = sqlx::query_scalar("SELECT username FROM users WHERE id = $1")
            .bind(person.as_uuid())
            .fetch_one(&state.pool)
            .await?;
        let body = MessageBody::parse(&mentioning_only(body.as_str(), &username))
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        Ok(Reply::InChannel { body, components })
    }

    fn parse(bot: &BotPrincipal, req: BotAnswerRequest) -> Result<Reply, AppError> {
        if req.take_there && (req.ephemeral || req.body.is_none()) {
            return Err(AppError::InvalidRequest(
                "take_there: only with a message everyone in the channel sees".into(),
            ));
        }
        // As on any message: components need `commands`, whatever the interaction's
        // scope, since clicks on them come back as interactions.
        let components = crate::apps::api::components(bot, req.components)?;
        let body = req
            .body
            .map(|b| MessageBody::parse(&b))
            .transpose()
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        match (body, req.ephemeral) {
            (None, false) if components.is_empty() => Ok(Reply::Acknowledge),
            (None, _) => Err(AppError::InvalidRequest(
                "an answer with components or only for the person needs a body".into(),
            )),
            (Some(body), true) if components.is_empty() => Ok(Reply::OnlyTo(body)),
            (Some(_), true) => Err(AppError::InvalidRequest(
                "an answer only for the person is text only".into(),
            )),
            (Some(body), false) => Ok(Reply::InChannel { body, components }),
        }
    }
}

/// The word filter reads what's typed into a command as it reads a message: the bot may
/// post it. Nothing here can wait for a moderator, so what would be held is refused.
async fn screen(
    conn: &mut PgConnection,
    person: UserId,
    channel: ChannelId,
    text: &str,
    options: &[OptionValueDto],
) -> Result<(), AppError> {
    let typed = options.iter().filter_map(|o| match &o.value {
        OptionValue::Text { text } => Some(text.as_str()),
        _ => None,
    });
    let texts: Vec<&str> = std::iter::once(text).chain(typed).collect();
    crate::word_filter::screen(conn, person, channel, &texts, false)
        .await
        .map(drop)
}

/// The message only the person sees: shaped like any other, but with no seq, and stored
/// nowhere.
fn ephemeral(
    bot: &BotPrincipal,
    channel: ChannelId,
    id: InteractionId,
    body: MessageBody,
) -> MessageDto {
    MessageDto {
        forum_post: None,
        forwarded: None,
        id: MessageId::new(),
        channel_id: channel,
        seq: None,
        author: bot.user.clone(),
        client_message_id: ClientMessageId::from_uuid(id.as_uuid()),
        body: body.into_string(),
        created_at: OffsetDateTime::now_utc(),
        edited_at: None,
        deleted: false,
        rev: 0,
        attachments: Vec::new(),
        reply_to: None,
        reactions: None,
        gif: None,
        call: None,
        thread_root: None,
        thread_seq: None,
        thread: None,
        components: Vec::new(),
        poll: None,
        event: None,
        play: None,
        ask: None,
        silent: false,
        link_cards: None,
    }
}
