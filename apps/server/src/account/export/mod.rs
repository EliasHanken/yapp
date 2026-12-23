//! Exporting your data (beta slice 7, decision 20). Asking needs your password and is
//! allowed once a day (a failed export doesn't count). One builder task builds exports
//! in turn, so many at once can't starve the database, and writes each as it reads it,
//! so a big one can't fill the memory. One that ended the server [`MAX_ATTEMPTS`] times
//! fails instead of being started again. The zip is kept in the exports
//! folder as `<id>.zip`, downloaded only with its owner's session, and deleted with its
//! row after [`KEEP_DAYS`]. Asking again replaces the last one at once.
//!
//! What's in it: [`build`]. How it's written: [`zipfile`], stored files: [`files`]. Entry
//! names: [`names`].

use std::path::PathBuf;
use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, header};
use sqlx::PgPool;
use time::OffsetDateTime;
use tokio_util::io::ReaderStream;
use uuid::Uuid;
use yapp_domain::UserId;
use yapp_protocol::account::ExportDto;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::RateLimitKind;

use crate::app::AppState;
use crate::error::AppError;
use crate::hub::Audience;

mod build;
mod files;
pub mod http;
mod names;
mod zipfile;

/// Days a finished export can be downloaded.
pub const KEEP_DAYS: i32 = 7;

/// How many times one export is started: again after a restart ended it, but not for ever.
const MAX_ATTEMPTS: i16 = 3;

/// Hours between one export asked for and the next.
pub const HOURS_BETWEEN: i32 = 24;

/// Where exports are built and kept, and how often the builder and the sweep look.
#[derive(Debug, Clone)]
pub struct ExportConfig {
    /// The exports folder (`--data-dir/exports` when serving). Only this module writes
    /// in it.
    pub dir: PathBuf,
    /// How often the builder looks for exports waiting (it's also woken when someone
    /// asks): picks up those a restart interrupted.
    pub every: Duration,
    /// How often expired exports and leftover files are removed.
    pub sweep_every: Duration,
    /// The most bytes of stored files one export holds; the rest are listed.
    pub files_cap: u64,
}

impl Default for ExportConfig {
    fn default() -> Self {
        Self {
            // Its own folder for each server, so tests' sweeps never meet.
            dir: std::env::temp_dir().join(format!("yapp-exports-{}", Uuid::now_v7())),
            every: Duration::from_secs(60),
            sweep_every: Duration::from_secs(3600),
            files_cap: 2 * 1024 * 1024 * 1024,
        }
    }
}

/// A row of `account_exports`.
#[derive(sqlx::FromRow)]
struct Row {
    state: String,
    requested_at: OffsetDateTime,
    size: Option<i64>,
    ready_at: Option<OffsetDateTime>,
    expires_at: Option<OffsetDateTime>,
}

impl Row {
    fn dto(self) -> ExportDto {
        let requested_at = self.requested_at;
        match (
            self.state.as_str(),
            self.size,
            self.ready_at,
            self.expires_at,
        ) {
            ("ready", Some(size), Some(ready_at), Some(expires_at)) => ExportDto::Ready {
                requested_at,
                ready_at,
                expires_at,
                size: size.try_into().unwrap_or(0),
            },
            ("failed", ..) => ExportDto::Failed { requested_at },
            _ => ExportDto::Building { requested_at },
        }
    }
}

/// The columns a [`Row`] reads.
macro_rules! columns {
    () => {
        "state, requested_at, size, ready_at, expires_at"
    };
}

