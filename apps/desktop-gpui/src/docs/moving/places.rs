//! Where a doc can go: into what, and why not into the rest.

use std::collections::{HashMap, HashSet};

use yapp_domain::{DocId, DocKind, MAX_DOC_DEPTH};
use yapp_protocol::docs::DocSummaryDto;

use super::super::tree;

/// Somewhere a doc can go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    /// `None` is the top of the workspace.
    pub(in crate::docs) into: Option<DocId>,
    pub(super) name: String,
    /// What it stands in itself: "Raids › Bosses".
    pub(super) under: String,
    pub(super) kind: DocKind,
    /// What the move does to who sees it, as it was when this was offered.
    pub(super) seen: Seen,
}

/// What a move does to who sees the doc and changes it, as far as that's known here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Seen {
    /// The workspace, if it goes to its top and everyone writes there.
    everyones: Option<String>,
    /// The closed places around where it is, and around where it goes.
    from: HashSet<DocId>,
    into: HashSet<DocId>,
}

impl Seen {
    /// That in words. Of no particular place it's what's always so.
    pub(super) fn in_words(&self) -> String {
        let there = match &self.everyones {
            Some(workspace) => format!("Everyone in {workspace} sees it there and can change it"),
            None => {
                "Whoever sees the new place sees it there, and whoever changes that can change it"
                    .to_owned()
            }
        };
        let hides = match self.into.is_subset(&self.from) {
            true => "",
            false => " Whoever doesn’t see the new place can’t see it any more.",
        };
        format!("What’s inside goes along. {there}, unless its own access says otherwise.{hides}")
    }
}

impl Target {
    /// `to` among `docs`, for `doc`, or with `None` the top of `workspace`, where everyone may
    /// write or not.
    pub(in crate::docs) fn of(
        docs: &[DocSummaryDto],
        doc: &DocSummaryDto,
        to: Option<&DocSummaryDto>,
        (workspace, is_everyones): (&str, bool),
    ) -> Target {
        let seen = Seen {
            everyones: (to.is_none() && is_everyones).then(|| workspace.to_owned()),
            from: closed_over(docs, doc),
            into: closed_around(docs, to),
        };
        let Some(to) = to else {
            return Target {
                into: None,
                name: format!("The top of {workspace}"),
                under: String::new(),
                kind: DocKind::Folder,
                seen,
            };
        };
        let over = tree::way_to(docs, to.id);
        let over: Vec<&str> = over.iter().map(|d| d.title.as_str()).collect();
        Target {
            into: Some(to.id),
            name: to.title.clone(),
            under: over.join(" › "),
            kind: to.kind,
            seen,
        }
    }

    /// As in "Moved to Raids", "Moved to the top of Gamers".
    pub(in crate::docs) fn in_words(&self) -> String {
        match (self.into, self.name.strip_prefix("The top")) {
            (None, Some(of)) => format!("the top{of}"),
            _ => self.name.clone(),
        }
    }

    pub(super) fn who_sees_it(&self) -> String {
        self.seen.in_words()
    }

    /// Whoever sees the doc where it is sees it there as well, and nobody else, as far as that's
    /// known here: two closed places may be for just the same people.
    pub(in crate::docs) fn same_see_it(&self) -> bool {
        self.seen.from == self.seen.into
    }

    /// Whether a move there does to who sees it what one to `other` does.
    pub(in crate::docs) fn is_seen_like(&self, other: &Target) -> bool {
        self.seen == other.seen
    }

    /// The closed places around what's there.
    pub(in crate::docs) fn closed(&self) -> &HashSet<DocId> {
        &self.seen.into
    }

    #[cfg(test)]
    pub(super) fn pretend(name: &str, under: &str) -> Target {
        Target {
            into: Some(DocId::new()),
            name: name.into(),
            under: under.into(),
            kind: DocKind::Folder,
            seen: Seen::default(),
        }
    }
}

/// Why a doc can't go somewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::docs) enum Cant {
    /// It's there.
    Already,
    /// That's the doc, or something in it.
    Itself,
    TooDeep,
    /// You may not put anything there.
    Change,
    /// Others would see it there, or not see it any more, and that's not yours to say.
    WhoSees,
    /// That's in another workspace than the one it's in, which is this.
    OutOf(String),
}

impl Cant {
    /// In a few words, for beside the place.
    pub(in crate::docs) fn why(&self) -> String {
        match self {
            Cant::Already => "It’s here already".into(),
            Cant::Itself => "Not into itself".into(),
            Cant::TooDeep => format!("Only {MAX_DOC_DEPTH} levels fit"),
            Cant::Change => "You can only read here".into(),
            Cant::WhoSees => "You can’t change who sees it".into(),
            Cant::OutOf(workspace) => format!("It stays in {workspace}"),
        }
    }
}

/// A doc that's to go somewhere among `docs`, its workspace's.
pub(in crate::docs) struct Going<'a> {
    docs: &'a [DocSummaryDto],
    pub(in crate::docs) doc: &'a DocSummaryDto,
    /// What goes along, and itself.
    all: HashSet<DocId>,
    levels: HashMap<DocId, usize>,
    /// How many levels it takes.
    high: usize,
}

