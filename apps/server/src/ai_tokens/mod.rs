//! Personal AI tokens and a workspace's AI tools switch (`mcp.v1`, ADR-0020,
//! docs/plans/2026-12-20-connect.md part 3, Connect slice 6).
//!
//! A token lets one person's own AI tool read one workspace through `/v1/mcp` (slice 7),
//! and nowhere else: it lives in its own table, and only [`AiTokenCaller`] reads it.
//! Making one takes the password and the two-step code, under the password-change limit.
//! It's said once and kept only as its SHA-256.
//!
//! It ends, at once and for good, when: its owner revokes it or all of theirs; a
//! workspace manager revokes it; the workspace's switch goes off; its owner changes their
//! password ([`crate::auth::change_password`]), uses a recovery code
//! ([`crate::recovery::recover`]), has two-step sign-in reset by the operator, or asks to
//! delete their account; and when they leave, are removed or are banned
//! ([`crate::workspaces::remove_in`]), in the transaction that does it. Every use also
//! checks all of that again, and that the membership is older than the token, so a
//! revocation missed by some later path still holds.
//!
//! Nothing here logs a token, a password or a code. The audit log names a token by its
//! name and its owner, never more.

pub mod caller;
pub mod http;

use std::time::Duration;

use sqlx::{FromRow, PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{AccessTokenId, DisplayName, Power, UserId, WorkspaceId};
use yapp_protocol::ai_tokens::{
    AiScope, AiTokenCreatedResponse, AiTokenDto, AiTokensResponse, AiToolsResponse,
    CreateAiTokenRequest, EXPIRY_DAYS, MAX_NAME_CHARS, MAX_TOKENS_PER_WORKSPACE, MemberAiTokenDto,
    TOKEN_PREFIX,
};
use yapp_protocol::http::AuditAction;

pub use caller::AiTokenCaller;

use crate::app::AppState;
use crate::auth::{random_token, token_hash};
use crate::error::AppError;
use crate::profiles::user_dto;
use crate::two_factor::{self, SignInCode};
use crate::{account, moderation, workspaces};

/// What making a token or turning a workspace's AI tools on says while the operator
/// hasn't started the server with `--mcp`.
const SWITCHED_OFF: &str = "AI tools are switched off on this server";
/// Ended tokens are deleted this long after they ended.
const KEEP_ENDED_DAYS: i32 = 30;
/// How often ended tokens are looked for.
const PRUNE_EVERY: Duration = Duration::from_secs(60 * 60);

/// The operator's switch (`--mcp`): `Unavailable` without it.
pub(crate) fn switched_on(state: &AppState) -> Result<(), AppError> {
    match state.config.mcp {
        true => Ok(()),
        false => Err(AppError::Unavailable(SWITCHED_OFF)),
    }
}

/// The scopes a token asked for `asked` gets: `channels:read` always, each once, in
/// [`AiScope::ALL`]'s order. Requests can't carry `Unknown` ([`yapp_protocol::strict`]).
fn scopes_for(asked: &[AiScope]) -> Vec<AiScope> {
    AiScope::ALL
        .into_iter()
        .filter(|s| *s == AiScope::ChannelsRead || asked.contains(s))
        .collect()
}

fn stored(scopes: &[AiScope]) -> Vec<&'static str> {
    scopes.iter().map(|s| s.as_str()).collect()
}

/// A token's name: the display-name rule, at most [`MAX_NAME_CHARS`] characters.
fn parse_name(name: &str) -> Result<String, AppError> {
    let name = DisplayName::parse(name).map_err(|e| {
        AppError::InvalidRequest(e.to_string().replace("display name", "a token's name"))
    })?;
    if name.as_str().chars().count() > MAX_NAME_CHARS {
        return Err(AppError::InvalidRequest(format!(
            "a token's name is at most {MAX_NAME_CHARS} characters"
        )));
    }
    Ok(name.as_str().to_owned())
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    workspace_id: Uuid,
    name: String,
    scopes: Vec<String>,
    private_channels: bool,
    created_at: OffsetDateTime,
    expires_at: OffsetDateTime,
    last_used_at: Option<OffsetDateTime>,
}

/// The columns of [`Row`], from `access_tokens t`.
macro_rules! token_columns {
    () => {
        "t.id, t.workspace_id, t.name, t.scopes, t.private_channels, t.created_at, \
         t.expires_at, t.last_used_at"
    };
}

