//! The bot fetches a yes, once, and says how it went.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use yapp_domain::{AskId, UserId};
use yapp_protocol::asks::{AskFingerprint, AskResult, HowItWent, TakeAsk, TakenAsk};

use super::answers::may_answer;
use super::own::{count, done, finish, own};
use super::{Held, checked};
use crate::app::AppState;
use crate::apps::bot::BotPrincipal;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};

/// `POST /v1/bot/asks/{id}/take`.
pub async fn take(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path(ask): Path<String>,
    body: Result<Json<TakeAsk>, JsonRejection>,
) -> Result<Json<TakenAsk>, AppError> {
    count(&state, &bot)?;
    let ask = parse_id::<AskId>(&ask)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move { taken(&state, &bot, ask, req).await })
        .await
        .map(Json)
}

async fn taken(
    state: &AppState,
    bot: &BotPrincipal,
    ask: AskId,
    req: TakeAsk,
) -> Result<TakenAsk, AppError> {
    let (mut tx, held) = own(state, bot, ask).await?;
    let the_yes = |held: Held| -> Result<TakenAsk, AppError> {
        let hash = held.fingerprint.as_slice().try_into();
        Ok(TakenAsk {
            card: held.card.0,
            fingerprint: AskFingerprint::from_bytes(hash.map_err(anyhow::Error::from)?),
        })
    };
    match held.state.as_str() {
        "yes" => {}
        // The reply was lost: the same try gets it again.
        "begun" if held.run == Some(req.run.as_uuid()) && held.just_taken => return the_yes(held),
        "begun" | "done" | "failed" => {
            return Err(AppError::Conflict("this yes was taken already"));
        }
        "open" => return Err(AppError::Conflict("nobody has answered this yet")),
        "no" => return Err(AppError::Conflict("the answer was no")),
        _ => {
            return Err(AppError::Conflict(
                "there's no yes to take: this ask is over",
            ));
        }
    }
    // Asked again: whoever said yes may have lost the right to since.
    let by = held.answered_by.map(UserId::from_uuid);
    let still = match by {
        Some(by) => may_answer(&mut tx, by, &held).await,
        None => Err(AppError::Forbidden),
    };
    match still {
        Ok(()) => {}
        Err(AppError::Internal(why)) => return Err(AppError::Internal(why)),
        Err(_) => {
            sqlx::query(
                "UPDATE app_asks SET state = 'void', over_at = clock_timestamp() WHERE id = $1",
            )
            .bind(held.id)
            .execute(&mut *tx)
            .await?;
            done(state, tx, &held).await?;
            return Err(AppError::Conflict(
                "this yes is void: whoever gave it may no longer, or you may no longer post there",
            ));
        }
    }
    let once = sqlx::query(
        "UPDATE app_asks SET state = 'begun', run = $2, taken_at = clock_timestamp() \
         WHERE id = $1 AND state = 'yes' AND run IS NULL \
         AND answered_at > clock_timestamp() - interval '1 hour'",
    )
    .bind(held.id)
    .bind(req.run.as_uuid())
    .execute(&mut *tx)
    .await?;
    if once.rows_affected() == 0 {
        return Err(AppError::Conflict(
            "there's no yes to take: this ask is over",
        ));
    }
    done(state, tx, &held).await?;
    tracing::info!(ask = %held.id, installation = %bot.installation, "a yes was taken");
    the_yes(held)
}

/// `POST /v1/bot/asks/{id}/result`.
pub async fn result(
    State(state): State<AppState>,
    bot: BotPrincipal,
    Path(ask): Path<String>,
    body: Result<Json<AskResult>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    count(&state, &bot)?;
    let ask = parse_id::<AskId>(&ask)?;
    let Json(req) = body.map_err(json_error)?;
    checked(req.says.as_ref())?;
    let went = match req.went {
        HowItWent::Done => "done",
        HowItWent::Failed => "failed",
    };
    finish(state, bot, ask, ("begun", went, req.says)).await
}
