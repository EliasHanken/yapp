//! What an agent's owner chose with an order: kept beside the message, for the agent's program alone
//! (`agents.ways.v1`, ADR-0022, 18, threat T218).
//!
//! - **Only from its owner, for one agent, and only what that one offers there** ([`check`]). All else
//!   gets one and the same answer, so nobody learns whose agent offers what.
//! - **It's as the message was sent.** An edit changes the text and not this, and a forwarded copy has
//!   none: nothing else writes here.
//! - **It stays with a deleted message,** of which nobody reads it. Taken away with the text, a program
//!   that reads the channel right then could get the order without it.
//! - **A program that knows nothing of a choice doesn't get such an order** ([`on`]). It would do
//!   it as it does any other, so an Ask would build.

use sqlx::types::Json;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;
use yapp_domain::{ChannelId, MessageId, UserId, mentions_bot};
use yapp_protocol::agent_offer::AgentWay;
use yapp_protocol::bot::BotMessageDto;

use super::offers::{Offer, offers};
use crate::apps::bot::BotPrincipal;
use crate::authz::readable_predicate;
use crate::error::AppError;

/// To whoever may not, whatever the reason is.
const REFUSED: &str = "You can only choose this for one agent of your own, and only what it offers in this \
    channel.";

/// One of them at least.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Choice {
    way: Option<AgentWay>,
    model: Option<String>,
    effort: Option<String>,
}

impl Choice {
    pub(crate) fn of(
        way: Option<AgentWay>,
        model: Option<String>,
        effort: Option<String>,
    ) -> Option<Choice> {
        let is_one = way.is_some() || model.is_some() || effort.is_some();
        is_one.then_some(Choice { way, model, effort })
    }

    fn is_in(&self, offer: &Offer) -> bool {
        // Each model has efforts of its own, and without a word it's the usual one.
        let model = self.model.as_ref().or(offer.usual_model.as_ref());
        let model = model.and_then(|id| offer.models.iter().find(|one| one.id == *id));
        let has = |id: &String| {
            model.is_some_and(|model| model.efforts.iter().any(|effort| effort.id == *id))
        };
        self.way.is_none_or(|way| offer.ways.contains(&way))
            && (self.model.is_none() || model.is_some())
            && self.effort.as_ref().is_none_or(has)
    }
}

#[derive(FromRow)]
struct Kept {
    message_id: Uuid,
    way: Option<String>,
    model: Option<String>,
    effort: Option<String>,
}

/// A message that's about to be posted.
pub(crate) struct Order<'a> {
    pub(crate) author: UserId,
    pub(crate) channel: ChannelId,
    pub(crate) body: &'a str,
    pub(crate) reply_to: Option<MessageId>,
    /// It's text in the channel. An agent's program reads no other.
    pub(crate) is_read: bool,
}

/// The agent that `order` with `choice` is for, if its author may choose that.
pub(crate) async fn check(
    conn: &mut PgConnection,
    order: &Order<'_>,
    choice: &Choice,
) -> Result<UserId, AppError> {
    #[derive(FromRow)]
    struct There {
        bot_id: Uuid,
        owner_id: Uuid,
        username: String,
        is_answered: bool,
    }
    let refused = || AppError::InvalidRequest(REFUSED.to_owned());
    let there: Vec<There> = sqlx::query_as(
        "SELECT g.bot_id, g.owner_id, u.username, \
         EXISTS (SELECT 1 FROM messages m WHERE m.id = $2 AND m.channel_id = c.id \
          AND m.author_id = g.bot_id) AS is_answered \
         FROM channels c JOIN app_installations i ON i.workspace_id = c.workspace_id \
         JOIN agents g ON g.installation_id = i.id JOIN users u ON u.id = g.bot_id \
         WHERE c.id = $1",
    )
    .bind(order.channel.as_uuid())
    .bind(order.reply_to.map(|message| message.as_uuid()))
    .fetch_all(&mut *conn)
    .await?;
    let mut to = there
        .iter()
        .filter(|one| one.is_answered || mentions_bot(order.body, &one.username));
    // With two it would be open whose choice it is.
    let (Some(agent), None) = (to.next(), to.next()) else {
        return Err(refused());
    };
    if agent.owner_id != order.author.as_uuid() || !order.is_read {
        return Err(refused());
    }
    let offer: Option<Json<Offer>> = sqlx::query_scalar(concat!(
        "SELECT o.offer ",
        offers!(),
        "WHERE g.bot_id = $1 AND o.channel_id = $2 AND ",
        readable_predicate!("$1"),
    ))
    .bind(agent.bot_id)
    .bind(order.channel.as_uuid())
    .fetch_optional(conn)
    .await?;
    match offer {
        Some(Json(offer)) if choice.is_in(&offer) => Ok(UserId::from_uuid(agent.bot_id)),
        _ => Err(refused()),
    }
}

/// `message` is an order for `agent`, with `choice`.
pub(crate) async fn keep(
    conn: &mut PgConnection,
    message: MessageId,
    agent: UserId,
    choice: &Choice,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO agent_orders (message_id, bot_id, way, model, effort) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(message.as_uuid())
    .bind(agent.as_uuid())
    .bind(choice.way.and_then(AgentWay::as_str))
    .bind(&choice.model)
    .bind(&choice.effort)
    .execute(conn)
    .await?;
    Ok(())
}

/// Whether `message` was sent with just this `choice`, or with none.
pub(crate) async fn is_with(
    conn: &mut PgConnection,
    message: MessageId,
    choice: Option<&Choice>,
) -> Result<bool, AppError> {
    let kept: Option<Kept> = sqlx::query_as(
        "SELECT message_id, way, model, effort FROM agent_orders WHERE message_id = $1",
    )
    .bind(message.as_uuid())
    .fetch_optional(conn)
    .await?;
    let kept =
        kept.and_then(|kept| Choice::of(kept.way.as_deref().map(way_of), kept.model, kept.effort));
    Ok(kept.as_ref() == choice)
}

/// Write on `messages`, as `bot` gets them, what was chosen with its own orders. If its program doesn't
/// `know` of a choice, such an order reads as a deleted message.
pub(in crate::apps) async fn on(
    conn: &mut PgConnection,
    bot: &BotPrincipal,
    know: bool,
    messages: &mut [BotMessageDto],
) -> Result<(), AppError> {
    if bot.owner.is_none() {
        return Ok(());
    }
    let ids: Vec<Uuid> = messages.iter().map(|m| m.id.as_uuid()).collect();
    let chosen: Vec<Kept> = sqlx::query_as(
        "SELECT message_id, way, model, effort FROM agent_orders \
         WHERE message_id = ANY($1) AND bot_id = $2",
    )
    .bind(&ids)
    .bind(bot.user.id.as_uuid())
    .fetch_all(conn)
    .await?;
    for kept in chosen {
        let its = |m: &&mut BotMessageDto| m.id.as_uuid() == kept.message_id;
        let Some(message) = messages.iter_mut().find(its) else {
            continue;
        };
        if message.deleted {
            continue;
        }
        if know {
            message.way = kept.way.as_deref().map(way_of);
            message.model = kept.model;
            message.effort = kept.effort;
        } else {
            message.body = String::new();
            message.components = Vec::new();
            message.deleted = true;
        }
    }
    Ok(())
}

/// As it's kept. One that this build doesn't know lets an agent only answer.
fn way_of(kept: &str) -> AgentWay {
    let all = [AgentWay::Ask, AgentWay::Plan, AgentWay::Build];
    let way = all.into_iter().find(|way| way.as_str() == Some(kept));
    way.unwrap_or(AgentWay::Unknown)
}
