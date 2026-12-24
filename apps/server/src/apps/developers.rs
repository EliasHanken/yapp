//! The rules for developers (ADR-0016's 2026-12-20 amendment, Connect slice 1, threat
//! T74): who may register apps, how many and how often, the names a developer who isn't
//! an instance admin may use, and the operator's bar.
//!
//! Every count is in the database, under the developer's row lock, so two requests at
//! once can't both take the last place, and a restart resets nothing. What counts over a
//! window is kept in `app_developer_actions`, apart from the apps themselves: deleting an
//! app frees its place among the developer's apps, but not the day's registrations or
//! uploads it used.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_app_manifest::developer::{after_prefix, id_prefix, reserved_word_in, unsupported_letter};
use yapp_app_manifest::{Manifest, WidgetSlot};
use yapp_domain::{AppId, UserId, Username};
use yapp_protocol::http::RateLimitKind;
use yapp_protocol::official::ID_PREFIX;

use crate::apps::official::{OfficialBots, is_official_id};
use crate::error::AppError;

/// Who may register apps on this server (`--app-registration`, `YAPP_APP_REGISTRATION`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AppRegistration {
    /// Every signed-in account (the founder's call of 2026-12-20).
    #[default]
    Everyone,
    /// Instance admins only, as before Connect.
    Admins,
}

/// Apps a developer who isn't an instance admin may hold at once.
pub const MAX_APPS: i64 = 5;
/// Apps an instance admin may hold at once.
pub const MAX_APPS_FOR_ADMINS: i64 = 25;
/// Apps a developer who isn't an instance admin may register in a rolling day, deleted
/// ones included.
pub const REGISTRATIONS_PER_DAY: i64 = 10;
/// Versions a developer who isn't an instance admin may upload in a rolling day, across
/// their apps.
pub const UPLOADS_PER_DAY: i64 = 30;
/// Versions an app of a developer who isn't an instance admin keeps at most: each is
/// kept forever, up to 64 KiB.
pub const MAX_VERSIONS: i64 = 100;
/// Times an app may be paused or resumed in a rolling hour, by anyone: each change
/// writes an audit entry in every workspace that has the app.
pub const PAUSE_CHANGES_PER_HOUR: i64 = 10;

/// Why a non-admin's app name with a letter the lookalike fold can't judge is refused
/// ([`unsupported_letter`]). Ids are ASCII by the manifest's own rule.
const NAME_LETTERS: &str = "App names can use Latin, Greek and Cyrillic letters, digits, \
                            spaces, emoji and punctuation for now";

const DAY_SECS: i64 = 24 * 60 * 60;
const HOUR_SECS: i64 = 60 * 60;

/// Something a developer did that counts against a limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Register,
    Upload,
    /// Pausing or resuming one app.
    Pause,
}

impl Action {
    fn as_str(self) -> &'static str {
        match self {
            Action::Register => "register",
            Action::Upload => "upload",
            Action::Pause => "pause",
        }
    }

    /// How many are allowed in how long, in seconds.
    fn limit(self) -> (i64, i64) {
        match self {
            Action::Register => (REGISTRATIONS_PER_DAY, DAY_SECS),
            Action::Upload => (UPLOADS_PER_DAY, DAY_SECS),
            Action::Pause => (PAUSE_CHANGES_PER_HOUR, HOUR_SECS),
        }
    }
}

/// Someone registering or changing their apps, as the rules see them.
#[derive(Debug, Clone)]
pub(crate) struct Developer {
    pub id: UserId,
    username: String,
    /// An instance admin: trusted with any id and name, and the higher limits.
    pub admin: bool,
    /// Barred by the operator (`yapp-server admin bar-developer`).
    pub barred: bool,
}

impl Developer {
    /// `id`, locked until the transaction ends: one change to a developer's apps at a
    /// time, so the counts below hold. Take it before any of their apps' rows.
    pub(crate) async fn lock(db: &mut PgConnection, id: UserId) -> Result<Self, AppError> {
        Self::read(db, id, true).await
    }

    async fn read(db: &mut PgConnection, id: UserId, lock: bool) -> Result<Self, AppError> {
        let sql = if lock {
            "SELECT username, instance_admin, apps_barred_at IS NOT NULL FROM users \
             WHERE id = $1 FOR UPDATE"
        } else {
            "SELECT username, instance_admin, apps_barred_at IS NOT NULL FROM users \
             WHERE id = $1"
        };
        let row: Option<(String, bool, bool)> = sqlx::query_as(sql)
            .bind(id.as_uuid())
            .fetch_optional(db)
            .await?;
        let (username, admin, barred) = row.ok_or(AppError::Unauthorized)?;
        Ok(Developer {
            id,
            username,
            admin,
            barred,
        })
    }

    /// May they register an app on a server registering for `registration`?
    pub(crate) fn may_register(&self, registration: AppRegistration) -> bool {
        !self.barred && (self.admin || registration == AppRegistration::Everyone)
    }

    /// Apps they may hold at once.
    pub(crate) fn max_apps(&self) -> i64 {
        if self.admin {
            MAX_APPS_FOR_ADMINS
        } else {
            MAX_APPS
        }
    }

