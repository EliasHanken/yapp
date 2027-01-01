//! How far you've read the pages in Docs, for the dot on one that changed since you last opened
//! it, whether their list stands in folders or by day, and whether you hid the one beside an open
//! page. Kept on this device, never synced, and gone when you sign out.
//!
//! All times are the server's, as its list of pages has them, so a clock that's wrong here doesn't
//! matter. What was there when a workspace's list was first seen counts as read: nobody wants a
//! dot on everything.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{DocId, DocKind, UserId, WorkspaceId};
use yapp_protocol::docs::DocSummaryDto;

use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

const KEY: &str = "docs.reads";
/// For a workspace, with its id after it. Alone it's from when all had one list, and holds until
/// something else is chosen.
const BY_DAY: &str = "docs.by_day";
const TREE_HIDDEN: &str = "docs.tree_hidden";
/// One that's deleted may come back, so what was read of it is kept: up to this many in a
/// workspace, which is far more than it can have.
const MOST_KEPT: usize = 1000;

/// How far you've read the pages of each workspace.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DocReads(HashMap<WorkspaceId, Place>);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Place {
    /// The newest change there was when its list was first seen, in microseconds since 1970.
    since: i64,
    /// The change a page was last read with.
    read: HashMap<DocId, i64>,
}

fn micros(at: OffsetDateTime) -> i64 {
    i64::try_from(at.unix_timestamp_nanos() / 1000).unwrap_or(i64::MAX)
}

impl DocReads {
    /// `workspace`'s list has these `docs`. The first time, all of them count as read. Whether
    /// that's something to keep.
    pub fn meet(&mut self, workspace: WorkspaceId, docs: &[DocSummaryDto]) -> bool {
        if let Some(place) = self.0.get_mut(&workspace) {
            let is_full = place.read.len() > MOST_KEPT;
            if is_full {
                place.read.retain(|id, _| docs.iter().any(|d| d.id == *id));
            }
            return is_full;
        }
        let newest = docs.iter().map(|d| micros(d.changed_at)).max();
        let place = Place {
            since: newest.unwrap_or_default(),
            read: HashMap::new(),
        };
        self.0.insert(workspace, place);
        true
    }

    /// You've read `doc` as it is in that list. Whether that's something to keep.
    pub fn read(&mut self, doc: &DocSummaryDto) -> bool {
        let at = micros(doc.changed_at);
        let place = self.0.entry(doc.workspace_id).or_default();
        let before = place.read.insert(doc.id, at);
        // Never back: an older list may arrive late.
        if let Some(before) = before.filter(|before| *before >= at) {
            place.read.insert(doc.id, before);
            return false;
        }
        true
    }

    /// Someone else than `me` changed `doc` since you read it.
    pub fn is_new(&self, doc: &DocSummaryDto, me: UserId) -> bool {
        let yours = doc.changed_by.as_ref().is_some_and(|by| by.id == me);
        let Some(place) = self.0.get(&doc.workspace_id) else {
            return false;
        };
        let read = place.read.get(&doc.id).copied().unwrap_or(place.since);
        doc.kind != DocKind::Folder && !yours && micros(doc.changed_at) > read.max(place.since)
    }
}

fn by_day_of(workspace: WorkspaceId) -> String {
    format!("{BY_DAY}.{workspace}")
}

impl ClientHandle {
    /// How far you've read the pages in Docs, as last kept on this device.
    pub fn doc_reads(&self) -> DocReads {
        let stored = self.shared.cache.pref(KEY).ok().flatten();
        let stored = stored.and_then(|json| serde_json::from_str(&json).ok());
        stored.unwrap_or_default()
    }

    /// Keep `reads`, without waiting for it to be written.
    pub fn keep_doc_reads(&self, reads: &DocReads) -> Result<()> {
        let json = serde_json::to_string(reads).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        self.shared.cache.queue_pref(KEY, &json)
    }

    /// Whether the list of `workspace`'s pages was last left by day instead of in folders.
    pub fn docs_by_day(&self, workspace: WorkspaceId) -> bool {
        let stored = |key: &str| self.shared.cache.pref(key).ok().flatten();
        let by_day = stored(&by_day_of(workspace)).or_else(|| stored(BY_DAY));
        by_day.as_deref() == Some("true")
    }

