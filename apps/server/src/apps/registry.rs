//! Registering apps and uploading their versions: any signed-in person (unless the
//! operator registers for admins only), who becomes the app's developer, within the
//! rules of [`super::developers`]. An app is private until its developer shares it; they
//! can pause it. Instance admins hold the kill switch.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_app_manifest::{Manifest, Scope, Version};
use yapp_domain::{AppId, InstallationId, UserId};
use yapp_protocol::apps::{AppDto, UpdateAppRequest};
use yapp_protocol::http::AuditAction;

use crate::account::{self, Proven};
use crate::apps::asks::ends::{self, Whose};
use crate::apps::developers::{self, Action, AppRegistration, Developer};
use crate::apps::limits::Asked;
use crate::apps::live::app_live;
use crate::apps::official::OfficialBots;
use crate::apps::{guard, installs, rules, secrets};
use crate::auth::Signed;
use crate::error::AppError;
use crate::moderation;
use crate::two_factor::Key;

/// The latest version's manifest of the app `a`, as a select-list expression.
macro_rules! latest_manifest {
    () => {
        "(SELECT v.manifest FROM app_versions v WHERE v.app_id = a.id ORDER BY v.ordinal DESC LIMIT 1)"
    };
}

/// Prefix of every webhook secret, so a leaked one is recognizable.
pub const WEBHOOK_SECRET_PREFIX: &str = "yapp_whsec_";

/// Read a manifest someone sent, reporting every problem with its field.
fn parse(toml: &str) -> Result<Manifest, AppError> {
    let manifest =
        Manifest::from_toml(toml).map_err(|e| AppError::InvalidManifest(e.to_string()))?;
    let docs = [Scope::DocsRead, Scope::DocsWrite];
    if let Some(scope) = docs.iter().find(|s| manifest.scopes().contains(s)) {
        return Err(AppError::InvalidManifest(format!(
            "scopes: {scope} is for agents, which people make in YAPP"
        )));
    }
    // An approval names a version and its scopes, and not yet what the app would ask people a yes
    // for. So nobody has approved that, and no app that asks gets in.
    if manifest.scopes().contains(&Scope::Asks) {
        return Err(AppError::InvalidManifest(
            "scopes: asks isn't open to apps on this server yet".into(),
        ));
    }
    Ok(manifest)
}

/// Read a stored manifest to decide on it (install, approve an upgrade): all of it, or
/// not at all. It was valid when stored, but maybe by a newer server (read after a
/// rollback): if this one can't read all of it, it's refused, as nobody may approve
/// scopes or events they can't be shown.
pub(crate) fn stored(json: &str) -> Result<Manifest, AppError> {
    let (manifest, left_out) = read_stored(json)?;
    if !left_out.is_empty() {
        warn_left_out(&manifest, &left_out);
        return Err(AppError::InvalidRequest(
            "this app needs a newer server".into(),
        ));
    }
    Ok(manifest)
}

/// Read a stored manifest to show it or what it offers (lists of apps, commands and
/// widgets; names in the audit log): what this server can't read is left out, and
/// logged, so one newer field never makes the app, or a list it's in, unreadable.
/// Leaving out only ever narrows: an unknown scope grants nothing. Fails only without
/// its identity, which is the server's fault.
pub(crate) fn shown(json: &str) -> Result<Manifest, AppError> {
    let (manifest, left_out) = read_stored(json)?;
    if !left_out.is_empty() {
        warn_left_out(&manifest, &left_out);
    }
    Ok(manifest)
}

/// Whether this server can't read all of a stored manifest (a newer server's): it
/// can't be installed or approved here until the server is updated.
pub(crate) fn needs_newer_server(json: &str) -> bool {
    !Manifest::from_stored_json(json).is_ok_and(|(_, left_out)| left_out.is_empty())
}

fn read_stored(json: &str) -> Result<(Manifest, Vec<yapp_app_manifest::FieldError>), AppError> {
    Manifest::from_stored_json(json)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("a stored manifest no longer reads: {e}")))
}

