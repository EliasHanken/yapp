//! What somebody made that works without signing in, for themselves ([`yapp_protocol::keys`]):
//! bots' tokens and webhooks' addresses, listed and ended. A new password leaves these, as others
//! may rely on them; agents' end with it.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use sqlx::{FromRow, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{InstallationId, UserId, WebhookId, WorkspaceId};
use yapp_protocol::keys::{BotKeyDto, KeysResponse, WebhookKeyDto};

use super::Ends;
use crate::app::AppState;
use crate::apps::tokens;
use crate::auth::AuthedSession;
use crate::authz::readable_predicate;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::parse_id;
use crate::webhooks;

#[derive(FromRow)]
struct BotKey {
    installation_id: Uuid,
    workspace_id: Uuid,
    workspace: Option<String>,
    name: String,
    agent: bool,
    made_at: OffsetDateTime,
    heard_at: Option<OffsetDateTime>,
    computer: Option<String>,
}

#[derive(FromRow)]
struct WebhookKey {
    id: Uuid,
    workspace_id: Uuid,
    workspace: Option<String>,
    name: String,
    channel: Option<String>,
    address_at: OffsetDateTime,
    last_used_at: Option<OffsetDateTime>,
}

/// What `person` made: every token that [`tokens::end_made_by`] ends, agents' too. A workspace's
/// and a channel's names only while they may know them.
async fn made_by(pool: &PgPool, person: UserId) -> Result<KeysResponse, AppError> {
    let bots: Vec<BotKey> = sqlx::query_as(
        "SELECT i.id AS installation_id, i.workspace_id, \
         CASE WHEN m.user_id IS NOT NULL THEN w.name END AS workspace, u.display_name AS name, \
         a.agent, t.created_at AS made_at, i.heard_at, l.computer \
         FROM bot_tokens t JOIN app_installations i ON i.id = t.installation_id \
         JOIN apps a ON a.id = i.app_id \
         JOIN users u ON u.id = i.bot_id JOIN workspaces w ON w.id = i.workspace_id \
         LEFT JOIN memberships m ON m.workspace_id = w.id AND m.user_id = $1 \
         LEFT JOIN app_linked_computers l ON l.installation_id = i.id \
         WHERE t.made_by = $1 ORDER BY t.created_at DESC, i.id",
    )
    .bind(person.as_uuid())
    .fetch_all(pool)
    .await?;
    let webhooks: Vec<WebhookKey> = sqlx::query_as(concat!(
        "SELECT h.id, h.workspace_id, \
         CASE WHEN m.user_id IS NOT NULL THEN w.name END AS workspace, u.display_name AS name, \
         CASE WHEN ",
        readable_predicate!("$1"),
        " THEN c.name END AS channel, h.address_at, h.last_used_at \
         FROM webhooks h JOIN channels c ON c.id = h.channel_id \
         JOIN users u ON u.id = h.bot_id JOIN workspaces w ON w.id = h.workspace_id \
         LEFT JOIN memberships m ON m.workspace_id = w.id AND m.user_id = $1 \
         WHERE h.secrets_holder = $1 AND h.token_hash IS NOT NULL \
         ORDER BY h.address_at DESC, h.id",
    ))
    .bind(person.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(KeysResponse {
        bots: bots
            .into_iter()
            .map(|b| BotKeyDto {
                installation_id: InstallationId::from_uuid(b.installation_id),
                workspace_id: WorkspaceId::from_uuid(b.workspace_id),
                workspace: b.workspace,
                name: b.name,
                agent: b.agent,
                made_at: b.made_at,
                heard_at: b.heard_at,
                computer: b.computer,
            })
            .collect(),
        webhooks: webhooks
            .into_iter()
            .map(|h| WebhookKeyDto {
                webhook_id: WebhookId::from_uuid(h.id),
                workspace_id: WorkspaceId::from_uuid(h.workspace_id),
                workspace: h.workspace,
                name: h.name,
                channel: h.channel,
                made_at: h.address_at,
                last_used_at: h.last_used_at,
            })
            .collect(),
    })
}

/// `GET /v1/account/keys`.
pub async fn list(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<Json<KeysResponse>, AppError> {
    made_by(&state.pool, session.user.id).await.map(Json)
}

/// Which of them to end.
enum Which {
    All,
    Bot(InstallationId),
    Webhook(WebhookId),
}

/// End `which` of what whoever has `session` made. One that isn't theirs, or ended already, is
/// `NotFound`.
async fn end(
    state: AppState,
    session: AuthedSession,
    which: Which,
) -> Result<StatusCode, AppError> {
    to_the_end(async move {
        let person = session.user.id;
        let mut tx = state.pool.begin().await?;
        super::hold_signed_in(&mut tx, session.signed()).await?;
        let bots = match which {
            Which::All => tokens::end_made_by(&mut tx, person, Ends::All).await?,
            Which::Bot(id) => tokens::end_made_by(&mut tx, person, Ends::Only(id)).await?,
            Which::Webhook(_) => Vec::new(),
        };
        // With them the codes that would make a new one, of a bot no computer has yet too.
        let codes = match which {
            Which::All => tokens::end_codes_of(&mut tx, person, Ends::All).await?,
            Which::Bot(id) => tokens::end_codes_of(&mut tx, person, Ends::Only(id)).await?,
            Which::Webhook(_) => 0,
        };
        let webhooks = match which {
            Which::All => webhooks::end_addresses_of(&mut tx, person, Ends::All).await?,
            Which::Webhook(id) => {
                webhooks::end_addresses_of(&mut tx, person, Ends::Only(id)).await?
            }
            Which::Bot(_) => 0,
        };
        if !matches!(which, Which::All) && bots.is_empty() && codes + webhooks == 0 {
            return Err(AppError::NotFound);
        }
        tx.commit().await?;
        tokens::ended(&state, &bots).await;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `DELETE /v1/account/keys`.
pub async fn end_all(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<StatusCode, AppError> {
    end(state, session, Which::All).await
}

/// `DELETE /v1/account/keys/bots/{installation}`.
pub async fn end_bot(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let which = Which::Bot(parse_id(&id)?);
    end(state, session, which).await
}

/// `DELETE /v1/account/keys/webhooks/{id}`.
pub async fn end_webhook(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let which = Which::Webhook(parse_id(&id)?);
    end(state, session, which).await
}
