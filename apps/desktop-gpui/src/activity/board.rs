//! What For you lists, decided without GPUI: its groups and rows, held still
//! while you're on it. A row you're looking at stays where it is: what it says follows
//! client-core, one that no longer needs you keeps its place without its words, and new
//! ones wait to be brought in. Only what you do yourself moves rows: finishing one,
//! putting it back, bringing in what's new.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use time::OffsetDateTime;
use yapp_client_core::friends::{FriendState, REQUEST_GONE};
use yapp_client_core::{Inbox, InboxAbout, InboxKey, InboxRow};
use yapp_domain::UserId;

use super::answering::asker;
use super::words::Words;
use crate::blocking::shown_name;
use crate::friends::FriendAction;

/// The page's groups, in the order shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Group {
    New,
    /// It comes later today, and doesn't need you yet.
    Later,
    Seen,
    AlsoNew,
}

impl Group {
    const ALL: [Group; 4] = [Group::New, Group::Later, Group::Seen, Group::AlsoNew];

    pub(super) fn title(self) -> &'static str {
        match self {
            Group::New => "New",
            Group::Later => "Later today",
            Group::Seen => "Seen, not done",
            Group::AlsoNew => "Also new",
        }
    }

    fn rows(self, inbox: &Inbox) -> &[InboxRow] {
        match self {
            Group::New => &inbox.new,
            Group::Later => &inbox.later,
            Group::Seen => &inbox.seen,
            Group::AlsoNew => &inbox.also_new,
        }
    }
}

/// One line of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Line {
    Heading(Group),
    Row(InboxKey),
}

/// A row as listed.
#[derive(Debug)]
pub(super) struct Listed {
    pub(super) row: InboxRow,
    /// Which group it belongs to, whichever it's drawn in.
    pub(super) group: Group,
    /// You opened it, and that was all it needed: it says what it did, and is over. Or it was a
    /// friend request: it says what became of that.
    over: bool,
    pub(super) words: Words,
}

impl Listed {
    fn new(row: &InboxRow, group: Group) -> Self {
        Listed {
            group,
            over: false,
            words: Words::of(row, group == Group::Later, OffsetDateTime::now_utc()),
            row: row.clone(),
        }
    }

    /// Whether it already says what `row` in `group` does.
    fn is(&self, row: &InboxRow, group: Group) -> bool {
        !self.over && self.group == group && self.row == *row
    }

    /// Not seen yet.
    pub(super) fn new_to_you(&self) -> bool {
        !self.over && matches!(self.group, Group::New | Group::AlsoNew)
    }

    /// If it's a friend request that's no longer listed, it says what became of that: you stand
    /// so with whoever asked (`now`).
    fn ends_as(&mut self, now: Option<&FriendState>) {
        let Some(from) = asker(&self.row) else {
            return;
        };
        let said = match now {
            // It waits still: more of them are listed as one row that counts them.
            Some(FriendState::AsksYou) => return,
            Some(FriendState::Friends) => FriendAction::Accept.done(shown_name(from), None),
            _ => REQUEST_GONE.to_owned(),
        };
        // Known better already, if it was answered here.
        if !self.over {
            self.words = Words::of_answered(from, said);
            self.over = true;
        }
    }

    /// It's of later today.
    pub(super) fn later(&self) -> bool {
        self.group == Group::Later
    }
}

/// Which lines were replaced, and by how many: for the list that draws them. The rest
/// stay, though what they say may have changed.
pub(super) type Change = Option<(Range<usize>, usize)>;

#[derive(Default)]
pub(super) struct Board {
    /// As client-core last had it.
    inbox: Arc<Inbox>,
    lines: Vec<Line>,
    /// The rows in `lines`; `None` for one that no longer needs you.
    rows: HashMap<InboxKey, Option<Listed>>,
    /// Rows you finished, until client-core answered: it may still list them.
    leaving: HashSet<InboxKey>,
    /// Where you stand with those who asked to be friends, as last looked up.
    pub(super) friends: HashMap<UserId, FriendState>,
    /// Rows you opened since everything was put where it belongs.
    opened: HashSet<InboxKey>,
    waiting: usize,
    untidy: bool,
    any_seen: bool,
}

