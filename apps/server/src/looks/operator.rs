//! `yapp-server admin looks`: the looks people reported, for whoever runs the server, and
//! taking one away, giving a workspace another name, or allowing both again. The app has no
//! page for the server's own reports yet.
//!
//! The command is another program than the server, so it leaves word in the database that
//! something changed, and the server tells the apps ([`spawn_teller`]).

use std::fmt::Write as _;
use std::time::Duration;

use sqlx::types::Json;
use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{IconShape, LookPictureId, ProfileColour, WorkspaceId, WorkspaceName};
use yapp_protocol::http::AuditAction;
use yapp_protocol::look::{BannerDto, IconDto, LookDto};
use yapp_protocol::reports::SeenLookDto;

use super::reported::{self, Now};
use super::{http, pictures};
use crate::app::AppState;
use crate::error::AppError;
use crate::moderation::{self, BanLock};
use crate::storage::ObjectStore;

pub use super::allow;

/// How often the server looks for what the command changed.
pub const TOLD_EVERY: Duration = Duration::from_secs(10);

/// A workspace whose look has open reports.
#[derive(Debug, PartialEq, Eq)]
pub struct Waiting {
    pub workspace: WorkspaceId,
    pub now: Now,
    /// Why, once each.
    pub reasons: Vec<String>,
    /// What those who reported it wrote.
    pub notes: Vec<String>,
    /// What they saw, once each, the first report's first.
    pub seen: Vec<SeenLookDto>,
}

/// Every workspace whose look has open reports, the longest waiting first.
pub async fn waiting(pool: &PgPool) -> Result<Vec<Waiting>, AppError> {
    #[derive(FromRow)]
    struct Row {
        look_of: Uuid,
        reason: String,
        note: String,
        look_name: Option<String>,
        look: Option<Json<LookDto>>,
    }
    let mut conn = pool.acquire().await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT look_of, reason, note, look_name, look FROM reports \
         WHERE look_of IS NOT NULL AND status = 'open' ORDER BY created_at, id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let about: Vec<Uuid> = rows.iter().map(|row| row.look_of).collect();
    let mut now = reported::now(&mut conn, &about).await?;
    let mut waiting: Vec<Waiting> = Vec::new();
    for row in rows {
        let workspace = WorkspaceId::from_uuid(row.look_of);
        let at = match waiting.iter().position(|w| w.workspace == workspace) {
            Some(at) => at,
            None => {
                // Gone since, and its reports with it.
                let Some(now) = now.remove(&row.look_of) else {
                    continue;
                };
                waiting.push(Waiting {
                    workspace,
                    now,
                    reasons: Vec::new(),
                    notes: Vec::new(),
                    seen: Vec::new(),
                });
                waiting.len() - 1
            }
        };
        let w = &mut waiting[at];
        if !w.reasons.contains(&row.reason) {
            w.reasons.push(row.reason);
        }
        if !row.note.is_empty() {
            w.notes.push(row.note);
        }
        if let Some(seen) = reported::seen(row.look_name, row.look)
            && !w.seen.contains(&seen)
        {
            w.seen.push(seen);
        }
    }
    Ok(waiting)
}

/// `waiting` as the command prints it, with where each picture is in `objects`.
pub fn describe(waiting: &[Waiting], objects: &ObjectStore) -> String {
    if waiting.is_empty() {
        return "no look is reported\n".into();
    }
    let mut out = String::new();
    for w in waiting {
        let changed = !w.seen.first().is_some_and(|seen| w.now.is_as(seen));
        let since = if changed { ", changed since" } else { "" };
        let reasons = w.reasons.join(", ");
        // What people wrote is quoted, so nothing in it moves the cursor or adds a line.
        let _ = writeln!(out, "{:?} ({}): {reasons}{since}", w.now.name, w.workspace);
        for note in &w.notes {
            let _ = writeln!(out, "  they wrote: {note:?}");
        }
        for seen in &w.seen {
            let look = in_words(&seen.look, objects);
            let _ = writeln!(out, "  reported: {:?}, {look}", seen.name);
        }
        let _ = writeln!(
            out,
            "  now: {:?}, {}",
            w.now.name,
            in_words(&w.now.look, objects)
        );
        if let Some(last) = &w.now.last {
            let _ = writeln!(out, "  can be put back: {}", in_words(last, objects));
        }
    }
    out
}

