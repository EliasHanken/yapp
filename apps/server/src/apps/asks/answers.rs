//! A person says yes or no to an ask. The server asks everything again here, whatever the app drew,
//! and the first answer counts.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use sqlx::PgConnection;
use uuid::Uuid;
use yapp_domain::{AskId, UserId, WorkspaceId};
use yapp_protocol::asks::{AnswerAsk, AskDto, YesOrNo};
use yapp_protocol::http::{AuditAction, MessageDto, RateLimitKind};

use super::{Held, Place, checked, long_enough};
use crate::app::AppState;
use crate::apps::live::installation_live;
use crate::apps::outbox;
use crate::auth::{self, AuthedSession};
use crate::chat;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};
use crate::messaging;
use crate::moderation;
use crate::{authz, peace};

/// `person` may say yes or no to `ask` now: the one function that decides it, for the answer and
/// again when the bot takes the yes. The caller holds the ask ([`Held::hold`]), and has a session
/// of `person`'s, or their answer. The fingerprint is the caller's to compare.
pub(super) async fn may_answer(
    tx: &mut PgConnection,
    person: UserId,
    ask: &Held,
) -> Result<(), AppError> {
    let workspace = WorkspaceId::from_uuid(ask.workspace_id);
    if !authz::can_read(&mut *tx, person, ask.channel()).await? {
        return Err(AppError::NotFound);
    }
    if let Some(until) = peace::timed_out_until(&mut *tx, person, workspace).await? {
        return Err(AppError::TimedOut(until));
    }
    if peace::lockdown_of(&mut *tx, workspace).await?.is_some() {
        return Err(AppError::Conflict(
            "the community is locked down: nobody can answer until that's over",
        ));
    }
    let role: Option<(String, bool)> = sqlx::query_as(concat!(
        "SELECT r.role, ",
        long_enough!(),
        " FROM memberships r JOIN users u ON u.id = r.user_id \
         WHERE r.workspace_id = $1 AND r.user_id = $2 AND u.kind <> 'bot'"
    ))
    .bind(ask.workspace_id)
    .bind(person.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    match role {
        Some((_, true)) => {}
        Some((role, false)) if role != "member" => {
            return Err(AppError::Conflict(
                "you can answer once you've had your role for a day",
            ));
        }
        _ => return Err(AppError::Forbidden),
    }
    let bot: Option<Uuid> = sqlx::query_scalar(concat!(
        "SELECT i.bot_id FROM app_installations i JOIN apps a ON a.id = i.app_id \
         JOIN app_versions v ON v.id = i.version_id WHERE i.id = $1 \
         AND v.scopes @> ARRAY['asks', 'messages:write'] AND ",
        installation_live!()
    ))
    .bind(ask.installation_id)
    .fetch_optional(&mut *tx)
    .await?;
    let may_post = match bot.map(UserId::from_uuid) {
        Some(bot) => authz::ensure_can_post(tx, bot, ask.channel()).await,
        None => Err(AppError::Forbidden),
    };
    match may_post {
        Err(AppError::Internal(why)) => Err(AppError::Internal(why)),
        Err(_) => Err(AppError::Conflict("the bot may no longer ask here")),
        Ok(()) => Ok(()),
    }
}

/// `POST /v1/asks/{id}/answer`. Only a person's session opens it: a bot's token and an AI token are
/// of other kinds.
pub async fn answer(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(ask): Path<String>,
    body: Result<Json<AnswerAsk>, JsonRejection>,
) -> Result<Json<AskDto>, AppError> {
    let ask = parse_id::<AskId>(&ask)?;
    let Json(req) = body.map_err(json_error)?;
    let person = session.user.id;
    state.limit(RateLimitKind::Votes, person)?;
    checked(req.says.as_ref())?;
    to_the_end(async move { record_answer(&state, &session, ask, req).await })
        .await
        .map(Json)
}

async fn record_answer(
    state: &AppState,
    session: &AuthedSession,
    ask: AskId,
    req: AnswerAsk,
) -> Result<AskDto, AppError> {
    let person = session.user.id;
    let mut tx = state.pool.begin().await?;
    let place = Place::of(&mut tx, ask).await?;
    // Before anything is held, so that nobody from outside holds it up.
    if !authz::can_read(&mut tx, person, place.channel()).await? {
        return Err(AppError::NotFound);
    }
    let held = Held::hold(&mut tx, ask, &place).await?;
    // Whoever signed out everywhere while this waited didn't say it.
    auth::ensure_live(&mut tx, session.session_id).await?;
    let said = match req.answer {
        YesOrNo::Yes => "yes",
        YesOrNo::No => "no",
        YesOrNo::Unknown => return Err(AppError::InvalidRequest("answer: yes or no".into())),
    };
    if (held.answered_by, held.answer.as_deref()) == (Some(person.as_uuid()), Some(said))
        && authz::can_read(&mut tx, person, held.channel()).await?
    {
        // Sent again, as the reply was lost.
        let mut messages = messaging::by_ids(&mut tx, &[held.message_id]).await?;
        return ask_of(messages.remove(&held.message()));
    }
    may_answer(&mut tx, person, &held).await?;
    match held.state.as_str() {
        "open" => {}
        "ran_out" => return Err(AppError::Conflict("its time is over")),
        "taken_back" => return Err(AppError::Conflict("the bot took this back")),
        "stopped" => return Err(AppError::Conflict("the bot was stopped")),
        _ => return Err(AppError::Conflict("somebody answered this already")),
    }
    if held.fingerprint != req.seen.as_bytes() {
        return Err(AppError::Conflict(
            "this isn't the card you saw: look at it again",
        ));
    }
    // The first answer wins, by the clock as it is now.
    let counts = sqlx::query(
        "UPDATE app_asks SET state = $2, answer = $2, answered_by = $3, \
         answered_at = clock_timestamp(), answer_says = $4 \
         WHERE id = $1 AND state = 'open' AND until > clock_timestamp()",
    )
    .bind(held.id)
    .bind(said)
    .bind(person.as_uuid())
    .bind(&req.says)
    .execute(&mut *tx)
    .await?;
    if counts.rows_affected() == 0 {
        return Err(AppError::Conflict("its time is over"));
    }
    let bot = held.card.0.known().map(|card| card.bot);
    // Neither the text nor the ask's id: with that, a short text could be guessed from the
    // fingerprint.
    let detail = format!("{said}: {} ({})", held.action_title, req.seen);
    let workspace = WorkspaceId::from_uuid(held.workspace_id);
    let action = AuditAction::AskAnswered;
    moderation::record_in_channel(
        &mut tx,
        workspace,
        person,
        action,
        bot,
        &detail,
        held.channel(),
    )
    .await?;
    outbox::ask_answered(&mut tx, &held.news(), req.answer, req.says).await?;
    let message = held.changed(&mut tx).await?;
    tx.commit().await?;
    tracing::info!(ask = %held.id, user = %person, answer = said, "an ask was answered");
    chat::publish_edit(state, held.channel(), &message, &[]).await;
    ask_of(Some(message))
}

/// The ask on `message`, which has one.
fn ask_of(message: Option<MessageDto>) -> Result<AskDto, AppError> {
    let ask = message.and_then(|message| message.ask);
    ask.map(|ask| *ask).ok_or(AppError::NotFound)
}

/// What somebody answered bots, for the export of their data: theirs, and not what the bot wrote.
pub(crate) async fn for_export(
    pool: &sqlx::PgPool,
    user: UserId,
) -> Result<Vec<serde_json::Value>, AppError> {
    let rows: Vec<sqlx::types::Json<serde_json::Value>> = sqlx::query_scalar(
        "SELECT json_build_object('message_id', message_id, 'channel_id', channel_id, \
         'action', action_title, 'answer', answer, 'at', answered_at, 'says', answer_says) \
         FROM app_asks WHERE answered_by = $1 ORDER BY answered_at, id",
    )
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|row| row.0).collect())
}
