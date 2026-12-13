//! Accounts by invite (no open signup). Instance admins create invite codes; a code
//! creates up to `max_uses` accounts before it expires, and can join them to a
//! workspace. Codes are random 256-bit tokens stored only as SHA-256 hashes, like
//! session tokens (ADR-0006).

use anyhow::Context as _;
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{DisplayName, InviteId, NewPassword, UserId, Username, WorkspaceId};
use yapp_protocol::http::{CreateInviteRequest, InviteDto, UserDto};

use crate::auth::{self, SessionMeta, SessionRow};
use crate::error::AppError;

use yapp_protocol::invite::CODE_PREFIX;

pub const DEFAULT_MAX_USES: u32 = 1;
pub const MAX_MAX_USES: u32 = 100;
pub const DEFAULT_HOURS: u32 = 7 * 24;
pub const MAX_HOURS: u32 = 30 * 24;

/// SQL predicate: the invite `i` can still create an account.
macro_rules! usable {
    () => {
        "i.revoked_at IS NULL AND i.expires_at > now() AND i.uses < i.max_uses"
    };
}

/// The columns of an [`InviteRow`]; a macro so queries stay `&'static str` literals.
macro_rules! select_invite {
    () => {
        "SELECT i.id, i.workspace_id, w.name, i.max_uses, i.uses, i.created_at, i.expires_at \
         FROM invites i LEFT JOIN workspaces w ON w.id = i.workspace_id"
    };
}

type InviteRow = (
    Uuid,
    Option<Uuid>,
    Option<String>,
    i32,
    i32,
    OffsetDateTime,
    OffsetDateTime,
);

fn dto(r: InviteRow) -> InviteDto {
    InviteDto {
        id: InviteId::from_uuid(r.0),
        workspace_id: r.1.map(WorkspaceId::from_uuid),
        workspace_name: r.2,
        max_uses: r.3.max(0) as u32,
        uses: r.4.max(0) as u32,
        created_at: r.5,
        expires_at: r.6,
    }
}

/// Create an invite; returns the code (shown once) and its listing.
pub async fn create(
    pool: &PgPool,
    created_by: Option<UserId>,
    req: &CreateInviteRequest,
) -> Result<(String, InviteDto), AppError> {
    let max_uses = req.max_uses.unwrap_or(DEFAULT_MAX_USES);
    if !(1..=MAX_MAX_USES).contains(&max_uses) {
        return Err(AppError::InvalidRequest(format!(
            "max_uses must be 1 to {MAX_MAX_USES}"
        )));
    }
    let hours = req.expires_in_hours.unwrap_or(DEFAULT_HOURS);
    if !(1..=MAX_HOURS).contains(&hours) {
        return Err(AppError::InvalidRequest(format!(
            "expires_in_hours must be 1 to {MAX_HOURS}"
        )));
    }
    if let Some(ws) = req.workspace_id {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM workspaces WHERE id = $1)")
                .bind(ws.as_uuid())
                .fetch_one(pool)
                .await?;
        if !exists {
            return Err(AppError::NotFound);
        }
    }
    let code = auth::random_token(CODE_PREFIX)?;
    let id = InviteId::new();
    sqlx::query(
        "INSERT INTO invites (id, token_hash, workspace_id, created_by, max_uses, expires_at) \
         VALUES ($1, $2, $3, $4, $5, now() + make_interval(hours => $6))",
    )
    .bind(id.as_uuid())
    .bind(auth::token_hash(&code))
    .bind(req.workspace_id.map(|w| w.as_uuid()))
    .bind(created_by.map(|u| u.as_uuid()))
    .bind(max_uses as i32)
    .bind(hours as i32)
    .execute(pool)
    .await?;
    const SQL: &str = concat!(select_invite!(), " WHERE i.id = $1");
    let row: InviteRow = sqlx::query_as(SQL)
        .bind(id.as_uuid())
        .fetch_one(pool)
        .await?;
    Ok((code, dto(row)))
}

/// Invites that can still create accounts, newest first.
pub async fn list_usable(pool: &PgPool) -> Result<Vec<InviteDto>, AppError> {
    const SQL: &str = concat!(
        select_invite!(),
        " WHERE ",
        usable!(),
        " ORDER BY i.created_at DESC"
    );
    let rows: Vec<InviteRow> = sqlx::query_as(SQL).fetch_all(pool).await?;
    Ok(rows.into_iter().map(dto).collect())
}

