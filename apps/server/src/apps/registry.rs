//! Registering apps and uploading their versions: any signed-in person, who becomes the
//! app's developer. Instance admins hold the kill switch.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_app_manifest::{Manifest, Version};
use yapp_domain::{AppId, UserId};
use yapp_protocol::apps::AppDto;
use yapp_protocol::http::AuditAction;

use crate::apps::limits::Asked;
use crate::apps::{guard, installs, rules};
use crate::auth::random_token;
use crate::error::AppError;
use crate::moderation;

/// The latest version's manifest of the app `a`, as a select-list expression.
macro_rules! latest_manifest {
    () => {
        "(SELECT v.manifest FROM app_versions v WHERE v.app_id = a.id ORDER BY v.ordinal DESC LIMIT 1)"
    };
}

/// Apps one person may register.
pub const MAX_APPS_PER_DEVELOPER: i64 = 25;
/// Prefix of every webhook secret, so a leaked one is recognizable.
pub const WEBHOOK_SECRET_PREFIX: &str = "yapp_whsec_";

/// Read a manifest someone sent, reporting every problem with its field.
fn parse(toml: &str) -> Result<Manifest, AppError> {
    Manifest::from_toml(toml).map_err(|e| AppError::InvalidManifest(e.to_string()))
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

/// Register an app from its manifest, owned by `developer`. Returns it and its webhook
/// secret, which is never shown again.
pub async fn register(
    pool: &PgPool,
    developer: UserId,
    toml: &str,
) -> Result<(AppDto, String), AppError> {
    let manifest = parse(toml)?;
    let secret = random_token(WEBHOOK_SECRET_PREFIX)?;
    let mut tx = pool.begin().await?;
    // One registration at a time per developer, so the count below holds.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(developer.as_uuid())
        .execute(&mut *tx)
        .await?;
    let owned: i64 = sqlx::query_scalar("SELECT count(*) FROM apps WHERE developer_id = $1")
        .bind(developer.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    if owned >= MAX_APPS_PER_DEVELOPER {
        return Err(AppError::InvalidRequest(format!(
            "you can have at most {MAX_APPS_PER_DEVELOPER} apps"
        )));
    }
    let id = AppId::new();
    let inserted = sqlx::query(
        "INSERT INTO apps (id, manifest_id, developer_id, webhook_secret) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (manifest_id) DO NOTHING",
    )
    .bind(id.as_uuid())
    .bind(manifest.id().as_str())
    .bind(developer.as_uuid())
    .bind(&secret)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        return Err(AppError::AppIdTaken);
    }
    insert_version(&mut tx, id, 1, &manifest).await?;
    tx.commit().await?;
    // Instance-level, so the server log rather than a workspace's audit log (ADR-0016).
    tracing::info!(app = %id, manifest_id = %manifest.id(), developer = %developer, "app registered");
    let app = AppDto {
        id,
        manifest: manifest_value(&manifest.to_canonical_json())?,
        killed: false,
    };
    Ok((app, secret))
}

/// Set or clear where `developer`'s `app` gets its webhooks (none: the bot gateway).
/// `development` allows plain `http://` and private addresses (ADR-0016 section 6).
pub async fn set_webhook(
    pool: &PgPool,
    developer: UserId,
    app: AppId,
    url: Option<&str>,
    development: bool,
) -> Result<Option<String>, AppError> {
    let url = match url {
        None => None,
        Some(text) => Some(
            guard::check_address(text, development)
                .map_err(|r| AppError::InvalidRequest(r.to_string()))?
                .to_string(),
        ),
    };
    let changed =
        sqlx::query("UPDATE apps SET webhook_url = $3 WHERE id = $1 AND developer_id = $2")
            .bind(app.as_uuid())
            .bind(developer.as_uuid())
            .bind(&url)
            .execute(pool)
            .await?
            .rows_affected();
    if changed == 0 {
        return Err(AppError::NotFound);
    }
    tracing::info!(%app, webhook = url.is_some(), "app webhook set");
    Ok(url)
}

/// Store `manifest` as `app`'s version number `ordinal`.
async fn insert_version(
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
    toml: &str,
) -> Result<AppDto, AppError> {
    let manifest = parse(toml)?;
    let mut tx = pool.begin().await?;
    // Exclusive: installs and approvals hold it shared, so they see one latest version.
    let row: Option<(String, bool)> = sqlx::query_as(
        "SELECT manifest_id, killed_at IS NOT NULL FROM apps \
         WHERE id = $1 AND developer_id = $2 FOR UPDATE",
    )
    .bind(app.as_uuid())
    .bind(developer.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let (manifest_id, killed) = row.ok_or(AppError::NotFound)?;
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
    let version = insert_version(&mut tx, app, ordinal + 1, &manifest).await?;
    installs::offer_version(&mut tx, app, version, &manifest).await?;
    tx.commit().await?;
    tracing::info!(app = %app, version = %manifest.version(), "app version uploaded");
    Ok(AppDto {
        id: app,
        manifest: manifest_value(&manifest.to_canonical_json())?,
        killed,
    })
}

/// `app` as anyone signed in may see it, to decide whether to install it: its latest
/// manifest, never its secret.
/// Who may see an app's manifest (`$2` is the viewer): its developer, and those who
/// may install apps, an instance admin or a workspace's owner or admin. To anyone else
/// it doesn't exist, so a stranger can't learn which apps (or webhook endpoints and
/// settings) an instance has.
macro_rules! may_see {
    () => {
        "(a.developer_id = $2 \
          OR EXISTS (SELECT 1 FROM users u WHERE u.id = $2 AND u.instance_admin) \
          OR EXISTS (SELECT 1 FROM memberships m WHERE m.user_id = $2 \
                     AND m.role IN ('owner', 'admin')))"
    };
}

/// App `app`, as `viewer` may see it ([`may_see`]): its latest manifest.
pub async fn get(pool: &PgPool, app: AppId, viewer: UserId) -> Result<AppDto, AppError> {
    let row: Option<(Uuid, bool, String)> = sqlx::query_as(concat!(
        "SELECT a.id, a.killed_at IS NOT NULL, ",
        latest_manifest!(),
        " FROM apps a WHERE a.id = $1 AND ",
        may_see!()
    ))
    .bind(app.as_uuid())
    .bind(viewer.as_uuid())
    .fetch_optional(pool)
    .await?;
    row.map(app_dto).ok_or(AppError::NotFound)?
}

/// The app registered under the manifest id `manifest_id` (`com.example.poll`), as
/// [`get`] shows it: an admin holding a manifest finds what to install.
pub async fn by_manifest_id(
    pool: &PgPool,
    manifest_id: &str,
    viewer: UserId,
) -> Result<AppDto, AppError> {
    let row: Option<(Uuid, bool, String)> = sqlx::query_as(concat!(
        "SELECT a.id, a.killed_at IS NOT NULL, ",
        latest_manifest!(),
        " FROM apps a WHERE a.manifest_id = $1 AND ",
        may_see!()
    ))
    .bind(manifest_id)
    .bind(viewer.as_uuid())
    .fetch_optional(pool)
    .await?;
    row.map(app_dto).ok_or(AppError::NotFound)?
}

/// The apps `developer` registered, oldest first.
pub async fn mine(pool: &PgPool, developer: UserId) -> Result<Vec<AppDto>, AppError> {
    let rows: Vec<(Uuid, bool, String)> = sqlx::query_as(concat!(
        "SELECT a.id, a.killed_at IS NOT NULL, ",
        latest_manifest!(),
        " FROM apps a WHERE a.developer_id = $1 ORDER BY a.id"
    ))
    .bind(developer.as_uuid())
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(app_dto).collect()
}

fn app_dto((id, killed, manifest): (Uuid, bool, String)) -> Result<AppDto, AppError> {
    Ok(AppDto {
        id: AppId::from_uuid(id),
        manifest: manifest_value(&manifest)?,
        killed,
    })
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
    let installed: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM app_installations WHERE app_id = $1)")
            .bind(app.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    if installed {
        return Err(AppError::AppInstalled(
            "a workspace still has this app: it must be uninstalled everywhere first",
        ));
    }
    sqlx::query("DELETE FROM apps WHERE id = $1")
        .bind(app.as_uuid())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    tracing::info!(app = %app, "app deleted");
    Ok(())
}

/// The kill switch: switch `app` off on every workspace, or back on, as instance admin
/// `admin` (the caller checked). Recorded in every workspace that has it, when it changes.
pub async fn set_killed(
    pool: &PgPool,
    admin: UserId,
    app: AppId,
    killed: bool,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    let row: Option<(String, bool)> = sqlx::query_as(
        "SELECT manifest_id, killed_at IS NOT NULL FROM apps WHERE id = $1 FOR UPDATE",
    )
    .bind(app.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let (manifest_id, was_killed) = row.ok_or(AppError::NotFound)?;
    if was_killed == killed {
        return Ok(());
    }
    sqlx::query("UPDATE apps SET killed_at = CASE WHEN $2 THEN now() ELSE NULL END WHERE id = $1")
        .bind(app.as_uuid())
        .bind(killed)
        .execute(&mut *tx)
        .await?;
    let installed: Vec<(Uuid, Uuid)> =
        sqlx::query_as("SELECT workspace_id, bot_id FROM app_installations WHERE app_id = $1")
            .bind(app.as_uuid())
            .fetch_all(&mut *tx)
            .await?;
    let action = if killed {
        AuditAction::AppKilled
    } else {
        AuditAction::AppUnkilled
    };
    for (workspace, bot) in installed {
        moderation::record(
            &mut tx,
            yapp_domain::WorkspaceId::from_uuid(workspace),
            admin,
            action,
            Some(UserId::from_uuid(bot)),
            &manifest_id,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}
