//! A bot's own credentials: its token, checked against the token table, never the
//! session table, so neither kind of token can stand in for the other (ADR-0016).

use std::collections::BTreeSet;

use sqlx::{FromRow, PgPool};
use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::{AppId, InstallationId, WorkspaceId};
use yapp_protocol::apps::BotSelfDto;
use yapp_protocol::http::UserDto;
use yapp_protocol::version::{
    ANSWER_LATER, BOT_FORWARDED, GAMES_PROGRAM, LINES, LINES_LIVE, MESSAGE_CARDS, PANEL_CHARTS,
    PANELS, PANELS_2,
};

use crate::apps::limits::Asked;
use crate::apps::live::installation_live;
use crate::apps::rules;
use crate::auth::token_hash;
use crate::error::AppError;
use crate::profiles::user_dto;

/// A bot whose token checked out, and whose installation may act: enabled, and its app
/// neither killed nor paused. What it may do is still each request's own check, by scope **and**
/// by the read rule in [`crate::authz`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotPrincipal {
    pub user: UserDto,
    pub installation: InstallationId,
    pub app: AppId,
    pub workspace: WorkspaceId,
    /// The approved version it runs on.
    pub version: String,
    /// The scopes approved for that version.
    pub scopes: BTreeSet<Scope>,
    /// The lower limits that version asks for.
    pub asked: Asked,
}

impl BotPrincipal {
    /// What `GET /v1/bot/me` says.
    pub fn to_dto(&self) -> BotSelfDto {
        BotSelfDto {
            user: self.user.clone(),
            installation_id: self.installation,
            app_id: self.app,
            workspace_id: self.workspace,
            version: self.version.clone(),
            scopes: rules::scope_names(&self.scopes),
            features: [
                MESSAGE_CARDS,
                PANELS,
                ANSWER_LATER,
                LINES,
                LINES_LIVE,
                PANEL_CHARTS,
                PANELS_2,
                GAMES_PROGRAM,
                BOT_FORWARDED,
            ]
            .map(str::to_owned)
            .to_vec(),
        }
    }
}

#[derive(FromRow)]
struct TokenRow {
    installation_id: Uuid,
    app_id: Uuid,
    workspace_id: Uuid,
    /// [`installation_live`]: enabled, its app neither killed nor paused.
    live: bool,
    /// Its `heard_at` is from the last minute.
    heard_lately: bool,
    version: String,
    scopes: Vec<String>,
    writes_per_minute: Option<i32>,
    reads_per_minute: Option<i32>,
    writes_per_day: Option<i32>,
    bot_id: Uuid,
    username: String,
    display_name: String,
    avatar_id: Option<Uuid>,
}

/// The token in `headers`' `Authorization: Bearer …`, if there is one.
pub fn bearer(headers: &axum::http::HeaderMap) -> Option<&str> {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
}

/// The bot `token` belongs to. `Unauthorized` for an unknown token (a rotated one, an
/// uninstalled app's, a session's); `AppDisabled` while its installation is disabled or
/// its app killed or paused.
///
/// Every call of a bot's comes here, and its open gateway again and again, so this is where
/// it's noted that it was heard, once a minute.
pub async fn authenticate(pool: &PgPool, token: &str) -> Result<BotPrincipal, AppError> {
    let row: Option<TokenRow> = sqlx::query_as(concat!(
        "SELECT i.id AS installation_id, i.app_id, i.workspace_id, ",
        installation_live!(),
        " AS live, coalesce(i.heard_at > now() - interval '1 minute', false) AS heard_lately, \
         v.version, v.scopes, \
         v.writes_per_minute, v.reads_per_minute, v.writes_per_day, \
         u.id AS bot_id, u.username, u.display_name, u.avatar_id \
         FROM bot_tokens t JOIN app_installations i ON i.id = t.installation_id \
         JOIN apps a ON a.id = i.app_id JOIN app_versions v ON v.id = i.version_id \
         JOIN users u ON u.id = i.bot_id WHERE t.token_hash = $1",
    ))
    .bind(token_hash(token))
    .fetch_optional(pool)
    .await?;
    let row = row.ok_or(AppError::Unauthorized)?;
    if !row.live {
        return Err(AppError::AppDisabled);
    }
    if !row.heard_lately
        && let Err(e) = note_heard(pool, row.installation_id).await
    {
        tracing::warn!(error = %e, "noting that a bot was heard failed");
    }
    Ok(BotPrincipal {
        user: user_dto(
            row.bot_id,
            row.username,
            row.display_name,
            row.avatar_id,
            true,
        ),
        installation: InstallationId::from_uuid(row.installation_id),
        app: AppId::from_uuid(row.app_id),
        workspace: WorkspaceId::from_uuid(row.workspace_id),
        version: row.version,
        scopes: rules::scopes_from(&row.scopes),
        asked: Asked {
            writes_per_minute: row.writes_per_minute.and_then(|n| u32::try_from(n).ok()),
            reads_per_minute: row.reads_per_minute.and_then(|n| u32::try_from(n).ok()),
            writes_per_day: row.writes_per_day.and_then(|n| u32::try_from(n).ok()),
        },
    })
}

/// Installation `id`'s bot was heard now. Left for its next call while someone changes the
/// installation, or notes it too: a call never waits for this.
async fn note_heard(pool: &PgPool, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE app_installations SET heard_at = now() WHERE id = \
         (SELECT id FROM app_installations WHERE id = $1 FOR NO KEY UPDATE SKIP LOCKED)",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}
