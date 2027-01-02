//! Incoming webhooks (docs/plans/2026-12-19-webhooks.md): a secret URL that posts into
//! one channel as the webhook's own bot.
//!
//! The bot is a user of kind `bot` with an ordinary `member` row, and a channel
//! membership when the channel is private, so its posts go through [`crate::chat`]
//! under the one read rule in [`crate::authz`], as an app's bot's do. It isn't an app
//! installation: no manifest, scopes, token on the bot API or events.
//!
//! The URL's token is stored only as its SHA-256; the GitHub secret is sealed under the
//! server's key file. Both are said once, when the webhook is made or renewed.

pub mod github;
pub mod http;
pub mod incoming;

use sqlx::{FromRow, PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, DisplayName, Power, UserId, Username, WebhookId, WorkspaceId};
use yapp_protocol::http::AuditAction;
use yapp_protocol::webhooks::{
    CreateWebhookRequest, MAX_WEBHOOKS_PER_WORKSPACE, WebhookCreatedResponse, WebhookDto,
    WebhookSecrets,
};

use crate::account::{self, Ends, Proven};
use crate::auth::{Signed, random_token, token_hash};
use crate::error::AppError;
use crate::profiles::user_dto;
use crate::two_factor::Key;
use crate::two_factor::sealed::Sealed;
use crate::{authz, moderation, standing, workspaces};

/// The start of every URL token, so a leaked one is recognizable.
pub const TOKEN_PREFIX: &str = "yapp_wh_";
/// The start of every GitHub secret.
pub const SECRET_PREFIX: &str = "yapp_whsig_";
/// Tries at a free username (`github-hook`, `github-hook-2`, …) before giving up.
const USERNAME_ATTEMPTS: u32 = 100;

/// What the GitHub secret is sealed for: this webhook, and only as a webhook's.
fn sealed_for(id: WebhookId) -> Vec<u8> {
    [b"webhook:".as_slice(), id.as_uuid().as_bytes()].concat()
}

/// What making or renewing a webhook needs besides the database.
#[derive(Clone, Copy)]
pub struct Sealing<'a> {
    pub key: &'a Key,
    /// The server's public origin, for the URL it says (`--public-origin`).
    pub origin: Option<&'a str>,
}

/// New secrets for `id`: the URL's token and the GitHub secret, said this once, and
/// what the database keeps of them.
struct Fresh {
    secrets: WebhookSecrets,
    token_hash: Vec<u8>,
    sealed: Sealed,
}

impl Fresh {
    fn new(id: WebhookId, sealing: Sealing<'_>) -> Result<Fresh, AppError> {
        let token = random_token(TOKEN_PREFIX)?;
        let github_secret = random_token(SECRET_PREFIX)?;
        let sealed = sealing
            .key
            .seal_for(&sealed_for(id), github_secret.as_bytes())?;
        Ok(Fresh {
            token_hash: token_hash(&token),
            secrets: WebhookSecrets {
                path: format!("/v1/hooks/{id}/{token}"),
                origin: sealing.origin.map(str::to_owned),
                github_secret,
            },
            sealed,
        })
    }
}

