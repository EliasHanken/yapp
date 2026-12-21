//! An app's log, for its developer (Connect slice 2, threat T75): each attempt at
//! sending its bot an event and what became of it, and each request of its bot's that
//! the bot API refused. Metadata only: the event's type or the route's template, the
//! outcome, the status, a coarse word for why, latency, which try. Never a body, a
//! message, a header, a URL, a channel or message id, or a secret, and the table's
//! checks hold every text column to that.
//!
//! **Coarse words.** A network failure is one of `unreachable` (no connection: refused,
//! filtered, or no route, all alike), `tls`, or `timeout` (connected, but no answer in
//! time), so the log plus test events can't tell a closed port from a filtered one.
//!
//! Kept [`KEEP`], and at most [`ROWS_PER_APP`] rows an app, by [`spawn_sweeper`].

use std::time::Duration;

use sqlx::{FromRow, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{AppId, InstallationId, UserId, WorkspaceId};
use yapp_protocol::apps::{AppLogEntryDto, AppLogKind, AppLogOutcome, AppLogResponse};

use crate::app::AppState;
use crate::error::AppError;

/// How long rows are kept.
pub const KEEP: Duration = Duration::from_secs(3 * 24 * 60 * 60);
/// Rows kept an app, newest first.
pub const ROWS_PER_APP: i64 = 500;
/// Rows a page.
pub const PAGE: i64 = 50;
/// How often old rows are pruned.
pub const SWEEP_EVERY: Duration = Duration::from_secs(60);

/// What became of an event, or of a bot's request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Delivered,
    Failed,
    Dropped,
    DeadLetter,
    Refused,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Outcome::Delivered => "delivered",
            Outcome::Failed => "failed",
            Outcome::Dropped => "dropped",
            Outcome::DeadLetter => "dead_letter",
            Outcome::Refused => "refused",
        }
    }
}

/// Why an attempt at an event failed, or why it stopped, as the log says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// No connection: refused, filtered, no route, or a name that didn't resolve.
    Unreachable,
    /// The TLS handshake failed.
    Tls,
    /// Connected, but no answer within the timeout.
    Timeout,
    /// The address guard refused it (T33), or the port isn't allowed (T74).
    Blocked,
    /// The webhook answered with a status other than `2xx`.
    Http(u16),
    /// The bot gateway sent it and the bot didn't ack in time.
    NotAcked,
    /// Its app has no webhook secret this server can open.
    NoSecret,
    /// The event couldn't be read or written out (the server's fault).
    Unreadable,
    /// Anything else on the way.
    Failed,
    /// The installation may no longer receive it: disabled, paused, killed, the scope or
    /// subscription gone, or the bot can't read the channel any more.
    NotAllowed,
    /// Still failing, or never fetched, a day after it was first tried or queued.
    Expired,
}

impl Problem {
    pub fn word(self) -> &'static str {
        match self {
            Problem::Unreachable => "unreachable",
            Problem::Tls => "tls",
            Problem::Timeout => "timeout",
            Problem::Blocked => "blocked",
            Problem::Http(s) => match s {
                300..=399 => "http_3xx",
                400..=499 => "http_4xx",
                500..=599 => "http_5xx",
                _ => "http_other",
            },
            Problem::NotAcked => "not_acked",
            Problem::NoSecret => "no_secret",
            Problem::Unreadable => "unreadable",
            Problem::Failed => "failed",
            Problem::NotAllowed => "not_allowed",
            Problem::Expired => "expired",
        }
    }

    fn status(self) -> Option<i16> {
        match self {
            Problem::Http(s) => i16::try_from(s).ok(),
            _ => None,
        }
    }
}

/// The event an attempt was at.
pub struct Attempted<'a> {
    pub app: Uuid,
    pub installation: Uuid,
    pub workspace: Uuid,
    /// Its type.
    pub event: &'a str,
    /// Which try, from 1; none for an event that never went out.
    pub attempt: Option<i32>,
    pub took: Option<Duration>,
}

/// Record what became of an event. A row that can't be written is logged and left out:
/// the log never holds up a delivery.
pub async fn delivery(
    pool: &PgPool,
    e: &Attempted<'_>,
    outcome: Outcome,
    problem: Option<Problem>,
) {
    if let Err(err) = write_delivery(pool, e, outcome, problem).await {
        tracing::warn!(error = %err, app = %e.app, "recording a delivery in the apps' log failed");
    }
}

