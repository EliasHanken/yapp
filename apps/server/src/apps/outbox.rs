//! The outbox (ADR-0016 section 6): each change writes its events in its own transaction,
//! one row per installation that may receive it, so an event is never lost and never
//! sent for a change that rolled back. [`super::delivery`] sends them after commit.
//!
//! An installation may receive an event when it is enabled, its app isn't switched off,
//! its approved version subscribes to the event and has its scope, the event wasn't its
//! own bot's doing, and, for an event in a channel, its bot may read the channel (the
//! unchanged rule in [`crate::authz`]). All of it is checked again just before sending.

use sqlx::{FromRow, PgConnection};
use uuid::Uuid;
use yapp_app_manifest::EventType;
use yapp_domain::{
    AskId, ChannelId, ClientAskId, DeliveryId, InstallationId, MessageId, ReactionEmoji, UserId,
    WorkspaceId,
};
use yapp_protocol::asks::{AskAnsweredData, AskOverData, AskState, YesOrNo};
use yapp_protocol::bot::{BotAuthorDto, BotMemberDto, BotMessageDto};
use yapp_protocol::events::{
    AppInstalledData, AppPingData, AppUninstalledData, Event, MemberJoinedData, MessageDeletedData,
    MessageEventData, ReactionAddedData,
};
use yapp_protocol::http::MessageDto;
use yapp_protocol::interactions::InteractionData;
use yapp_protocol::panels::PanelEventData;

use crate::apps::api::bot_message;
use crate::apps::live::may_hear;
use crate::authz::readable_predicate;
use crate::error::AppError;

/// Most events queued for one installation; beyond it, new ones are dead letters at once.
/// The count stops there (`LIMIT 10000` below), so a long queue costs a post no more.
pub const QUEUE_CAP: i64 = 10_000;

/// Largest envelope, in bytes; a larger event is a dead letter at once.
pub const MAX_ENVELOPE: usize = 64 * 1024;

/// What the envelope adds around `type` and `data`, at most, in bytes.
const ENVELOPE_OVERHEAD: usize = 512;

/// An installation an event goes to, and how many events it already has queued.
#[derive(FromRow)]
struct Recipient {
    installation: Uuid,
    app: Uuid,
    workspace: Uuid,
    queued: i64,
}

/// The parts every recipient query shares: enabled, its app neither killed nor paused,
/// subscribed, scoped, not the actor's own bot. `$2` is the event type, `$3` its scope
/// (or null), `$4` the actor (or null).
macro_rules! may_receive {
    () => {
        concat!(
            crate::apps::live::installation_live!(),
            " AND $2 = ANY(v.events) \
             AND ($3::text IS NULL OR $3 = ANY(v.scopes)) AND i.bot_id IS DISTINCT FROM $4"
        )
    };
}

macro_rules! recipient_columns {
    () => {
        "SELECT i.id AS installation, i.app_id AS app, i.workspace_id AS workspace, \
         (SELECT count(*) FROM (SELECT 1 FROM app_events e WHERE e.installation_id = i.id \
          AND e.dead_at IS NULL LIMIT 10000) q) AS queued \
         FROM app_installations i JOIN apps a ON a.id = i.app_id \
         JOIN app_versions v ON v.id = i.version_id "
    };
}

/// Who may receive `kind` happening in `channel` (`$1`), its bot able to read it.
const IN_CHANNEL: &str = concat!(
    recipient_columns!(),
    "JOIN channels c ON c.workspace_id = i.workspace_id WHERE c.id = $1 AND ",
    may_receive!(),
    " AND ",
    may_hear!(),
    " AND ",
    readable_predicate!("i.bot_id")
);

/// Who may receive `kind` happening in workspace `$1`.
const IN_WORKSPACE: &str = concat!(
    recipient_columns!(),
    "WHERE i.workspace_id = $1 AND ",
    may_receive!(),
    " AND ",
    may_hear!()
);