fn warn_left_out(manifest: &Manifest, left_out: &[yapp_app_manifest::FieldError]) {
    let parts: Vec<String> = left_out.iter().map(ToString::to_string).collect();
    tracing::warn!(
        app = %manifest.id(),
        left_out = %parts.join("; "),
        "a stored manifest has parts this server can't read"
    );
}

/// `rows` read with `read`, leaving out (and logging) any that fail: one app whose
/// stored manifest doesn't read never takes a whole list down.
pub(crate) fn readable<R, T>(rows: Vec<R>, read: impl Fn(R) -> Result<T, AppError>) -> Vec<T> {
    rows.into_iter()
        .filter_map(|row| {
            read(row)
                .inspect_err(|e| tracing::warn!(error = %e, "an app left out of a list"))
                .ok()
        })
        .collect()
}

/// Canonical JSON as the value sent to apps.
pub(crate) fn manifest_value(json: &str) -> Result<serde_json::Value, AppError> {
    serde_json::from_str(json).map_err(|e| AppError::Internal(e.into()))
}

/// Register an app from its manifest, owned by `developer`, on a server registering for
/// `registration`, beside its `official` bots. Returns it, private, and its webhook
/// secret, which is never shown again and is stored sealed under `key` ([`secrets`]).
pub async fn register(
    pool: &PgPool,
    key: &Key,
    developer: UserId,
    registration: AppRegistration,
    official: &OfficialBots,
    toml: &str,
) -> Result<(AppDto, String), AppError> {
    let mut tx = pool.begin().await?;
    // One registration at a time per developer, so the counts below hold.
    let developer = Developer::lock(&mut tx, developer).await?;
    if !developer.may_register(registration) {
        return Err(AppError::Forbidden);
    }
    let manifest = parse(toml)?;
    developer.check_names(&manifest, true, official)?;
    ensure_room(&mut tx, &developer).await?;
    let (id, secret) = enroll(&mut tx, key, &developer, &manifest, Origin::Theirs)
        .await?
        .ok_or(AppError::AppIdTaken)?;
    let app = own(&mut tx, developer.id, id).await?;
    tx.commit().await?;
    // Instance-level, so the server log rather than a workspace's audit log (ADR-0016).
    tracing::info!(app = %id, manifest_id = %manifest.id(), developer = %developer.id, "app registered");
    Ok((app, secret))
}

/// Who wrote an app's manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    /// Its developer.
    Theirs,
    /// The server, for them ([`super::making`]).
    Made,
    /// The same, for an agent of theirs ([`super::agents`]).
    Agent,
}

/// `developer`, who is locked, may have one more app, today too.
pub(crate) async fn ensure_room(
    tx: &mut PgConnection,
    developer: &Developer,
) -> Result<(), AppError> {
    let owned: i64 = sqlx::query_scalar("SELECT count(*) FROM apps WHERE developer_id = $1")
        .bind(developer.id.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    let most = developer.max_apps();
    if owned >= most {
        return Err(AppError::InvalidRequest(format!(
            "you can have at most {most} apps: delete one to make another"
        )));
    }
    if !developer.admin {
        developers::within_limit(tx, developer.id, Action::Register, None).await?;
    }
    Ok(())
}

/// Store `developer`'s new app with `manifest` as its first version. Returns it and its
/// webhook secret; `None` if another app has its manifest id.
pub(crate) async fn enroll(
    tx: &mut PgConnection,
    key: &Key,
    developer: &Developer,
    manifest: &Manifest,
    origin: Origin,
) -> Result<Option<(AppId, String)>, AppError> {
    let id = AppId::new();
    let secret = secrets::fresh(key, id)?;
    let inserted = sqlx::query(
        "INSERT INTO apps (id, manifest_id, developer_id, webhook_secret_ct, \
         webhook_secret_nonce, made, agent) VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT (manifest_id) DO NOTHING",
    )
    .bind(id.as_uuid())
    .bind(manifest.id().as_str())
    .bind(developer.id.as_uuid())
    .bind(&secret.sealed.ciphertext)
    .bind(&secret.sealed.nonce[..])
    .bind(origin != Origin::Theirs)
    .bind(origin == Origin::Agent)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        return Ok(None);
    }
    insert_version(tx, id, 1, manifest).await?;
    developers::record(tx, developer.id, Action::Register, Some(id)).await?;
    Ok(Some((id, secret.secret)))
}

