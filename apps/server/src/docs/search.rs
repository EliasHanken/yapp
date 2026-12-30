//! Finding words in the text of docs (`docs.search.v1`, docs/plans/2026-12-27-docs.md, slice 20).
//! How long a search may be and how long it may take is [`crate::search`]'s, as for messages. What
//! counts as a word is [`yapp_domain::search_words`]' alone, for pages and searches: the database is
//! given the words and never splits a text, which it does otherwise, and by its own locale.
//!
//! - **Only what they see.** The docs somebody sees are told by [`View`], and only the words of
//!   those are read at all. So neither an answer, nor how long it takes, nor "more" says anything of
//!   a page that's hidden, deleted or somewhere else.
//! - **What the page says now.** The words kept in `workspace_doc_words` ([`keep`]) only say which
//!   pages may have them. Each is then read as it is this moment ([`live::text_now`]), and is left
//!   out if they aren't in it any more: what was taken out of a page is never shown.
//! - **A few seconds behind for what's new.** The words are kept whenever the text is: at the first
//!   letter, after every twenty edits, and once nobody writes for five seconds. Doing it at each
//!   letter would cost all who type for the few who search just then. Pages from before there was
//!   search get theirs once the server has started ([`spawn_filling`]).

use axum::Json;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{DocId, FoundWord, SearchWords, UserId, WorkspaceId, search_words};
use yapp_protocol::docs_search::{DocHitDto, DocSearchResponse, MAX_DOC_HITS, MAX_DOC_PIECE_CHARS};
use yapp_protocol::http::RateLimitKind;

use super::live;
use super::tree::View;
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::http::parse_id;
use crate::search::{MAX_QUERY_CHARS, STATEMENT_TIMEOUT, terms, timed_out};

/// How many pages are read for one answer at the most: a few more than are in it, for those that
/// lost the words just now.
const MOST_READ: usize = MAX_DOC_HITS + 10;
/// How much of a piece may stand before the first of its words, in characters.
const BEFORE_IT: usize = 40;

/// Keep the words of `doc`, which says `text` now.
pub(super) async fn keep(db: &mut PgConnection, doc: DocId, text: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO workspace_doc_words (doc_id, words) VALUES ($1, array_to_tsvector($2)) \
         ON CONFLICT (doc_id) DO UPDATE SET words = EXCLUDED.words",
    )
    .bind(doc.as_uuid())
    .bind(kept_words(text))
    .execute(db)
    .await?;
    Ok(())
}

/// Each word of `text` once, as it's kept: no more of it than a search can ask for, as the database
/// holds none of any length.
fn kept_words(text: &str) -> Vec<String> {
    let mut words = search_words(text);
    words.iter_mut().for_each(|word| *word = no_longer(word));
    words.sort_unstable();
    words.dedup();
    words
}

fn no_longer(word: &str) -> String {
    word.chars().take(MAX_QUERY_CHARS).collect()
}

/// Every word of `query` as a word or the start of one, for the database. They're letters and
/// digits only, so nothing in them ends the quotes.
fn to_tsquery(query: &str) -> Result<String, AppError> {
    let words = terms(query)?.into_iter();
    let words = words.map(|word| format!("'{}':*", no_longer(&word)));
    Ok(words.collect::<Vec<_>>().join(" & "))
}

/// Keep the words of pages that have none: those from before there was search.
pub(crate) fn spawn_filling(state: AppState) {
    tokio::spawn(async move {
        tokio::select! {
            () = state.shutdown.cancelled() => {}
            filled = fill(&state.pool) => if let Err(e) = filled {
                tracing::warn!(error = %e, "keeping the words of docs from before failed");
            }
        }
    });
}

