//! What the list of pages has in it, from the top down: the tree of the community, or all pages
//! by the day they were changed, or those that have what's typed in their name, and after them
//! those that have it in their text ([`super::in_text`]).

use gpui::SharedString;
use time::OffsetDateTime;
use yapp_domain::DocId;
use yapp_protocol::docs::DocSummaryDto;

use super::super::{DocsPage, Place};
use crate::docs::found::Piece;
use crate::docs::tree::{self, Line, Within};
use crate::docs::{find, is_folder, when};
use crate::remote::Remote;

/// How the pages stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::docs::page) enum Shows {
    Folders,
    ByDay,
    Found,
}

/// Rows under one name.
pub(super) struct Section<'a> {
    pub name: SharedString,
    /// How many there are, where that's said.
    pub count: Option<usize>,
    /// The name is the community's, over what stands at its top.
    pub is_top: bool,
    pub entries: Vec<Entry<'a>>,
}

pub(super) enum Entry<'a> {
    Doc(Listed<'a>),
    /// Something to say in a row's place.
    Quiet(&'static str),
    /// The list is on its way.
    Coming,
    /// The same, about what's going on.
    Said(&'static str),
    /// The list couldn't be loaded.
    Failed(&'a str),
    /// The text of the pages couldn't be searched.
    NotSearched(&'a str),
}

/// A doc as a row shows it.
pub(super) struct Listed<'a> {
    pub doc: &'a DocSummaryDto,
    /// Where it is in the tree; `None` in the other lists.
    pub line: Option<Line<'a>>,
    /// Which one it is from 1, of how many: of those next to it in the tree, and else of all.
    pub nth: (usize, usize),
    /// What's in it, while that isn't shown.
    pub within: Option<Within<'a>>,
    /// Something in it you may not change, so it can't be picked up. Said in the tree alone.
    pub holds_fixed: bool,
    /// What was found in its text.
    pub piece: Option<&'a Piece>,
}

impl<'a> Listed<'a> {
    /// One that isn't in the tree, the `nth`.
    pub(super) fn alone(doc: &'a DocSummaryDto, nth: (usize, usize)) -> Listed<'a> {
        Listed {
            doc,
            line: None,
            nth,
            within: None,
            holds_fixed: false,
            piece: None,
        }
    }
}

impl<'a> Section<'a> {
    pub(super) fn docs(&self) -> impl Iterator<Item = &Listed<'a>> {
        self.entries.iter().filter_map(|entry| match entry {
            Entry::Doc(listed) => Some(listed),
            _ => None,
        })
    }
}

impl DocsPage {
    pub(in crate::docs::page) fn shows(&self) -> Shows {
        match (self.overview.is_finding(), self.overview.by_day) {
            (true, _) => Shows::Found,
            (false, true) => Shows::ByDay,
            (false, false) => Shows::Folders,
        }
    }

    pub(in crate::docs::page) fn is_new(&self, doc: &DocSummaryDto) -> bool {
        self.everywhere
            .reads
            .borrow()
            .is_new(doc, self.client.user_id())
    }

    pub(super) fn sections(&self, now: OffsetDateTime) -> Vec<Section<'_>> {
        match self.shows() {
            Shows::Folders => (self.place.iter())
                .map(|place| self.place_section(place))
                .collect(),
            Shows::ByDay => self.by_day(now),
            Shows::Found => self.found(),
        }
    }

    /// The docs the arrows go through, from the top down.
    pub(in crate::docs::page) fn walked_docs(&self) -> Vec<DocId> {
        let sections = self.sections(OffsetDateTime::now_utc());
        let docs = sections.iter().flat_map(Section::docs);
        docs.map(|listed| listed.doc.id).collect()
    }

    fn place_section<'a>(&'a self, place: &'a Place) -> Section<'a> {
        let entries = match &place.docs {
            Remote::Loading => vec![Entry::Coming],
            Remote::Failed(why) => vec![Entry::Failed(why)],
            Remote::Loaded(all) if all.docs.is_empty() => vec![Entry::Quiet("No pages yet.")],
            Remote::Loaded(all) => {
                let within = tree::within(&all.docs, |doc| self.is_new(doc));
                let holds_fixed = tree::holding(&all.docs, |doc| !self.may_change(doc));
                let lines = tree::lines(&all.docs, &self.opened).into_iter();
                let rows = lines.map(|line| {
                    Entry::Doc(Listed {
                        doc: line.doc,
                        nth: (line.nth, line.of),
                        within: (within.get(&line.doc.id).copied()).filter(|_| !line.open),
                        holds_fixed: holds_fixed.contains(&line.doc.id),
                        line: Some(line),
                        piece: None,
                    })
                });
                rows.collect()
            }
        };
        Section {
            name: place.name.clone().into(),
            count: None,
            is_top: true,
            entries,
        }
    }

    /// What `doc` is in: "Raids › Bosses".
    pub(super) fn path_of(&self, doc: &DocSummaryDto) -> Option<String> {
        let over = self.way_to(doc);
        let path: Vec<&str> = over.iter().map(|d| d.title.as_str()).collect();
        (!path.is_empty()).then(|| path.join(" › "))
    }

    fn all_docs(&self) -> impl Iterator<Item = &DocSummaryDto> {
        self.place.iter().flat_map(Place::docs)
    }

    fn by_day(&self, now: OffsetDateTime) -> Vec<Section<'_>> {
        let mut pages: Vec<_> = self.all_docs().filter(|d| !is_folder(d)).collect();
        pages.sort_by_key(|d| std::cmp::Reverse(d.changed_at));
        let mut sections: Vec<Section> = Vec::new();
        let all = pages.len();
        for (ix, page) in pages.into_iter().enumerate() {
            let name = when::day_group(page.changed_at, now, &self.tz);
            if sections.last().is_none_or(|last| last.name != name) {
                sections.push(Section {
                    name: name.into(),
                    count: Some(0),
                    is_top: false,
                    entries: Vec::new(),
                });
            }
            if let Some(section) = sections.last_mut() {
                section
                    .entries
                    .push(Entry::Doc(Listed::alone(page, (ix + 1, all))));
                section.count = Some(section.entries.len());
            }
        }
        sections.extend(self.not_there());
        sections
    }

    /// The list isn't there yet, or couldn't be had: what's in it is neither by any day nor found.
    fn not_there(&self) -> Option<Section<'_>> {
        self.place.as_ref().and_then(|place| {
            let entry = match &place.docs {
                Remote::Loading => Entry::Coming,
                Remote::Failed(why) => Entry::Failed(why),
                Remote::Loaded(_) => return None,
            };
            Some(Section {
                name: place.name.clone().into(),
                count: None,
                is_top: true,
                entries: vec![entry],
            })
        })
    }

    /// Those with every typed word in their name, the best first, and then those with them in their
    /// text; nothing if there are none.
    fn found(&self) -> Vec<Section<'_>> {
        let named = self.found_by_name();
        let ids = named
            .iter()
            .flat_map(Section::docs)
            .map(|listed| listed.doc.id);
        let ids: Vec<DocId> = ids.collect();
        let all = named.into_iter().chain(self.found_in_text(&ids));
        all.chain(self.not_there()).collect()
    }

    fn found_by_name(&self) -> Option<Section<'_>> {
        let words = find::words(&self.overview.typed);
        let ranked = self.all_docs();
        let ranked = ranked.filter_map(|d| Some((find::rank(&d.title, &words)?, d)));
        let mut ranked: Vec<_> = ranked.collect();
        ranked.sort_by_key(|(rank, _)| *rank);
        let folders = ranked.iter().filter(|(_, d)| is_folder(d)).count();
        let name = match (folders, ranked.len() - folders) {
            (0, 0) => return None,
            (0, pages) => many(pages, "page"),
            (folders, 0) => many(folders, "folder"),
            (folders, pages) => format!("{} and {}", many(pages, "page"), many(folders, "folder")),
        };
        let all = ranked.len();
        let entries = ranked.into_iter().enumerate();
        let entries = entries.map(|(ix, (_, d))| Entry::Doc(Listed::alone(d, (ix + 1, all))));
        Some(Section {
            name: name.into(),
            count: None,
            is_top: false,
            entries: entries.collect(),
        })
    }

    /// Who else is in `listed`, or in what's in it while that isn't shown.
    pub(super) fn who_is_here(&self, listed: &Listed) -> crate::docs::here::Readers {
        let mut here = self.who_is_in(listed.doc);
        let is_closed = listed.line.is_some_and(|line| line.holds > 0 && !line.open);
        // Seldom anyone is, and then there's nothing to go through.
        if is_closed {
            let place = self.place(listed.doc.workspace_id);
            let place = place.filter(|p| !p.open.is_empty());
            let open = place.map(|p| (&p.open, p.docs()));
            let inside = open.into_iter().flat_map(|(open, docs)| {
                let inside = tree::inside(docs, listed.doc.id).into_iter();
                inside.filter(|d| open.contains_key(&d.id))
            });
            for doc in inside {
                let more = self.who_is_in(doc);
                here.unnamed += more.unnamed;
                for user in more.users {
                    let is_there = |u: &Option<_>| match (u, &user) {
                        (Some(a), Some(b)) => same_person(a, b),
                        _ => false,
                    };
                    if !here.users.iter().any(is_there) {
                        here.users.push(user);
                    }
                }
            }
        }
        here
    }
}

fn same_person(a: &yapp_protocol::http::UserDto, b: &yapp_protocol::http::UserDto) -> bool {
    a.id == b.id
}

/// "1 page", "3 pages".
fn many(n: usize, what: &str) -> String {
    match n {
        1 => format!("1 {what}"),
        _ => format!("{n} {what}s"),
    }
}
