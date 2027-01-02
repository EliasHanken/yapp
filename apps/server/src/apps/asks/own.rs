//! What a bot does with an ask of its own once it's there: here, take it back. None of it counts
//! among the bot's writes, or a busy bot couldn't.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use sqlx::PgTransaction;
use yapp_app_manifest::Scope;
use yapp_domain::AskId;
use yapp_protocol::asks::TakeBackAsk;

use super::{Held, Place, checked, hold_app};
use crate::app::AppState;
use crate::apps::api;
use crate::apps::bot::BotPrincipal;
use crate::apps::limits::Use;
use crate::chat;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};

/// `ask`, held for `bot`, whose ask it is: another bot's is as unknown as none. It runs, with the
/// token it came with.
pub(super) async fn own(
    state: &AppState,
    bot: &BotPrincipal,
    ask: AskId,
) -> Result<(PgTransaction<'static>, Held), AppError> {
    let mut tx = state.pool.begin().await?;
    let place = Place::of(&mut tx, ask).await?;
    if place.installation() != bot.installation {
        return Err(AppError::NotFound);
    }
    let held = Held::hold(&mut tx, ask, &place).await?;
    hold_app(&mut tx, bot.installation, bot).await?;
    Ok((tx, held))
}

/// Counted before anything is looked up, by a limit of its own.
pub(super) fn count(state: &AppState, bot: &BotPrincipal) -> Result<(), AppError> {
    api::count(state, bot, Use::Ask)?;
    api::require(bot, Scope::Asks)
}

/// Commit what was done to `held`, and tell those who read its channel.
pub(super) async fn done(
    state: &AppState,
    mut tx: PgTransaction<'static>,
    held: &Held,
) -> Result<(), AppError> {
    let message = held.changed(&mut tx).await?;
    tx.commit().await?;
    chat::publish_edit(state, held.channel(), &message, &[]).await;
    Ok(())
}

/// `DELETE /v1/bot/asks/{id}`.
pub async fn take_back(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path(ask): Path<String>,
    body: Result<Json<TakeBackAsk>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    count(&state, &bot)?;
    let ask = parse_id::<AskId>(&ask)?;
    let Json(req) = body.map_err(json_error)?;
    checked(req.says.as_ref())?;
    finish(state, bot, ask, ("open", "taken_back", req.says)).await
}

/// The bot says the last word on an ask that is in the first of the states, which brings it to the
/// second. Said again, it's no error, and changes nothing.
pub(super) async fn finish(
    state: AppState,
    bot: BotPrincipal,
    ask: AskId,
    (from, to, says): (&'static str, &'static str, Option<String>),
) -> Result<StatusCode, AppError> {
    to_the_end(async move {
        let (mut tx, held) = own(&state, &bot, ask).await?;
        if held.state == to {
            return Ok(StatusCode::NO_CONTENT);
        }
        if held.state != from {
            return Err(AppError::Conflict(match from {
                "open" => "somebody answered this, or it's over: it can't be taken back",
                _ => "say how it went once, after taking the yes",
            }));
        }
        sqlx::query(
            "UPDATE app_asks SET state = $2, bot_says = $3, over_at = clock_timestamp() \
             WHERE id = $1",
        )
        .bind(held.id)
        .bind(to)
        .bind(&says)
        .execute(&mut *tx)
        .await?;
        done(&state, tx, &held).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
