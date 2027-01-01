//! A workspace's docs as the tree they stand in, made from the flat list the server sends:
//! the rows to draw with what's opened, and the way to a doc.
//!
//! The list is only what you see, and what you see is never inside something you don't. If a
//! server says so all the same, such a doc stands at the top.

use std::collections::{HashMap, HashSet};

use yapp_domain::DocId;
use yapp_protocol::docs::DocSummaryDto;

use super::is_folder;
use crate::rich_text::steps;

/// One row of the tree.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Line<'a> {
    pub(super) doc: &'a DocSummaryDto,
    /// 1 at the top.
    pub(super) level: usize,
    /// Where it stands among those next to it, from 1, and how many those are.
    pub(super) nth: usize,
    pub(super) of: usize,
    /// How many stand right in it.
    pub(super) holds: usize,
    /// What's in it is shown.
    pub(super) open: bool,
}

impl Line<'_> {
    /// "3 inside", for something that holds others, and "Empty" for a folder that doesn't.
    pub(super) fn holds_in_words(&self) -> Option<String> {
        match self.holds {
            0 => is_folder(self.doc).then(|| "Empty".to_owned()),
            n => Some(format!("{n} inside")),
        }
    }
}

type Inside<'a> = HashMap<Option<DocId>, Vec<&'a DocSummaryDto>>;

/// What stands right in what, each in the order of the list.
fn by_parent(docs: &[DocSummaryDto]) -> Inside<'_> {
    steps::take(docs.len());
    let there: HashSet<DocId> = docs.iter().map(|d| d.id).collect();
    let mut inside = Inside::new();
    for doc in docs {
        let parent = doc.parent.filter(|p| there.contains(p));
        inside.entry(parent).or_default().push(doc);
    }
    inside
}

/// The rows, from the top down, with what's in those that are `open`.
pub(super) fn lines<'a>(docs: &'a [DocSummaryDto], open: &HashSet<DocId>) -> Vec<Line<'a>> {
    let inside = by_parent(docs);
    let rows = |parent: Option<DocId>, level: usize| {
        let there = inside.get(&parent).map_or(&[][..], Vec::as_slice);
        let inside = &inside;
        let line = move |(ix, doc): (usize, &&'a DocSummaryDto)| {
            let holds = inside.get(&Some(doc.id)).map_or(0, Vec::len);
            Line {
                doc,
                level,
                nth: ix + 1,
                of: there.len(),
                holds,
                open: holds > 0 && open.contains(&doc.id),
            }
        };
        // Backwards, as the last put on the pile is taken first.
        there.iter().enumerate().map(line).rev().collect::<Vec<_>>()
    };
    let mut pile = rows(None, 1);
    let mut lines = Vec::new();
    while let Some(line) = pile.pop() {
        if line.open {
            pile.extend(rows(Some(line.doc.id), line.level + 1));
        }
        lines.push(line);
    }
    lines
}

/// What `doc` stands in, from the top down.
pub(super) fn way_to(docs: &[DocSummaryDto], doc: DocId) -> Vec<&DocSummaryDto> {
    let find = |id: DocId| docs.iter().find(|d| d.id == id);
    let up = |at: &&DocSummaryDto| at.parent.and_then(find);
    // No longer than there are docs, should a server ever send a loop.
    let over = std::iter::successors(find(doc), up).skip(1);
    let mut way: Vec<_> = over.take(docs.len()).collect();
    way.reverse();
    way
}

/// Everything in `doc`, at any depth.
pub(super) fn inside(docs: &[DocSummaryDto], doc: DocId) -> Vec<&DocSummaryDto> {
    let by_parent = by_parent(docs);
    let right_in = |id: DocId| by_parent.get(&Some(id)).into_iter().flatten().copied();
    let mut pile: Vec<_> = right_in(doc).collect();
    let mut found: Vec<&DocSummaryDto> = Vec::new();
    while let Some(at) = pile.pop() {
        // Not twice, should a server ever send a loop.
        if at.id != doc && !found.iter().any(|d| d.id == at.id) {
            found.push(at);
            pile.extend(right_in(at.id));
        }
    }
    found
}

/// What's in something, at any depth, in short.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Within<'a> {
    /// The page in it that was changed last.
    pub(super) newest: Option<&'a DocSummaryDto>,
    /// One of them is new to you.
    pub(super) has_new: bool,
}

/// [`Within`] for everything that holds a page. `is_new` says whether one is new to you.
pub(super) fn within(
    docs: &[DocSummaryDto],
    is_new: impl Fn(&DocSummaryDto) -> bool,
) -> HashMap<DocId, Within<'_>> {
    let by_id: HashMap<DocId, &DocSummaryDto> = docs.iter().map(|d| (d.id, d)).collect();
    let mut all: HashMap<DocId, Within> = HashMap::new();
    for page in docs.iter().filter(|d| !is_folder(d)) {
        let new = is_new(page);
        let up = |at: &DocId| by_id.get(at)?.parent.filter(|p| by_id.contains_key(p));
        // No longer than there are docs, should a server ever send a loop.
        for over in std::iter::successors(up(&page.id), up).take(docs.len()) {
            let within = all.entry(over).or_default();
            within.has_new |= new;
            if (within.newest).is_none_or(|newest| newest.changed_at < page.changed_at) {
                within.newest = Some(page);
            }
        }
    }
    all
}