/// `NotFound` unless `developer` made `app`: what only an app's developer may see or do
/// is, to anyone else, about an app that doesn't exist.
pub(crate) async fn ensure_developer(
    pool: &PgPool,
    developer: UserId,
    app: AppId,
) -> Result<(), AppError> {
    let found: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM apps WHERE id = $1 AND developer_id = $2")
            .bind(app.as_uuid())
            .bind(developer.as_uuid())
            .fetch_optional(pool)
            .await?;
    found.map(drop).ok_or(AppError::NotFound)
}

/// Set or clear where `app`, which is `who`'s, gets its webhooks (none: the bot gateway). An
/// address is told what happens wherever the app is, so setting one takes their password.
/// `development` allows plain `http://` and private addresses (ADR-0016 section 6). A
/// developer who isn't an instance admin may use port 443 or 1024 to 65535 only
/// ([`guard::check_port`]).
pub(crate) async fn set_webhook(
    pool: &PgPool,
    key: &Key,
    who: Signed,
    app: AppId,
    to: Option<(&str, &Proven)>,
    development: bool,
) -> Result<Option<String>, AppError> {
    let developer = who.user;
    let admin = crate::invites::is_instance_admin(pool, developer).await?;
    let refused = |r: guard::Refused| AppError::InvalidRequest(r.to_string());
    let url = match to {
        None => None,
        Some((text, _)) => {
            let url = guard::check_address(text, development).map_err(refused)?;
            if !admin && !development {
                guard::check_port(&url).map_err(refused)?;
            }
            Some(url.to_string())
        }
    };
    // The person before the app.
    let mut tx = pool.begin().await?;
    match to {
        Some((_, proven)) => proven.lock(&mut tx, key).await?,
        None => account::hold_signed_in(&mut tx, who).await?,
    }
    ensure_no_agent(&mut tx, app).await?;
    let changed =
        sqlx::query("UPDATE apps SET webhook_url = $3 WHERE id = $1 AND developer_id = $2")
            .bind(app.as_uuid())
            .bind(developer.as_uuid())
            .bind(&url)
            .execute(&mut *tx)
            .await?
            .rows_affected();
    if changed == 0 {
        return Err(AppError::NotFound);
    }
    tx.commit().await?;
    tracing::info!(%app, webhook = url.is_some(), "app webhook set");
    Ok(url)
}

/// Refuse where `app` is an agent's: the server wrote its manifest, and it hears of things over
/// its connection alone. Asked before what only a developer may do to an app of theirs.
async fn ensure_no_agent(db: &mut PgConnection, app: AppId) -> Result<(), AppError> {
    let agent: Option<bool> = sqlx::query_scalar("SELECT agent FROM apps WHERE id = $1")
        .bind(app.as_uuid())
        .fetch_optional(db)
        .await?;
    match agent {
        Some(true) => Err(AppError::Conflict(
            "this app is an agent: YAPP decides what it may do and who has it",
        )),
        _ => Ok(()),
    }
}

