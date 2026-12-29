//! Typing together in a doc ([`DOCS_LIVE`](crate::version::DOCS_LIVE),
//! docs/plans/2026-12-27-docs.md, "Typing together"): no Save; the server puts small edits in
//! order and passes them on to who has the page open.
//!
//! - `PUT /v1/docs/{id}/open` ([`OpenDocRequest`]): [`OpenDocResponse`]. This device shows the
//!   page from now on, and hears of it on its gateway connection. Asked again whenever the
//!   connection is new, or a `doc.over` came. `DELETE` there: `204`, it doesn't any more.
//! - `POST /v1/docs/{id}/edits` ([`EditDocRequest`]): [`DocEditsResponse`]. `conflict`: open the
//!   page again first. `forbidden`: you read it, but may not change it (now).
//! - `GET /v1/docs/{id}/edits?after=` ([`DocEditsQuery`]): [`DocEditsResponse`], what a device
//!   missed. `conflict` as above, also when they aren't kept any more, or are too many: a device
//!   that was away for longer says how far it is when it opens the page.
//! - `PUT /v1/docs/{id}/cursor` ([`DocCursorRequest`]): `204`.
//! - `PUT` and `DELETE /v1/workspaces/{id}/docs/watching`: `204`. This device shows the
//!   workspace's list of docs, and hears `docs.open`, `doc.changed` and `docs.changed`.
//!
//! A page somebody doesn't see is `not_found` everywhere, as one that doesn't exist.
//!
//! # Numbers
//!
//! A doc's edits are numbered from 1, without gaps, and never anew. An edit names the number of
//! the last one its device had (`on`). The server moves it past those since
//! ([`DocEdit::moved_past`]), so it's never refused for being late, and answers with all of them,
//! this one at its place among them. The device does the same with what it had, and ends with
//! the same text. A device keeps what comes with the next number, drops what it has, and asks
//! for what's missing. Its own edits come back to it like everyone's.
//!
//! Positions are counted in Unicode scalar values ([`yapp_domain::DocEdit`]).

use serde::{Deserialize, Serialize};
use yapp_domain::{DocEdit, DocEditId, DocId, Stays, UserId, WorkspaceId};

use crate::docs::DocSummaryDto;

/// How long edits are kept: a device that was away for longer can't join what it wrote.
pub const DOC_EDITS_KEPT_DAYS: i64 = 7;

/// Body of `PUT /v1/docs/{id}/open`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenDocRequest {
    /// The number of the last edit this device has: it's sent those since, if they're kept,
    /// and the whole text otherwise. Whoever only reads is sent edits only from after this device
    /// opened the doc: older ones would say what was taken out of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub have: Option<u64>,
}

/// Answer to `PUT /v1/docs/{id}/open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenDocResponse {
    /// [`DocSummaryDto::may_change`] says whether you type or read.
    pub doc: DocSummaryDto,
    /// Of the newest edit.
    pub number: u64,
    /// The text as of `number`. Missing if `edits` are all this device lacks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Those after the one it said it has.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<DocEditedDto>,
    /// This device, among the cursors.
    pub device: u32,
    #[serde(flatten)]
    pub people: DocPeople,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cursors: Vec<DocCursorDto>,
}

/// One edit, at its place in the order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocEditedDto {
    pub number: u64,
    pub id: DocEditId,
    /// Who made it. Missing if their account is gone, or there's a block between you.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<UserId>,
    /// For the text that the edit before it left.
    pub edit: DocEdit,
}

/// Body of `POST /v1/docs/{id}/edits`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditDocRequest {
    /// The same whenever this edit is sent again.
    pub id: DocEditId,
    /// The number of the edit it was made on.
    pub on: u64,
    pub edit: DocEdit,
    /// Where the cursor is after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<DocSelection>,
}

/// Edits in order, up to the newest.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocEditsResponse {
    pub edits: Vec<DocEditedDto>,
}

/// Query of `GET /v1/docs/{id}/edits`. For edits that this device can't be sent it's `conflict`: open
/// the doc again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocEditsQuery {
    pub after: u64,
}

/// A cursor, or what's selected: from where to where the cursor is, which may be before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocSelection {
    pub from: usize,
    pub to: usize,
}

impl DocSelection {
    /// Where it is after `edit`. `stays` is for one that's a cursor, with nothing selected.
    #[must_use]
    pub fn moved_past(self, edit: &DocEdit, stays: Stays) -> DocSelection {
        if self.from == self.to {
            let place = edit.place(self.to, stays);
            return DocSelection {
                from: place,
                to: place,
            };
        }
        let held = edit.stretch(self.from.min(self.to)..self.from.max(self.to));
        match self.from < self.to {
            true => DocSelection {
                from: held.start,
                to: held.end,
            },
            false => DocSelection {
                from: held.end,
                to: held.start,
            },
        }
    }
}

/// Body of `PUT /v1/docs/{id}/cursor`: only when nothing waits to be sent, since it says a
/// place in a text the server knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocCursorRequest {
    /// The number of the last edit in the text it's a place in.
    pub on: u64,
    pub at: DocSelection,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Who has a doc open. You are among them, whoever else is left out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocPeople {
    /// Those who may type first, and of each kind who came first. Not everyone when many are
    /// there: what's told has to fit in a frame.
    pub people: Vec<DocPersonDto>,
    /// How many have it open besides `people`. Apps from before this field don't show them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more: u32,
    /// How many milliseconds a device waits between two edits or cursors it sends: more when
    /// many are there.
    pub beat_ms: u64,
}

/// One person who has a doc open, on however many devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocPersonDto {
    pub user_id: UserId,
    /// They may type. What it says of you holds from now on.
    pub may_change: bool,
}

/// Where someone is in a doc. Someone who only reads has no cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocCursorDto {
    /// Which of the devices that have the doc open. Someone may be there with two.
    pub device: u32,
    pub user_id: UserId,
    pub at: DocSelection,
}

/// `doc.edited`: new edits in a doc this device has open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocEdited {
    pub doc_id: DocId,
    /// Of the newest. If `edits` don't reach it, they were too long for a frame: ask for them.
    pub number: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<DocEditedDto>,
}

/// `doc.cursors`: those that moved by themselves since the last frame. Edits move all of them,
/// which every device does by itself. Left out for a device that falls behind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocCursors {
    pub doc_id: DocId,
    /// The number of the last edit in the text they're places in.
    pub number: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cursors: Vec<DocCursorDto>,
    /// Devices without a cursor any more.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gone: Vec<u32>,
}

/// `doc.people`: who has it open changed, or what they may do. A cursor of
/// somebody who isn't in it stays until `doc.cursors` says that it's gone, or [`DocPeople::more`]
/// is 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocPeopleChanged {
    pub doc_id: DocId,
    #[serde(flatten)]
    pub people: DocPeople,
}

/// `docs.open`: which docs of a workspace somebody has open, of those you see. All of them each
/// time, every three seconds at most.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocsOpen {
    pub workspace_id: WorkspaceId,
    pub docs: Vec<DocOpenDto>,
}

/// A doc somebody has open, and who.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocOpenDto {
    pub doc_id: DocId,
    /// As in [`DocPeople::people`], but fewer the more docs are open.
    pub people: Vec<UserId>,
    /// How many have it open besides `people`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more: u32,
}