/// `user` asks for an export, with their `password`. It's built in the background.
pub async fn request(
    state: &AppState,
    user: UserId,
    password: &str,
) -> Result<ExportDto, AppError> {
    super::check_password(&state.pool, user, password).await?;
    let mut tx = state.pool.begin().await?;
    // The last one asked for, and how many seconds until another may be (none or
    // negative: now). Locked, so two at once can't both pass.
    let last: Option<(Uuid, String, i64)> = sqlx::query_as(
        "SELECT id, state, ceil(extract(epoch FROM requested_at \
             + make_interval(hours => $2) - now()))::bigint \
         FROM account_exports WHERE user_id = $1 FOR UPDATE",
    )
    .bind(user.as_uuid())
    .bind(HOURS_BETWEEN)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((_, state_was, wait)) = &last
        && state_was != "failed"
        && *wait > 0
    {
        state
            .rate_limit_hits
            .record(user, RateLimitKind::Export, OffsetDateTime::now_utc());
        return Err(AppError::RateLimited {
            retry_after_s: u64::try_from(*wait).unwrap_or(1),
            limit: Some(RateLimitKind::Export),
        });
    }
    let row: Row = sqlx::query_as(concat!(
        "INSERT INTO account_exports (id, user_id) VALUES ($1, $2) \
         ON CONFLICT (user_id) DO UPDATE SET id = EXCLUDED.id, requested_at = now(), \
             state = 'building', attempts = 0, size = NULL, ready_at = NULL, expires_at = NULL \
         RETURNING ",
        columns!(),
        ""
    ))
    .bind(Uuid::now_v7())
    .bind(user.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    if let Some((old, ..)) = last {
        remove_file(&state.config.exports.dir, old).await;
    }
    state.exports_wake.notify_one();
    tracing::info!(%user, "export asked for");
    Ok(row.dto())
}

/// `user`'s latest export, if any; an expired one is none.
pub async fn current(pool: &PgPool, user: UserId) -> Result<Option<ExportDto>, AppError> {
    let row: Option<Row> = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM account_exports WHERE user_id = $1 \
         AND (expires_at IS NULL OR expires_at > now())"
    ))
    .bind(user.as_uuid())
    .fetch_optional(pool)
    .await?;
    Ok(row.map(Row::dto))
}

/// `user`'s ready export, as a download. Anyone else's never: the row is found by the
/// session's own user. Not cached anywhere on the way.
pub async fn download(state: &AppState, user: UserId) -> Result<(HeaderMap, Body), AppError> {
    let row: Option<(Uuid, i64, OffsetDateTime)> = sqlx::query_as(
        "SELECT id, size, ready_at FROM account_exports \
         WHERE user_id = $1 AND state = 'ready' AND expires_at > now()",
    )
    .bind(user.as_uuid())
    .fetch_optional(&state.pool)
    .await?;
    let (id, size, ready_at) = row.ok_or(AppError::NotFound)?;
    let file = match tokio::fs::File::open(zip_path(&state.config.exports.dir, id)).await {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(AppError::NotFound),
        Err(e) => return Err(AppError::Internal(e.into())),
    };
    let mut headers = HeaderMap::new();
    let value = |s: &str| HeaderValue::from_str(s).map_err(|e| AppError::Internal(e.into()));
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    headers.insert(header::CONTENT_LENGTH, value(&size.to_string())?);
    headers.insert(
        header::CONTENT_DISPOSITION,
        value(&format!(
            "attachment; filename=\"yapp-export-{}.zip\"",
            ready_at.date()
        ))?,
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok((headers, Body::from_stream(ReaderStream::new(file))))
}

/// `user`'s export goes, row and file (their account is being emptied).
pub(crate) async fn remove_for(
    conn: &mut sqlx::PgConnection,
    user: UserId,
) -> Result<Vec<Uuid>, AppError> {
    Ok(
        sqlx::query_scalar("DELETE FROM account_exports WHERE user_id = $1 RETURNING id")
            .bind(user.as_uuid())
            .fetch_all(&mut *conn)
            .await?,
    )
}

/// Remove export `id`'s zip, if it's there.
pub(crate) async fn remove_file(dir: &std::path::Path, id: Uuid) {
    match tokio::fs::remove_file(zip_path(dir, id)).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!(error = %e, export = %id, "removing an export's file failed");
        }
        _ => {}
    }
}

fn zip_path(dir: &std::path::Path, id: Uuid) -> PathBuf {
    dir.join(format!("{id}.zip"))
}

/// Build exports as they're asked for, and sweep expired ones, until shutdown. One task:
/// one export at a time, and the sweep never meets a build half done.
pub fn spawn_job(state: AppState) {
    tokio::spawn(async move {
        let config = state.config.exports.clone();
        let mut look = tokio::time::interval(config.every);
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut sweep_tick = tokio::time::interval(config.sweep_every);
        sweep_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = look.tick() => {}
                () = state.exports_wake.notified() => {}
                _ = sweep_tick.tick() => {
                    if let Err(e) = sweep(&state).await {
                        tracing::warn!(error = %e, "sweeping exports failed");
                    }
                    continue;
                }
                () = state.shutdown.cancelled() => return,
            }
            if let Err(e) = build_waiting(&state).await {
                tracing::warn!(error = %e, "building exports failed");
            }
        }
    });
}