impl Board {
    pub(super) fn lines(&self) -> &[Line] {
        &self.lines
    }

    pub(super) fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The row `key`, if it's listed and still needs you.
    pub(super) fn row(&self, key: InboxKey) -> Option<&Listed> {
        self.shown(key).filter(|listed| !listed.over)
    }

    /// The row `key` as it's drawn: one you opened says what it did, also once it's over.
    pub(super) fn shown(&self, key: InboxKey) -> Option<&Listed> {
        self.rows.get(&key)?.as_ref()
    }

    /// The rows that are over and still say what they did.
    pub(super) fn over(&self) -> impl Iterator<Item = &InboxRow> {
        let listed = self.rows.values().flatten();
        listed
            .filter(|listed| listed.over)
            .map(|listed| &listed.row)
    }

    /// Those of `keys` keep only their places.
    pub(super) fn blank(&mut self, keys: &[InboxKey]) {
        for key in keys {
            if let Some(held) = self.rows.get_mut(key) {
                *held = None;
            }
        }
    }

    /// You opened `key`. If that's all it needs, it doesn't lose its words under your eyes.
    pub(super) fn open(&mut self, key: InboxKey) {
        self.opened.insert(key);
    }

    /// The row `key` is drawn at `now`. What an event's says goes by the time, and it may
    /// have been listed long before.
    pub(super) fn drawn(&mut self, key: InboxKey, now: OffsetDateTime) {
        if let Some(Some(listed)) = self.rows.get_mut(&key)
            && matches!(listed.row.about, InboxAbout::Event { .. })
        {
            listed.words = Words::of(&listed.row, listed.later(), now);
        }
    }

    /// Everything listed that still needs you.
    pub(super) fn listed(&self) -> impl Iterator<Item = &Listed> {
        self.rows.values().flatten().filter(|listed| !listed.over)
    }

    /// How many new rows wait to be brought in.
    pub(super) fn waiting(&self) -> usize {
        self.waiting
    }

    /// Whether a row is only kept where it was: it no longer needs you, or belongs in
    /// another group now.
    pub(super) fn is_untidy(&self) -> bool {
        self.untidy
    }

    /// Whether there's anything for "Done with all seen" to finish.
    pub(super) fn any_seen(&self) -> bool {
        self.any_seen
    }

    /// What's asked at each draw, worked out as the list changes.
    fn look_over(&mut self) {
        self.untidy = self.find_untidy();
        self.any_seen = !self.seen().is_empty();
    }

    fn find_untidy(&self) -> bool {
        let kept = |group: Group| {
            let drawn = self.drawn_in(group);
            (drawn.into_iter()).any(|key| self.row(key).is_none_or(|row| row.group != group))
        };
        let later = self.inbox.later.iter().map(InboxRow::key);
        Group::ALL.into_iter().any(kept)
            || (later.into_iter())
                .any(|key| !self.rows.contains_key(&key) && !self.leaving.contains(&key))
    }

    /// The rows' keys, in the order shown.
    pub(super) fn keys(&self) -> impl DoubleEndedIterator<Item = InboxKey> {
        self.lines.iter().filter_map(|line| match line {
            Line::Row(key) => Some(*key),
            Line::Heading(_) => None,
        })
    }

    pub(super) fn first(&self) -> Option<InboxKey> {
        self.keys().next()
    }

    pub(super) fn last(&self) -> Option<InboxKey> {
        self.keys().next_back()
    }

    pub(super) fn line_of(&self, key: InboxKey) -> Option<usize> {
        self.lines.iter().position(|l| *l == Line::Row(key))
    }

    /// The rows drawn under Seen that are seen: not one marked unread since.
    pub(super) fn seen(&self) -> Vec<InboxKey> {
        let mut keys = self.drawn_in(Group::Seen);
        keys.retain(|key| self.row(*key).is_some_and(|row| row.group == Group::Seen));
        keys
    }