/// Everything that holds, at any depth, one that `is` so.
pub(super) fn holding(
    docs: &[DocSummaryDto],
    is: impl Fn(&DocSummaryDto) -> bool,
) -> HashSet<DocId> {
    let by_id: HashMap<DocId, &DocSummaryDto> = docs.iter().map(|d| (d.id, d)).collect();
    let mut found = HashSet::new();
    for doc in docs.iter().filter(|d| is(d)) {
        let mut over = doc.parent;
        // What's over one that was found already was found with it, also in a loop.
        while let Some(at) = over
            .and_then(|at| by_id.get(&at))
            .filter(|at| found.insert(at.id))
        {
            over = at.parent;
        }
    }
    found
}

#[cfg(test)]
pub(super) mod tests {
    use time::OffsetDateTime;
    use uuid::Uuid;
    use yapp_domain::{DocKind, WorkspaceId};

    use super::*;

    pub(crate) fn id(n: u128) -> DocId {
        DocId::from_uuid(Uuid::from_u128(n))
    }

    pub(crate) fn doc(n: u128, parent: Option<u128>) -> DocSummaryDto {
        DocSummaryDto {
            id: id(n),
            workspace_id: WorkspaceId::from_uuid(Uuid::nil()),
            kind: DocKind::Page,
            parent: parent.map(id),
            closed: false,
            may_change: None,
            may_delete: None,
            title: n.to_string(),
            version: 1,
            changed_by: None,
            changed_at: OffsetDateTime::UNIX_EPOCH,
            authors: Vec::new(),
            more_authors: 0,
        }
    }

    fn titles(docs: &[DocSummaryDto], open: &[u128]) -> Vec<(String, usize)> {
        let open = open.iter().copied().map(id).collect();
        let lines = lines(docs, &open).into_iter();
        lines.map(|l| (l.doc.title.clone(), l.level)).collect()
    }

    #[test]
    fn whats_opened_shows_whats_in_it_one_level_further_in() {
        let docs = [doc(1, None), doc(2, Some(1)), doc(3, Some(2)), doc(4, None)];
        let rows = |open: &[u128]| titles(&docs, open);
        assert_eq!(rows(&[]), [("1".into(), 1), ("4".into(), 1)]);
        // Something open in what's closed isn't shown, and is still open after.
        assert_eq!(rows(&[2]), rows(&[]));
        assert_eq!(
            rows(&[1, 2]),
            [
                ("1".into(), 1),
                ("2".into(), 2),
                ("3".into(), 3),
                ("4".into(), 1)
            ]
        );
        let all = lines(&docs, &HashSet::from([id(1), id(4)]));
        assert!(all[0].open && !all[2].open, "nothing in it to show");
        assert_eq!((all[2].nth, all[2].of, all[0].holds), (2, 2, 1));
    }

    #[test]
    fn the_way_to_a_doc_starts_at_the_top() {
        let docs = [doc(1, None), doc(2, Some(1)), doc(3, Some(2)), doc(4, None)];
        let way = |n| -> Vec<String> {
            let way = way_to(&docs, id(n)).into_iter();
            way.map(|d| d.title.clone()).collect()
        };
        assert_eq!(way(3), ["1", "2"]);
        assert_eq!(way(4), [""; 0]);
        assert_eq!(way(9), [""; 0]);
        assert_eq!(inside(&docs, id(1)).len(), 2);
        assert_eq!(inside(&docs, id(4)).len(), 0);
    }

    #[test]
    fn whats_new_in_something_shows_all_the_way_up() {
        let mut docs = [doc(1, None), doc(2, Some(1)), doc(3, Some(2)), doc(4, None)];
        (docs[0].kind, docs[2].changed_at) = (
            DocKind::Folder,
            docs[0].changed_at.saturating_add(time::Duration::HOUR),
        );
        let within = within(&docs, |d| d.id == id(3));
        for over in [1, 2] {
            let over = within[&id(over)];
            assert_eq!(over.newest.map(|d| d.id), Some(id(3)));
            assert!(over.has_new);
        }
        assert_eq!(within.len(), 2, "nothing is in the others");
    }

    #[test]
    fn what_holds_one_like_that_is_all_thats_over_it() {
        // 1 holds 2, which holds 3 and 4; 5 holds 6.
        let docs = [
            doc(1, None),
            doc(2, Some(1)),
            doc(3, Some(2)),
            doc(4, Some(2)),
            doc(5, None),
            doc(6, Some(5)),
        ];
        let over = |ids: &[u128]| {
            let ids: Vec<DocId> = ids.iter().copied().map(id).collect();
            holding(&docs, |d| ids.contains(&d.id))
        };
        assert_eq!(over(&[3, 4]), HashSet::from([id(1), id(2)]));
        assert_eq!(over(&[1, 6]), HashSet::from([id(5)]), "not itself");
        assert!(over(&[]).is_empty());
        let odd = [doc(1, Some(2)), doc(2, Some(1)), doc(3, Some(9))];
        assert_eq!(holding(&odd, |_| true), HashSet::from([id(1), id(2)]));
    }

    #[test]
    fn a_doc_in_something_you_arent_sent_stands_at_the_top_and_a_loop_ends() {
        assert_eq!(titles(&[doc(2, Some(1))], &[]), [("2".into(), 1)]);
        let odd = [doc(1, Some(2)), doc(2, Some(1))];
        assert_eq!(titles(&odd, &[1, 2]), []);
        assert_eq!(way_to(&odd, id(1)).len(), 2);
        assert_eq!(inside(&odd, id(1)).len(), 1);
        assert_eq!(within(&odd, |_| false).len(), 2);
    }
}
