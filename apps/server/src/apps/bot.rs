//! A bot's own credentials: its token, checked against the token table, never the
//! session table, so neither kind of token can stand in for the other (ADR-0016).

use std::collections::BTreeSet;

use sqlx::{FromRow, PgPool};
use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::{AppId, InstallationId, UserId, WorkspaceId};
use yapp_protocol::apps::BotSelfDto;
use yapp_protocol::http::UserDto;
use yapp_protocol::version::{
    AGENTS_DOING, AGENTS_PAGES, AGENTS_READERS, AGENTS_STOP, AGENTS_TAB, AGENTS_TAB_2, AGENTS_WAYS,
    AGENTS_WRITE, ANSWER_LATER, ASKS, BOT_FORWARDED, BOTS_VOICE, GAMES_PROGRAM, LINES, LINES_LIVE,
    MESSAGE_CARDS, MESSAGE_CARDS_2, PANEL_CHARTS, PANELS, PANELS_2,
};

use crate::app::AppState;
use crate::apps::agents;
use crate::apps::limits::Asked;
use crate::apps::live::installation_live;
use crate::apps::rules;
use crate::auth::token_hash;
use crate::error::AppError;
use crate::profiles::user_dto;

/// A bot whose token checked out, and whose installation may act: enabled, and its app
/// neither killed nor paused. What it may do is still each request's own check, by scope **and**
/// by the read rule in [`crate::authz`].
///
/// A handler that takes one refuses agents: one for them too takes [`AgentOrBot`].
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
    /// Whose agent it is ([`crate::apps::agents`]), if it's one.
    pub owner: Option<UserDto>,
    /// The server made it for somebody ([`crate::apps::making`]), and not as an agent.
    pub made: bool,
    /// Its app's developer, while their account exists.
    pub maker: Option<UserId>,
    /// Only its maker can use it so far: it says nothing to anyone else.
    pub trying: bool,
    /// It's an agent, and all agents in its workspace are stopped ([`agents::stops`]).
    pub(crate) stopped: bool,
    /// Of the token it asked with, for what has to ask again whether it's still that one.
    pub(crate) token: BotTokenHash,
}

/// A bot token's hash, as it's stored. It isn't printed.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct BotTokenHash(Vec<u8>);

impl BotTokenHash {
    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for BotTokenHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BotTokenHash(..)")
    }
}

/// A [`BotPrincipal`] that may be an agent. Only the routes that are for agents take it, so a new
/// one refuses them until somebody says otherwise.
///
/// An agent is refused while those in its workspace are stopped. What it may do even then takes
/// [`EvenStopped`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentOrBot(pub BotPrincipal);

/// An [`AgentOrBot`] also while its workspace's agents are stopped: for what begins nothing, and where
/// it says that it stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvenStopped(pub BotPrincipal);