    /// The rows drawn under Seen that no longer need you.
    pub(super) fn gone_from_seen(&self) -> Vec<InboxKey> {
        let mut keys = self.drawn_in(Group::Seen);
        keys.retain(|key| self.row(*key).is_none());
        keys
    }

    /// The rows drawn in `group`, those that no longer need you too.
    fn drawn_in(&self, group: Group) -> Vec<InboxKey> {
        (self.lines.iter())
            .skip_while(|line| **line != Line::Heading(group))
            .skip(1)
            .map_while(|line| match line {
                Line::Row(key) => Some(*key),
                Line::Heading(_) => None,
            })
            .collect()
    }

    /// Client-core has `inbox` now. `still`: you're looking, so rows keep their places
    /// and new ones wait; with nothing here that needs you, there's nothing to hold but what
    /// became of a request.
    pub(super) fn take(&mut self, inbox: Arc<Inbox>, still: bool) -> Change {
        self.inbox = inbox;
        let mut now: HashMap<InboxKey, (Group, &InboxRow)> = HashMap::new();
        for group in Group::ALL {
            now.extend(
                group
                    .rows(&self.inbox)
                    .iter()
                    .map(|r| (r.key(), (group, r))),
            );
        }
        // A request you answered may be made again, once this one is no longer listed.
        let asked = |key: &InboxKey| matches!(key, InboxKey::FriendRequest(_));
        (self.leaving).retain(|key| !asked(key) || now.contains_key(key));
        now.retain(|key, _| !self.leaving.contains(key));
        let needs_you = |key| {
            now.get(key)
                .is_some_and(|(group, _)| *group != Group::Later)
        };
        let mut held = self.rows.iter();
        if !still || !held.any(|(key, held)| needs_you(key) || (asked(key) && held.is_some())) {
            return self.bring_in();
        }
        for (key, held) in &mut self.rows {
            match now.remove(key) {
                None => match held {
                    Some(held) if asked(key) => {
                        let from = asker(&held.row).map(|from| from.id);
                        held.ends_as(from.and_then(|id| self.friends.get(&id)));
                    }
                    Some(held) if self.opened.contains(key) => held.over = true,
                    _ => *held = None,
                },
                Some((group, row)) if held.as_ref().is_none_or(|h| !h.is(row, group)) => {
                    *held = Some(Listed::new(row, group))
                }
                Some(_) => {}
            }
        }
        // What's later today is no news: it comes in as you tidy up.
        let news = |(group, _): &&(Group, &InboxRow)| *group != Group::Later;
        self.waiting = now.values().filter(news).count();
        self.look_over();
        None
    }

    /// List everything as client-core has it: what waited comes in, what no longer needs
    /// you goes, and each row is in the group it belongs to now.
    pub(super) fn bring_in(&mut self) -> Change {
        self.rows.clear();
        self.opened.clear();
        self.waiting = 0;
        let mut groups = Group::ALL.map(|_| Vec::new());
        for (group, keys) in Group::ALL.into_iter().zip(&mut groups) {
            for row in group.rows(&self.inbox) {
                let key = row.key();
                if !self.leaving.contains(&key) {
                    self.rows.insert(key, Some(Listed::new(row, group)));
                    keys.push(key);
                }
            }
        }
        self.draw(groups)
    }

    /// You finished `keys`: they leave at once, without waiting for client-core.
    pub(super) fn leave(&mut self, keys: &[InboxKey]) -> Change {
        self.leaving.extend(keys);
        self.keep_rows(|key, _| !keys.contains(key))
    }

    /// The friend request `key` is over, and `said` is what became of it. It keeps its place.
    /// Says whether it's listed.
    pub(super) fn settle(&mut self, key: InboxKey, said: String) -> bool {
        let Some(held) = self.rows.get_mut(&key).and_then(Option::as_mut) else {
            return false;
        };
        let Some(from) = asker(&held.row) else {
            return false;
        };
        held.words = Words::of_answered(from, said);
        held.over = true;
        // Client-core may list it a moment longer.
        if self.inbox.row(key).is_some() {
            self.leaving.insert(key);
        }
        self.look_over();
        true
    }

