//! `yapp-server admin looks`: the looks people reported, for whoever runs the server, and
//! taking one away, giving a workspace another name, or allowing both again. The app has no
//! page for the server's own reports yet.
//!
//! The command is another program than the server, so it leaves word in the database that
//! something changed, and the server tells the apps ([`spawn_teller`]).

use std::fmt::Write as _;
use std::time::Duration;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{IconShape, LookPictureId, ProfileColour, WorkspaceId, WorkspaceName};
use yapp_protocol::http::AuditAction;
use yapp_protocol::look::{BannerDto, IconDto, LookDto};
use yapp_protocol::reports::SeenLookDto;

use super::pictures;
use super::reported::{self, Now};
use crate::app::AppState;
use crate::error::AppError;
use crate::moderation::{self, BanLock};
use crate::storage::ObjectStore;
use crate::workspaces;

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
    let mut conn = pool.acquire().await?;
    let rows: Vec<(Uuid, Uuid, String, String)> = sqlx::query_as(
        "SELECT id, look_of, reason, note FROM reports \
         WHERE look_of IS NOT NULL AND status = 'open' ORDER BY created_at, id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let reports: Vec<Uuid> = rows.iter().map(|row| row.0).collect();
    let mut seen = reported::seen(&mut conn, &reports).await?;
    let about: Vec<Uuid> = rows.iter().map(|row| row.1).collect();
    let mut now = reported::now(&mut conn, &about).await?;
    let mut waiting: Vec<Waiting> = Vec::new();
    for (report, look_of, reason, note) in rows {
        let workspace = WorkspaceId::from_uuid(look_of);
        let at = match waiting.iter().position(|w| w.workspace == workspace) {
            Some(at) => at,
            None => {
                // Gone since, and its reports with it.
                let Some(now) = now.remove(&look_of) else {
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
        if !w.reasons.contains(&reason) {
            w.reasons.push(reason);
        }
        if !note.is_empty() {
            w.notes.push(note);
        }
        for seen in seen.remove(&report).unwrap_or_default() {
            if !w.seen.contains(&seen) {
                w.seen.push(seen);
            }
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
        let since = match w.now.changed_since(&w.seen) {
            true => ", changed since",
            false => "",
        };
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

/// What the command did, and how it is now.
#[derive(Debug, PartialEq, Eq)]
pub struct Done {
    pub now: Now,
    /// Pictures whose files couldn't be deleted, and those that had none: this isn't the
    /// server's data folder, or they were lost before.
    pub undeleted: Vec<LookPictureId>,
    pub missing: Vec<LookPictureId>,
}

/// Take `workspace`'s look away if `look` says so ([`super::take_away`]), with its files in
/// `objects`; call it `name` if there's one, and keep it from choosing another. Both or
/// neither happen, and the reports about it are closed.
pub async fn change(
    pool: &PgPool,
    objects: &ObjectStore,
    workspace: WorkspaceId,
    look: bool,
    name: Option<&WorkspaceName>,
) -> Result<Done, AppError> {
    let mut tx = pool.begin().await?;
    moderation::lock_bans(&mut tx, workspace, BanLock::Change).await?;
    let pictures = match look {
        true => super::take_away(&mut tx, workspace).await?,
        false => Vec::new(),
    };
    if let Some(name) = name {
        rename(&mut tx, workspace, name).await?;
    }
    let outcome = match look {
        true => "look_removed",
        false => "name_removed",
    };
    close_reports(&mut tx, workspace, outcome).await?;
    let now = now(&mut tx, workspace).await?;
    tx.commit().await?;
    let mut missing = Vec::new();
    for picture in &pictures {
        if !objects.path(&picture.to_string()).exists() {
            missing.push(*picture);
        }
    }
    Ok(Done {
        now,
        undeleted: pictures::delete_files(objects, &pictures).await,
        missing,
    })
}

/// Let `workspace` choose a look and a name again ([`super::allow`]).
pub async fn allow(pool: &PgPool, workspace: WorkspaceId) -> Result<Now, AppError> {
    super::allow(pool, workspace).await?;
    now(&mut *pool.acquire().await?, workspace).await
}

async fn now(conn: &mut PgConnection, workspace: WorkspaceId) -> Result<Now, AppError> {
    let mut found = reported::now(conn, &[workspace.as_uuid()]).await?;
    found.remove(&workspace.as_uuid()).ok_or(AppError::NotFound)
}

/// How `workspace` is `now`, as the command prints it once it changed something.
pub fn describe_now(workspace: WorkspaceId, now: &Now, objects: &ObjectStore) -> String {
    let look = in_words(&now.look, objects);
    let locked = match (now.look_locked, now.name_locked) {
        (true, true) => "nobody there can change the look or the name until you --allow it",
        (true, false) => "nobody there can change the look until you --allow it",
        (false, true) => "nobody there can change the name until you --allow it",
        (false, false) => "both the look and the name can be changed there",
    };
    format!("now: {:?} ({workspace}), {look}\n{locked}\n", now.name)
}

async fn rename(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    name: &WorkspaceName,
) -> Result<(), AppError> {
    sqlx::query("UPDATE workspaces SET name = $2, name_locked = true WHERE id = $1")
        .bind(workspace.as_uuid())
        .bind(name.as_str())
        .execute(&mut *tx)
        .await?;
    let action = AuditAction::NameRemoved;
    moderation::record_without_actor(tx, workspace, action, None, name.as_str()).await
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
            if let Err(e) = tell_untold(&state).await {
                tracing::warn!(error = %e, "telling of looks the command changed failed");
            }
        }
    });
}

/// Tell those members now. The mark goes only once it's known whom to tell: until then a
/// failure leaves it for the next time.
async fn tell_untold(state: &AppState) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    let untold: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE workspaces SET look_untold = false WHERE look_untold RETURNING id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut members = Vec::new();
    for workspace in untold {
        let workspace = WorkspaceId::from_uuid(workspace);
        members.push(workspaces::member_ids(&mut tx, workspace).await?);
    }
    tx.commit().await?;
    for members in members {
        state.directory_changed(&members);
    }
    Ok(())
}