async fn write_delivery(
    pool: &PgPool,
    e: &Attempted<'_>,
    outcome: Outcome,
    problem: Option<Problem>,
) -> anyhow::Result<()> {
    let latency = e
        .took
        .map(|t| i32::try_from(t.as_millis()).unwrap_or(i32::MAX));
    sqlx::query(
        "INSERT INTO app_log (app_id, installation_id, workspace_id, kind, what, outcome, \
         status, error, latency_ms, attempt) \
         VALUES ($1, $2, $3, 'delivery', $4, $5, $6, $7, $8, $9)",
    )
    .bind(e.app)
    .bind(e.installation)
    .bind(e.workspace)
    .bind(e.event)
    .bind(outcome.as_str())
    .bind(problem.and_then(Problem::status))
    .bind(problem.map(Problem::word))
    .bind(latency)
    .bind(e.attempt)
    .execute(pool)
    .await?;
    Ok(())
}

/// The bot whose request it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caller {
    pub installation: InstallationId,
    pub app: AppId,
    pub workspace: WorkspaceId,
}

/// A request the bot API refused.
pub struct Refusal<'a> {
    /// The method and route template: `POST /v1/bot/channels/{id}/messages`.
    pub route: &'a str,
    pub status: u16,
    /// Its error code (`missing_scope`), when it has one.
    pub code: Option<&'a str>,
    /// The scope it lacked, or the limit it hit.
    pub detail: Option<&'a str>,
}

/// Record that the bot API refused `caller`'s request, unless it has had its share of
/// rows this minute ([`crate::app::Config::app_log_api_errors`]): a bot hammering a
/// refusal costs one row now and then, not one a request.
pub async fn refused(state: &AppState, caller: Caller, r: &Refusal<'_>) {
    let key = format!("app_log:{}", caller.installation);
    if state.app_log_limiter.check(&key).is_err() {
        return;
    }
    let written = sqlx::query(
        "INSERT INTO app_log (app_id, installation_id, workspace_id, kind, what, outcome, \
         status, error, detail) VALUES ($1, $2, $3, 'api', $4, 'refused', $5, $6, $7)",
    )
    .bind(caller.app.as_uuid())
    .bind(caller.installation.as_uuid())
    .bind(caller.workspace.as_uuid())
    .bind(r.route)
    .bind(i16::try_from(r.status).ok())
    .bind(r.code)
    .bind(r.detail)
    .execute(&state.pool)
    .await;
    if let Err(e) = written {
        tracing::warn!(error = %e, app = %caller.app, "recording a bot API refusal failed");
    }
}

#[derive(FromRow)]
struct Row {
    id: i64,
    at: OffsetDateTime,
    kind: String,
    installation_id: Uuid,
    workspace_id: Uuid,
    workspace_name: Option<String>,
    what: String,
    outcome: String,
    status: Option<i16>,
    error: Option<String>,
    detail: Option<String>,
    latency_ms: Option<i32>,
    attempt: Option<i32>,
}

impl Row {
    fn into_dto(self) -> AppLogEntryDto {
        let kind = match self.kind.as_str() {
            "delivery" => AppLogKind::Delivery,
            "api" => AppLogKind::Api,
            _ => AppLogKind::Unknown,
        };
        let outcome = match self.outcome.as_str() {
            "delivered" => AppLogOutcome::Delivered,
            "failed" => AppLogOutcome::Failed,
            "dropped" => AppLogOutcome::Dropped,
            "dead_letter" => AppLogOutcome::DeadLetter,
            "refused" => AppLogOutcome::Refused,
            _ => AppLogOutcome::Unknown,
        };
        AppLogEntryDto {
            id: self.id,
            at: self.at,
            kind,
            installation_id: InstallationId::from_uuid(self.installation_id),
            workspace_id: WorkspaceId::from_uuid(self.workspace_id),
            workspace_name: self.workspace_name,
            what: self.what,
            outcome,
            status: self.status.and_then(|s| u16::try_from(s).ok()),
            error: self.error,
            detail: self.detail,
            latency_ms: self.latency_ms.and_then(|n| u32::try_from(n).ok()),
            attempt: self.attempt.and_then(|n| u32::try_from(n).ok()),
        }
    }
}