/// Make a webhook in `workspace` as `actor`, who manages its webhooks and can read the
/// channel. Answers it and its secrets, which are never said again.
pub(crate) async fn create(
    pool: &PgPool,
    sealing: Sealing<'_>,
    proven: &Proven,
    workspace: WorkspaceId,
    req: &CreateWebhookRequest,
) -> Result<WebhookCreatedResponse, AppError> {
    let actor = proven.user();
    let name =
        DisplayName::parse(&req.name).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    let mut tx = pool.begin().await?;
    // One at a time, so two makers can't both take the last place.
    standing::take_turn(&mut tx, actor, workspace, Power::ManageWebhooks).await?;
    proven.lock(&mut tx, sealing.key).await?;
    let channel: Option<(String, String)> =
        sqlx::query_as("SELECT kind, medium FROM channels WHERE id = $1 AND workspace_id = $2")
            .bind(req.channel_id.as_uuid())
            .bind(workspace.as_uuid())
            .fetch_optional(&mut *tx)
            .await?;
    let Some((kind, medium)) = channel else {
        return Err(AppError::NotFound);
    };
    if !authz::can_read(&mut tx, actor, req.channel_id).await? {
        return Err(AppError::NotFound);
    }
    if medium != "text" {
        return Err(AppError::InvalidRequest(
            "a webhook posts into a text channel".into(),
        ));
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM webhooks WHERE workspace_id = $1")
        .bind(workspace.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_WEBHOOKS_PER_WORKSPACE {
        return Err(AppError::Conflict(
            "this workspace has as many webhooks as it may: delete one first",
        ));
    }

    let bot = create_bot(&mut tx, &name).await?;
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member')")
        .bind(workspace.as_uuid())
        .bind(bot.as_uuid())
        .execute(&mut *tx)
        .await?;
    if kind == "private" {
        sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
            .bind(req.channel_id.as_uuid())
            .bind(bot.as_uuid())
            .execute(&mut *tx)
            .await?;
    }
    let id = WebhookId::new();
    let fresh = Fresh::new(id, sealing)?;
    sqlx::query(
        "INSERT INTO webhooks (id, workspace_id, channel_id, bot_id, token_hash, secret_ct, \
         secret_nonce, created_by, secrets_holder) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8)",
    )
    .bind(id.as_uuid())
    .bind(workspace.as_uuid())
    .bind(req.channel_id.as_uuid())
    .bind(bot.as_uuid())
    .bind(&fresh.token_hash)
    .bind(&fresh.sealed.ciphertext)
    .bind(&fresh.sealed.nonce[..])
    .bind(actor.as_uuid())
    .execute(&mut *tx)
    .await?;
    let row = row(&mut tx, id).await?.ok_or(AppError::NotFound)?;
    row.record(&mut tx, actor, AuditAction::WebhookCreated)
        .await?;
    tx.commit().await?;
    Ok(WebhookCreatedResponse {
        webhook: row.into_dto(),
        secrets: fresh.secrets,
    })
}

/// A new bot user named `name`, with no usable password.
async fn create_bot(db: &mut PgConnection, name: &DisplayName) -> Result<UserId, AppError> {
    let id = UserId::new();
    for attempt in 1..=USERNAME_ATTEMPTS {
        let username = bot_username(name.as_str(), attempt);
        if crate::account::deletion::username_held(&mut *db, username.as_str()).await? {
            continue;
        }
        // `!` is not a password hash, and sign-in refuses bots outright.
        let inserted = sqlx::query(
            "INSERT INTO users (id, username, display_name, password_hash, kind) \
             VALUES ($1, $2, $3, '!', 'bot') ON CONFLICT ((lower(username))) DO NOTHING",
        )
        .bind(id.as_uuid())
        .bind(username.as_str())
        .bind(name.as_str())
        .execute(&mut *db)
        .await?;
        if inserted.rows_affected() == 1 {
            return Ok(id);
        }
    }
    Err(AppError::Internal(anyhow::anyhow!(
        "no free username for a webhook's bot"
    )))
}

/// `github-hook`, `github-hook-2`, …: the name's letters and digits, lowercased, or
/// `webhook` when it has none.
fn bot_username(name: &str, attempt: u32) -> Username {
    let suffix = match attempt {
        0 | 1 => "-hook".to_owned(),
        n => format!("-hook-{n}"),
    };
    let mut stem = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            stem.push(c.to_ascii_lowercase());
        } else if !stem.is_empty() && !stem.ends_with('-') {
            stem.push('-');
        }
    }
    let stem = stem.trim_end_matches('-');
    let stem = if stem.is_empty() { "webhook" } else { stem };
    let stem: String = stem.chars().take(32 - suffix.len()).collect();
    let name = format!("{}{suffix}", stem.trim_end_matches('-'));
    #[allow(clippy::expect_used)] // ASCII letters, digits and dashes, cut to fit
    Username::parse(&name).expect("a webhook's username always fits the username rules")
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    workspace_id: Uuid,
    channel_id: Uuid,
    channel_name: String,
    bot_id: Uuid,
    bot_username: String,
    bot_name: String,
    bot_avatar: Option<Uuid>,
    creator_id: Option<Uuid>,
    creator_username: Option<String>,
    creator_name: Option<String>,
    creator_avatar: Option<Uuid>,
    creator_bot: Option<bool>,
    created_at: OffsetDateTime,
    last_used_at: Option<OffsetDateTime>,
    needs_address: bool,
}