/// `look` in a line, with where its pictures are in `objects`.
fn in_words(look: &LookDto, objects: &ObjectStore) -> String {
    let file = |picture: LookPictureId| objects.path(&picture.to_string()).display().to_string();
    let icon = match &look.icon {
        IconDto::Letters { letters } => Some(format!("letters {letters:?}")),
        IconDto::Emoji { emoji } => Some(format!("emoji {emoji}")),
        IconDto::Picture { picture } => Some(format!("icon {}", file(*picture))),
        IconDto::Name | IconDto::Unknown => None,
    };
    let banner = match look.banner {
        BannerDto::Drawn => Some("a drawn banner".to_owned()),
        BannerDto::Picture { picture } => Some(format!("banner {}", file(picture))),
        BannerDto::None | BannerDto::Unknown => None,
    };
    let colour = look.colour.map(|c| ProfileColour::as_str(c).to_owned());
    let shape = look.shape.map(|s| IconShape::as_str(s).to_owned());
    let parts: Vec<String> = [icon, banner, colour, shape]
        .into_iter()
        .flatten()
        .collect();
    match parts.is_empty() {
        true => "the made-up look".into(),
        false => parts.join(", "),
    }
}

/// Take `workspace`'s look away ([`super::take_away`]), with its files in `objects`, and
/// close the reports about it. Returns the pictures whose files couldn't be deleted.
pub async fn take_away(
    pool: &PgPool,
    objects: &ObjectStore,
    workspace: WorkspaceId,
) -> Result<Vec<LookPictureId>, AppError> {
    let mut tx = pool.begin().await?;
    let unused = super::take_away(&mut tx, workspace).await?;
    close_reports(&mut tx, workspace, "look_removed").await?;
    tx.commit().await?;
    Ok(pictures::delete_files(objects, &unused).await)
}

/// Call `workspace` `name`, keep it from choosing another, and close the reports about it.
pub async fn rename(
    pool: &PgPool,
    workspace: WorkspaceId,
    name: &WorkspaceName,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    moderation::lock_bans(&mut tx, workspace, BanLock::Change).await?;
    sqlx::query("UPDATE workspaces SET name = $2, name_locked = true WHERE id = $1")
        .bind(workspace.as_uuid())
        .bind(name.as_str())
        .execute(&mut *tx)
        .await?;
    let action = AuditAction::NameRemoved;
    moderation::record_without_actor(&mut tx, workspace, action, None, name.as_str()).await?;
    close_reports(&mut tx, workspace, "name_removed").await?;
    tx.commit().await?;
    Ok(())
}

/// Close the reports about `workspace`, since `outcome` happened, and leave word for the
/// server to tell its members.
async fn close_reports(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    outcome: &str,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE reports SET status = 'actioned', handled_at = now(), outcome = $2 \
         WHERE look_of = $1 AND status = 'open'",
    )
    .bind(workspace.as_uuid())
    .bind(outcome)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE workspaces SET look_untold = true WHERE id = $1")
        .bind(workspace.as_uuid())
        .execute(tx)
        .await?;
    Ok(())
}

/// Tell the members of workspaces the command changed, soon after, until shutdown. Those
/// who aren't connected hear of it when they are.
pub(crate) fn spawn_teller(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(state.config.looks_every);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            let untold: Result<Vec<Uuid>, _> = sqlx::query_scalar(
                "UPDATE workspaces SET look_untold = false WHERE look_untold RETURNING id",
            )
            .fetch_all(&state.pool)
            .await;
            match untold {
                Ok(untold) => {
                    for workspace in untold {
                        http::tell_members(&state, WorkspaceId::from_uuid(workspace)).await;
                    }
                }
                Err(e) => tracing::warn!(error = %e, "looking for changed looks failed"),
            }
        }
    });
}
