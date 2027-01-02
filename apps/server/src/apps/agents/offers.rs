//! What an agent's owner may choose with an order (`agents.ways.v1`, ADR-0022, 18, threat T218): kept as
//! its program says it, for the community it's in.
//!
//! - **It counts only with the token it was said with.** Linked anew, or after its owner's password
//!   changed, there's nothing to choose until its program says so again.
//! - **It goes when an older program reads a channel** ([`reads`]), which would do any order as it
//!   always did.
//! - **All of it is for the owner alone.** Others learn where it takes orders, if they read that
//!   channel. What its computer is called and may do is none of their business.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use sqlx::types::Json;
use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::{ChannelId, UserId, WorkspaceId};
use yapp_protocol::agent_offer::{
    AgentModelDto, AgentWay, SayAgentOfferRequest, wrong_with_models, wrong_with_picks,
};
use yapp_protocol::agents::AgentDto;

use crate::app::AppState;
use crate::apps::api::{count, may_read, require};
use crate::apps::bot::BotPrincipal;
use crate::apps::limits::Use;
use crate::authz::readable_predicate;
use crate::error::AppError;

/// As it's kept.
#[derive(Serialize, Deserialize)]
pub(super) struct Offer {
    pub(super) ways: Vec<AgentWay>,
    pub(super) models: Vec<AgentModelDto>,
    pub(super) usual_model: Option<String>,
    #[serde(default)]
    quick_model: Option<String>,
    #[serde(default)]
    deep_model: Option<String>,
    computer: Option<String>,
}

/// `PUT /v1/bot/offer`.
pub(super) async fn says(
    state: &AppState,
    bot: &BotPrincipal,
    said: SayAgentOfferRequest,
) -> Result<(), AppError> {
    count(state, bot, Use::Storage)?;
    if bot.owner.is_none() {
        return Err(AppError::NotFound);
    }
    require(bot, Scope::MessagesRead)?;
    let channel = said.channel;
    let offer = read(said)?;
    let mut tx = state.pool.begin().await?;
    // So a token that's taken back meanwhile leaves none behind it.
    super::hold(state, &mut tx, bot).await?;
    may_read(&mut tx, bot, channel).await?;
    sqlx::query(
        "INSERT INTO agent_offers (installation_id, token_hash, channel_id, offer) \
         VALUES ($1, $2, $3, $4) ON CONFLICT (installation_id) \
         DO UPDATE SET token_hash = $2, channel_id = $3, offer = $4",
    )
    .bind(bot.installation.as_uuid())
    .bind(bot.token.as_bytes())
    .bind(channel.as_uuid())
    .bind(Json(offer))
    .execute(&mut *tx)
    .await
    .map_err(too_large)?;
    tx.commit().await?;
    Ok(())
}

/// Each name and id within its own limits can still be more than is kept. Only the database counts it as
/// it keeps it.
fn too_large(e: sqlx::Error) -> AppError {
    let limit = e.as_database_error().and_then(|e| e.constraint());
    match limit {
        Some("agent_offers_size") => {
            AppError::InvalidRequest("too much in all: fewer models, or shorter names".to_owned())
        }
        _ => e.into(),
    }
}

fn read(said: SayAgentOfferRequest) -> Result<Offer, AppError> {
    let wrong = |why: &str| AppError::InvalidRequest(why.to_owned());
    let mut ways = said.ways;
    ways.retain(|way| *way != AgentWay::Unknown);
    ways.sort_unstable();
    ways.dedup();
    if ways.is_empty() {
        return Err(wrong("ways: one or more of ask, plan, build"));
    }
    let (quick, deep) = (said.quick_model, said.deep_model);
    let why = wrong_with_models(&said.models, said.usual_model.as_deref())
        .or_else(|| wrong_with_picks(&said.models, quick.as_deref(), deep.as_deref()));
    if let Some(why) = why {
        return Err(wrong(why));
    }
    Ok(Offer {
        ways,
        models: said.models,
        usual_model: said.usual_model,
        quick_model: quick,
        deep_model: deep,
        computer: (said.computer.as_deref())
            .map(super::label)
            .transpose()
            .map_err(|_| wrong("computer: 1 to 40 characters on one line"))?,
    })
}

/// `bot` reads a channel. If its program doesn't `know` of a choice, there's none from now on.
pub(in crate::apps) async fn reads(
    conn: &mut PgConnection,
    bot: &BotPrincipal,
    know: bool,
) -> Result<(), AppError> {
    if bot.owner.is_none() || know {
        return Ok(());
    }
    sqlx::query("DELETE FROM agent_offers WHERE installation_id = $1")
        .bind(bot.installation.as_uuid())
        .execute(conn)
        .await?;
    Ok(())
}

/// SQL: the offers `o` that count, of the agents `g`.
macro_rules! offers {
    () => {
        "FROM agent_offers o JOIN agents g ON g.installation_id = o.installation_id \
         JOIN bot_tokens t ON t.installation_id = o.installation_id AND t.token_hash = o.token_hash \
         JOIN channels c ON c.id = o.channel_id "
    };
}
pub(super) use offers;

/// Write on `agents`, those of `workspace` as `viewer` sees them, what each says is to choose from.
pub(super) async fn on(
    conn: &mut PgConnection,
    viewer: UserId,
    workspace: WorkspaceId,
    agents: &mut [AgentDto],
) -> Result<(), AppError> {
    let rows: Vec<(Uuid, Uuid, Json<Offer>)> = sqlx::query_as(concat!(
        "SELECT g.bot_id, o.channel_id, o.offer ",
        offers!(),
        "WHERE c.workspace_id = $2 AND ",
        readable_predicate!("$1"),
    ))
    .bind(viewer.as_uuid())
    .bind(workspace.as_uuid())
    .fetch_all(conn)
    .await?;
    let mut offers: HashMap<Uuid, _> = (rows.into_iter())
        .map(|(bot, channel, Json(offer))| (bot, (ChannelId::from_uuid(channel), offer)))
        .collect();
    for agent in agents {
        let Some((channel, offer)) = offers.remove(&agent.bot.id.as_uuid()) else {
            continue;
        };
        agent.channel = Some(channel);
        if agent.owner.id == viewer {
            agent.ways = offer.ways;
            agent.models = offer.models;
            agent.usual_model = offer.usual_model;
            agent.quick_model = offer.quick_model;
            agent.deep_model = offer.deep_model;
            agent.computer = offer.computer;
        }
    }
    Ok(())
}
