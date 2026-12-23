//! Server-side search (M1 slice 8). Matches every word of a query, each as a word or the
//! start of one, in the messages of channels the searcher can read, newest first.
//!
//! Access uses [`authz::readable_predicate`], the same rule as reading history and the
//! gateway, inside the query itself: there is no separate list to fall out of date.

use sqlx::PgPool;
use yapp_domain::{ChannelId, MessageId, UserId, WorkspaceId};
use yapp_protocol::http::MessageDto;

use crate::ai_tokens::AiTokenCaller;
use crate::authz::{self, mcp_reach, mcp_unblocked, readable_predicate};
use crate::error::AppError;
use crate::messaging::{MessageRow, select_messages};
use crate::workspaces;

/// Longest query accepted, in characters.
pub const MAX_QUERY_CHARS: usize = 200;
/// Most words a query may have.
pub const MAX_TERMS: usize = 8;
/// Most results in a page.
pub const MAX_LIMIT: u16 = 50;
/// The longest one search may run in the database; a very common word on a large server
/// stops here instead of tying up a connection.
pub(crate) const STATEMENT_TIMEOUT: &str = "SET LOCAL statement_timeout = '3s'";

/// Where to search: everywhere you can read, or narrowed.
#[derive(Debug, Clone, Copy, Default)]
pub struct Scope {
    pub workspace: Option<WorkspaceId>,
    pub channel: Option<ChannelId>,
    /// Only messages by this person.
    pub author: Option<UserId>,
    /// Include replies that are only in a thread: only for apps that speak threads
    /// (ADR-0015), as older ones can't read a message without a seq.
    pub thread_replies: bool,
    /// Include forums' messages: only for apps that show forums (`forum.v1`).
    pub forums: bool,
    /// A personal AI token's reach (ADR-0020 §4), filtered in the query; only
    /// [`Scope::for_token`] makes one.
    pub mcp: Option<McpReach>,
}

/// What an AI token's search is narrowed to, besides the read rule: its workspace (in
/// [`Scope::workspace`]), and public channels only unless the token reads private ones.
/// Its field is private, so only [`Scope::for_token`] makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McpReach {
    public_only: bool,
}

impl Scope {
    /// The scope of an MCP search for `caller`, built from the token alone: its
    /// workspace, its private-channel setting, and every kind of message a reader of
    /// the workspace can see (thread replies, forums). `authz::mcp_reach` and
    /// `authz::mcp_unblocked` are in the query, so `limit` and `has_more` count only
    /// what the token may read.
    pub fn for_token(caller: &AiTokenCaller) -> Scope {
        Scope {
            workspace: Some(caller.workspace),
            channel: None,
            author: None,
            thread_replies: true,
            forums: true,
            mcp: Some(McpReach {
                public_only: !caller.private_channels,
            }),
        }
    }
}

/// The words a search matches, as [`to_tsquery`] cleans them: what an AI token's Recent
/// use shows, never the raw input.
pub fn terms(input: &str) -> Result<Vec<String>, AppError> {
    if input.chars().count() > MAX_QUERY_CHARS {
        return Err(AppError::InvalidRequest(format!(
            "a search is at most {MAX_QUERY_CHARS} characters"
        )));
    }
    let terms: Vec<String> = input
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| word.chars().count() >= 2)
        .map(str::to_lowercase)
        .collect();
    if terms.is_empty() {
        return Err(AppError::InvalidRequest(
            "type at least one word of two letters or more".into(),
        ));
    }
    if terms.len() > MAX_TERMS {
        return Err(AppError::InvalidRequest(format!(
            "a search is at most {MAX_TERMS} words"
        )));
    }
    Ok(terms)
}

/// Turn what someone typed into a Postgres `tsquery`: its words (letters and digits;
/// everything else separates them, so no query syntax gets through), lowercased, each
/// matching as a prefix, all required. Single letters are dropped: as a prefix they'd
/// match nearly everything.
pub fn to_tsquery(input: &str) -> Result<String, AppError> {
    Ok(terms(input)?
        .iter()
        .map(|t| format!("{t}:*"))
        .collect::<Vec<_>>()
        .join(" & "))
}

