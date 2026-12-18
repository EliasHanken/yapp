//! Crash reports (beta slice 8, docs/plans/2026-12-18-beta-slice8.md, T68): apps send a
//! report of their own crash after the person agreed; the server keeps it without who
//! sent it, scrubbed again, for 90 days, and the operator reads them grouped by
//! fingerprint with `yapp-server admin crashes`. No HTTP route reads them.

use std::collections::HashMap;
use std::time::Instant;

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use serde_json::Value;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};
use yapp_crash::scrub::{Machine, scrub_frame, scrub_text};
use yapp_domain::UserId;
use yapp_protocol::crash::{
    CrashKind, CrashReportRequest, MAX_CRASH_ARCH_CHARS, MAX_CRASH_FRAME_CHARS, MAX_CRASH_FRAMES,
    MAX_CRASH_LOCATION_CHARS, MAX_CRASH_OS_CHARS, MAX_CRASH_SUMMARY_CHARS, MAX_CRASH_VERSION_CHARS,
};
use yapp_protocol::http::RateLimitKind;

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::http::json_error;

/// How long a report is kept.
pub const KEEP: Duration = Duration::days(90);
/// Longest thread name, in characters.
const MAX_THREAD_CHARS: usize = 64;
/// How often old reports are swept.
const SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// `POST /v1/crash-reports`.
pub async fn file_crash_report(
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<CrashReportRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(req) = body.map_err(json_error)?;
    // The account is needed only for its limits: nothing about it is kept.
    let user = session.user.id;
    state.limit(RateLimitKind::CrashReports, user)?;
    let report = checked(req)?;
    // The same crash again from the same account today: counted on the report kept,
    // spending neither the account's day nor the server's.
    if let Some(id) = state.crash_reports_seen.kept(user, &report.fingerprint) {
        count_repeat(&state.pool, id).await?;
        return Ok(StatusCode::NO_CONTENT);
    }
    // Only a report that will be kept spends a day's place: the account's first, so one
    // account can't spend the server's whole day, then the server's.
    let limited = |retry: crate::auth::RetryAfter| {
        state
            .rate_limit_hits
            .record(user, RateLimitKind::CrashReports, OffsetDateTime::now_utc());
        AppError::RateLimited {
            retry_after_s: retry.0,
            limit: Some(RateLimitKind::CrashReports),
        }
    };
    state
        .crash_report_daily
        .check(&user.to_string())
        .map_err(limited)?;
    state.crash_report_ceiling.check("all").map_err(limited)?;
    let id = store(&state.pool, &report).await?;
    state.crash_reports_seen.keep(user, &report.fingerprint, id);
    Ok(StatusCode::NO_CONTENT)
}

/// Which crashes each account sent today, and the report each was kept as: in memory
/// only, so nothing stored links a report to an account.
#[derive(Debug, Default)]
pub struct Seen {
    kept: std::sync::Mutex<HashMap<(UserId, String), (i64, Instant)>>,
}

/// Most crashes remembered: past it, the oldest are forgotten (and a repeat of one is
/// then kept again, within the limits).
const SEEN_MAX: usize = 10_000;
const DAY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

impl Seen {
    /// The report `user`'s crash `fingerprint` was kept as today, if it was.
    fn kept(&self, user: UserId, fingerprint: &str) -> Option<i64> {
        let kept = self.kept.lock().unwrap_or_else(|p| p.into_inner());
        kept.get(&(user, fingerprint.to_owned()))
            .filter(|(_, at)| at.elapsed() < DAY)
            .map(|(id, _)| *id)
    }

    fn keep(&self, user: UserId, fingerprint: &str, id: i64) {
        let mut kept = self.kept.lock().unwrap_or_else(|p| p.into_inner());
        kept.retain(|_, (_, at)| at.elapsed() < DAY);
        if kept.len() >= SEEN_MAX
            && let Some(oldest) = kept
                .iter()
                .min_by_key(|(_, (_, at))| *at)
                .map(|(k, _)| k.clone())
        {
            kept.remove(&oldest);
        }
        kept.insert((user, fingerprint.to_owned()), (id, Instant::now()));
    }
}