/// Store `manifest` as `app`'s version number `ordinal`.
pub(crate) async fn insert_version(
    db: &mut PgConnection,
    app: AppId,
    ordinal: i32,
    manifest: &Manifest,
) -> Result<Uuid, AppError> {
    let id = Uuid::now_v7();
    let asked = Asked::from(manifest.limits());
    let column = |n: Option<u32>| n.and_then(|n| i32::try_from(n).ok());
    sqlx::query(
        "INSERT INTO app_versions (id, app_id, ordinal, version, manifest, scopes, \
         writes_per_minute, reads_per_minute, writes_per_day, events) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(id)
    .bind(app.as_uuid())
    .bind(ordinal)
    .bind(manifest.version().to_string())
    .bind(manifest.to_canonical_json())
    .bind(rules::scope_names(manifest.scopes()))
    .bind(column(asked.writes_per_minute))
    .bind(column(asked.reads_per_minute))
    .bind(column(asked.writes_per_day))
    .bind(
        manifest
            .events()
            .iter()
            .map(|e| e.as_str())
            .collect::<Vec<_>>(),
    )
    .execute(db)
    .await?;
    Ok(id)
}

/// Upload a new version of `developer`'s `app`. It keeps the manifest id and has a higher
/// version. Installations move to it at once when it asks for nothing new; otherwise it
/// waits for each workspace's approval.
pub async fn upload(
    pool: &PgPool,
    developer: UserId,
    app: AppId,
    official: &OfficialBots,
    toml: &str,
) -> Result<AppDto, AppError> {
    upload_read(pool, developer, app, official, &parse(toml)?).await
}

/// [`upload`], once the manifest is read. Tests store one with it that [`parse`] refuses.
pub async fn upload_read(
    pool: &PgPool,
    developer: UserId,
    app: AppId,
    official: &OfficialBots,
    manifest: &Manifest,
) -> Result<AppDto, AppError> {
    let mut tx = pool.begin().await?;
    // The developer first, then the app: the order registering and pausing take them in.
    let developer = Developer::lock(&mut tx, developer).await?;
    // Exclusive: installs and approvals hold it shared, so they see one latest version.
    let row: Option<(String, bool)> = sqlx::query_as(
        "SELECT manifest_id, killed_at IS NOT NULL FROM apps \
         WHERE id = $1 AND developer_id = $2 FOR UPDATE",
    )
    .bind(app.as_uuid())
    .bind(developer.id.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let (manifest_id, killed) = row.ok_or(AppError::NotFound)?;
    ensure_no_agent(&mut tx, app).await?;
    // So lifting a kill never brings back a version nobody reviewed.
    if killed {
        return Err(AppError::AppKilled);
    }
    if manifest.id().as_str() != manifest_id {
        return Err(AppError::InvalidManifest(format!(
            "id: must stay {manifest_id}"
        )));
    }
    let (ordinal, latest): (i32, String) = sqlx::query_as(
        "SELECT ordinal, version FROM app_versions WHERE app_id = $1 \
         ORDER BY ordinal DESC LIMIT 1",
    )
    .bind(app.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    let latest = Version::parse(&latest).map_err(|e| AppError::Internal(e.into()))?;
    if *manifest.version() <= latest {
        return Err(AppError::InvalidManifest(format!(
            "version: must be higher than {latest}"
        )));
    }
    developer.check_names(manifest, false, official)?;
    if !developer.admin {
        let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM app_versions WHERE app_id = $1")
            .bind(app.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
        if kept >= developers::MAX_VERSIONS {
            return Err(AppError::InvalidRequest(format!(
                "an app keeps at most {} versions",
                developers::MAX_VERSIONS
            )));
        }
        developers::within_limit(&mut tx, developer.id, Action::Upload, None).await?;
    }
    let version = insert_version(&mut tx, app, ordinal + 1, manifest).await?;
    installs::offer_version(&mut tx, app, version, manifest).await?;
    developers::record(&mut tx, developer.id, Action::Upload, Some(app)).await?;
    let dto = own(&mut tx, developer.id, app).await?;
    tx.commit().await?;
    tracing::info!(app = %app, version = %manifest.version(), "app version uploaded");
    Ok(dto)
}

/// Who may see app `a`'s manifest, and install it (`$2` is the viewer): its developer
/// and instance admins; and, once its developer shared it, those who may install apps
/// anywhere ([`Power::ManageApps`](yapp_domain::Power::ManageApps)). To anyone else it doesn't exist, so a
/// stranger can't learn which apps (or webhook endpoints and settings) an instance has.
/// [`installs::install`] checks it too: an app's id shows in every installation list
/// it's in, so hiding the app isn't enough.
macro_rules! may_see {
    () => {
        concat!(
            "(a.developer_id = $2 \
          OR EXISTS (SELECT 1 FROM users u WHERE u.id = $2 AND u.instance_admin) \
          OR (a.shared AND EXISTS (SELECT 1 FROM memberships m WHERE m.user_id = $2 \
                     AND ",
            $crate::standing::holds!("m", "'manage_apps'"),
            ")))"
        )
    };
}
pub(crate) use may_see;

/// What an app's row says about it, for [`AppDto`]; `a` is the app, `d` its developer (an
/// official app has none). Every route returning an app reads it through these and
/// [`AppRow::into_dto`], so all return the same shape.
macro_rules! app_columns {
    () => {
        concat!(
            "a.id, a.killed_at IS NOT NULL AS killed, a.paused_at IS NOT NULL AS paused, \
             a.shared, d.id AS developer_id, d.username AS developer_username, \
             d.display_name AS developer_display_name, d.avatar_id AS developer_avatar, ",
            latest_manifest!(),
            " AS manifest FROM apps a LEFT JOIN users d ON d.id = a.developer_id"
        )
    };
}

/// App `app`, as `viewer` may see it ([`may_see`]): its latest manifest and who made it.
pub async fn get(pool: &PgPool, app: AppId, viewer: UserId) -> Result<AppDto, AppError> {
    let row: Option<AppRow> = sqlx::query_as(concat!(
        "SELECT ",
        app_columns!(),
        " WHERE a.id = $1 AND ",
        may_see!()
    ))
    .bind(app.as_uuid())
    .bind(viewer.as_uuid())
    .fetch_optional(pool)
    .await?;
    row.ok_or(AppError::NotFound)?.into_dto()
}

/// The app registered under the manifest id `manifest_id` (`com.example.poll`), as
/// [`get`] shows it: an admin holding a manifest finds what to install.
pub async fn by_manifest_id(
    pool: &PgPool,
    manifest_id: &str,
    viewer: UserId,
) -> Result<AppDto, AppError> {
    let row: Option<AppRow> = sqlx::query_as(concat!(
        "SELECT ",
        app_columns!(),
        " WHERE a.manifest_id = $1 AND ",
        may_see!()
    ))
    .bind(manifest_id)
    .bind(viewer.as_uuid())
    .fetch_optional(pool)
    .await?;
    row.ok_or(AppError::NotFound)?.into_dto()
}

/// The apps `developer` registered, oldest first.
pub async fn mine(pool: &PgPool, developer: UserId) -> Result<Vec<AppDto>, AppError> {
    let rows: Vec<AppRow> = sqlx::query_as(concat!(
        "SELECT ",
        app_columns!(),
        " WHERE a.developer_id = $1 ORDER BY a.id"
    ))
    .bind(developer.as_uuid())
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(|row| row.into_dto()).collect()
}

/// The official apps that run here and `viewer` may add, by id.
pub(crate) async fn official(pool: &PgPool, viewer: UserId) -> Result<Vec<AppDto>, AppError> {
    let rows: Vec<AppRow> = sqlx::query_as(concat!(
        "SELECT ",
        app_columns!(),
        " WHERE a.official = $1 AND ",
        app_live!(),
        " AND ",
        may_see!(),
        " ORDER BY a.manifest_id"
    ))
    .bind(true)
    .bind(viewer.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(readable(rows, AppRow::into_dto))
}

/// `developer`'s `app`, as they see it: what registering, uploading and `PATCH` return,
/// read back in their transaction.
async fn own(db: &mut PgConnection, developer: UserId, app: AppId) -> Result<AppDto, AppError> {
    let row: AppRow = sqlx::query_as(concat!(
        "SELECT ",
        app_columns!(),
        " WHERE a.id = $1 AND a.developer_id = $2"
    ))
    .bind(app.as_uuid())
    .bind(developer.as_uuid())
    .fetch_optional(db)
    .await?
    .ok_or(AppError::NotFound)?;
    row.into_dto()
}

#[derive(sqlx::FromRow)]
struct AppRow {
    id: Uuid,
    killed: bool,
    paused: bool,
    shared: bool,
    developer_id: Option<Uuid>,
    developer_username: Option<String>,
    developer_display_name: Option<String>,
    developer_avatar: Option<Uuid>,
    manifest: String,
}

impl AppRow {
    /// The app as every route returns it, with who made it.
    fn into_dto(self) -> Result<AppDto, AppError> {
        let developer = match (
            self.developer_id,
            self.developer_username,
            self.developer_display_name,
        ) {
            (Some(id), Some(username), Some(display_name)) => Some(crate::profiles::user_dto(
                id,
                username,
                display_name,
                self.developer_avatar,
                false,
            )),
            _ => None,
        };
        Ok(AppDto {
            id: AppId::from_uuid(self.id),
            manifest: manifest_value(&self.manifest)?,
            killed: self.killed,
            paused: self.paused,
            shared: self.shared,
            developer,
        })
    }
}

/// `PATCH /v1/apps/{id}`: `developer` pauses or resumes `app`, or shares it or makes it
/// private. Pausing and resuming never touch the kill, are recorded in every workspace
/// that has the app, and are limited ([`developers::PAUSE_CHANGES_PER_HOUR`]); saying
/// what it already is changes and counts nothing. To anyone but its developer the app
/// doesn't exist. Answers whether it was paused or resumed, too.
pub async fn update(
    pool: &PgPool,
    developer: UserId,
    app: AppId,
    change: &UpdateAppRequest,
) -> Result<(AppDto, bool), AppError> {
    let mut tx = pool.begin().await?;
    let developer = Developer::lock(&mut tx, developer).await?;
    let row: Option<(String, bool)> = sqlx::query_as(
        "SELECT manifest_id, paused_at IS NOT NULL FROM apps \
         WHERE id = $1 AND developer_id = $2 FOR UPDATE",
    )
    .bind(app.as_uuid())
    .bind(developer.id.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let (manifest_id, was_paused) = row.ok_or(AppError::NotFound)?;
    if let Some(shared) = change.shared {
        ensure_no_agent(&mut tx, app).await?;
        sqlx::query("UPDATE apps SET shared = $2 WHERE id = $1")
            .bind(app.as_uuid())
            .bind(shared)
            .execute(&mut *tx)
            .await?;
    }
    let changed = change.paused.filter(|paused| *paused != was_paused);
    if let Some(paused) = changed {
        developers::within_limit(&mut tx, developer.id, Action::Pause, Some(app)).await?;
        set_paused(&mut tx, app, &manifest_id, paused).await?;
        developers::record(&mut tx, developer.id, Action::Pause, Some(app)).await?;
        tracing::info!(%app, paused, "app pause changed");
    }
    let dto = own(&mut tx, developer.id, app).await?;
    tx.commit().await?;
    Ok((dto, changed.is_some()))
}

/// Pause or resume `app`, recorded in every workspace that has it, without an actor, as
/// upgrades are: its developer needn't be a member there, and an official app has none.
pub(crate) async fn set_paused(
    db: &mut PgConnection,
    app: AppId,
    manifest_id: &str,
    paused: bool,
) -> Result<(), AppError> {
    sqlx::query("UPDATE apps SET paused_at = CASE WHEN $2 THEN now() END WHERE id = $1")
        .bind(app.as_uuid())
        .bind(paused)
        .execute(&mut *db)
        .await?;
    let action = if paused {
        AuditAction::AppPaused
    } else {
        AuditAction::AppResumed
    };
    if paused {
        ends::stop(db, Whose::App(app)).await?;
    }
    for (workspace, bot) in installed_in(db, app).await? {
        moderation::record_without_actor(db, workspace, action, Some(bot), manifest_id).await?;
    }
    Ok(())
}

/// The workspaces that have `app`, and its bot in each.
async fn installed_in(
    db: &mut PgConnection,
    app: AppId,
) -> Result<Vec<(yapp_domain::WorkspaceId, UserId)>, AppError> {
    let rows: Vec<(Uuid, Uuid)> =
        sqlx::query_as("SELECT workspace_id, bot_id FROM app_installations WHERE app_id = $1")
            .bind(app.as_uuid())
            .fetch_all(db)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(w, b)| (yapp_domain::WorkspaceId::from_uuid(w), UserId::from_uuid(b)))
        .collect())
}

/// Delete `developer`'s `app` and all its versions. Only while no workspace has it.
pub async fn delete(pool: &PgPool, developer: UserId, app: AppId) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    let found: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM apps WHERE id = $1 AND developer_id = $2 FOR UPDATE")
            .bind(app.as_uuid())
            .bind(developer.as_uuid())
            .fetch_optional(&mut *tx)
            .await?;
    found.ok_or(AppError::NotFound)?;
    if is_installed(&mut tx, app).await? {
        return Err(AppError::AppInstalled(
            "a workspace still has this app: it must be uninstalled everywhere first",
        ));
    }
    remove(&mut tx, app).await?;
    tx.commit().await?;
    Ok(())
}

/// Whether any workspace has `app`, which the caller locked: until then one may be getting it.
pub(crate) async fn is_installed(db: &mut PgConnection, app: AppId) -> Result<bool, AppError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM app_installations WHERE app_id = $1)";
    let installed = sqlx::query_scalar(sql).bind(app.as_uuid());
    Ok(installed.fetch_one(db).await?)
}

/// Delete `app`, which no workspace has, and all its versions.
pub(crate) async fn remove(db: &mut PgConnection, app: AppId) -> Result<(), AppError> {
    sqlx::query("DELETE FROM apps WHERE id = $1")
        .bind(app.as_uuid())
        .execute(db)
        .await?;
    tracing::info!(%app, "app deleted");
    Ok(())
}

/// An installation's app, locked.
pub(crate) struct LockedApp {
    pub id: AppId,
    /// None for YAPP's own.
    pub developer: Option<UserId>,
    /// The server made it for them ([`super::making`]).
    pub made: bool,
    /// And it's an agent ([`super::agents`]).
    pub agent: bool,
    pub killed: bool,
}

/// Lock the app of `installation`. Take it before the installation, as where a version is
/// uploaded.
pub(crate) async fn lock_app_of(
    db: &mut PgConnection,
    installation: InstallationId,
) -> Result<LockedApp, AppError> {
    let app: Option<(Uuid, Option<Uuid>, bool, bool, bool)> = sqlx::query_as(
        "SELECT id, developer_id, made, agent, killed_at IS NOT NULL FROM apps \
         WHERE id = (SELECT app_id FROM app_installations WHERE id = $1) FOR UPDATE",
    )
    .bind(installation.as_uuid())
    .fetch_optional(db)
    .await?;
    let (id, developer, made, agent, killed) = app.ok_or(AppError::NotFound)?;
    Ok(LockedApp {
        id: AppId::from_uuid(id),
        developer: developer.map(UserId::from_uuid),
        made,
        agent,
        killed,
    })
}

/// The kill switch: switch `app` off on every workspace, or back on, as instance admin
/// `admin` (the caller checked). Recorded in every workspace that has it, when it changes;
/// whether it did.
pub async fn set_killed(
    pool: &PgPool,
    admin: UserId,
    app: AppId,
    killed: bool,
) -> Result<bool, AppError> {
    let mut tx = pool.begin().await?;
    let changed = kill_in(&mut tx, Some(admin), app, killed).await?;
    tx.commit().await?;
    Ok(changed)
}

/// [`set_killed`] on `db`, by `admin`, or by the operator (`None`: the audit entries
/// have no actor). Whether it changed anything; `NotFound` for no such app.
pub(crate) async fn kill_in(
    db: &mut PgConnection,
    admin: Option<UserId>,
    app: AppId,
    killed: bool,
) -> Result<bool, AppError> {
    let row: Option<(String, bool)> = sqlx::query_as(
        "SELECT manifest_id, killed_at IS NOT NULL FROM apps WHERE id = $1 FOR UPDATE",
    )
    .bind(app.as_uuid())
    .fetch_optional(&mut *db)
    .await?;
    let (manifest_id, was_killed) = row.ok_or(AppError::NotFound)?;
    if was_killed == killed {
        return Ok(false);
    }
    sqlx::query("UPDATE apps SET killed_at = CASE WHEN $2 THEN now() ELSE NULL END WHERE id = $1")
        .bind(app.as_uuid())
        .bind(killed)
        .execute(&mut *db)
        .await?;
    let action = if killed {
        AuditAction::AppKilled
    } else {
        AuditAction::AppUnkilled
    };
    if killed {
        ends::stop(db, Whose::App(app)).await?;
    }
    for (workspace, bot) in installed_in(db, app).await? {
        match admin {
            Some(admin) => {
                moderation::record(db, workspace, admin, action, Some(bot), &manifest_id).await?;
            }
            None => {
                moderation::record_without_actor(db, workspace, action, Some(bot), &manifest_id)
                    .await?;
            }
        }
    }
    Ok(true)
}