    /// For a developer who isn't an instance admin: the manifest's id starts with their
    /// username as its first part (when `new`, since an app's id never changes), and
    /// neither the whole id, username included, nor the app's name holds a reserved
    /// word. The bot's username is the id's last part, so checking the id covers it.
    /// Nor may either read like an `official` bot's. A panel's title, which stands beside
    /// YAPP's own tabs, holds no reserved word. Instance admins may use any, but for
    /// the ids of official apps, which nobody registers.
    pub(crate) fn check_names(
        &self,
        manifest: &Manifest,
        new: bool,
        official: &OfficialBots,
    ) -> Result<(), AppError> {
        let refused =
            |field: &str, why: String| AppError::InvalidManifest(format!("{field}: {why}"));
        if new && is_official_id(manifest.id().as_str()) {
            return Err(refused(
                "id",
                format!("`{ID_PREFIX}` is for the bots that come with YAPP"),
            ));
        }
        if self.admin {
            return Ok(());
        }
        let taken = |name: &str| format!("reads like {name}, a bot that comes with YAPP");
        if new {
            let id = manifest.id().as_str();
            let prefix = id_prefix(&self.username).map_err(|e| refused("id", e.to_string()))?;
            if after_prefix(id, prefix).is_none() {
                return Err(refused(
                    "id",
                    format!("must start with `{prefix}.`, your username"),
                ));
            }
            if let Some(word) = reserved_word_in(id) {
                return Err(refused("id", format!("can't hold the word `{word}`")));
            }
            if let Some(name) = official.named_in(id) {
                return Err(refused("id", taken(name)));
            }
        }
        if unsupported_letter(manifest.name()).is_some() {
            return Err(refused("name", NAME_LETTERS.to_owned()));
        }
        if let Some(word) = reserved_word_in(manifest.name()) {
            return Err(refused("name", format!("can't hold the word `{word}`")));
        }
        if let Some(name) = official.named_in(manifest.name()) {
            return Err(refused("name", taken(name)));
        }
        for panel in manifest.widgets_in(WidgetSlot::ChannelPanel) {
            if let Some(word) = reserved_word_in(&panel.title) {
                let why = format!("a panel's title can't hold the word `{word}`");
                return Err(refused("widgets", why));
            }
        }
        Ok(())
    }
}

/// May `user` register apps on a server registering for `registration`? What
/// `AccountDto.may_register_apps` says.
pub async fn may_register(
    pool: &PgPool,
    user: UserId,
    registration: AppRegistration,
) -> Result<bool, AppError> {
    let mut conn = pool.acquire().await?;
    Ok(Developer::read(&mut conn, user, false)
        .await?
        .may_register(registration))
}

/// Refuse with `429` if `developer` used up `action`'s allowance (for `app`, if it's
/// per app), saying when the oldest use counted leaves the window. The caller holds
/// the developer's lock.
pub(crate) async fn within_limit(
    db: &mut PgConnection,
    developer: UserId,
    action: Action,
    app: Option<AppId>,
) -> Result<(), AppError> {
    let (allowed, window) = action.limit();
    let (used, retry_after): (i64, Option<i64>) = sqlx::query_as(
        "SELECT count(*), \
         ceil(extract(epoch FROM min(at) + make_interval(secs => $4) - now()))::bigint \
         FROM app_developer_actions \
         WHERE developer_id = $1 AND action = $2 AND ($3::uuid IS NULL OR app_id = $3) \
         AND at > now() - make_interval(secs => $4)",
    )
    .bind(developer.as_uuid())
    .bind(action.as_str())
    .bind(app.map(|a| a.as_uuid()))
    .bind(window as f64)
    .fetch_one(db)
    .await?;
    if used < allowed {
        return Ok(());
    }
    Err(AppError::RateLimited {
        retry_after_s: u64::try_from(retry_after.unwrap_or(1).max(1)).unwrap_or(1),
        limit: Some(RateLimitKind::Apps),
    })
}

/// Count `action` by `developer` (on `app`), and forget their uses older than the
/// longest window.
pub(crate) async fn record(
    db: &mut PgConnection,
    developer: UserId,
    action: Action,
    app: Option<AppId>,
) -> Result<(), AppError> {
    sqlx::query(
        "DELETE FROM app_developer_actions WHERE developer_id = $1 \
         AND at <= now() - make_interval(secs => $2)",
    )
    .bind(developer.as_uuid())
    .bind(DAY_SECS as f64)
    .execute(&mut *db)
    .await?;
    sqlx::query(
        "INSERT INTO app_developer_actions (developer_id, action, app_id) VALUES ($1, $2, $3)",
    )
    .bind(developer.as_uuid())
    .bind(action.as_str())
    .bind(app.map(|a| a.as_uuid()))
    .execute(db)
    .await?;
    Ok(())
}

/// The operator's bar (`yapp-server admin bar-developer`): `username` may no longer
/// register apps, and every app of theirs is killed, recorded in each workspace that
/// has it, so a kill can't be dodged by registering under a new id. Lifting the bar
/// lets them register again; their apps stay killed until an instance admin lifts
/// each kill. Returns how many apps were killed, or `None` if there's no such user.
pub async fn bar(
    pool: &PgPool,
    username: &Username,
    barred: bool,
) -> Result<Option<u64>, AppError> {
    let mut tx = pool.begin().await?;
    let user: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM users WHERE lower(username) = lower($1) FOR UPDATE")
            .bind(username.as_str())
            .fetch_optional(&mut *tx)
            .await?;
    let Some(user) = user else {
        return Ok(None);
    };
    sqlx::query(
        "UPDATE users SET apps_barred_at = CASE WHEN $2 THEN coalesce(apps_barred_at, now()) END \
         WHERE id = $1",
    )
    .bind(user)
    .bind(barred)
    .execute(&mut *tx)
    .await?;
    let mut killed = 0;
    if barred {
        let apps: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM apps WHERE developer_id = $1 ORDER BY id")
                .bind(user)
                .fetch_all(&mut *tx)
                .await?;
        for app in apps {
            if crate::apps::registry::kill_in(&mut tx, None, AppId::from_uuid(app), true).await? {
                killed += 1;
            }
        }
    }
    tx.commit().await?;
    tracing::info!(developer = %user, barred, killed, "developer bar changed");
    Ok(Some(killed))
}