/// One more of report `id`'s crash, from the same account.
async fn count_repeat(pool: &PgPool, id: i64) -> Result<(), AppError> {
    sqlx::query("UPDATE crash_reports SET repeats = repeats + 1 WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// `req` within its limits and scrubbed again, or why not. A modified app's report is
/// held to the same rules as ours.
pub fn checked(req: CrashReportRequest) -> Result<CrashReportRequest, AppError> {
    let invalid = |why: &str| AppError::InvalidRequest(why.into());
    let short = |text: &str, max: usize| text.chars().count() <= max;
    let plain = |text: &str, extra: &[char]| {
        !text.is_empty()
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || extra.contains(&c))
    };
    if !short(&req.app_version, MAX_CRASH_VERSION_CHARS)
        || !plain(&req.app_version, &['.', '-', '+'])
    {
        return Err(invalid("app_version is a version, at most 32 characters"));
    }
    if !short(&req.os, MAX_CRASH_OS_CHARS) || !plain(&req.os, &['.', '-', '_', ' ']) {
        return Err(invalid("os is a name and version, at most 64 characters"));
    }
    if !short(&req.arch, MAX_CRASH_ARCH_CHARS) || !plain(&req.arch, &['_']) {
        return Err(invalid("arch is an architecture, at most 16 characters"));
    }
    if req.fingerprint.len() != 16
        || !req
            .fingerprint
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    {
        return Err(invalid("fingerprint is 16 lowercase hex digits"));
    }
    if !short(&req.summary, MAX_CRASH_SUMMARY_CHARS)
        || req
            .location
            .as_deref()
            .is_some_and(|l| !short(l, MAX_CRASH_LOCATION_CHARS))
        || req
            .thread
            .as_deref()
            .is_some_and(|t| !short(t, MAX_THREAD_CHARS))
    {
        return Err(invalid("summary, location or thread is too long"));
    }
    if req.frames.len() > MAX_CRASH_FRAMES
        || req.frames.iter().any(|f| !short(f, MAX_CRASH_FRAME_CHARS))
    {
        return Err(invalid("at most 64 frames of at most 300 characters"));
    }
    // One line each, with no control characters (ESC, CR, LF, C1): they would reach the
    // operator's terminal through `admin crashes`. A tab is let through as a space.
    let one_line = |text: &str| !text.chars().any(|c| c.is_control() && c != '\t');
    let texts = [
        Some(req.summary.as_str()),
        req.location.as_deref(),
        req.thread.as_deref(),
    ];
    if !texts.into_iter().flatten().all(one_line) || !req.frames.iter().all(|f| one_line(f)) {
        return Err(invalid(
            "summary, location, thread and frames are one line each",
        ));
    }
    let scrub = |text: &str| scrub_text(text, &Machine::none());
    Ok(CrashReportRequest {
        summary: scrub(&req.summary),
        location: req.location.as_deref().map(scrub),
        thread: req.thread.as_deref().map(scrub),
        frames: req
            .frames
            .iter()
            .map(|f| scrub_frame(f, &Machine::none()))
            .collect(),
        ..req
    })
}

/// Keep `report`: its parsed and scrubbed form, nothing about who sent it. Returns its id.
pub async fn store(pool: &PgPool, report: &CrashReportRequest) -> Result<i64, AppError> {
    let body = serde_json::to_value(report)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("encoding a crash report: {e}")))?;
    Ok(sqlx::query_scalar(
        "INSERT INTO crash_reports (app_version, os, arch, kind, fingerprint, body)
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
    )
    .bind(&report.app_version)
    .bind(&report.os)
    .bind(&report.arch)
    .bind(report.kind.as_str())
    .bind(&report.fingerprint)
    .bind(body)
    .fetch_one(pool)
    .await?)
}

/// Forget reports received [`KEEP`] before `now`. Returns how many.
pub async fn sweep(pool: &PgPool, now: OffsetDateTime) -> Result<u64, AppError> {
    Ok(
        sqlx::query("DELETE FROM crash_reports WHERE received_at <= $1")
            .bind(now - KEEP)
            .execute(pool)
            .await?
            .rows_affected(),
    )
}

/// Sweep old reports now and then every hour, until shutdown.
pub fn spawn_sweeper(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(SWEEP_EVERY);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            match sweep(&state.pool, OffsetDateTime::now_utc()).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(swept = n, "forgot old crash reports"),
                Err(e) => tracing::warn!(error = %e, "sweeping crash reports failed"),
            }
        }
    });
}

/// One bug's reports, for `admin crashes`.
#[derive(Debug, Clone, PartialEq)]
pub struct CrashGroup {
    pub fingerprint: String,
    /// Reports kept, plus the repeats counted on them.
    pub count: i64,
    pub first_seen: OffsetDateTime,
    pub last_seen: OffsetDateTime,
    pub versions: Vec<String>,
    /// The newest report, as kept.
    pub latest: Value,
}

/// Which reports `admin crashes` lists.
#[derive(Debug, Clone, Default)]
pub struct CrashFilter {
    pub since: Option<OffsetDateTime>,
    pub version: Option<String>,
    pub kind: Option<CrashKind>,
}