/// Whether installation `$1` may receive `kind` about itself. As it's installed it has no token
/// yet: whether it [`may_hear`] is asked when it's sent.
const ITSELF: &str = concat!(recipient_columns!(), "WHERE i.id = $1 AND ", may_receive!());

/// Whether installation `$1`, being removed, may be told: only by webhook, since its
/// bot's token goes with it and the gateway can't be reached.
const LEAVING: &str = concat!(
    recipient_columns!(),
    "WHERE i.id = $1 AND a.webhook_url IS NOT NULL AND ",
    may_receive!(),
    " AND ",
    may_hear!()
);

/// Installation `$1`, if its bot may hear about something of its own in channel `$2`, which it has
/// by the scope `$3`.
const OWN: &str = concat!(
    recipient_columns!(),
    "JOIN channels c ON c.id = $2 WHERE i.id = $1 AND ",
    crate::apps::live::installation_live!(),
    " AND ",
    may_hear!(),
    " AND $3 = ANY(v.scopes) AND ",
    readable_predicate!("i.bot_id")
);

enum Scope {
    Channel(ChannelId),
    Workspace(WorkspaceId),
    Installation(InstallationId),
    Leaving(InstallationId),
}

async fn recipients(
    conn: &mut PgConnection,
    scope: Scope,
    kind: EventType,
    actor: Option<UserId>,
) -> Result<Vec<Recipient>, AppError> {
    let (sql, id) = match scope {
        Scope::Channel(c) => (IN_CHANNEL, c.as_uuid()),
        Scope::Workspace(w) => (IN_WORKSPACE, w.as_uuid()),
        Scope::Installation(i) => (ITSELF, i.as_uuid()),
        Scope::Leaving(i) => (LEAVING, i.as_uuid()),
    };
    Ok(sqlx::query_as(sql)
        .bind(id)
        .bind(kind.as_str())
        .bind(kind.required_scope().map(|s| s.as_str()))
        .bind(actor.map(|a| a.as_uuid()))
        .fetch_all(conn)
        .await?)
}

/// Queue `event` for each of `to`.
async fn enqueue(
    conn: &mut PgConnection,
    to: &[Recipient],
    channel: Option<ChannelId>,
    message: Option<MessageId>,
    event: &Event,
) -> Result<(), AppError> {
    if to.is_empty() {
        return Ok(());
    }
    let mut tagged = serde_json::to_value(event).map_err(anyhow::Error::from)?;
    let size = tagged.to_string().len() + ENVELOPE_OVERHEAD;
    let data = tagged
        .get_mut("data")
        .map(serde_json::Value::take)
        .unwrap_or_default();
    for r in to {
        let dead = if size > MAX_ENVELOPE {
            Some("too_large")
        } else if r.queued >= QUEUE_CAP {
            Some("queue_full")
        } else {
            None
        };
        // A dead letter keeps no data: only what the admin page shows.
        sqlx::query(
            "INSERT INTO app_events (id, installation_id, app_id, workspace_id, channel_id, \
             message_id, type, data, dead_at, last_error) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, \
             CASE WHEN $9::text IS NULL THEN $8 ELSE '{}'::jsonb END, \
             CASE WHEN $9::text IS NULL THEN NULL ELSE now() END, $9)",
        )
        .bind(DeliveryId::new().as_uuid())
        .bind(r.installation)
        .bind(r.app)
        .bind(r.workspace)
        .bind(channel.map(|c| c.as_uuid()))
        .bind(message.map(|m| m.as_uuid()))
        .bind(event.type_name())
        .bind(&data)
        .bind(dead)
        .execute(&mut *conn)
        .await?;
        if let Some(reason) = dead {
            tracing::warn!(installation = %r.installation, reason, "event dead on arrival");
        }
    }
    Ok(())
}

async fn is_bot(conn: &mut PgConnection, user: UserId) -> Result<bool, AppError> {
    crate::apps::installs::is_bot(conn, user).await
}