    /// Client-core has finished `keys`: what it lists of them from now on is news.
    pub(super) fn answered(&mut self, keys: &[InboxKey]) {
        for key in keys {
            self.leaving.remove(key);
        }
    }

    fn keep_rows(&mut self, stays: impl Fn(&InboxKey, &Option<Listed>) -> bool) -> Change {
        self.rows.retain(|key, listed| stays(key, listed));
        if self.listed().all(Listed::later) {
            return self.bring_in();
        }
        let groups = Group::ALL.map(|group| {
            let mut keys = self.drawn_in(group);
            keys.retain(|key| self.rows.contains_key(key));
            keys
        });
        self.draw(groups)
    }

    /// Those of `keys` that need you again are back in their places at once, whatever
    /// else waits.
    pub(super) fn bring_back(&mut self, keys: &[InboxKey]) -> Change {
        self.answered(keys);
        let groups = Group::ALL.map(|group| {
            let mut drawn = self.drawn_in(group);
            for (ix, row) in group.rows(&self.inbox).iter().enumerate() {
                let key = row.key();
                if !keys.contains(&key) || self.rows.contains_key(&key) {
                    continue;
                }
                self.rows.insert(key, Some(Listed::new(row, group)));
                self.waiting = self.waiting.saturating_sub(1);
                // Before the first one drawn that comes after it.
                let later: HashSet<InboxKey> =
                    (group.rows(&self.inbox)[ix..].iter().map(InboxRow::key)).collect();
                let at = drawn.iter().position(|k| later.contains(k));
                drawn.insert(at.unwrap_or(drawn.len()), key);
            }
            drawn
        });
        self.draw(groups)
    }

    /// Draw `groups`, each under its heading if it has any. What the lines have in common
    /// with those before, at the top and at the end, stays.
    fn draw(&mut self, groups: [Vec<InboxKey>; 4]) -> Change {
        let mut lines = Vec::with_capacity(self.rows.len() + groups.len());
        for (group, keys) in Group::ALL.into_iter().zip(groups) {
            if !keys.is_empty() {
                lines.push(Line::Heading(group));
                lines.extend(keys.into_iter().map(Line::Row));
            }
        }
        let same = |(a, b): &(&Line, &Line)| a == b;
        let top = self.lines.iter().zip(&lines).take_while(same).count();
        let (old, new) = (&self.lines[top..], &lines[top..]);
        let end = (old.iter().rev().zip(new.iter().rev()))
            .take_while(same)
            .count();
        let (gone, come) = (old.len() - end, new.len() - end);
        self.lines = lines;
        self.look_over();
        (gone + come > 0).then_some((top..top + gone, come))
    }

    /// The row `by` steps from `from`, no further than either end; from nowhere, the
    /// first.
    pub(super) fn beside(&self, from: Option<InboxKey>, by: isize) -> Option<InboxKey> {
        let keys: Vec<InboxKey> = self.keys().collect();
        let at = from.and_then(|from| keys.iter().position(|k| *k == from));
        let to = at.map_or(0, |at| at.saturating_add_signed(by));
        keys.get(to).or(keys.last()).copied()
    }

    /// The row to go to when `keys` leave: the next one after them, else the one before.
    pub(super) fn after(&self, keys: &[InboxKey]) -> Option<InboxKey> {
        let all: Vec<InboxKey> = self.keys().collect();
        let last = all.iter().rposition(|k| keys.contains(k))?;
        let before = || all[..last].iter().rfind(|k| !keys.contains(k));
        all.get(last + 1).or_else(before).copied()
    }

    /// The row at `line` or the first one after it, else the last one before.
    pub(super) fn nearest(&self, line: usize) -> Option<InboxKey> {
        let row = |line: &Line| match line {
            Line::Row(key) => Some(*key),
            Line::Heading(_) => None,
        };
        let (before, from) = self.lines.split_at(line.min(self.lines.len()));
        (from.iter().find_map(row)).or_else(|| before.iter().rev().find_map(row))
    }
}