/// `developer`'s `app`'s log, newest first, [`PAGE`] rows before row `before` (from the
/// newest without it), only what went wrong with `errors_only`. A workspace's name only
/// where the developer is a member. To anyone else the app doesn't exist.
pub async fn page(
    pool: &PgPool,
    developer: UserId,
    app: AppId,
    before: Option<i64>,
    errors_only: bool,
) -> Result<AppLogResponse, AppError> {
    crate::apps::registry::ensure_developer(pool, developer, app).await?;
    let mut rows: Vec<Row> = sqlx::query_as(
        "SELECT l.id, l.at, l.kind, l.installation_id, l.workspace_id, \
         CASE WHEN m.user_id IS NOT NULL THEN w.name END AS workspace_name, \
         l.what, l.outcome, l.status, l.error, l.detail, l.latency_ms, l.attempt \
         FROM app_log l JOIN workspaces w ON w.id = l.workspace_id \
         LEFT JOIN memberships m ON m.workspace_id = l.workspace_id AND m.user_id = $2 \
         WHERE l.app_id = $1 AND ($3::bigint IS NULL OR l.id < $3) \
         AND (NOT $4 OR l.outcome <> 'delivered') \
         ORDER BY l.id DESC LIMIT $5",
    )
    .bind(app.as_uuid())
    .bind(developer.as_uuid())
    .bind(before)
    .bind(errors_only)
    .bind(PAGE + 1)
    .fetch_all(pool)
    .await?;
    let more = rows.len() > PAGE as usize;
    rows.truncate(PAGE as usize);
    let entries: Vec<AppLogEntryDto> = rows.into_iter().map(Row::into_dto).collect();
    let next_before = more.then(|| entries.last().map(|e| e.id)).flatten();
    Ok(AppLogResponse {
        entries,
        next_before,
    })
}

/// Delete rows older than [`KEEP`], and each app's beyond its newest [`ROWS_PER_APP`].
pub async fn prune(pool: &PgPool) -> anyhow::Result<u64> {
    let old = sqlx::query("DELETE FROM app_log WHERE at < now() - make_interval(secs => $1)")
        .bind(KEEP.as_secs_f64())
        .execute(pool)
        .await?
        .rows_affected();
    let over = sqlx::query(
        "DELETE FROM app_log l USING (SELECT id, row_number() OVER \
         (PARTITION BY app_id ORDER BY id DESC) AS n FROM app_log WHERE app_id IN \
         (SELECT app_id FROM app_log GROUP BY app_id HAVING count(*) > $1)) r \
         WHERE l.id = r.id AND r.n > $1",
    )
    .bind(ROWS_PER_APP)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(old + over)
}

/// Prune the log, and forget webhook secrets whose overlap is over
/// ([`crate::apps::secrets::forget_lapsed`]), every [`SWEEP_EVERY`], until the server
/// shuts down.
pub fn spawn_sweeper(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(SWEEP_EVERY);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            if let Err(e) = prune(&state.pool).await {
                tracing::warn!(error = %e, "pruning the apps' log failed");
            }
            if let Err(e) = crate::apps::secrets::forget_lapsed(&state.pool).await {
                tracing::warn!(error = %e, "forgetting lapsed webhook secrets failed");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_are_told_by_their_hundred() {
        let word = |s| Problem::Http(s).word();
        assert_eq!(
            [word(301), word(404), word(500), word(503), word(102)],
            ["http_3xx", "http_4xx", "http_5xx", "http_5xx", "http_other"]
        );
        assert_eq!(Problem::Http(500).status(), Some(500));
        assert_eq!(Problem::Timeout.status(), None);
    }

    /// Every word fits the table's check, so no insert fails on it.
    #[test]
    fn every_word_is_one_the_table_takes() {
        for p in [
            Problem::Unreachable,
            Problem::Tls,
            Problem::Timeout,
            Problem::Blocked,
            Problem::Http(999),
            Problem::NotAcked,
            Problem::NoSecret,
            Problem::Unreadable,
            Problem::Failed,
            Problem::NotAllowed,
            Problem::Expired,
        ] {
            let w = p.word();
            assert!(
                !w.is_empty()
                    && w.len() <= 40
                    && w.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
                "{w}"
            );
        }
    }
}
