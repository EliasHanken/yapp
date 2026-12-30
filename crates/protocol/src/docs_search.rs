//! Finding words in the text of a workspace's docs
//! ([`DOCS_SEARCH`](crate::version::DOCS_SEARCH), docs/plans/2026-12-27-docs.md, slice 20).
//!
//! `GET /v1/workspaces/{id}/docs/search?q=…` ([`DocSearchResponse`]): the pages you see whose text
//! has every word of `q`, each as a word or the start of one, those changed last first.
//!
//! - It's as in the search for messages: `q` is at most 200 characters and 8 words, a single letter
//!   counts for nothing, and it's `invalid_request` with nothing left to look for. It counts
//!   against the same limit, `search`.
//! - What a page says now is searched: no old version, nothing that's deleted, no comment and no
//!   name of a page. What's typed is found a few seconds later; what's taken out is never shown.
//! - Nothing says that there are pages you don't see. A workspace you aren't in is `not_found`.

use serde::{Deserialize, Serialize};
use yapp_domain::DocId;

/// Most pages in an answer.
pub const MAX_DOC_HITS: usize = 20;
/// Most characters of [`DocHitDto::piece`], but for the "…" on either end.
pub const MAX_DOC_PIECE_CHARS: usize = 180;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocSearchResponse {
    /// Each page once, at most [`MAX_DOC_HITS`].
    pub hits: Vec<DocHitDto>,
    /// More pages that you see have them.
    pub has_more: bool,
}

/// A page with the words in its text. Its name and all else about it are in the list of docs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocHitDto {
    pub doc_id: DocId,
    /// Where the first of the words that `piece` is about begins in the text, in characters. The
    /// text may have changed by the time it's opened: look for the words nearest to it.
    pub at: usize,
    /// The text around them, as it's written: Markdown, with "…" where it's cut within a line.
    pub piece: String,
}