/// The query for [`Row`]s, ending in `$where`.
macro_rules! select_rows {
    ($where:expr) => {
        concat!(
            "SELECT w.id, w.workspace_id, w.channel_id, c.name AS channel_name, ",
            "b.id AS bot_id, b.username AS bot_username, b.display_name AS bot_name, ",
            "b.avatar_id AS bot_avatar, u.id AS creator_id, u.username AS creator_username, ",
            "u.display_name AS creator_name, u.avatar_id AS creator_avatar, ",
            "u.kind = 'bot' AS creator_bot, w.created_at, w.last_used_at, ",
            "w.token_hash IS NULL AS needs_address ",
            "FROM webhooks w JOIN channels c ON c.id = w.channel_id ",
            "JOIN users b ON b.id = w.bot_id LEFT JOIN users u ON u.id = w.created_by ",
            $where
        )
    };
}

impl Row {
    /// Record what `actor` did to it, as "GitHub in #general": in the channel, whose name
    /// not everyone who reads the log may know.
    async fn record(
        &self,
        db: &mut PgConnection,
        actor: UserId,
        action: AuditAction,
    ) -> Result<(), AppError> {
        moderation::record_in_channel(
            db,
            WorkspaceId::from_uuid(self.workspace_id),
            actor,
            action,
            Some(UserId::from_uuid(self.bot_id)),
            &format!("{} in #{}", self.bot_name, self.channel_name),
            ChannelId::from_uuid(self.channel_id),
        )
        .await
    }

    fn into_dto(self) -> WebhookDto {
        let created_by = match (self.creator_id, self.creator_username, self.creator_name) {
            (Some(id), Some(username), Some(name)) => Some(user_dto(
                id,
                username,
                name,
                self.creator_avatar,
                self.creator_bot.unwrap_or(false),
            )),
            _ => None,
        };
        WebhookDto {
            id: WebhookId::from_uuid(self.id),
            workspace_id: WorkspaceId::from_uuid(self.workspace_id),
            channel_id: ChannelId::from_uuid(self.channel_id),
            name: self.bot_name.clone(),
            bot: user_dto(
                self.bot_id,
                self.bot_username,
                self.bot_name,
                self.bot_avatar,
                true,
            ),
            created_by,
            created_at: self.created_at,
            last_used_at: self.last_used_at,
            needs_address: self.needs_address,
        }
    }
}

async fn row(db: &mut PgConnection, id: WebhookId) -> Result<Option<Row>, AppError> {
    Ok(sqlx::query_as(select_rows!("WHERE w.id = $1"))
        .bind(id.as_uuid())
        .fetch_optional(db)
        .await?)
}

/// `workspace`'s webhooks in channels `actor` can read, oldest first, for `actor`, who
/// manages them. One in a private channel they aren't in isn't theirs to see (T72).
pub async fn list(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<Vec<WebhookDto>, AppError> {
    let mut conn = pool.acquire().await?;
    standing::ensure_may_view(&mut conn, actor, workspace, Power::ManageWebhooks).await?;
    let rows: Vec<Row> = sqlx::query_as(select_rows!(concat!(
        "WHERE w.workspace_id = $1 AND ",
        authz::readable_predicate!("$2"),
        " ORDER BY w.created_at, w.id"
    )))
    .bind(workspace.as_uuid())
    .bind(actor.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(Row::into_dto).collect())
}

/// Whether `bot` is a webhook's that posts into `channel`.
pub(crate) async fn posts_into(
    db: &mut PgConnection,
    bot: UserId,
    channel: ChannelId,
) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM webhooks WHERE bot_id = $1 AND channel_id = $2)",
    )
    .bind(bot.as_uuid())
    .bind(channel.as_uuid())
    .fetch_one(db)
    .await?)
}

/// Lock webhook `id` for a change by `who`, who must be signed in, manage its workspace's webhooks
/// and read its channel: renewing hands out a URL that posts there (T72). Its workspace
/// first ([`standing::take_turn`]), then `actor`, with what they showed
/// for a new address, then the webhook.
async fn managed(
    db: &mut PgConnection,
    who: Signed,
    id: WebhookId,
    proven: Option<(&Proven, &Key)>,
) -> Result<Row, AppError> {
    let actor = who.user;
    let workspace: Option<Uuid> =
        sqlx::query_scalar("SELECT workspace_id FROM webhooks WHERE id = $1")
            .bind(id.as_uuid())
            .fetch_optional(&mut *db)
            .await?;
    let workspace = WorkspaceId::from_uuid(workspace.ok_or(AppError::NotFound)?);
    standing::take_turn(db, actor, workspace, Power::ManageWebhooks).await?;
    match proven {
        Some((proven, key)) => proven.lock(db, key).await?,
        None => account::hold_signed_in(db, who).await?,
    }
    sqlx::query("SELECT 1 FROM webhooks WHERE id = $1 FOR UPDATE")
        .bind(id.as_uuid())
        .execute(&mut *db)
        .await?;
    let row = row(db, id).await?.ok_or(AppError::NotFound)?;
    if !authz::can_read(db, actor, ChannelId::from_uuid(row.channel_id)).await? {
        return Err(AppError::NotFound);
    }
    Ok(row)
}