impl<'a> Going<'a> {
    pub(in crate::docs) fn new(docs: &'a [DocSummaryDto], doc: &'a DocSummaryDto) -> Going<'a> {
        let every = docs.iter().map(|d| d.id).collect();
        let levels = tree::lines(docs, &every).into_iter();
        let levels: HashMap<DocId, usize> = levels.map(|l| (l.doc.id, l.level)).collect();
        let level_of = |id: DocId| levels.get(&id).copied().unwrap_or(1);
        let inside = tree::inside(docs, doc.id);
        let here = level_of(doc.id);
        let deepest = inside.iter().map(|d| level_of(d.id)).max();
        Going {
            docs,
            doc,
            all: inside.iter().map(|d| d.id).chain([doc.id]).collect(),
            high: deepest.unwrap_or(here).saturating_sub(here) + 1,
            levels,
        }
    }

    /// Whether `doc` goes along, or is what goes.
    pub(in crate::docs) fn takes(&self, doc: DocId) -> bool {
        self.all.contains(&doc)
    }

    /// Whether it can go into `to`, or with `None` to the top. `refuses` says why you may not put
    /// it there.
    pub(in crate::docs) fn to(
        &self,
        to: Option<&DocSummaryDto>,
        refuses: impl Fn(Option<&DocSummaryDto>) -> Option<Cant>,
    ) -> Result<(), Cant> {
        if to.is_some_and(|to| self.takes(to.id)) {
            return Err(Cant::Itself);
        }
        if self.doc.parent == to.map(|to| to.id) {
            return Err(Cant::Already);
        }
        if let Some(why) = refuses(to) {
            return Err(why);
        }
        let level = to.map_or(0, |to| self.levels.get(&to.id).copied().unwrap_or(1));
        match level + self.high <= MAX_DOC_DEPTH {
            true => Ok(()),
            false => Err(Cant::TooDeep),
        }
    }
}

/// Where `doc` can go among `docs`, its workspace's. `workspace` is its name, and whether everyone
/// writes at its top. `refuses` says why you may not put it into a doc, or at the top.
pub(in crate::docs) fn targets(
    docs: &[DocSummaryDto],
    doc: &DocSummaryDto,
    workspace: (&str, bool),
    refuses: impl Fn(Option<&DocSummaryDto>) -> Option<Cant>,
) -> Vec<Target> {
    let going = Going::new(docs, doc);
    let all = tree::lines(going.docs, &docs.iter().map(|d| d.id).collect());
    let into = all.iter().map(|line| Some(line.doc));
    let can = std::iter::once(None)
        .chain(into)
        .filter(|to| going.to(*to, &refuses).is_ok());
    can.map(|to| Target::of(docs, doc, to, workspace)).collect()
}

/// The closed ones around whatever is in `place`, or at the top.
fn closed_around(docs: &[DocSummaryDto], place: Option<&DocSummaryDto>) -> HashSet<DocId> {
    let way = place.map(|to| tree::way_to(docs, to.id).into_iter().chain([to]));
    let closed = way.into_iter().flatten().filter(|d| d.closed);
    closed.map(|d| d.id).collect()
}

/// The same for `doc`, where it is.
pub(in crate::docs) fn closed_over(docs: &[DocSummaryDto], doc: &DocSummaryDto) -> HashSet<DocId> {
    let way = tree::way_to(docs, doc.id).into_iter();
    way.filter(|d| d.closed).map(|d| d.id).collect()
}

/// Nobody who doesn't see `doc` where it is would in `to` (`None`: the top), and nobody loses what
/// somebody else made. That's how far those go who don't manage the workspace. Whom a closed place
/// is for isn't told here, so one for just the same people isn't known as such.
pub(in crate::docs) fn opens_and_hides_nothing(
    docs: &[DocSummaryDto],
    doc: &DocSummaryDto,
    to: Option<&DocSummaryDto>,
) -> bool {
    let (from, into) = (closed_over(docs, doc), closed_around(docs, to));
    let going = std::iter::once(doc).chain(tree::inside(docs, doc.id));
    let mut theirs = going.map(|d| d.may_delete == Some(true));
    from.is_subset(&into) && (into.is_subset(&from) || theirs.all(|is| is))
}

#[cfg(test)]
mod tests {
    use super::super::super::tree::tests::{doc, id};
    use super::*;

