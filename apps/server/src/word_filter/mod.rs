//! The word filter (beta slice 5b): per workspace, at most [`MAX_ENTRIES`] patterns, each
//! blocking a message or holding it for a moderator. Entries are kept as typed and
//! normalized when read ([`matcher`]), so a newer Unicode table never strands one; a
//! duplicate after normalizing is refused when added.
//!
//! Posting asks [`screen`] in the posting transaction; an edit asks it too, where a hold
//! becomes a block (an edit can't be held without hiding the original).

pub mod held;
pub mod http;
pub mod matcher;

use sqlx::PgConnection;
use uuid::Uuid;
use yapp_domain::{ChannelId, Power, UserId, WordFilterEntryId, WorkspaceId};
use yapp_protocol::http::AuditAction;
use yapp_protocol::peace::{
    FilterAction, MAX_FILTER_NOTE_CHARS, MAX_WORD_FILTER_ENTRIES, WordFilterEntryDto,
    WordFilterResponse,
};

use crate::error::AppError;
use crate::moderation::record;
use crate::standing;
use matcher::Pattern;

pub use matcher::{normalize, skeleton};

/// The most entries a workspace has.
pub const MAX_ENTRIES: usize = MAX_WORD_FILTER_ENTRIES;

/// What the filter says about a message's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    /// Held for a moderator: the pattern (as typed) it matched.
    Hold(String),
}

/// What a blocked sender is told when the workspace wrote no note.
pub const DEFAULT_NOTE: &str = "This message has words this workspace doesn't allow";

/// Screen `texts` (a message's text, a post's title, a poll's options) that `author`
/// would post in `channel`. A block is `Filtered` with the workspace's note; a hold is
/// [`Verdict::Hold`] when `may_hold`, else a block too. Conversations, bots and those
/// who may set slow mode pass.
pub async fn screen(
    conn: &mut PgConnection,
    author: UserId,
    channel: ChannelId,
    texts: &[&str],
    may_hold: bool,
) -> Result<Verdict, AppError> {
    let rules = rules(conn, Some(channel), None).await?;
    judge(conn, author, &rules, texts, may_hold).await
}

/// Screen `texts` that `author` would name something in `workspace` with, as [`screen`]
/// does a message: `Filtered` if any has a filtered word, since a name can't be held.
pub async fn screen_name(
    conn: &mut PgConnection,
    author: UserId,
    workspace: WorkspaceId,
    texts: &[&str],
) -> Result<(), AppError> {
    let rules = rules(conn, None, Some(workspace)).await?;
    judge(conn, author, &rules, texts, false).await.map(drop)
}

/// Whether the filter in `channel` blocks or holds `text`, whoever says it: for what a bot passes
/// on, like the name of a song.
pub(crate) async fn stops(
    conn: &mut PgConnection,
    channel: ChannelId,
    text: &str,
) -> Result<bool, AppError> {
    let rules = rules(conn, Some(channel), None).await?;
    let text = matcher::Text::new(text);
    let mut patterns = rules.iter().filter_map(|(typed, ..)| Pattern::new(typed));
    Ok(patterns.any(|pattern| pattern.matches(&text)))
}

/// A pattern and what it does, with the workspace it holds in and its note.
type Rule = (String, String, Uuid, String);

/// The filter that holds in `workspace`, or else in `channel`'s.
async fn rules(
    conn: &mut PgConnection,
    channel: Option<ChannelId>,
    workspace: Option<WorkspaceId>,
) -> Result<Vec<Rule>, AppError> {
    Ok(sqlx::query_as(
        "SELECT f.pattern, f.action, w.id, w.filter_note \
         FROM workspaces w \
         JOIN word_filters f ON f.workspace_id = w.id \
         WHERE w.id = COALESCE($2, (SELECT workspace_id FROM channels WHERE id = $1)) \
         ORDER BY f.action, f.created_at",
    )
    .bind(channel.map(|c| c.as_uuid()))
    .bind(workspace.map(|w| w.as_uuid()))
    .fetch_all(conn)
    .await?)
}

/// What the filter `rows` makes of `texts` by `author`: anything passes from a bot and from
/// those who may set slow mode.
async fn judge(
    conn: &mut PgConnection,
    author: UserId,
    rows: &[Rule],
    texts: &[&str],
    may_hold: bool,
) -> Result<Verdict, AppError> {
    let Some((_, _, workspace, note)) = rows.first() else {
        return Ok(Verdict::Pass);
    };
    let workspace = WorkspaceId::from_uuid(*workspace);
    let who = standing::look_up(&mut *conn, author, workspace).await?;
    if who.is_some_and(|w| w.may(Power::SetSlowMode)) || crate::apps::is_bot(conn, author).await? {
        return Ok(Verdict::Pass);
    }
    let text = matcher::Text::new(&texts.join("\n"));
    // Blocks first ("block" sorts before "hold").
    for (typed, action, ..) in rows {
        let Some(pattern) = Pattern::new(typed) else {
            continue;
        };
        if !pattern.matches(&text) {
            continue;
        }
        return match (action.as_str(), may_hold) {
            ("hold", true) => Ok(Verdict::Hold(typed.clone())),
            _ => Err(AppError::Filtered(match note.as_str() {
                "" => DEFAULT_NOTE.to_owned(),
                note => note.to_owned(),
            })),
        };
    }
    Ok(Verdict::Pass)
}