/// `message.created` or `message.updated`, by the message's author.
async fn message(
    conn: &mut PgConnection,
    kind: EventType,
    message: &MessageDto,
) -> Result<(), AppError> {
    let channel = message.channel_id;
    let author = message.author.id;
    let shown = bot_message(message, is_bot(conn, author).await?);
    if kind == EventType::MessageUpdated {
        newest_only(conn, &shown).await?;
    }
    let to = recipients(conn, Scope::Channel(channel), kind, Some(author)).await?;
    if to.is_empty() {
        return Ok(());
    }
    let data = MessageEventData {
        channel_id: channel,
        message: shown,
    };
    let event = match kind {
        EventType::MessageUpdated => Event::MessageUpdated(data),
        _ => Event::MessageCreated(data),
    };
    enqueue(conn, &to, Some(channel), Some(message.id), &event).await
}

/// An edit replaces what's still waiting about the message: earlier `message.updated`
/// events are dropped (this edit's is the one sent), and a `message.created` not yet sent
/// carries the new text. Old text never goes out after it was edited away.
async fn newest_only(conn: &mut PgConnection, shown: &BotMessageDto) -> Result<(), AppError> {
    let id = shown.id.as_uuid();
    sqlx::query(
        "DELETE FROM app_events WHERE message_id = $1 AND type = 'message.updated' \
         AND dead_at IS NULL",
    )
    .bind(id)
    .execute(&mut *conn)
    .await?;
    let now = serde_json::to_value(shown).map_err(anyhow::Error::from)?;
    sqlx::query(
        "UPDATE app_events SET data = jsonb_set(data, '{message}', $2) \
         WHERE message_id = $1 AND type = 'message.created' AND dead_at IS NULL",
    )
    .bind(id)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// `message.created`.
pub async fn message_created(conn: &mut PgConnection, m: &MessageDto) -> Result<(), AppError> {
    message(conn, EventType::MessageCreated, m).await
}

/// `message.updated`.
pub async fn message_updated(conn: &mut PgConnection, m: &MessageDto) -> Result<(), AppError> {
    message(conn, EventType::MessageUpdated, m).await
}

/// `message.deleted`, by `actor`.
pub async fn message_deleted(
    conn: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
    actor: UserId,
) -> Result<(), AppError> {
    // Its text goes with it: nothing waiting or dead-lettered keeps it.
    sqlx::query(
        "DELETE FROM app_events WHERE message_id = $1 \
         AND type IN ('message.created', 'message.updated')",
    )
    .bind(message.as_uuid())
    .execute(&mut *conn)
    .await?;
    let kind = EventType::MessageDeleted;
    let to = recipients(conn, Scope::Channel(channel), kind, Some(actor)).await?;
    let event = Event::MessageDeleted(MessageDeletedData {
        channel_id: channel,
        message_id: message,
    });
    enqueue(conn, &to, Some(channel), Some(message), &event).await
}

/// `reaction.added`: `actor` added `emoji` to `message`.
pub async fn reaction_added(
    conn: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
    actor: UserId,
    emoji: &ReactionEmoji,
) -> Result<(), AppError> {
    let kind = EventType::ReactionAdded;
    let to = recipients(conn, Scope::Channel(channel), kind, Some(actor)).await?;
    if to.is_empty() {
        return Ok(());
    }
    let event = Event::ReactionAdded(ReactionAddedData {
        channel_id: channel,
        message_id: message,
        user: BotAuthorDto {
            id: actor,
            bot: is_bot(conn, actor).await?,
        },
        emoji: emoji.as_str().to_owned(),
    });
    enqueue(conn, &to, Some(channel), Some(message), &event).await
}

/// `workspace.member.joined`: `user` joined `workspace`.
pub async fn member_joined(
    conn: &mut PgConnection,
    workspace: WorkspaceId,
    user: UserId,
) -> Result<(), AppError> {
    let kind = EventType::WorkspaceMemberJoined;
    let to = recipients(conn, Scope::Workspace(workspace), kind, Some(user)).await?;
    if to.is_empty() {
        return Ok(());
    }
    let (username, display_name, avatar, bot): (String, String, Option<Uuid>, bool) =
        sqlx::query_as(
            "SELECT username, display_name, avatar_id, kind = 'bot' FROM users WHERE id = $1",
        )
        .bind(user.as_uuid())
        .fetch_one(&mut *conn)
        .await?;
    let event = Event::WorkspaceMemberJoined(MemberJoinedData {
        member: BotMemberDto {
            id: user,
            username,
            display_name,
            avatar: avatar.map(yapp_domain::ProfileImageId::from_uuid),
            bot,
        },
    });
    enqueue(conn, &to, None, None, &event).await
}

/// `app.installed`, to the new installation itself.
pub async fn app_installed(
    conn: &mut PgConnection,
    installation: InstallationId,
    version: &str,
    scopes: Vec<String>,
) -> Result<(), AppError> {
    let kind = EventType::AppInstalled;
    let to = recipients(conn, Scope::Installation(installation), kind, None).await?;
    let event = Event::AppInstalled(AppInstalledData {
        version: version.to_owned(),
        scopes,
    });
    enqueue(conn, &to, None, None, &event).await
}

/// `channel` is being deleted with its messages: nothing about it waits to be sent, or is
/// kept, any more.
pub(crate) async fn forget_channel(
    conn: &mut PgConnection,
    channel: ChannelId,
) -> Result<(), AppError> {
    sqlx::query("DELETE FROM app_events WHERE channel_id = $1")
        .bind(channel.as_uuid())
        .execute(conn)
        .await?;
    Ok(())
}

/// `app.uninstalled`, to the installation being removed: everything else it had queued
/// is dropped first. Call while the installation still exists; the event outlives it.
pub async fn app_uninstalled(
    conn: &mut PgConnection,
    installation: InstallationId,
) -> Result<(), AppError> {
    sqlx::query("DELETE FROM app_events WHERE installation_id = $1")
        .bind(installation.as_uuid())
        .execute(&mut *conn)
        .await?;
    let kind = EventType::AppUninstalled;
    let to = recipients(conn, Scope::Leaving(installation), kind, None).await?;
    let event = Event::AppUninstalled(AppUninstalledData {});
    enqueue(conn, &to, None, None, &event).await
}

/// An `interaction`, to the one installation whose command or button it was. Its
/// delivery id is the interaction's id; it has a lane of its own, so it never waits
/// behind the channel's other events, and it is never retried ([`super::queue`]). The
/// caller checked who may send it and that the bot may receive it; both are checked
/// again when it's sent.
pub async fn interaction(
    conn: &mut PgConnection,
    to: Interacted,
    data: &InteractionData,
) -> Result<(), AppError> {
    let event = Event::Interaction(data.clone());
    let mut tagged = serde_json::to_value(&event).map_err(anyhow::Error::from)?;
    let data_json = tagged
        .get_mut("data")
        .map(serde_json::Value::take)
        .unwrap_or_default();
    sqlx::query(
        "INSERT INTO app_events (id, installation_id, app_id, workspace_id, channel_id, type, data) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(data.interaction_id.as_uuid())
    .bind(to.installation.as_uuid())
    .bind(to.app.as_uuid())
    .bind(to.workspace.as_uuid())
    .bind(data.channel_id.as_uuid())
    .bind(event.type_name())
    .bind(&data_json)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// `panel.added` or `panel.removed` (`event`), to the installation whose panel it is, if its
/// bot may hear of it. No subscription: whoever added the panel wants it filled.
pub async fn panel(
    conn: &mut PgConnection,
    installation: InstallationId,
    channel: ChannelId,
    panel_id: &str,
    event: fn(PanelEventData) -> Event,
) -> Result<(), AppError> {
    let to = owner(conn, installation, channel, "widgets").await?;
    let event = event(PanelEventData {
        channel_id: channel,
        panel_id: panel_id.to_owned(),
    });
    enqueue(conn, &to, Some(channel), None, &event).await
}

/// `installation`, if its bot may hear about something of its own in `channel`.
async fn owner(
    conn: &mut PgConnection,
    installation: InstallationId,
    channel: ChannelId,
    scope: &str,
) -> Result<Vec<Recipient>, AppError> {
    Ok(sqlx::query_as(OWN)
        .bind(installation.as_uuid())
        .bind(channel.as_uuid())
        .bind(scope)
        .fetch_all(conn)
        .await?)
}

/// An ask that there's news of ([`super::asks`]).
#[derive(Debug, Clone, Copy)]
pub struct AskNews {
    pub ask: AskId,
    pub client: ClientAskId,
    pub installation: InstallationId,
    pub channel: ChannelId,
    pub message: MessageId,
}

/// `ask.answered`, to the bot that asked: what somebody said, not who.
pub async fn ask_answered(
    conn: &mut PgConnection,
    ask: &AskNews,
    answer: YesOrNo,
    says: Option<String>,
) -> Result<(), AppError> {
    let data = AskAnsweredData {
        ask_id: ask.ask,
        client_ask_id: ask.client,
        channel_id: ask.channel,
        answer,
        says,
    };
    ask_news(conn, ask, Event::AskAnswered(data)).await
}

/// `ask.over`, to the bot that asked: it's in `state` now.
pub async fn ask_over(
    conn: &mut PgConnection,
    ask: &AskNews,
    state: AskState,
) -> Result<(), AppError> {
    let data = AskOverData {
        ask_id: ask.ask,
        client_ask_id: ask.client,
        channel_id: ask.channel,
        state,
    };
    ask_news(conn, ask, Event::AskOver(data)).await
}

async fn ask_news(conn: &mut PgConnection, ask: &AskNews, event: Event) -> Result<(), AppError> {
    let to = owner(conn, ask.installation, ask.channel, "asks").await?;
    enqueue(conn, &to, Some(ask.channel), Some(ask.message), &event).await
}

/// Hold the app of `installation` until the transaction ends, before storing something of the
/// installation's and an event for it, which hold both. An upload takes the app first too,
/// then where it's installed ([`super::installs::offer_version`]): the other way round, the
/// two would wait for each other.
pub async fn hold_app(
    conn: &mut PgConnection,
    installation: InstallationId,
) -> Result<(), AppError> {
    sqlx::query(
        "SELECT 1 FROM apps a JOIN app_installations i ON i.app_id = a.id WHERE i.id = $1 \
         FOR KEY SHARE OF a",
    )
    .bind(installation.as_uuid())
    .execute(conn)
    .await?;
    Ok(())
}

/// The installation an interaction goes to.
#[derive(Debug, Clone, Copy)]
pub struct Interacted {
    pub installation: InstallationId,
    pub app: yapp_domain::AppId,
    pub workspace: WorkspaceId,
}

/// An `app.ping`, a test event, to `installation`, if it may act now (enabled, its app
/// neither killed nor paused); whether it was queued. It has no data, no author and no
/// channel, needs no subscription or scope, and is sent like any other event: checked
/// again when it goes out, signed, through the guard or over the gateway.
pub async fn ping(pool: &sqlx::PgPool, installation: InstallationId) -> Result<bool, AppError> {
    let event = Event::AppPing(AppPingData {});
    let queued = sqlx::query(concat!(
        "INSERT INTO app_events (id, installation_id, app_id, workspace_id, type, data) \
         SELECT $2, i.id, i.app_id, i.workspace_id, $3, '{}'::jsonb \
         FROM app_installations i JOIN apps a ON a.id = i.app_id WHERE i.id = $1 AND ",
        crate::apps::live::installation_live!(),
        " AND ",
        may_hear!()
    ))
    .bind(installation.as_uuid())
    .bind(DeliveryId::new().as_uuid())
    .bind(event.type_name())
    .execute(pool)
    .await?
    .rows_affected();
    Ok(queued > 0)
}