/// The reports matching `filter`, one group per fingerprint, most recently seen first.
pub async fn groups(pool: &PgPool, filter: &CrashFilter) -> Result<Vec<CrashGroup>, AppError> {
    type Row = (
        String,
        i64,
        OffsetDateTime,
        OffsetDateTime,
        Vec<String>,
        Value,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT fingerprint, count(*) + sum(repeats), min(received_at), max(received_at),
                array_agg(DISTINCT app_version ORDER BY app_version),
                (array_agg(body ORDER BY received_at DESC, id DESC))[1]
         FROM crash_reports
         WHERE ($1::timestamptz IS NULL OR received_at >= $1)
           AND ($2::text IS NULL OR app_version = $2)
           AND ($3::text IS NULL OR kind = $3)
         GROUP BY fingerprint
         ORDER BY max(received_at) DESC, fingerprint",
    )
    .bind(filter.since)
    .bind(filter.version.as_deref())
    .bind(filter.kind.map(CrashKind::as_str))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(fingerprint, count, first_seen, last_seen, versions, latest)| CrashGroup {
                fingerprint,
                count,
                first_seen,
                last_seen,
                versions,
                latest,
            },
        )
        .collect())
}

/// Forget every report with `fingerprint` (a fixed bug). Returns how many.
pub async fn delete_group(pool: &PgPool, fingerprint: &str) -> Result<u64, AppError> {
    Ok(
        sqlx::query("DELETE FROM crash_reports WHERE fingerprint = $1")
            .bind(fingerprint)
            .execute(pool)
            .await?
            .rows_affected(),
    )
}

/// `7d`, `24h` or `30m` as a length of time.
pub fn parse_age(text: &str) -> Result<Duration, String> {
    let bad = || format!("{text:?}: give a number and d, h or m, like 7d");
    let (number, unit) = text.split_at(text.len().saturating_sub(1));
    let n: i64 = number.parse().map_err(|_| bad())?;
    match unit {
        "d" => Ok(Duration::days(n)),
        "h" => Ok(Duration::hours(n)),
        "m" => Ok(Duration::minutes(n)),
        _ => Err(bad()),
    }
}

/// `panic` or `native`.
pub fn parse_kind(text: &str) -> Result<CrashKind, String> {
    match text {
        "panic" => Ok(CrashKind::Panic),
        "native" => Ok(CrashKind::Native),
        _ => Err(format!("{text:?}: the kind is panic or native")),
    }
}

/// How many of a group's top frames `admin crashes` lists.
const FRAMES_LISTED: usize = 3;

/// `groups` as `admin crashes` prints them: per group, its count, when, which versions,
/// then the newest report's summary and top frames.
pub fn describe(groups: &[CrashGroup]) -> String {
    use std::fmt::Write as _;
    // Every stored field is shown escaped: a row from any version can't move the cursor,
    // forge a line or hide text on the operator's terminal.
    let safe = |text: &str| terminal_safe(text);
    if groups.is_empty() {
        return "No crash reports.\n".into();
    }
    let date = |at: OffsetDateTime| {
        at.format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default()
    };
    let mut out = String::new();
    for g in groups {
        let text = |field: &str| safe(g.latest.get(field).and_then(Value::as_str).unwrap_or(""));
        let _ = writeln!(
            out,
            "{}  {}× {}  {} – {}  versions {}",
            safe(&g.fingerprint),
            g.count,
            text("kind"),
            date(g.first_seen),
            date(g.last_seen),
            safe(&g.versions.join(", "))
        );
        let _ = writeln!(out, "    {}", text("summary"));
        if let Some(at) = g.latest.get("location").and_then(Value::as_str) {
            let _ = writeln!(out, "    at {}", safe(at));
        }
        let frames = g.latest.get("frames").and_then(Value::as_array);
        for frame in frames.into_iter().flatten().take(FRAMES_LISTED) {
            let _ = writeln!(out, "      {}", safe(frame.as_str().unwrap_or("")));
        }
    }
    out
}

/// A report in full for `admin crashes --show`: pretty JSON, each line terminal-safe
/// (JSON leaves DEL, C1 controls and bidi overrides as they are).
pub fn show(report: &Value) -> String {
    let json = serde_json::to_string_pretty(report).unwrap_or_default();
    let lines: Vec<String> = json.lines().map(terminal_safe).collect();
    lines.join("\n") + "\n"
}