/// Give webhook `id` a new URL and GitHub secret; the old ones stop at once.
pub(crate) async fn regenerate(
    pool: &PgPool,
    sealing: Sealing<'_>,
    proven: &Proven,
    id: WebhookId,
) -> Result<WebhookCreatedResponse, AppError> {
    let actor = proven.user();
    let mut tx = pool.begin().await?;
    let mut row = managed(&mut tx, proven.who(), id, Some((proven, sealing.key))).await?;
    let fresh = Fresh::new(id, sealing)?;
    sqlx::query(
        "UPDATE webhooks SET token_hash = $2, secret_ct = $3, secret_nonce = $4, \
         secrets_holder = $5, address_at = now() WHERE id = $1",
    )
    .bind(id.as_uuid())
    .bind(&fresh.token_hash)
    .bind(&fresh.sealed.ciphertext)
    .bind(&fresh.sealed.nonce[..])
    .bind(actor.as_uuid())
    .execute(&mut *tx)
    .await?;
    row.needs_address = false;
    row.record(&mut tx, actor, AuditAction::WebhookRegenerated)
        .await?;
    tx.commit().await?;
    Ok(WebhookCreatedResponse {
        webhook: row.into_dto(),
        secrets: fresh.secrets,
    })
}

/// End the address of every webhook that `person` has it of, or of those `which` says. The webhooks
/// stay, silent until they get a new one, and the audit log says so. The caller has `person`'s row
/// locked, which renewing one waits for. Answers how many.
pub(crate) async fn end_addresses_of(
    tx: &mut PgConnection,
    person: UserId,
    which: Ends<WebhookId>,
) -> Result<u64, AppError> {
    let ended: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE webhooks SET token_hash = NULL \
         WHERE secrets_holder = $1 AND token_hash IS NOT NULL AND ($2::uuid IS NULL OR id = $2) \
             AND ($3::uuid IS NULL OR workspace_id = $3) \
         RETURNING id",
    )
    .bind(person.as_uuid())
    .bind(which.only().map(|id| id.as_uuid()))
    .bind(which.workspace().map(|w| w.as_uuid()))
    .fetch_all(&mut *tx)
    .await?;
    for id in &ended {
        if let Some(row) = row(&mut *tx, WebhookId::from_uuid(*id)).await? {
            row.record(&mut *tx, which.by(person), AuditAction::WebhookEnded)
                .await?;
        }
    }
    Ok(ended.len() as u64)
}

/// Delete webhook `id`: its URL stops, its bot leaves the workspace and its channels.
/// The bot's user stays, so its messages keep an author. Answers the bot.
pub async fn delete(pool: &PgPool, who: Signed, id: WebhookId) -> Result<UserId, AppError> {
    let actor = who.user;
    let mut tx = pool.begin().await?;
    let row = managed(&mut tx, who, id, None).await?;
    let (workspace, bot) = (
        WorkspaceId::from_uuid(row.workspace_id),
        UserId::from_uuid(row.bot_id),
    );
    sqlx::query("DELETE FROM webhooks WHERE id = $1")
        .bind(id.as_uuid())
        .execute(&mut *tx)
        .await?;
    workspaces::remove_in(&mut tx, actor, workspace, bot).await?;
    row.record(&mut tx, actor, AuditAction::WebhookDeleted)
        .await?;
    tx.commit().await?;
    Ok(bot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_webhooks_username_comes_from_its_name() {
        assert_eq!(bot_username("GitHub", 1).as_str(), "github-hook");
        assert_eq!(
            bot_username("Deploys to prod!", 2).as_str(),
            "deploys-to-prod-hook-2"
        );
        assert_eq!(bot_username("Ünïcode ✨", 1).as_str(), "n-code-hook");
        assert_eq!(bot_username("✨✨", 1).as_str(), "webhook-hook");
        let long = bot_username(&"a".repeat(64), 100);
        assert!(long.as_str().len() <= 32 && long.as_str().ends_with("-hook-100"));
    }
}