/// Messages matching `query` in `scope`, newest first, older than `before` if given.
/// A scope the searcher can't read is [`AppError::NotFound`], like one that doesn't exist.
pub async fn search(
    pool: &PgPool,
    viewer: UserId,
    query: &str,
    scope: Scope,
    before: Option<MessageId>,
    limit: u16,
) -> Result<(Vec<MessageDto>, bool), AppError> {
    let tsquery = to_tsquery(query)?;
    let limit = i64::from(limit.clamp(1, MAX_LIMIT));
    let mut conn = pool.begin().await?;
    sqlx::query(STATEMENT_TIMEOUT).execute(&mut *conn).await?;
    if let Some(channel) = scope.channel
        && !authz::can_read(&mut conn, viewer, channel).await?
    {
        return Err(AppError::NotFound);
    }
    if let Some(workspace) = scope.workspace
        && workspaces::role_of(&mut conn, viewer, workspace)
            .await?
            .is_none()
    {
        return Err(AppError::NotFound);
    }
    const SQL: &str = concat!(
        select_messages!(),
        "JOIN channels c ON c.id = m.channel_id \
         WHERE m.search @@ to_tsquery('simple', $1) AND m.deleted_at IS NULL AND m.call IS NULL AND ",
        readable_predicate!("$2"),
        " AND ($3::uuid IS NULL OR m.channel_id = $3) \
         AND ($4::uuid IS NULL OR c.workspace_id = $4) \
         AND ($5::uuid IS NULL OR m.id < $5) \
         AND ($7::uuid IS NULL OR m.author_id = $7) \
         AND ($8 OR m.seq IS NOT NULL) \
         AND ($9 OR c.medium <> 'forum') \
         AND ($10::boolean IS NULL OR ",
        mcp_reach!("$2", "$4", "NOT $10"),
        " AND ",
        mcp_unblocked!("$2", "m.author_id"),
        ") ORDER BY m.id DESC LIMIT $6"
    );
    let mut rows: Vec<MessageRow> = sqlx::query_as(SQL)
        .bind(&tsquery)
        .bind(viewer.as_uuid())
        .bind(scope.channel.map(|c| c.as_uuid()))
        .bind(scope.workspace.map(|w| w.as_uuid()))
        .bind(before.map(|m| m.as_uuid()))
        .bind(limit + 1)
        .bind(scope.author.map(|u| u.as_uuid()))
        .bind(scope.thread_replies)
        .bind(scope.forums)
        .bind(scope.mcp.map(|r| r.public_only))
        .fetch_all(&mut *conn)
        .await
        .map_err(timed_out)?;
    let has_more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    rows.into_iter()
        .map(MessageRow::into_dto)
        .collect::<Result<_, _>>()
        .map(|v| (v, has_more))
}

/// A search cancelled by [`STATEMENT_TIMEOUT`] is the searcher's to narrow, not a fault.
fn timed_out(e: sqlx::Error) -> AppError {
    match ran_out(&e) {
        true => {
            AppError::InvalidRequest("that search matches too much: add more of the words".into())
        }
        false => e.into(),
    }
}

/// Whether [`STATEMENT_TIMEOUT`] stopped it.
pub(crate) fn ran_out(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(db) if db.code().as_deref() == Some("57014"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_become_required_prefixes() {
        assert_eq!(to_tsquery("Board game").unwrap(), "board:* & game:*");
        assert_eq!(
            to_tsquery("  élan  Ünïcode ").unwrap(),
            "élan:* & ünïcode:*"
        );
        assert_eq!(to_tsquery("2026 plans").unwrap(), "2026:* & plans:*");
    }

    #[test]
    fn query_syntax_is_only_a_separator() {
        assert_eq!(to_tsquery("fine & !dandy | x").unwrap(), "fine:* & dandy:*");
        assert_eq!(to_tsquery("'a':* <-> (bc)").unwrap(), "bc:*");
        assert_eq!(to_tsquery("it's").unwrap(), "it:*");
    }

    #[test]
    fn nothing_to_search_for_or_too_much_is_refused() {
        for q in ["", "   ", "&|!()", "a b c"] {
            assert!(to_tsquery(q).is_err(), "{q:?}");
        }
        assert!(to_tsquery(&"x".repeat(MAX_QUERY_CHARS + 1)).is_err());
        let many = (0..=MAX_TERMS)
            .map(|i| format!("w{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        assert!(to_tsquery(&many).is_err());
    }
}