async fn fill(pool: &PgPool) -> Result<(), AppError> {
    // The deleted ones too, as they may come back.
    let without: Vec<Uuid> = sqlx::query_scalar(
        "SELECT d.id FROM workspace_docs d WHERE d.kind = 'page' AND NOT EXISTS \
         (SELECT 1 FROM workspace_doc_words w WHERE w.doc_id = d.id)",
    )
    .fetch_all(pool)
    .await?;
    for doc in without.into_iter().map(DocId::from_uuid) {
        let mut db = pool.acquire().await?;
        // One that can't be read, or that's gone by now, isn't in the way of the others.
        let now = match live::text_now(&mut db, doc).await {
            Ok(now) => now,
            Err(e) => {
                tracing::warn!(%doc, error = %e, "a doc's words weren't kept");
                continue;
            }
        };
        // Not over what was kept meanwhile, which is newer.
        sqlx::query(
            "INSERT INTO workspace_doc_words (doc_id, words) \
             SELECT id, array_to_tsvector($2) FROM workspace_docs WHERE id = $1 \
             ON CONFLICT (doc_id) DO NOTHING",
        )
        .bind(doc.as_uuid())
        .bind(kept_words(&now.text))
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

/// The pages of `workspace` that `viewer` sees and that have every word of `query` in their text,
/// those changed last first.
async fn search(
    pool: &PgPool,
    viewer: UserId,
    workspace: WorkspaceId,
    query: &str,
) -> Result<DocSearchResponse, AppError> {
    let tsquery = to_tsquery(query)?;
    let words = SearchWords::typed(query);
    let mut tx = pool.begin().await?;
    // Who sees what and what it says have to be of the same moment.
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    sqlx::query(STATEMENT_TIMEOUT).execute(&mut *tx).await?;
    let view = View::of(&mut tx, viewer, workspace).await?;
    let seen: Vec<Uuid> = view.seen().map(|doc| doc.as_uuid()).collect();
    // Apart, so that the database looks for the words in no others: it may pick the order itself.
    let may_have: Vec<Uuid> = sqlx::query_scalar(
        "WITH w AS MATERIALIZED \
         (SELECT doc_id, words FROM workspace_doc_words WHERE doc_id = ANY($1)) \
         SELECT w.doc_id FROM w \
         JOIN workspace_docs d ON d.id = w.doc_id \
         JOIN workspace_doc_versions v ON v.doc_id = d.id AND v.version = d.version \
         LEFT JOIN workspace_doc_texts t ON t.doc_id = d.id AND t.since IS NOT NULL \
         WHERE w.words @@ $2::text::tsquery \
         ORDER BY coalesce(t.changed_at, v.changed_at) DESC, d.id LIMIT $3",
    )
    .bind(&seen)
    .bind(&tsquery)
    .bind(i64::try_from(MOST_READ).unwrap_or(i64::MAX))
    .fetch_all(&mut *tx)
    .await
    .map_err(timed_out)?;
    let mut found = DocSearchResponse::default();
    for doc in may_have.into_iter().map(DocId::from_uuid) {
        let text = match live::text_now(&mut tx, doc).await {
            Ok(now) => now.text,
            // One that can't be read right now, which was logged: the others are found.
            Err(AppError::Conflict(_)) => continue,
            Err(e) => return Err(e),
        };
        let Some((at, piece)) = piece(&text, &words) else {
            continue;
        };
        if found.hits.len() == MAX_DOC_HITS {
            found.has_more = true;
            break;
        }
        found.hits.push(DocHitDto {
            doc_id: doc,
            at,
            piece,
        });
    }
    Ok(found)
}

/// What to show of `text` for `words`: where the first of them there begins, in characters, and the
/// text around it. Where most of them stand together, and of several such places the first. `None`
/// unless all of them are in `text`.
fn piece(text: &str, words: &SearchWords) -> Option<(usize, String)> {
    let places = words.places(text);
    if !words.are_all_in(&places) {
        return None;
    }
    let first = &places[most_together(text, &places)?].at;
    let before = &text[..first.start];
    let line = before.rfind('\n').map_or(0, |end| end + 1);
    let from = match before[line..].char_indices().rev().nth(BEFORE_IT) {
        None => line,
        // Not from within a word, if there's a space before the one that was found.
        Some((at, _)) => {
            let space = before[line + at..].find(char::is_whitespace);
            space.map_or(line + at, |space| line + at + space)
        }
    };
    let is_cut = from > line;
    let from = from + (text[from..].len() - text[from..].trim_start().len());
    let rest = &text[from..];
    let to = match rest.char_indices().nth(MAX_DOC_PIECE_CHARS) {
        None => rest.len(),
        Some((at, _)) => {
            let space = rest[..at].rfind(char::is_whitespace);
            space.filter(|to| from + to >= first.end).unwrap_or(at)
        }
    };
    let ends_a_line = rest[to..].is_empty() || rest[to..].starts_with('\n');
    let (over, under) = (
        if is_cut { "…" } else { "" },
        if ends_a_line { "" } else { "…" },
    );
    let piece = format!("{over}{}{under}", rest[..to].trim_end());
    Some((before.chars().count(), piece))
}

/// The one of `places` with the most different words from it on that fit into a piece.
fn most_together(text: &str, places: &[FoundWord]) -> Option<usize> {
    let room = MAX_DOC_PIECE_CHARS - BEFORE_IT;
    let all = places.iter().map(|place| place.nth).max()? + 1;
    let mut best: Option<(usize, usize)> = None;
    for (ix, first) in places.iter().enumerate() {
        let end = text[first.at.start..].char_indices().nth(room);
        let end = end.map_or(text.len(), |(at, _)| first.at.start + at);
        let near = places[ix..].iter().take_while(|place| place.at.end <= end);
        let mut there: Vec<usize> = near.map(|place| place.nth).collect();
        there.sort_unstable();
        there.dedup();
        if best.is_none_or(|(most, _)| there.len() > most) {
            best = Some((there.len(), ix));
        }
        if there.len() == all {
            break;
        }
    }
    best.map(|(_, ix)| ix)
}

#[derive(Deserialize)]
pub(super) struct SearchQuery {
    q: String,
}

/// `GET /v1/workspaces/{id}/docs/search`.
pub(super) async fn get(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    query: Result<Query<SearchQuery>, QueryRejection>,
) -> Result<Json<DocSearchResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Query(SearchQuery { q }) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let me = session.user.id;
    state.limit(RateLimitKind::Search, me)?;
    Ok(Json(search(&state.pool, me, workspace, &q).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str, typed: &str) -> Option<(usize, String)> {
        piece(text, &SearchWords::typed(typed))
    }

    fn shows(at: usize, piece: &str) -> Option<(usize, String)> {
        Some((at, piece.to_owned()))
    }

    #[test]
    fn a_short_text_is_shown_from_its_line_on() {
        let text = "# Blåbær\n\nBring the **old** saves.\nThen play.";
        let from_there = "Bring the **old** saves.\nThen play.";
        assert_eq!(shown(text, "save old"), shows(22, from_there));
        assert_eq!(shown(text, "blåb"), shows(2, text));
        assert_eq!(shown(text, "old new"), None, "not all of them");
    }

    #[test]
    fn a_long_line_is_cut_between_words() {
        let line = format!("{}needle {}", "before ".repeat(30), "after ".repeat(60));
        let (at, piece) = shown(&line, "needle").unwrap();
        assert_eq!(at, 210);
        assert!(piece.starts_with("…before before "), "{piece}");
        assert!(piece.ends_with(" after…"), "{piece}");
        assert!(piece.chars().count() <= MAX_DOC_PIECE_CHARS + 2, "{piece}");
        let before = piece.split("needle").next().unwrap().chars().count();
        assert!(before <= BEFORE_IT + 1, "{piece}");
    }

    #[test]
    fn a_word_without_an_end_is_cut_where_it_has_to_be() {
        let text = format!("å{}", "æ".repeat(5_000));
        let (at, piece) = shown(&text, "åæ").unwrap();
        assert_eq!((at, piece.chars().count()), (0, MAX_DOC_PIECE_CHARS + 1));
        let text = format!("{}-needle", "ø".repeat(5_000));
        let (at, piece) = shown(&text, "needle").unwrap();
        assert_eq!(at, 5_001);
        assert!(piece.ends_with("ø-needle"), "{piece}");
    }

    #[test]
    fn its_where_the_words_stand_together() {
        let text = format!("One raid.\n{}\nThe raid plan.\nA plan.", "x ".repeat(200));
        let (at, piece) = shown(&text, "plan raid").unwrap();
        assert_eq!((at, &piece[..]), (415, "The raid plan.\nA plan."));
    }
}
