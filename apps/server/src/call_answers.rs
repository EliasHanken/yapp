//! "How was the call?" (docs/plans/2026-12-27-how-was-the-call.md, T171): apps send what
//! someone pressed after a call. The server only counts it, by day, app version and system,
//! without who sent it, for 90 days. The operator reads the counts with
//! `yapp-server admin call-answers`; no HTTP route reads them.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use sqlx::PgPool;
use time::{Date, Duration, OffsetDateTime};
use yapp_protocol::call_answers::CallAnswerRequest;
use yapp_protocol::http::RateLimitKind;

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::http::json_error;

/// How long a day's answers are kept.
pub const KEEP: Duration = Duration::days(90);
/// How often old answers are swept.
const SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// `POST /v1/call-answers`.
pub async fn take_call_answer(
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<CallAnswerRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(req) = body.map_err(json_error)?;
    // The account is needed only for its limit: nothing about it is kept.
    state.limit(RateLimitKind::CallAnswers, session.user.id)?;
    check(&req)?;
    count(&state.pool, &req, OffsetDateTime::now_utc().date()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The systems the app is made for, as it names them.
const SYSTEMS: [&str; 3] = ["macos", "windows", "linux"];

/// Whether `req`'s texts are a version and a system of the app's. They're kept, and reach
/// the operator's terminal, so no other word gets in.
fn check(req: &CallAnswerRequest) -> Result<(), AppError> {
    let invalid = |why: &str| Err(AppError::InvalidRequest(why.into()));
    if !is_version(&req.app_version) {
        return invalid("app_version is three numbers, such as 0.0.10");
    }
    if !SYSTEMS.contains(&req.os.as_str()) {
        return invalid("os is macos, windows or linux");
    }
    Ok(())
}

/// `0.0.10`: three numbers of at most 4 digits.
fn is_version(text: &str) -> bool {
    let number =
        |part: &str| (1..=4).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit());
    text.split('.').count() == 3 && text.split('.').all(number)
}

/// One more who said this on `day`.
async fn count(pool: &PgPool, req: &CallAnswerRequest, day: Date) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO call_answers AS a (day, answer, app_version, os) VALUES ($1, $2, $3, $4)
         ON CONFLICT (day, answer, app_version, os) DO UPDATE SET count = a.count + 1",
    )
    .bind(day)
    .bind(req.answer.as_str())
    .bind(&req.app_version)
    .bind(&req.os)
    .execute(pool)
    .await?;
    Ok(())
}

/// Forget the days that are [`KEEP`] or more before `now`. Returns how many counts went.
pub async fn sweep(pool: &PgPool, now: OffsetDateTime) -> Result<u64, AppError> {
    Ok(sqlx::query("DELETE FROM call_answers WHERE day <= $1")
        .bind((now - KEEP).date())
        .execute(pool)
        .await?
        .rows_affected())
}

/// Sweep old answers now and then every hour, until shutdown.
pub fn spawn_sweeper(state: AppState) {
    // Detached on purpose: it ends with the server.
    tokio::spawn(async move {
        let mut every = tokio::time::interval(SWEEP_EVERY);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            match sweep(&state.pool, OffsetDateTime::now_utc()).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(swept = n, "forgot old answers about calls"),
                Err(e) => tracing::warn!(error = %e, "sweeping answers about calls failed"),
            }
        }
    });
}

/// What people with one version on one system said.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Tally {
    pub app_version: String,
    pub os: String,
    pub good: i64,
    pub bad_sound: i64,
}

/// The answers of the last `age` (all that are kept without one), those with most bad sound
/// first. An answer has only its day, so the first day counts whole.
pub async fn tallies(
    pool: &PgPool,
    age: Option<Duration>,
    now: OffsetDateTime,
) -> Result<Vec<Tally>, AppError> {
    Ok(sqlx::query_as(
        "SELECT app_version, os,
                coalesce(sum(count) FILTER (WHERE answer = 'good'), 0)::bigint AS good,
                coalesce(sum(count) FILTER (WHERE answer = 'poor'), 0)::bigint AS bad_sound
         FROM call_answers
         WHERE $1::date IS NULL OR day >= $1
         GROUP BY app_version, os
         ORDER BY bad_sound DESC, good DESC, app_version, os",
    )
    .bind(age.map(|age| (now - age).date()))
    .fetch_all(pool)
    .await?)
}

/// `tallies` as `admin call-answers` prints them: everyone's together, then a line for each
/// version and system.
pub fn describe(tallies: &[Tally]) -> String {
    use std::fmt::Write as _;
    if tallies.is_empty() {
        return "No answers about calls.\n".into();
    }
    let good: i64 = tallies.iter().map(|t| t.good).sum();
    let bad: i64 = tallies.iter().map(|t| t.bad_sound).sum();
    let answers = match good + bad {
        1 => "1 answer".to_owned(),
        many => format!("{many} answers"),
    };
    let mut out = format!("{answers}: {good} good, {bad} bad sound\n");
    for t in tallies {
        let _ = writeln!(
            out,
            "    YAPP {} on {}: {} good, {} bad sound",
            t.app_version, t.os, t.good, t.bad_sound
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_operator_reads_everyones_answers_and_then_each_versions() {
        let tally = |version: &str, os: &str, good, bad_sound| Tally {
            app_version: version.into(),
            os: os.into(),
            good,
            bad_sound,
        };
        let text = describe(&[
            tally("0.0.10", "windows", 2, 3),
            tally("0.0.10", "macos", 7, 0),
        ]);
        assert_eq!(
            text,
            "12 answers: 9 good, 3 bad sound\n\
             \x20   YAPP 0.0.10 on windows: 2 good, 3 bad sound\n\
             \x20   YAPP 0.0.10 on macos: 7 good, 0 bad sound\n"
        );
        assert_eq!(describe(&[]), "No answers about calls.\n");
    }
}
