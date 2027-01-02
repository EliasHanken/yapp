//! Installations: an app in a workspace, approved by its owner or an admin, with a bot
//! user and the bot's token. Every step is in the workspace's audit log.
//!
//! Only owners and admins manage installations: to members they are `Forbidden`, and to
//! anyone outside the workspace they don't exist (`NotFound`).
//!
//! A bot's token reads what the bot reads, the private channels people let it into
//! included, and an admin may not be in those. So whatever would have a token read there
//! by an admin's doing (a new token, an upgrade that starts reading messages, enabling a
//! bot that reads them) is for one who reads them too ([`ensure_reads_as`]). Stopping a
//! bot is open to every admin. What whoever holds the token is kept out of, the bot
//! doesn't read either ([`crate::channel_bans`]).

use sqlx::{FromRow, PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_app_manifest::{Manifest, Scope};
use yapp_domain::{AppId, GameId, GameLabel, InstallationId, Power, UserId, WorkspaceId};
use yapp_protocol::apps::{
    AppActionDto, AppGameDto, Approval, DeliveryDto, DeveloperInstallationDto, InstallAppRequest,
    InstallationDto, PendingUpgradeDto,
};
use yapp_protocol::http::AuditAction;

use crate::account::{self, Proven};
use crate::apps::asks::ends::{self, Whose};
use crate::apps::live::{app_live, installation_live};
use crate::apps::outbox;
use crate::apps::panels::{self, Placed};
use crate::apps::registry::{self, manifest_value, may_see, needs_newer_server, shown, stored};
use crate::apps::rules::{self, Upgrade};
use crate::auth::{Signed, random_token, token_hash};
use crate::authz;
use crate::error::AppError;
use crate::moderation;
use crate::profiles::user_dto;
use crate::standing;
use crate::two_factor::Key;
use crate::workspaces;

/// Installations with their app, approved version, latest version and bot, filtered by
/// `$where`. A macro so each query stays a `&'static str` literal.
macro_rules! installations_where {
    ($where:literal) => {
        concat!(
            "SELECT i.id, i.app_id, i.workspace_id, i.enabled, i.created_at, ",
            "a.killed_at IS NOT NULL AS killed, a.paused_at IS NOT NULL AS paused, a.official, ",
            "v.version, v.manifest, v.scopes, ",
            "l.version AS latest_version, l.scopes AS latest_scopes, ",
            "CASE WHEN l.id <> v.id THEN l.manifest END AS latest_manifest, ",
            "u.id AS bot_id, u.username AS bot_username, u.display_name AS bot_display_name, ",
            "u.avatar_id AS bot_avatar, i.trying, i.last_delivery_at, i.last_delivery_error, ",
            "CASE WHEN a.made THEN a.developer_id END AS made_by, ",
            "NOT a.official AND NOT EXISTS (SELECT 1 FROM bot_tokens t ",
            "WHERE t.installation_id = i.id) AS needs_token, a.webhook_url, ",
            "ARRAY(SELECT g.name FROM games g WHERE a.made AND NOT a.agent AND g.app_id = a.id ",
            "ORDER BY g.id) AS games, ",
            "ARRAY(SELECT g.id FROM games g WHERE a.made AND NOT a.agent AND g.app_id = a.id ",
            "ORDER BY g.id) AS game_ids ",
            "FROM app_installations i JOIN apps a ON a.id = i.app_id ",
            "JOIN app_versions v ON v.id = i.version_id JOIN users u ON u.id = i.bot_id ",
            "CROSS JOIN LATERAL (SELECT lv.id, lv.version, lv.scopes, lv.manifest FROM app_versions lv ",
            "WHERE lv.app_id = i.app_id ORDER BY lv.ordinal DESC LIMIT 1) l WHERE ",
            $where
        )
    };
}

/// Prefix of every bot token, so a leaked one is recognizable (sessions use `yapp_s_`).
pub const BOT_TOKEN_PREFIX: &str = "yapp_b_";
/// Tries at a free bot username ([`rules::bot_usernames`]) before giving up.
const USERNAME_ATTEMPTS: usize = 20;

/// Is `user` a bot?
pub async fn is_bot(db: &mut PgConnection, user: UserId) -> Result<bool, AppError> {
    let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM users WHERE id = $1")
        .bind(user.as_uuid())
        .fetch_optional(db)
        .await?;
    Ok(kind.as_deref() == Some("bot"))
}

/// An app's version, as stored.
#[derive(FromRow)]
pub(super) struct VersionRow {
    pub id: Uuid,
    pub ordinal: i32,
    pub version: String,
    pub manifest: String,
}

/// The latest version of `app`.
pub(super) async fn latest_version(
    db: &mut PgConnection,
    app: AppId,
) -> Result<VersionRow, AppError> {
    Ok(sqlx::query_as(
        "SELECT id, ordinal, version, manifest FROM app_versions WHERE app_id = $1 \
         ORDER BY ordinal DESC LIMIT 1",
    )
    .bind(app.as_uuid())
    .fetch_one(db)
    .await?)
}

/// Install `request`'s app into `workspace` as `actor`, an owner or admin, approving
/// exactly the version and scopes they were shown. The app must be one `actor` may see
/// (its developer, an instance admin, or anyone managing a workspace once it's shared):
/// knowing its id isn't enough, since ids show in every installation list. Returns the
/// installation and its bot's token, which is never shown again; for an official app the
/// token is empty, since only the bots' process gets one ([`super::official`]).
///
/// Only for a token does `actor` have to be `proven`.
pub(crate) async fn install(
    pool: &PgPool,
    key: &Key,
    (who, proven): (Signed, Option<&Proven>),
    workspace: WorkspaceId,
    request: &InstallAppRequest,
) -> Result<(InstallationDto, String), AppError> {
    let mut tx = pool.begin().await?;
    // The person before the app and its installations.
    match proven {
        Some(proven) => proven.lock(&mut tx, key).await?,
        None => account::hold_signed_in(&mut tx, who).await?,
    }
    let actor = who.user;
    standing::ensure_may(&mut tx, actor, workspace, Power::ManageApps).await?;
    // Shared with other installs, exclusive with uploads, the kill switch and pausing:
    // the version approved below stays the latest until this commits.
    let app: Option<(bool, bool, bool, bool)> = sqlx::query_as(concat!(
        "SELECT ",
        app_live!(),
        ", a.killed_at IS NOT NULL, a.official, a.agent FROM apps a WHERE a.id = $1 AND ",
        may_see!(),
        " FOR SHARE OF a"
    ))
    .bind(request.app_id.as_uuid())
    .bind(actor.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let (live, killed, official, agent) = app.ok_or(AppError::NotFound)?;
    if agent {
        return Err(AppError::Conflict(
            "an agent is in one community: make another one for this one",
        ));
    }
    if !official {
        Proven::needed(proven)?;
    }
    match (live, killed) {
        (true, _) => {}
        (false, true) => return Err(AppError::AppKilled),
        (false, false) => return Err(AppError::AppPaused),
    }
    let latest = latest_version(&mut tx, request.app_id).await?;
    let manifest = stored(&latest.manifest)?;
    rules::check_approval(&request.approval, &latest.version, &manifest)?;

    let (id, bot) = place(
        &mut tx,
        actor,
        workspace,
        request.app_id,
        &latest,
        &manifest,
        Arrival::for_all(AuditAction::AppInstalled),
    )
    .await?;
    let token = if official {
        sqlx::query("INSERT INTO official_bots (bot_id, workspace_id) VALUES ($1, $2)")
            .bind(bot.as_uuid())
            .bind(workspace.as_uuid())
            .execute(&mut *tx)
            .await?;
        String::new()
    } else {
        hold_token(&mut tx, id, actor).await?;
        set_token(&mut tx, id, Some(actor)).await?
    };
    tx.commit().await?;
    Ok((installation_dto(pool, id).await?, token))
}

/// How an app comes into a workspace.
#[derive(Debug, Clone, Copy)]
pub(super) struct Arrival {
    /// What the audit log calls that.
    pub installed: AuditAction,
    /// Only its maker has it at first ([`super::making::bots`]).
    pub trying: bool,
}

impl Arrival {
    /// Everyone has it at once.
    pub(super) fn for_all(installed: AuditAction) -> Arrival {
        Arrival {
            installed,
            trying: false,
        }
    }
}

/// Put `app` in `workspace` as `actor`, on its `latest` version, with a bot of its own that
/// has no token yet. Who may, and what they
/// approved, the caller checked.
pub(super) async fn place(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    app: AppId,
    latest: &VersionRow,
    manifest: &Manifest,
    Arrival { installed, trying }: Arrival,
) -> Result<(InstallationId, UserId), AppError> {
    let bot = create_bot(tx, manifest).await?;
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member')")
        .bind(workspace.as_uuid())
        .bind(bot.as_uuid())
        .execute(&mut *tx)
        .await?;
    let id = InstallationId::new();
    let inserted = sqlx::query(
        "INSERT INTO app_installations \
           (id, app_id, workspace_id, bot_id, version_id, installed_by, trying) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (app_id, workspace_id) DO NOTHING",
    )
    .bind(id.as_uuid())
    .bind(app.as_uuid())
    .bind(workspace.as_uuid())
    .bind(bot.as_uuid())
    .bind(latest.id)
    .bind(actor.as_uuid())
    .bind(trying)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        // Dropping the transaction takes back the bot made above.
        return Err(AppError::AppInstalled(
            "this app is already installed in this workspace",
        ));
    }
    if !trying {
        // Other bots hear of one that's being tried once everyone may use it.
        outbox::member_joined(tx, workspace, bot).await?;
    }
    outbox::app_installed(
        tx,
        id,
        &latest.version,
        rules::scope_names(manifest.scopes()),
    )
    .await?;
    let detail = rules::version_detail(manifest.name(), &latest.version, manifest.scopes());
    moderation::record(tx, workspace, actor, installed, Some(bot), &detail).await?;
    Ok((id, bot))
}

/// A new bot user for `manifest`'s app: named after it, with no usable password.
async fn create_bot(db: &mut PgConnection, manifest: &Manifest) -> Result<UserId, AppError> {
    let id = UserId::new();
    let usernames = rules::bot_usernames(manifest.id().last_segment());
    for username in usernames.take(USERNAME_ATTEMPTS) {
        if crate::account::deletion::username_held(&mut *db, username.as_str()).await? {
            continue;
        }
        // `!` is not a password hash, so nothing verifies against it; sign-in also
        // refuses bots outright.
        let inserted = sqlx::query(
            "INSERT INTO users (id, username, display_name, password_hash, kind) \
             VALUES ($1, $2, $3, '!', 'bot') ON CONFLICT ((lower(username))) DO NOTHING",
        )
        .bind(id.as_uuid())
        .bind(username.as_str())
        .bind(manifest.name())
        .execute(&mut *db)
        .await?;
        if inserted.rows_affected() == 1 {
            return Ok(id);
        }
    }
    Err(AppError::Internal(anyhow::anyhow!(
        "no free username for a bot of {}",
        manifest.id()
    )))
}

/// Give `installation`'s bot a new token, replacing any it had. `by` made it, and it ends with
/// what they made ([`super::tokens`]); nobody did if it's an official app's. Returns the token.
pub(crate) async fn set_token(
    db: &mut PgConnection,
    installation: InstallationId,
    by: Option<UserId>,
) -> Result<String, AppError> {
    let token = random_token(BOT_TOKEN_PREFIX)?;
    sqlx::query(
        "INSERT INTO bot_tokens (installation_id, token_hash, made_by) VALUES ($1, $2, $3) \
         ON CONFLICT (installation_id) DO UPDATE \
         SET token_hash = $2, made_by = $3, created_at = now()",
    )
    .bind(installation.as_uuid())
    .bind(token_hash(&token))
    .bind(by.map(|by| by.as_uuid()))
    .execute(db)
    .await?;
    Ok(token)
}

/// A new version of `app` was uploaded: move each installation not on it yet to it if it asks for
/// nothing that installation hasn't approved ([`rules::upgrade`]), or record that it waits for approval.
pub(crate) async fn offer_version(
    db: &mut PgConnection,
    app: AppId,
    version: Uuid,
    manifest: &Manifest,
) -> Result<(), AppError> {
    let installed: Vec<(Uuid, Uuid, Uuid, Vec<String>, String)> = sqlx::query_as(
        "SELECT i.id, i.workspace_id, i.bot_id, v.scopes, v.manifest FROM app_installations i \
         JOIN app_versions v ON v.id = i.version_id \
         WHERE i.app_id = $1 AND i.version_id <> $2 FOR UPDATE OF i",
    )
    .bind(app.as_uuid())
    .bind(version)
    .fetch_all(&mut *db)
    .await?;
    let detail = rules::version_detail(
        manifest.name(),
        &manifest.version().to_string(),
        manifest.scopes(),
    );
    for (installation, workspace, bot, scopes, approved) in installed {
        let (workspace, bot) = (WorkspaceId::from_uuid(workspace), UserId::from_uuid(bot));
        let approved = shown(&approved);
        let actions = approved
            .as_ref()
            .map_or(&[][..], |approved| approved.actions());
        let action = match rules::upgrade(&rules::scopes_from(&scopes), actions, manifest) {
            Upgrade::Automatic => {
                move_to(
                    db,
                    InstallationId::from_uuid(installation),
                    bot,
                    version,
                    manifest,
                )
                .await?;
                AuditAction::AppUpgraded
            }
            Upgrade::NeedsApproval => AuditAction::AppUpgradeRequested,
        };
        moderation::record_without_actor(db, workspace, action, Some(bot), &detail).await?;
    }
    Ok(())
}

/// Run `installation` on `version`; its bot takes the version's name. An ask that this version
/// couldn't make is over, as are all if the bot was called something else.
async fn move_to(
    db: &mut PgConnection,
    installation: InstallationId,
    bot: UserId,
    version: Uuid,
    manifest: &Manifest,
) -> Result<(), AppError> {
    sqlx::query("UPDATE app_installations SET version_id = $2 WHERE id = $1")
        .bind(installation.as_uuid())
        .bind(version)
        .execute(&mut *db)
        .await?;
    let renamed = sqlx::query(
        "UPDATE users SET display_name = $2 WHERE id = $1 AND display_name IS DISTINCT FROM $2",
    )
    .bind(bot.as_uuid())
    .bind(manifest.name())
    .execute(&mut *db)
    .await?;
    let may_ask = renamed.rows_affected() == 0
        && [Scope::Asks, Scope::MessagesWrite]
            .iter()
            .all(|scope| manifest.scopes().contains(scope));
    let kept: Vec<(String, String)> = (manifest.actions().iter())
        .filter(|_| may_ask)
        .map(|action| (action.id.clone(), action.title.clone()))
        .collect();
    ends::stop_all_but(db, Whose::Installation(installation), &kept).await
}

/// What a manager's change needs to know about an installation.
#[derive(FromRow)]
pub(super) struct Managed {
    pub workspace_id: Uuid,
    pub bot_id: Uuid,
    pub version_id: Uuid,
    pub manifest: String,
    /// The scopes approved for the version it runs on.
    scopes: Vec<String>,
    bot_name: String,
    /// Its app is one of YAPP's own.
    official: bool,
    /// It's somebody's agent ([`super::agents`]).
    agent: bool,
    /// Only who made it has it so far ([`super::making::bots`]).
    pub trying: bool,
    developer_id: Option<Uuid>,
    /// It runs: neither it nor its app is switched off.
    pub live: bool,
}

impl Managed {
    /// Whether the bot may read messages where it is.
    fn reads_messages(&self) -> bool {
        rules::scopes_from(&self.scopes).contains(&Scope::MessagesRead)
    }

    /// The app's name for the audit log: from its manifest, or its bot's name if this
    /// server can't read that at all (a newer server's), so admins can always switch it
    /// off and remove it.
    pub(super) fn audit_name(&self) -> String {
        audit_name(&self.manifest, &self.bot_name)
    }
}

fn audit_name(manifest: &str, bot_name: &str) -> String {
    match shown(manifest) {
        Ok(manifest) => manifest.name().to_owned(),
        Err(e) => {
            tracing::warn!(error = %e, "an app named by its bot in the audit log");
            bot_name.to_owned()
        }
    }
}

/// Each of `installations` with its workspace, its bot and its app's name for the audit log.
pub(super) async fn names_of(
    db: &mut PgConnection,
    installations: &[Uuid],
) -> Result<Vec<(Uuid, Uuid, Uuid, String)>, AppError> {
    let found: Vec<(Uuid, Uuid, Uuid, String, String)> = sqlx::query_as(
        "SELECT i.id, i.workspace_id, i.bot_id, v.manifest, u.display_name \
         FROM app_installations i JOIN app_versions v ON v.id = i.version_id \
         JOIN users u ON u.id = i.bot_id WHERE i.id = ANY($1) ORDER BY i.id",
    )
    .bind(installations)
    .fetch_all(db)
    .await?;
    Ok(found
        .into_iter()
        .map(|(id, workspace, bot, manifest, bot_name)| {
            (id, workspace, bot, audit_name(&manifest, &bot_name))
        })
        .collect())
}

/// Lock `installation` for a change by `actor`, who must manage its workspace.
pub(super) async fn managed(
    db: &mut PgConnection,
    actor: UserId,
    installation: InstallationId,
) -> Result<Managed, AppError> {
    let row = locked(&mut *db, installation).await?;
    let workspace = WorkspaceId::from_uuid(row.workspace_id);
    standing::ensure_may(db, actor, workspace, Power::ManageApps).await?;
    Ok(row)
}

/// Lock `installation`, whoever asks.
async fn locked(db: &mut PgConnection, installation: InstallationId) -> Result<Managed, AppError> {
    // By itself: whoever waits for the row while it moves to another version would find none, as
    // the one query would still look for it on the version before.
    sqlx::query("SELECT 1 FROM app_installations WHERE id = $1 FOR UPDATE")
        .bind(installation.as_uuid())
        .execute(&mut *db)
        .await?;
    let row: Option<Managed> = sqlx::query_as(concat!(
        "SELECT i.workspace_id, i.bot_id, i.version_id, v.manifest, v.scopes, \
                u.display_name AS bot_name, a.official, a.agent, i.trying, a.developer_id, ",
        installation_live!(),
        " AS live \
         FROM app_installations i JOIN app_versions v ON v.id = i.version_id \
         JOIN users u ON u.id = i.bot_id JOIN apps a ON a.id = i.app_id \
         WHERE i.id = $1",
    ))
    .bind(installation.as_uuid())
    .fetch_optional(db)
    .await?;
    row.ok_or(AppError::NotFound)
}

/// `actor` reads every channel `bot` does in `workspace`, or is told who can do this
/// instead. It says that a channel they can't read exists, never which.
async fn ensure_reads_as(
    db: &mut PgConnection,
    actor: UserId,
    bot: UserId,
    workspace: WorkspaceId,
) -> Result<(), AppError> {
    if authz::reads_all_that(db, actor, bot, workspace).await? {
        return Ok(());
    }
    Err(AppError::Conflict(
        "this app's bot reads a channel you can't: ask an admin who can to do this, or \
         uninstall the app and install it again",
    ))
}

/// Approve the version `installation`'s app has waiting, exactly as `approval` names it.
pub async fn approve_upgrade(
    pool: &PgPool,
    actor: UserId,
    installation: InstallationId,
    approval: &Approval,
) -> Result<InstallationDto, AppError> {
    let mut tx = pool.begin().await?;
    // The app row first, shared, then the installation: the order an upload takes them
    // in (app, then its installations), so the two never wait on each other in a
    // deadlock. Holding the app also keeps an upload from landing mid-approval.
    let app: Option<Uuid> =
        sqlx::query_scalar("SELECT app_id FROM app_installations WHERE id = $1")
            .bind(installation.as_uuid())
            .fetch_optional(&mut *tx)
            .await?;
    let app = AppId::from_uuid(app.ok_or(AppError::NotFound)?);
    sqlx::query("SELECT 1 FROM apps WHERE id = $1 FOR SHARE")
        .bind(app.as_uuid())
        .execute(&mut *tx)
        .await?;
    // An installation never changes app, so `app` still holds once it's locked.
    let row = managed(&mut tx, actor, installation).await?;
    let latest = latest_version(&mut tx, app).await?;
    if latest.id == row.version_id {
        return Err(AppError::InvalidRequest(
            "no version of this app is waiting for approval".into(),
        ));
    }
    let manifest = stored(&latest.manifest)?;
    rules::check_approval(approval, &latest.version, &manifest)?;
    let bot = UserId::from_uuid(row.bot_id);
    let workspace = WorkspaceId::from_uuid(row.workspace_id);
    if manifest.scopes().contains(&Scope::MessagesRead) && !row.reads_messages() {
        ensure_reads_as(&mut tx, actor, bot, workspace).await?;
    }
    move_approved(&mut tx, actor, installation, &row, latest.id, &manifest).await?;
    tx.commit().await?;
    installation_dto(pool, installation).await
}

/// Run `installation`, which is `row`, on a version that `actor` approved.
pub(super) async fn move_approved(
    tx: &mut PgConnection,
    actor: UserId,
    installation: InstallationId,
    row: &Managed,
    version: Uuid,
    manifest: &Manifest,
) -> Result<(), AppError> {
    let bot = UserId::from_uuid(row.bot_id);
    move_to(tx, installation, bot, version, manifest).await?;
    let version = manifest.version().to_string();
    let detail = rules::version_detail(manifest.name(), &version, manifest.scopes());
    moderation::record(
        tx,
        WorkspaceId::from_uuid(row.workspace_id),
        actor,
        AuditAction::AppUpgradeApproved,
        Some(bot),
        &detail,
    )
    .await
}

/// Disable or enable `installation`. A disabled bot's token is refused and it gets no
/// events; enabling resumes from then on.
pub async fn set_enabled(
    pool: &PgPool,
    actor: UserId,
    installation: InstallationId,
    enabled: bool,
) -> Result<(InstallationDto, bool), AppError> {
    let mut tx = pool.begin().await?;
    let row = managed(&mut tx, actor, installation).await?;
    let changed =
        sqlx::query("UPDATE app_installations SET enabled = $2 WHERE id = $1 AND enabled <> $2")
            .bind(installation.as_uuid())
            .bind(enabled)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            > 0;
    if changed {
        let action = if enabled {
            AuditAction::AppEnabled
        } else {
            AuditAction::AppDisabled
        };
        let name = row.audit_name();
        let workspace = WorkspaceId::from_uuid(row.workspace_id);
        let bot = UserId::from_uuid(row.bot_id);
        if enabled && row.reads_messages() {
            ensure_reads_as(&mut tx, actor, bot, workspace).await?;
        }
        if !enabled {
            panels::jobs::stop_all(&mut tx, installation).await?;
            ends::stop(&mut tx, Whose::Installation(installation)).await?;
        }
        moderation::record(&mut tx, workspace, actor, action, Some(bot), &name).await?;
    }
    tx.commit().await?;
    Ok((installation_dto(pool, installation).await?, changed))
}

/// Replace `installation`'s bot token. The old one stops working at once. Returns the
/// workspace too if the token has another holder now: the bot may be in other channels there.
pub(crate) async fn rotate_token(
    pool: &PgPool,
    key: &Key,
    proven: &Proven,
    installation: InstallationId,
) -> Result<(String, Option<WorkspaceId>), AppError> {
    let mut tx = pool.begin().await?;
    let actor = proven.user();
    proven.lock(&mut tx, key).await?;
    if managed(&mut tx, actor, installation).await?.agent {
        return Err(AppError::Conflict(
            "nobody holds an agent's token but its computer: its owner links one with a code",
        ));
    }
    let given = give_token(&mut tx, actor, installation, AuditAction::AppTokenRotated).await?;
    tx.commit().await?;
    Ok((given.token, given.another_holder))
}

/// A bot's new token, and what whoever gave it has to do.
pub(super) struct Given {
    pub token: String,
    /// The app's name.
    pub name: String,
    /// The workspace, if someone else held the token before.
    pub another_holder: Option<WorkspaceId>,
}

/// Give `actor` a new token for `installation`'s bot, and write `action` in the audit log. The
/// one before stops working, so the computer that had it is no longer linked, and neither would
/// a code link one ([`super::making`]).
pub(super) async fn give_token(
    tx: &mut PgConnection,
    actor: UserId,
    installation: InstallationId,
    action: AuditAction,
) -> Result<Given, AppError> {
    let row = may_have_token(tx, actor, installation).await?;
    let workspace = WorkspaceId::from_uuid(row.workspace_id);
    let token = set_token(tx, installation, Some(actor)).await?;
    // Whoever held the old one may have asked.
    ends::stop(tx, Whose::Installation(installation)).await?;
    let another = hold_token(tx, installation, actor).await?;
    for gone in [
        "DELETE FROM app_link_codes WHERE installation_id = $1",
        "DELETE FROM app_linked_computers WHERE installation_id = $1",
    ] {
        sqlx::query(gone)
            .bind(installation.as_uuid())
            .execute(&mut *tx)
            .await?;
    }
    let (bot, name) = (UserId::from_uuid(row.bot_id), row.audit_name());
    moderation::record(tx, workspace, actor, action, Some(bot), &name).await?;
    Ok(Given {
        token,
        name,
        another_holder: another.then_some(workspace),
    })
}

/// Lock `installation` for `actor`, who may have its bot's token: they manage the workspace's
/// apps and read all the bot does. Whatever the bot's scopes are: a token outlives an upgrade
/// that adds to them, and one that only writes would still post where `actor` can't. Refused
/// for an official app: its token is the bots' process's alone. While someone is trying a bot
/// they made it's theirs alone: with it come what they write to the bot, and its answers.
pub(super) async fn may_have_token(
    tx: &mut PgConnection,
    actor: UserId,
    installation: InstallationId,
) -> Result<Managed, AppError> {
    let row = managed(tx, actor, installation).await?;
    if row.official {
        return Err(AppError::Conflict(
            "this bot comes with YAPP and runs on this server: nobody uses its token",
        ));
    }
    if row.trying && row.developer_id != Some(actor.as_uuid()) {
        return Err(AppError::Conflict(
            "whoever made this bot is trying it: until everyone may use it, only they link it",
        ));
    }
    let workspace = WorkspaceId::from_uuid(row.workspace_id);
    ensure_reads_as(tx, actor, UserId::from_uuid(row.bot_id), workspace).await?;
    Ok(row)
}

/// `person` holds the token of `installation`'s bot, which is kept out of what they are from
/// now on (`bot_keepers`). Whether someone else did.
async fn hold_token(
    tx: &mut PgConnection,
    installation: InstallationId,
    person: UserId,
) -> Result<bool, AppError> {
    let another = sqlx::query(
        "UPDATE app_installations SET token_holder = $2 \
         WHERE id = $1 AND token_holder IS DISTINCT FROM $2",
    )
    .bind(installation.as_uuid())
    .bind(person.as_uuid())
    .execute(tx)
    .await?;
    Ok(another.rows_affected() > 0)
}

/// Uninstall: the installation and its token go, its bot leaves the workspace and its
/// channels. The bot's user stays, so its messages keep an author. An app the server made goes
/// with its last installation: nobody could install it anew, and it would count among its
/// maker's for good. Returns the bot, and the panels it had.
pub async fn uninstall(
    pool: &PgPool,
    who: Signed,
    installation: InstallationId,
) -> Result<(WorkspaceId, UserId, Vec<Placed>), AppError> {
    let mut tx = pool.begin().await?;
    account::hold_signed_in(&mut tx, who).await?;
    let actor = who.user;
    let app = registry::lock_app_of(&mut tx, installation).await?;
    managed(&mut tx, actor, installation).await?;
    let gone = take_away(&mut tx, actor, installation, &app).await?;
    tx.commit().await?;
    Ok(gone)
}

/// [`uninstall`] in the caller's transaction, which commits it. The caller checked that `actor`
/// may, and locked `app`.
pub(super) async fn take_away(
    tx: &mut PgConnection,
    actor: UserId,
    installation: InstallationId,
    app: &registry::LockedApp,
) -> Result<(WorkspaceId, UserId, Vec<Placed>), AppError> {
    let row = locked(&mut *tx, installation).await?;
    let (workspace, bot) = (
        WorkspaceId::from_uuid(row.workspace_id),
        UserId::from_uuid(row.bot_id),
    );
    outbox::app_uninstalled(&mut *tx, installation).await?;
    ends::stop(&mut *tx, Whose::Installation(installation)).await?;
    let panels = panels::of_installation(&mut *tx, installation).await?;
    sqlx::query("DELETE FROM app_installations WHERE id = $1")
        .bind(installation.as_uuid())
        .execute(&mut *tx)
        .await?;
    Box::pin(workspaces::remove_in(&mut *tx, actor, workspace, bot)).await?;
    let name = row.audit_name();
    moderation::record(
        &mut *tx,
        workspace,
        actor,
        AuditAction::AppUninstalled,
        Some(bot),
        &name,
    )
    .await?;
    if app.made && !registry::is_installed(&mut *tx, app.id).await? {
        registry::remove(&mut *tx, app.id).await?;
    }
    Ok((workspace, bot, panels))
}

/// The installations in `workspace`, for `actor`, an owner or admin.
pub async fn list(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<Vec<InstallationDto>, AppError> {
    let mut conn = pool.acquire().await?;
    standing::ensure_may_view(&mut conn, actor, workspace, Power::ManageApps).await?;
    let rows: Vec<InstallationRow> = sqlx::query_as(installations_where!(
        "i.workspace_id = $1 ORDER BY i.created_at, i.id"
    ))
    .bind(workspace.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    rows.into_iter().map(InstallationRow::into_dto).collect()
}

/// `installation` as its managers see it (the caller checked they may).
pub(super) async fn installation_dto(
    pool: &PgPool,
    installation: InstallationId,
) -> Result<InstallationDto, AppError> {
    let row: InstallationRow = sqlx::query_as(installations_where!("i.id = $1"))
        .bind(installation.as_uuid())
        .fetch_one(pool)
        .await?;
    row.into_dto()
}

/// What a stored manifest's app asks people a yes for: nothing, if this server can't read it.
fn actions_of(manifest: &str) -> Vec<AppActionDto> {
    let Ok(manifest) = shown(manifest) else {
        return Vec::new();
    };
    let actions = manifest.actions().iter().map(|action| AppActionDto {
        id: action.id.clone(),
        title: action.title.clone(),
    });
    actions.collect()
}

#[derive(FromRow)]
struct InstallationRow {
    id: Uuid,
    app_id: Uuid,
    workspace_id: Uuid,
    enabled: bool,
    created_at: OffsetDateTime,
    killed: bool,
    paused: bool,
    official: bool,
    version: String,
    manifest: String,
    scopes: Vec<String>,
    latest_version: String,
    latest_scopes: Vec<String>,
    /// Only if that version waits.
    latest_manifest: Option<String>,
    bot_id: Uuid,
    bot_username: String,
    bot_display_name: String,
    bot_avatar: Option<Uuid>,
    trying: bool,
    last_delivery_at: Option<OffsetDateTime>,
    last_delivery_error: Option<String>,
    made_by: Option<Uuid>,
    needs_token: bool,
    webhook_url: Option<String>,
    /// Of the same games, in the same order.
    games: Vec<String>,
    game_ids: Vec<Uuid>,
}

/// Games, by name.
fn named(ids: &[Uuid], names: &[String]) -> Vec<AppGameDto> {
    let games = ids.iter().zip(names).filter_map(|(id, name)| {
        Some(AppGameDto {
            id: GameId::from_uuid(*id),
            name: GameLabel::parse(name).ok()?,
        })
    });
    let mut games: Vec<AppGameDto> = games.collect();
    games.sort_by_cached_key(|game| (game.name.as_str().to_lowercase(), game.id));
    games
}

impl InstallationRow {
    fn into_dto(self) -> Result<InstallationDto, AppError> {
        let mut manifest = manifest_value(&self.manifest)?;
        // Its command is its maker's to know, who has it from [`super::making::bots`]. That the
        // bot is here is for whoever manages apps to see, and to end.
        if let Some(manifest) = manifest.as_object_mut().filter(|_| self.trying) {
            manifest.remove("commands");
        }
        Ok(InstallationDto {
            id: InstallationId::from_uuid(self.id),
            app_id: AppId::from_uuid(self.app_id),
            workspace_id: WorkspaceId::from_uuid(self.workspace_id),
            bot: user_dto(
                self.bot_id,
                self.bot_username,
                self.bot_display_name,
                self.bot_avatar,
                true,
            ),
            manifest,
            version: self.version,
            scopes: self.scopes,
            enabled: self.enabled,
            killed: self.killed,
            paused: self.paused,
            pending_upgrade: self.latest_manifest.map(|waiting| PendingUpgradeDto {
                version: self.latest_version,
                scopes: self.latest_scopes,
                actions: actions_of(&waiting),
                needs_newer_server: needs_newer_server(&waiting),
            }),
            installed_at: self.created_at,
            last_delivery: self.last_delivery_at.map(|at| DeliveryDto {
                at,
                error: self.last_delivery_error,
            }),
            needs_newer_server: needs_newer_server(&self.manifest),
            official: self.official,
            made_by: self.made_by.map(UserId::from_uuid),
            needs_token: self.needs_token,
            // The rest of the address is for its developer alone.
            sends_to: (self.webhook_url.filter(|_| self.needs_token)).and_then(|url| {
                reqwest::Url::parse(&url)
                    .ok()?
                    .host_str()
                    .map(str::to_owned)
            }),
            games: named(&self.game_ids, &self.games),
        })
    }
}

/// Where `developer`'s `app` is installed, oldest first: how it's doing in each, never
/// who is there. A workspace's name only where the developer is a member. To anyone but
/// its developer the app doesn't exist.
pub async fn for_developer(
    pool: &PgPool,
    developer: UserId,
    app: AppId,
) -> Result<Vec<DeveloperInstallationDto>, AppError> {
    crate::apps::registry::ensure_developer(pool, developer, app).await?;
    let rows: Vec<DeveloperRow> = sqlx::query_as(
        "SELECT i.id, i.workspace_id, \
         CASE WHEN m.user_id IS NOT NULL THEN w.name END AS workspace_name, \
         v.version, i.enabled, a.killed_at IS NOT NULL AS killed, \
         a.paused_at IS NOT NULL AS paused, \
         CASE WHEN l.id <> v.id THEN l.version END AS pending_version, \
         i.created_at, i.last_delivery_at, i.last_delivery_error \
         FROM app_installations i JOIN apps a ON a.id = i.app_id \
         JOIN app_versions v ON v.id = i.version_id \
         JOIN workspaces w ON w.id = i.workspace_id \
         LEFT JOIN memberships m ON m.workspace_id = i.workspace_id AND m.user_id = $2 \
         CROSS JOIN LATERAL (SELECT lv.id, lv.version FROM app_versions lv \
             WHERE lv.app_id = i.app_id ORDER BY lv.ordinal DESC LIMIT 1) l \
         WHERE i.app_id = $1 AND a.developer_id = $2 ORDER BY i.created_at, i.id",
    )
    .bind(app.as_uuid())
    .bind(developer.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(DeveloperRow::into_dto).collect())
}

#[derive(FromRow)]
struct DeveloperRow {
    id: Uuid,
    workspace_id: Uuid,
    workspace_name: Option<String>,
    version: String,
    enabled: bool,
    killed: bool,
    paused: bool,
    pending_version: Option<String>,
    created_at: OffsetDateTime,
    last_delivery_at: Option<OffsetDateTime>,
    last_delivery_error: Option<String>,
}

impl DeveloperRow {
    fn into_dto(self) -> DeveloperInstallationDto {
        DeveloperInstallationDto {
            id: InstallationId::from_uuid(self.id),
            workspace_id: WorkspaceId::from_uuid(self.workspace_id),
            workspace_name: self.workspace_name,
            version: self.version,
            enabled: self.enabled,
            killed: self.killed,
            paused: self.paused,
            pending_version: self.pending_version,
            installed_at: self.created_at,
            last_delivery: self.last_delivery_at.map(|at| DeliveryDto {
                at,
                error: self.last_delivery_error,
            }),
        }
    }
}

/// Queue an `app.ping` for `installation`, as `actor`: its app's developer, or one of
/// its workspace's managers (a member is `Forbidden`; anyone else finds nothing).
/// Refused while the installation is disabled, or its app paused or killed, and past
/// [`crate::app::Config::test_events_per_caller`] for this app and caller. It goes the
/// way every event goes ([`super::queue`]).
pub async fn test_event(
    state: &crate::app::AppState,
    actor: UserId,
    installation: InstallationId,
) -> Result<(), AppError> {
    let pool = &state.pool;
    let row: Option<(Uuid, Uuid, Option<Uuid>, bool, bool, bool)> = sqlx::query_as(
        "SELECT i.app_id, i.workspace_id, a.developer_id, i.enabled, \
         a.killed_at IS NOT NULL, a.paused_at IS NOT NULL \
         FROM app_installations i JOIN apps a ON a.id = i.app_id WHERE i.id = $1",
    )
    .bind(installation.as_uuid())
    .fetch_optional(pool)
    .await?;
    let (app, workspace, developer, enabled, killed, paused) = row.ok_or(AppError::NotFound)?;
    if developer != Some(actor.as_uuid()) {
        let mut conn = pool.acquire().await?;
        let workspace = WorkspaceId::from_uuid(workspace);
        standing::ensure_may(&mut conn, actor, workspace, Power::ManageApps).await?;
    }
    if killed {
        return Err(AppError::AppKilled);
    }
    if paused {
        return Err(AppError::AppPaused);
    }
    if !enabled {
        return Err(AppError::AppDisabled);
    }
    let key = format!("test_event:{app}:{actor}");
    state.test_event_limiter.check(&key).map_err(|r| {
        let kind = yapp_protocol::http::RateLimitKind::Apps;
        state
            .rate_limit_hits
            .record(actor, kind, OffsetDateTime::now_utc());
        AppError::RateLimited {
            retry_after_s: r.0,
            limit: Some(kind),
        }
    })?;
    if !outbox::ping(pool, installation).await? {
        // Switched off between the look and the queuing.
        return Err(AppError::AppDisabled);
    }
    state.events_queued();
    tracing::info!(%installation, "test event queued");
    Ok(())
}