    fn named(targets: &[Target]) -> Vec<&str> {
        targets.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn a_closed_place_is_left_by_nobody_and_entered_with_ones_own() {
        // 1 is closed and holds 2; 3 in it is closed as well. 4 holds 5; 6 is closed.
        let mut docs = [
            doc(1, None),
            doc(2, Some(1)),
            doc(3, Some(1)),
            doc(4, None),
            doc(5, Some(4)),
            doc(6, None),
        ];
        for ix in [0, 2, 5] {
            docs[ix].closed = true;
        }
        for ix in [1, 3] {
            docs[ix].may_delete = Some(true);
        }
        let may = |docs: &[DocSummaryDto], ix: usize, to: Option<u128>| {
            let to = to.map(|to| docs.iter().find(|d| d.id == id(to)).unwrap());
            opens_and_hides_nothing(docs, &docs[ix], to)
        };
        // Out of it nothing goes, also what's one's own; further in, what's one's own.
        assert!(!may(&docs, 1, None) && !may(&docs, 1, Some(4)) && !may(&docs, 1, Some(6)));
        assert!(may(&docs, 1, Some(1)) && may(&docs, 1, Some(3)));
        assert!(!may(&docs, 2, None), "its own setting isn't all there is");
        // With somebody else's in it, it isn't one's own.
        assert!(!may(&docs, 3, Some(1)) && !may(&docs, 4, Some(1)));
        assert!(may(&docs, 4, None) && may(&docs, 5, Some(4)));
        docs[4].may_delete = Some(true);
        assert!(may(&docs, 3, Some(1)));
    }

    #[test]
    fn a_doc_goes_anywhere_but_into_itself_where_it_is_or_too_deep() {
        // 1 holds 2, which holds 3; 4 to 8 stand in each other.
        let docs = [
            doc(1, None),
            doc(2, Some(1)),
            doc(3, Some(2)),
            doc(4, None),
            doc(5, Some(4)),
            doc(6, Some(5)),
            doc(7, Some(6)),
            doc(8, Some(7)),
        ];
        let anywhere = |_: Option<&DocSummaryDto>| None;
        // 2 and what's in it are two high: under 7, at four deep, it just fits.
        let for_2 = targets(&docs, &docs[1], ("Home", true), anywhere);
        assert_eq!(named(&for_2), ["The top of Home", "4", "5", "6", "7"]);
        let for_1 = targets(&docs, &docs[0], ("Home", true), anywhere);
        assert_eq!(named(&for_1), ["4", "5", "6"], "it's at the top");
        let mine = |to: Option<&DocSummaryDto>| match to {
            Some(to) if to.id == id(5) => None,
            _ => Some(Cant::Change),
        };
        let mine = targets(&docs, &docs[1], ("Home", true), mine);
        assert_eq!((named(&mine), &mine[0].under[..]), (vec!["5"], "4"));
    }

    #[test]
    fn a_place_that_isnt_offered_says_why() {
        // 1 holds 2, which holds 3; 4 to 8 stand in each other.
        let docs = [
            doc(1, None),
            doc(2, Some(1)),
            doc(3, Some(2)),
            doc(4, None),
            doc(5, Some(4)),
            doc(6, Some(5)),
            doc(7, Some(6)),
            doc(8, Some(7)),
        ];
        let going = Going::new(&docs, &docs[1]);
        let to = |ix: usize| going.to(Some(&docs[ix]), |_| None);
        assert_eq!(to(0), Err(Cant::Already));
        assert_eq!((to(1), to(2)), (Err(Cant::Itself), Err(Cant::Itself)));
        assert_eq!((to(6), to(7)), (Ok(()), Err(Cant::TooDeep)));
        assert_eq!(going.to(None, |_| None), Ok(()));
        // What it is comes before what you may.
        let nothing = |_: Option<&DocSummaryDto>| Some(Cant::Change);
        assert_eq!(going.to(Some(&docs[2]), nothing), Err(Cant::Itself));
        assert_eq!(going.to(Some(&docs[3]), nothing), Err(Cant::Change));
        assert_eq!(going.to(Some(&docs[7]), nothing), Err(Cant::Change));
    }

    #[test]
    fn the_same_see_it_where_the_same_places_around_are_closed() {
        // 1 is closed and holds 2 and 3, which holds 4; 5 is open, and 6 closed.
        let mut docs = [
            doc(1, None),
            doc(2, Some(1)),
            doc(3, Some(1)),
            doc(4, Some(3)),
            doc(5, None),
            doc(6, None),
        ];
        (docs[0].closed, docs[5].closed) = (true, true);
        let there = |ix: usize, to: Option<usize>| {
            Target::of(&docs, &docs[ix], to.map(|to| &docs[to]), ("Home", true))
        };
        let same = |ix: usize, to: Option<usize>| there(ix, to).same_see_it();
        assert!(same(3, Some(0)) && same(1, Some(2)));
        assert!(!same(1, None) && !same(1, Some(5)) && !same(4, Some(2)));
        // Its own setting goes along with it.
        assert!(same(5, Some(4)) && same(4, None));
        // Some lose sight of it only where it gets into something closed.
        let hides = |ix: usize, to: Option<usize>| {
            let says = there(ix, to).who_sees_it();
            says.ends_with("can’t see it any more.")
        };
        assert!(hides(4, Some(2)) && hides(1, Some(5)));
        assert!(!hides(1, None) && !hides(3, Some(0)) && !hides(4, None));
    }
}