/// Live: not revoked, not expired.
macro_rules! live {
    () => {
        "t.revoked_at IS NULL AND t.expires_at > now()"
    };
}

impl Row {
    fn into_dto(self) -> AiTokenDto {
        AiTokenDto {
            id: AccessTokenId::from_uuid(self.id),
            workspace_id: WorkspaceId::from_uuid(self.workspace_id),
            name: self.name,
            scopes: self
                .scopes
                .iter()
                .map(|s| AiScope::from_stored(s))
                .collect(),
            private_channels: self.private_channels,
            created_at: self.created_at,
            expires_at: self.expires_at,
            last_used_at: self.last_used_at,
        }
    }
}

/// A token request whose own fields check out, before any password is tried: so a
/// mistake in it never counts against the password-change limit.
pub struct NewToken<'a> {
    req: &'a CreateAiTokenRequest,
    name: String,
    scopes: Vec<AiScope>,
}

impl<'a> NewToken<'a> {
    pub fn check(req: &'a CreateAiTokenRequest) -> Result<NewToken<'a>, AppError> {
        let name = parse_name(&req.name)?;
        if !EXPIRY_DAYS.contains(&req.expires_in_days) {
            return Err(AppError::InvalidRequest(
                "a token lasts 7, 30 or 90 days".into(),
            ));
        }
        Ok(NewToken {
            req,
            name,
            scopes: scopes_for(&req.scopes),
        })
    }
}

/// Make the token `new` asks for, for `user`, if the password (and the two-step code,
/// used up) in it are theirs, they're a member of the workspace and its AI tools are on.
/// The caller checked the operator's switch and counted the attempt against the
/// password-change limit.
pub async fn create(
    pool: &PgPool,
    key: &two_factor::Key,
    user: UserId,
    new: NewToken<'_>,
) -> Result<AiTokenCreatedResponse, AppError> {
    let NewToken { req, name, scopes } = new;
    let mut tx = pool.begin().await?;
    // The account row, locked: a password change, a recovery or a deletion request
    // waits for this token and then revokes it, or goes first and the password fails.
    // It also keeps two of this person's requests from both taking the last place.
    let phc: Option<String> = sqlx::query_scalar(
        "SELECT password_hash FROM users WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(user.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let phc = phc.ok_or(AppError::Unauthorized)?;
    if !account::password_matches(&req.password, phc).await? {
        return Err(AppError::WrongPassword);
    }
    let code = SignInCode {
        key,
        code: req.code.as_deref(),
    };
    two_factor::check_sign_in(&mut tx, user, code)
        .await
        .map_err(|e| match e {
            AppError::InvalidTwoFactor { .. } => AppError::InvalidTwoFactor { signing_in: false },
            other => other,
        })?;

    // The membership and the switch, held until this commits: leaving, removal and the
    // switch going off wait, then revoke this token too.
    let member: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM memberships WHERE workspace_id = $1 AND user_id = $2 FOR SHARE",
    )
    .bind(req.workspace_id.as_uuid())
    .bind(user.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    if member.is_none() {
        return Err(AppError::NotFound);
    }
    let enabled: bool =
        sqlx::query_scalar("SELECT ai_tools_enabled FROM workspaces WHERE id = $1 FOR SHARE")
            .bind(req.workspace_id.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    if !enabled {
        return Err(AppError::Forbidden);
    }
    let live: i64 = sqlx::query_scalar(concat!(
        "SELECT count(*) FROM access_tokens t WHERE t.user_id = $1 AND t.workspace_id = $2 AND ",
        live!()
    ))
    .bind(user.as_uuid())
    .bind(req.workspace_id.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if usize::try_from(live).unwrap_or(usize::MAX) >= MAX_TOKENS_PER_WORKSPACE {
        return Err(AppError::Conflict(
            "you have as many AI tokens for this workspace as you may: revoke one first",
        ));
    }

    let id = AccessTokenId::new();
    let secret = random_token(TOKEN_PREFIX)?;
    let row: Row = sqlx::query_as(concat!(
        "INSERT INTO access_tokens AS t (id, user_id, workspace_id, name, scopes, \
         private_channels, token_hash, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, now() + make_interval(days => $8)) RETURNING ",
        token_columns!()
    ))
    .bind(id.as_uuid())
    .bind(user.as_uuid())
    .bind(req.workspace_id.as_uuid())
    .bind(&name)
    .bind(stored(&scopes))
    .bind(req.private_channels)
    .bind(token_hash(&secret))
    .bind(i32::from(req.expires_in_days))
    .fetch_one(&mut *tx)
    .await?;
    moderation::record(
        &mut tx,
        req.workspace_id,
        user,
        AuditAction::AiTokenCreated,
        Some(user),
        &name,
    )
    .await?;
    tx.commit().await?;
    tracing::info!(%user, token = %id, workspace = %req.workspace_id, "AI token made");
    Ok(AiTokenCreatedResponse {
        token: row.into_dto(),
        secret,
    })
}

/// `user`'s live tokens, newest first, and the workspaces they're in whose AI tools are
/// on.
pub async fn mine(pool: &PgPool, user: UserId) -> Result<AiTokensResponse, AppError> {
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT ",
        token_columns!(),
        " FROM access_tokens t WHERE t.user_id = $1 AND ",
        live!(),
        " ORDER BY t.created_at DESC, t.id DESC"
    ))
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    let workspaces: Vec<Uuid> = sqlx::query_scalar(
        "SELECT w.id FROM workspaces w JOIN memberships m ON m.workspace_id = w.id \
         WHERE m.user_id = $1 AND w.ai_tools_enabled ORDER BY lower(w.name), w.id",
    )
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(AiTokensResponse {
        tokens: rows.into_iter().map(Row::into_dto).collect(),
        workspaces: workspaces.into_iter().map(WorkspaceId::from_uuid).collect(),
    })
}

/// Revoke `user`'s live token `id`: `NotFound` for anyone else's, or one that ended.
pub async fn revoke_own(pool: &PgPool, user: UserId, id: AccessTokenId) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    let ended: Option<(Uuid, String)> = sqlx::query_as(concat!(
        "UPDATE access_tokens t SET revoked_at = now() WHERE t.id = $1 AND t.user_id = $2 AND ",
        live!(),
        " RETURNING t.workspace_id, t.name"
    ))
    .bind(id.as_uuid())
    .bind(user.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let (workspace, name) = ended.ok_or(AppError::NotFound)?;
    record_revoked(
        &mut tx,
        WorkspaceId::from_uuid(workspace),
        user,
        user,
        &name,
    )
    .await?;
    tx.commit().await?;
    tracing::info!(%user, token = %id, "AI token revoked by its owner");
    Ok(())
}

/// Revoke every live token of `user`'s, each recorded in its workspace's audit log.
pub async fn revoke_all_own(pool: &PgPool, user: UserId) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    let ended: Vec<(Uuid, String)> = sqlx::query_as(concat!(
        "UPDATE access_tokens t SET revoked_at = now() WHERE t.user_id = $1 AND ",
        live!(),
        " RETURNING t.workspace_id, t.name"
    ))
    .bind(user.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    for (workspace, name) in &ended {
        record_revoked(
            &mut tx,
            WorkspaceId::from_uuid(*workspace),
            user,
            user,
            name,
        )
        .await?;
    }
    tx.commit().await?;
    tracing::info!(%user, revoked = ended.len(), "AI tokens revoked by their owner");
    Ok(())
}

async fn record_revoked(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    actor: UserId,
    owner: UserId,
    name: &str,
) -> Result<(), AppError> {
    moderation::record(
        db,
        workspace,
        actor,
        AuditAction::AiTokenRevoked,
        Some(owner),
        name,
    )
    .await
}

/// Revoke every token of `user`'s, in the caller's transaction: their password changed,
/// a recovery code was used, the operator reset their two-step sign-in, or they asked to
/// delete their account. Not audited: it says nothing a workspace's managers need, and
/// would tell them about the account. Answers how many ended.
pub(crate) async fn revoke_all_of(db: &mut PgConnection, user: UserId) -> Result<u64, AppError> {
    let ended = sqlx::query(
        "UPDATE access_tokens SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(user.as_uuid())
    .execute(&mut *db)
    .await?
    .rows_affected();
    Ok(ended)
}

/// Revoke `user`'s tokens for `workspace`, in the caller's transaction: they're leaving,
/// removed or banned ([`workspaces::remove_in`]).
pub(crate) async fn revoke_in_workspace(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    user: UserId,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE access_tokens SET revoked_at = now() \
         WHERE workspace_id = $1 AND user_id = $2 AND revoked_at IS NULL",
    )
    .bind(workspace.as_uuid())
    .bind(user.as_uuid())
    .execute(&mut *db)
    .await?;
    Ok(())
}

/// `actor` may manage `workspace`'s AI tools: `NotFound` outside it, `Forbidden` without
/// the power (owners and admins have it).
async fn ensure_may_manage(
    db: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<(), AppError> {
    match workspaces::role_of(db, actor, workspace).await? {
        None => Err(AppError::NotFound),
        Some(r) if r.may(Power::ManageSettings) => Ok(()),
        Some(_) => Err(AppError::Forbidden),
    }
}

/// `workspace`'s switch and its members' live tokens, newest first.
async fn tools(db: &mut PgConnection, workspace: WorkspaceId) -> Result<AiToolsResponse, AppError> {
    let enabled: bool = sqlx::query_scalar("SELECT ai_tools_enabled FROM workspaces WHERE id = $1")
        .bind(workspace.as_uuid())
        .fetch_one(&mut *db)
        .await?;
    #[derive(FromRow)]
    struct MemberRow {
        #[sqlx(flatten)]
        token: Row,
        user_id: Uuid,
        username: String,
        display_name: String,
        avatar_id: Option<Uuid>,
    }
    let rows: Vec<MemberRow> = sqlx::query_as(concat!(
        "SELECT ",
        token_columns!(),
        ", u.id AS user_id, u.username, u.display_name, u.avatar_id \
         FROM access_tokens t JOIN users u ON u.id = t.user_id \
         WHERE t.workspace_id = $1 AND ",
        live!(),
        " ORDER BY t.created_at DESC, t.id DESC"
    ))
    .bind(workspace.as_uuid())
    .fetch_all(&mut *db)
    .await?;
    Ok(AiToolsResponse {
        enabled,
        tokens: rows
            .into_iter()
            .map(|r| MemberAiTokenDto {
                // Only people make tokens.
                user: user_dto(r.user_id, r.username, r.display_name, r.avatar_id, false),
                token: r.token.into_dto(),
            })
            .collect(),
    })
}

/// `GET /v1/workspaces/{id}/ai-tools`, for its managers.
pub async fn workspace_tools(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<AiToolsResponse, AppError> {
    let mut conn = pool.acquire().await?;
    ensure_may_manage(&mut conn, actor, workspace).await?;
    tools(&mut conn, workspace).await
}

/// Turn `workspace`'s AI tools on or off as `actor`, who manages them. Off revokes
/// every token for it, for good. A change is audited; asking for what it is already
/// changes nothing. Turning it on needs `--mcp` (checked by the caller).
pub async fn set_enabled(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    enabled: bool,
) -> Result<AiToolsResponse, AppError> {
    let mut tx = pool.begin().await?;
    ensure_may_manage(&mut tx, actor, workspace).await?;
    // Takes the row's lock: a token being made holds it shared, so this waits for it and
    // then revokes it with the rest.
    let changed = sqlx::query(
        "UPDATE workspaces SET ai_tools_enabled = $2 WHERE id = $1 AND ai_tools_enabled <> $2",
    )
    .bind(workspace.as_uuid())
    .bind(enabled)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if changed {
        let mut revoked = 0;
        if !enabled {
            revoked = sqlx::query(
                "UPDATE access_tokens SET revoked_at = now() \
                 WHERE workspace_id = $1 AND revoked_at IS NULL",
            )
            .bind(workspace.as_uuid())
            .execute(&mut *tx)
            .await?
            .rows_affected();
        }
        let action = match enabled {
            true => AuditAction::AiToolsEnabled,
            false => AuditAction::AiToolsDisabled,
        };
        moderation::record(&mut tx, workspace, actor, action, None, "").await?;
        tracing::info!(%workspace, %actor, enabled, revoked, "AI tools switched");
    }
    let now = tools(&mut tx, workspace).await?;
    tx.commit().await?;
    Ok(now)
}

/// Revoke member's token `id` in `workspace` as `actor`, who manages its AI tools.
/// `NotFound` for a token of another workspace, or one that ended.
pub async fn revoke_as_manager(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    id: AccessTokenId,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    ensure_may_manage(&mut tx, actor, workspace).await?;
    let ended: Option<(Uuid, String)> = sqlx::query_as(concat!(
        "UPDATE access_tokens t SET revoked_at = now() \
         WHERE t.id = $1 AND t.workspace_id = $2 AND ",
        live!(),
        " RETURNING t.user_id, t.name"
    ))
    .bind(id.as_uuid())
    .bind(workspace.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let (owner, name) = ended.ok_or(AppError::NotFound)?;
    record_revoked(&mut tx, workspace, actor, UserId::from_uuid(owner), &name).await?;
    tx.commit().await?;
    tracing::info!(%workspace, %actor, token = %id, "AI token revoked by a manager");
    Ok(())
}

/// `user`'s tokens for their export, each with its Recent use (7 days): never a hash.
/// Ended ones too, while they're kept.
pub(crate) async fn for_export(
    pool: &PgPool,
    user: UserId,
) -> Result<Vec<serde_json::Value>, AppError> {
    #[derive(FromRow)]
    struct ExportRow {
        #[sqlx(flatten)]
        token: Row,
        workspace: String,
        revoked_at: Option<OffsetDateTime>,
    }
    let rows: Vec<ExportRow> = sqlx::query_as(concat!(
        "SELECT ",
        token_columns!(),
        ", w.name AS workspace, t.revoked_at FROM access_tokens t \
         JOIN workspaces w ON w.id = t.workspace_id WHERE t.user_id = $1 \
         ORDER BY t.created_at, t.id"
    ))
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    let mut used = crate::mcp::activity::for_export(pool, user).await?;
    rows.into_iter()
        .map(|r| {
            let recent_use = used.remove(&r.token.id).unwrap_or_default();
            let mut v = serde_json::to_value(r.token.into_dto())
                .map_err(|e| AppError::Internal(e.into()))?;
            v["recent_use"] =
                serde_json::to_value(recent_use).map_err(|e| AppError::Internal(e.into()))?;
            v["workspace"] = r.workspace.into();
            v["revoked_at"] = match r.revoked_at {
                Some(t) => t
                    .format(&time::format_description::well_known::Rfc3339)
                    .map_err(|e| AppError::Internal(e.into()))?
                    .into(),
                None => serde_json::Value::Null,
            };
            Ok(v)
        })
        .collect()
}

/// Delete tokens that ended more than 30 days ago. Answers how many went.
pub async fn prune(pool: &PgPool) -> Result<u64, AppError> {
    Ok(sqlx::query(
        // `least` skips a NULL: when it ended, by revoking or expiring.
        "DELETE FROM access_tokens \
         WHERE least(revoked_at, expires_at) < now() - make_interval(days => $1)",
    )
    .bind(KEEP_ENDED_DAYS)
    .execute(pool)
    .await?
    .rows_affected())
}

/// [`prune`] every hour until shutdown, and AI tool calls older than 7 days
/// ([`crate::mcp::activity::prune`]).
pub fn spawn_sweeper(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(PRUNE_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            if let Err(e) = prune(&state.pool).await {
                tracing::warn!(error = %e, "deleting ended AI tokens failed");
            }
            if let Err(e) = crate::mcp::activity::prune(&state.pool).await {
                tracing::warn!(error = %e, "deleting old AI tool calls failed");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_token_reads_channels_and_scopes_come_once_in_order() {
        assert_eq!(scopes_for(&[]), vec![AiScope::ChannelsRead]);
        assert_eq!(
            scopes_for(&[AiScope::MembersRead, AiScope::MembersRead]),
            vec![AiScope::ChannelsRead, AiScope::MembersRead]
        );
        assert_eq!(
            scopes_for(&[AiScope::Unknown]),
            vec![AiScope::ChannelsRead],
            "never stored"
        );
    }

    #[test]
    fn a_tokens_name_is_one_short_line() {
        assert_eq!(parse_name("  Claude  ").unwrap(), "Claude");
        assert!(parse_name(&"a".repeat(40)).is_ok());
        assert!(parse_name(&"a".repeat(41)).is_err());
        assert!(parse_name("").is_err());
        assert!(parse_name("a\nb").is_err());
        assert!(parse_name("a\u{200b}b").is_err());
    }
}