impl BotPrincipal {
    /// What `GET /v1/bot/me` says, on a server where bots may ask people for a yes
    /// ([`Config::asks`](crate::app::Config::asks)) or may not. Agents never may.
    pub fn to_dto(&self, asks: bool) -> BotSelfDto {
        BotSelfDto {
            user: self.user.clone(),
            installation_id: self.installation,
            app_id: self.app,
            workspace_id: self.workspace,
            version: self.version.clone(),
            scopes: rules::scope_names(&self.scopes),
            features: [
                MESSAGE_CARDS,
                MESSAGE_CARDS_2,
                PANELS,
                ANSWER_LATER,
                LINES,
                LINES_LIVE,
                PANEL_CHARTS,
                PANELS_2,
                GAMES_PROGRAM,
                BOT_FORWARDED,
                BOTS_VOICE,
            ]
            .into_iter()
            .chain(self.owner.iter().flat_map(|_| {
                [
                    AGENTS_WRITE,
                    AGENTS_PAGES,
                    AGENTS_READERS,
                    AGENTS_TAB,
                    AGENTS_DOING,
                    AGENTS_TAB_2,
                    AGENTS_WAYS,
                    AGENTS_STOP,
                ]
            }))
            .chain((asks && self.owner.is_none()).then_some(ASKS))
            .map(str::to_owned)
            .collect(),
            owner: self.owner.clone(),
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
    /// Its app was made for an agent.
    agent: bool,
    made: bool,
    developer_id: Option<Uuid>,
    trying: bool,
    /// The agents of its workspace are stopped.
    stopped: bool,
    /// Of an agent's own row, if that's there.
    owner_id: Option<Uuid>,
    owner_username: Option<String>,
    owner_name: Option<String>,
    owner_avatar: Option<Uuid>,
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
/// An agent's is `AppDisabled` here, whatever it wants: it gets in only where somebody thought of
/// it, by [`authenticate_any`].
pub async fn authenticate(state: &AppState, token: &str) -> Result<BotPrincipal, AppError> {
    let bot = authenticate_any(state, token).await?;
    match bot.owner {
        None => Ok(bot),
        Some(_) => Err(AppError::AppDisabled),
    }
}

/// [`authenticate`], also for an agent, while its owner may have it there
/// ([`agents::ensure_may_run`]).
///
/// Every call of a bot's comes here, and its open gateway again and again, so this is where
/// it's noted that it was heard, once a minute.
pub async fn authenticate_any(state: &AppState, token: &str) -> Result<BotPrincipal, AppError> {
    let pool = &state.pool;
    let token = BotTokenHash(token_hash(token));
    let row: Option<TokenRow> = sqlx::query_as(concat!(
        "SELECT i.id AS installation_id, i.app_id, i.workspace_id, ",
        installation_live!(),
        " AS live, coalesce(i.heard_at > now() - interval '1 minute', false) AS heard_lately, \
         v.version, v.scopes, \
         v.writes_per_minute, v.reads_per_minute, v.writes_per_day, \
         u.id AS bot_id, u.username, u.display_name, u.avatar_id, \
         a.agent, a.made, a.developer_id, i.trying, \
         w.agents_stop_id IS NOT NULL AS stopped, g.owner_id, o.username AS owner_username, \
         o.display_name AS owner_name, o.avatar_id AS owner_avatar \
         FROM bot_tokens t JOIN app_installations i ON i.id = t.installation_id \
         JOIN apps a ON a.id = i.app_id JOIN app_versions v ON v.id = i.version_id \
         JOIN workspaces w ON w.id = i.workspace_id \
         JOIN users u ON u.id = i.bot_id LEFT JOIN agents g ON g.installation_id = i.id \
         LEFT JOIN users o ON o.id = g.owner_id \
         WHERE t.token_hash = $1",
    ))
    .bind(token.as_bytes())
    .fetch_optional(pool)
    .await?;
    let row = row.ok_or(AppError::Unauthorized)?;
    if !row.live {
        return Err(AppError::AppDisabled);
    }
    let owner = match (row.owner_id, row.owner_username, row.owner_name) {
        (Some(id), Some(username), Some(name)) => {
            Some(user_dto(id, username, name, row.owner_avatar, false))
        }
        _ => None,
    };
    if row.agent {
        // Without its row nobody answers for it: it's not another kind of bot then.
        let owner = owner.as_ref().ok_or(AppError::AppDisabled)?;
        let workspace = WorkspaceId::from_uuid(row.workspace_id);
        agents::ensure_may_run(state, owner.id, workspace).await?;
    }
    if !row.heard_lately
        && let Err(e) = note_heard(pool, row.installation_id).await
    {
        tracing::warn!(error = %e, "noting that a bot was heard failed");
    }
    Ok(BotPrincipal {
        token,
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
        owner,
        made: row.made && !row.agent,
        maker: row.developer_id.map(UserId::from_uuid),
        trying: row.trying,
        stopped: row.stopped && row.agent,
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