pub async fn revoke(pool: &PgPool, id: InviteId) -> Result<(), AppError> {
    let done =
        sqlx::query("UPDATE invites SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL")
            .bind(id.as_uuid())
            .execute(pool)
            .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

/// A validated registration.
pub struct Registration<'a> {
    pub invite: &'a str,
    pub username: Username,
    pub display_name: DisplayName,
    pub password: NewPassword,
}

/// Create an account with an invite and sign it in. The invite use, the account, its
/// workspace membership and its session commit together: a taken username leaves the
/// invite unused. Every unusable code gets the same `InvalidInvite`.
pub async fn register(
    pool: &PgPool,
    r: Registration<'_>,
    meta: SessionMeta<'_>,
) -> Result<(String, SessionRow, UserDto), AppError> {
    let hash = auth::token_hash(r.invite);
    // Cheap check first, so a bad code costs no password hashing.
    const USABLE: &str = concat!(
        "SELECT EXISTS (SELECT 1 FROM invites i WHERE i.token_hash = $1 AND ",
        usable!(),
        ")"
    );
    let usable: bool = sqlx::query_scalar(USABLE)
        .bind(&hash)
        .fetch_one(pool)
        .await?;
    if !usable {
        return Err(AppError::InvalidInvite);
    }
    let password = r.password.as_str().to_owned();
    let phc = tokio::task::spawn_blocking(move || auth::hash_password(&password))
        .await
        .context("password hashing task")??;

    let mut tx = pool.begin().await?;
    const CLAIM: &str = concat!(
        "UPDATE invites i SET uses = i.uses + 1 WHERE i.token_hash = $1 AND ",
        usable!(),
        " RETURNING i.workspace_id"
    );
    let Some((workspace,)): Option<(Option<Uuid>,)> = sqlx::query_as(CLAIM)
        .bind(&hash)
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Err(AppError::InvalidInvite);
    };
    let id = UserId::new();
    let inserted = sqlx::query(
        "INSERT INTO users (id, username, display_name, password_hash) VALUES ($1, $2, $3, $4) \
         ON CONFLICT ((lower(username))) DO NOTHING",
    )
    .bind(id.as_uuid())
    .bind(r.username.as_str())
    .bind(r.display_name.as_str())
    .bind(&phc)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        return Err(AppError::UsernameTaken); // rolls back the invite use
    }
    if let Some(ws) = workspace {
        sqlx::query(
            "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member') \
             ON CONFLICT DO NOTHING",
        )
        .bind(ws)
        .bind(id.as_uuid())
        .execute(&mut *tx)
        .await?;
    }
    let (token, session) = auth::insert_session(&mut *tx, id, meta).await?;
    tx.commit().await?;
    let user = UserDto {
        id,
        username: r.username.as_str().to_owned(),
        display_name: r.display_name.as_str().to_owned(),
    };
    Ok((token, session, user))
}

/// Grant or remove instance administration (operator CLI). False if no such user.
pub async fn set_instance_admin(
    pool: &PgPool,
    username: &Username,
    admin: bool,
) -> Result<bool, AppError> {
    let done = sqlx::query("UPDATE users SET instance_admin = $2 WHERE lower(username) = $1")
        .bind(username.as_str())
        .bind(admin)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() == 1)
}

/// The id of the workspace called `name` (operator CLI).
pub async fn workspace_by_name(pool: &PgPool, name: &str) -> Result<Option<WorkspaceId>, AppError> {
    let id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM workspaces WHERE name = $1")
        .bind(name)
        .fetch_optional(pool)
        .await?;
    Ok(id.map(WorkspaceId::from_uuid))
}

/// May `user` administer this instance (invites)?
pub async fn is_instance_admin(pool: &PgPool, user: UserId) -> Result<bool, AppError> {
    let admin: Option<bool> = sqlx::query_scalar("SELECT instance_admin FROM users WHERE id = $1")
        .bind(user.as_uuid())
        .fetch_optional(pool)
        .await?;
    Ok(admin.unwrap_or(false))
}