/// The workspace's filter, for those who may manage it.
pub async fn list(
    conn: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<WordFilterResponse, AppError> {
    standing::ensure_may_view(&mut *conn, actor, workspace, Power::ManageWordFilter).await?;
    let entries = entries(&mut *conn, workspace).await?;
    let note: String = sqlx::query_scalar("SELECT filter_note FROM workspaces WHERE id = $1")
        .bind(workspace.as_uuid())
        .fetch_one(&mut *conn)
        .await?;
    Ok(WordFilterResponse { entries, note })
}

async fn entries(
    conn: &mut PgConnection,
    workspace: WorkspaceId,
) -> Result<Vec<WordFilterEntryDto>, AppError> {
    let rows: Vec<(Uuid, String, String, time::OffsetDateTime)> = sqlx::query_as(
        "SELECT id, pattern, action, created_at FROM word_filters \
         WHERE workspace_id = $1 ORDER BY created_at, id",
    )
    .bind(workspace.as_uuid())
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, pattern, action, created_at)| WordFilterEntryDto {
            id: WordFilterEntryId::from_uuid(id),
            pattern,
            action: FilterAction::parse(&action),
            created_at,
        })
        .collect())
}

/// Add `typed` to the filter. `NameTaken` for one that matches the same as an entry
/// already there.
pub async fn add(
    conn: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    typed: &str,
    action: FilterAction,
) -> Result<WordFilterEntryDto, AppError> {
    let typed = typed.trim().to_lowercase();
    let len = typed.chars().count();
    if !(2..=64).contains(&len) {
        return Err(AppError::InvalidRequest(
            "a filtered word is 2 to 64 characters".into(),
        ));
    }
    let Some(pattern) = Pattern::new(&typed) else {
        return Err(AppError::InvalidRequest(
            "a filtered word needs letters".into(),
        ));
    };
    if action == FilterAction::Unknown {
        return Err(AppError::InvalidRequest("block or hold".into()));
    }
    // One change at a time per workspace, so the count and duplicates hold.
    standing::take_turn(&mut *conn, actor, workspace, Power::ManageWordFilter).await?;
    let have = entries(&mut *conn, workspace).await?;
    if have.len() >= MAX_ENTRIES {
        return Err(AppError::InvalidRequest(format!(
            "a workspace filters at most {MAX_ENTRIES} words"
        )));
    }
    let key = pattern.key();
    if have
        .iter()
        .any(|e| Pattern::new(&e.pattern).is_some_and(|p| p.key() == key))
    {
        return Err(AppError::NameTaken);
    }
    let id = WordFilterEntryId::new();
    let created_at: time::OffsetDateTime = sqlx::query_scalar(
        "INSERT INTO word_filters (id, workspace_id, pattern, action, created_by) \
         VALUES ($1, $2, $3, $4, $5) RETURNING created_at",
    )
    .bind(id.as_uuid())
    .bind(workspace.as_uuid())
    .bind(&typed)
    .bind(action.as_str())
    .bind(actor.as_uuid())
    .fetch_one(&mut *conn)
    .await?;
    record(
        &mut *conn,
        workspace,
        actor,
        AuditAction::WordFilterChanged,
        None,
        &format!("added “{typed}” ({})", action.as_str()),
    )
    .await?;
    Ok(WordFilterEntryDto {
        id,
        pattern: typed,
        action,
        created_at,
    })
}

/// Take `entry` off the filter.
pub async fn remove(
    conn: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    entry: WordFilterEntryId,
) -> Result<(), AppError> {
    standing::take_turn(&mut *conn, actor, workspace, Power::ManageWordFilter).await?;
    let removed: Option<String> = sqlx::query_scalar(
        "DELETE FROM word_filters WHERE id = $1 AND workspace_id = $2 RETURNING pattern",
    )
    .bind(entry.as_uuid())
    .bind(workspace.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    let Some(pattern) = removed else {
        return Err(AppError::NotFound);
    };
    record(
        &mut *conn,
        workspace,
        actor,
        AuditAction::WordFilterChanged,
        None,
        &format!("removed “{pattern}”"),
    )
    .await
}

/// Set the note a blocked sender sees; empty for the default.
pub async fn set_note(
    conn: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    note: &str,
) -> Result<(), AppError> {
    let note = note.trim();
    if note.chars().count() > MAX_FILTER_NOTE_CHARS {
        return Err(AppError::InvalidRequest(format!(
            "a note is at most {MAX_FILTER_NOTE_CHARS} characters"
        )));
    }
    standing::take_turn(&mut *conn, actor, workspace, Power::ManageWordFilter).await?;
    sqlx::query("UPDATE workspaces SET filter_note = $2 WHERE id = $1")
        .bind(workspace.as_uuid())
        .bind(note)
        .execute(&mut *conn)
        .await?;
    record(
        &mut *conn,
        workspace,
        actor,
        AuditAction::WordFilterChanged,
        None,
        "changed the note",
    )
    .await
}