/// `text` with every control, bidi and invisible formatting character written as an
/// escape (`\u{1b}`, `\n`), so printing it can't drive a terminal.
fn terminal_safe(text: &str) -> String {
    text.chars()
        .map(|c| {
            let unseen = c.is_control()
                || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
                    | '\u{2060}'..='\u{2069}' | '\u{FEFF}');
            if unseen {
                c.escape_unicode().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> CrashReportRequest {
        CrashReportRequest {
            app_version: "0.0.3".into(),
            os: "macos 15.2".into(),
            arch: "aarch64".into(),
            kind: CrashKind::Panic,
            fingerprint: "8f3c1e0a9b2d4c17".into(),
            summary: "called `Option::unwrap()` on a `None` value".into(),
            location: Some("apps/desktop-gpui/src/message_list.rs:412:31".into()),
            thread: Some("main".into()),
            frames: vec!["yapp_gpui::shell::Shell::select_channel".into()],
        }
    }

    #[test]
    fn a_good_report_passes_unchanged() {
        assert_eq!(checked(request()).ok(), Some(request()));
    }

    #[test]
    fn shapes_outside_the_limits_are_refused() {
        let cases: Vec<fn(&mut CrashReportRequest)> = vec![
            |r| r.fingerprint = "8F3C1E0A9B2D4C17".into(),
            |r| r.fingerprint = "8f3c".into(),
            |r| r.app_version = "0.0.3; drop table".into(),
            |r| r.os = String::new(),
            |r| r.arch = "x".repeat(17),
            |r| r.summary = "x".repeat(301),
            |r| r.frames = vec!["f".into(); 65],
            |r| r.frames = vec!["f".repeat(301)],
            |r| r.thread = Some("t".repeat(65)),
        ];
        for (i, change) in cases.into_iter().enumerate() {
            let mut r = request();
            change(&mut r);
            assert!(checked(r).is_err(), "case {i}");
        }
    }

    #[test]
    fn ages_and_kinds_read_as_the_cli_takes_them() {
        assert_eq!(parse_age("7d"), Ok(Duration::days(7)));
        assert_eq!(parse_age("24h"), Ok(Duration::hours(24)));
        assert!(parse_age("7").is_err());
        assert!(parse_age("d").is_err());
        assert_eq!(parse_kind("native"), Ok(CrashKind::Native));
        assert!(parse_kind("unknown").is_err());
    }

    #[test]
    fn a_group_reads_as_count_versions_summary_and_frames() {
        let at = OffsetDateTime::UNIX_EPOCH;
        let group = CrashGroup {
            fingerprint: "8f3c1e0a9b2d4c17".into(),
            count: 3,
            first_seen: at,
            last_seen: at,
            versions: vec!["0.0.2".into(), "0.0.3".into()],
            latest: serde_json::to_value(request()).unwrap_or_default(),
        };
        let text = describe(&[group]);
        assert!(text.starts_with("8f3c1e0a9b2d4c17  3× panic"), "{text}");
        assert!(text.contains("versions 0.0.2, 0.0.3"), "{text}");
        assert!(
            text.contains("    called `Option::unwrap()` on a `None` value"),
            "{text}"
        );
        assert!(
            text.contains("at apps/desktop-gpui/src/message_list.rs:412:31"),
            "{text}"
        );
        assert!(
            text.contains("      yapp_gpui::shell::Shell::select_channel"),
            "{text}"
        );
        assert_eq!(describe(&[]), "No crash reports.\n");
    }

    #[test]
    fn describe_shows_control_characters_escaped() {
        let mut latest = serde_json::to_value(request()).unwrap_or_default();
        latest["summary"] = Value::from("ok\u{1b}]8;;http://x\u{7}\rforged\nrow\u{202E}");
        latest["frames"] = Value::from(vec!["f\u{9b}2J"]);
        let group = CrashGroup {
            fingerprint: "8f3c1e0a9b2d4c17".into(),
            count: 1,
            first_seen: OffsetDateTime::UNIX_EPOCH,
            last_seen: OffsetDateTime::UNIX_EPOCH,
            versions: vec!["0.0.3".into()],
            latest,
        };
        let text = describe(std::slice::from_ref(&group));
        assert!(
            text.contains(r"ok\u{1b}]8;;http://x\u{7}\u{d}forged\u{a}row\u{202e}"),
            "{text}"
        );
        assert!(text.contains(r"f\u{9b}2J"), "{text}");
        assert!(!text.chars().any(|c| c.is_control() && c != '\n'), "{text}");
        assert_eq!(text.lines().count(), 4, "no forged rows: {text}");
        let full = show(&group.latest);
        assert!(!full.chars().any(|c| c.is_control() && c != '\n'), "{full}");
        assert!(full.contains(r"\u{9b}"), "{full}");
    }
}