    /// Keep that, without waiting for it to be written.
    pub fn keep_docs_by_day(&self, workspace: WorkspaceId, by_day: bool) -> Result<()> {
        let key = by_day_of(workspace);
        self.shared.cache.queue_pref(&key, &by_day.to_string())
    }

    /// Whether you hid the pages that stand beside an open one.
    pub fn hides_docs_tree(&self) -> bool {
        let stored = self.shared.cache.pref(TREE_HIDDEN).ok().flatten();
        stored.as_deref() == Some("true")
    }

    /// Keep that, without waiting for it to be written.
    pub fn keep_docs_tree_hidden(&self, hidden: bool) -> Result<()> {
        self.shared
            .cache
            .queue_pref(TREE_HIDDEN, &hidden.to_string())
    }
}

#[cfg(test)]
mod tests {
    use time::Duration;
    use yapp_protocol::http::UserDto;

    use super::*;

    fn person() -> UserDto {
        UserDto {
            id: UserId::new(),
            username: "ada".into(),
            display_name: "Ada".into(),
            avatar: None,
            bot: false,
        }
    }

    /// A page of `workspace`, last changed by `by` so many seconds in.
    fn page(workspace: WorkspaceId, by: &UserDto, seconds: i64) -> DocSummaryDto {
        DocSummaryDto {
            id: DocId::new(),
            workspace_id: workspace,
            kind: DocKind::Page,
            parent: None,
            closed: false,
            may_change: None,
            may_delete: None,
            title: "Rules".into(),
            version: 1,
            changed_by: Some(by.clone()),
            changed_at: OffsetDateTime::UNIX_EPOCH + Duration::seconds(seconds),
            authors: Vec::new(),
            more_authors: 0,
        }
    }

    fn changed(doc: &DocSummaryDto, by: &UserDto, seconds: i64) -> DocSummaryDto {
        DocSummaryDto {
            id: doc.id,
            ..page(doc.workspace_id, by, seconds)
        }
    }

    #[test]
    fn a_page_is_new_when_someone_else_changed_it_since_you_read_it() {
        let (ws, ada, me) = (WorkspaceId::new(), person(), person());
        let rules = page(ws, &ada, 10);
        let mut reads = DocReads::default();
        assert!(!reads.is_new(&rules, me.id), "before its list was seen");
        assert!(reads.meet(ws, std::slice::from_ref(&rules)));
        assert!(!reads.is_new(&rules, me.id), "it was there before you");

        let later = changed(&rules, &ada, 20);
        assert!(!reads.meet(ws, std::slice::from_ref(&later)));
        assert!(reads.is_new(&later, me.id));
        assert!(!reads.is_new(&changed(&rules, &me, 20), me.id), "yours");
        assert!(reads.read(&later));
        assert!(!reads.is_new(&later, me.id));
        // An older list that comes late takes nothing back.
        assert!(!reads.read(&rules));
        assert!(!reads.is_new(&later, me.id));
        assert!(reads.is_new(&changed(&rules, &ada, 21), me.id));
    }

    #[test]
    fn a_page_that_comes_later_is_new_and_a_folder_never_is() {
        let (ws, ada, me) = (WorkspaceId::new(), person(), person());
        let mut reads = DocReads::default();
        reads.meet(ws, &[]);
        let first = page(ws, &ada, 10);
        assert!(reads.is_new(&first, me.id));
        let folder = DocSummaryDto {
            kind: DocKind::Folder,
            ..first
        };
        assert!(!reads.is_new(&folder, me.id));
    }

    #[test]
    fn whats_kept_reads_the_same_and_doesnt_grow_without_end() {
        let (ws, ada, me) = (WorkspaceId::new(), person(), person());
        let mut reads = DocReads::default();
        reads.meet(ws, &[]);
        let last = page(ws, &ada, 10);
        for _ in 0..=MOST_KEPT {
            reads.read(&page(ws, &ada, 10));
        }
        reads.read(&last);
        assert!(reads.meet(ws, std::slice::from_ref(&last)));
        assert_eq!(reads.0[&ws].read.len(), 1);
        let json = serde_json::to_string(&reads).expect("it can be kept");
        let again: DocReads = serde_json::from_str(&json).expect("and read");
        assert_eq!(again, reads);
        assert!(!again.is_new(&last, me.id));
    }
}