/// Build every export waiting, oldest first.
async fn build_waiting(state: &AppState) -> Result<(), AppError> {
    loop {
        // Counted before it starts: a build that ends the server can't say so after.
        let next: Option<(Uuid, Uuid, i16)> = sqlx::query_as(
            "UPDATE account_exports SET attempts = attempts + 1 WHERE id = \
             (SELECT id FROM account_exports WHERE state = 'building' \
              ORDER BY requested_at LIMIT 1) RETURNING id, user_id, attempts",
        )
        .fetch_optional(&state.pool)
        .await?;
        let Some((id, user, attempt)) = next else {
            return Ok(());
        };
        let user = UserId::from_uuid(user);
        let built = match attempt <= MAX_ATTEMPTS {
            true => build::build(state, id, user).await,
            false => Err(AppError::Internal(anyhow::anyhow!(
                "started {MAX_ATTEMPTS} times and never finished"
            ))),
        };
        finish(state, id, user, built).await?;
    }
}

/// Record how building export `id` went (its zip's size, if it was `built`), and tell
/// `user`'s devices.
async fn finish(
    state: &AppState,
    id: Uuid,
    user: UserId,
    built: Result<u64, AppError>,
) -> Result<(), AppError> {
    let row: Option<Row> = match &built {
        Ok(size) => {
            sqlx::query_as(concat!(
                "UPDATE account_exports SET state = 'ready', size = $2, ready_at = now(), \
                     expires_at = now() + make_interval(days => $3) \
                 WHERE id = $1 AND state = 'building' RETURNING ",
                columns!(),
                ""
            ))
            .bind(id)
            .bind(i64::try_from(*size).unwrap_or(i64::MAX))
            .bind(KEEP_DAYS)
            .fetch_optional(&state.pool)
            .await?
        }
        Err(e) => {
            tracing::warn!(error = %e, export = %id, "building an export failed");
            sqlx::query_as(concat!(
                "UPDATE account_exports SET state = 'failed' \
                 WHERE id = $1 AND state = 'building' RETURNING ",
                columns!(),
                ""
            ))
            .bind(id)
            .fetch_optional(&state.pool)
            .await?
        }
    };
    let Some(row) = row else {
        // Replaced or removed while it was built: its file is no one's.
        remove_file(&state.config.exports.dir, id).await;
        return Ok(());
    };
    if built.is_ok() {
        tracing::info!(%user, export = %id, "export ready");
    }
    let frame = ServerFrame::AccountExport(row.dto());
    state.hub.send_to_user_as(user, &frame, Audience::Account);
    Ok(())
}

/// Remove expired exports and old failed ones, then any file in the folder that isn't
/// a ready export's (one a crash or a replaced export left).
async fn sweep(state: &AppState) -> Result<(), AppError> {
    let gone: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM account_exports WHERE (state = 'ready' AND expires_at <= now()) \
         OR (state <> 'ready' AND requested_at <= now() - make_interval(days => $1)) \
         RETURNING id",
    )
    .bind(KEEP_DAYS)
    .fetch_all(&state.pool)
    .await?;
    if !gone.is_empty() {
        tracing::info!(removed = gone.len(), "expired exports removed");
    }
    let ready: std::collections::HashSet<Uuid> =
        sqlx::query_scalar("SELECT id FROM account_exports WHERE state = 'ready'")
            .fetch_all(&state.pool)
            .await?
            .into_iter()
            .collect();
    let dir = &state.config.exports.dir;
    let mut entries = match tokio::fs::read_dir(dir).await {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(AppError::Internal(e.into())),
    };
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|e| AppError::Internal(e.into()))?
    {
        let name = entry.file_name();
        let Some((stem, ext)) = name.to_str().and_then(|n| n.rsplit_once('.')) else {
            continue;
        };
        // Only files this module makes; anything else in the folder is left alone.
        let Ok(id) = Uuid::parse_str(stem) else {
            continue;
        };
        let keep = ext == "zip" && ready.contains(&id);
        if !keep
            && matches!(ext, "zip" | "part" | "files")
            && let Err(e) = tokio::fs::remove_file(entry.path()).await
        {
            tracing::warn!(error = %e, export = %id, "removing an export's file failed");
        }
    }
    Ok(())
}
