//! Six small movements that say what just changed (idea 18): a new message settles into
//! its place, a reaction's number rolls to the next, someone joining a call steps in, faces
//! in a row make room for one that comes, a panel at the side slides from its edge, and a row
//! that changed places glides to its new one ([`glide`]). Words that change
//! have a way too ([`turning`]). They move as the rest of the app does
//! ([`crate::motion`]), and not at all where the system asks for less motion.
//!
//! Each plays once, for what just happened: what's drawn again, scrolled back to or
//! opened with its channel stands still ([`JustNow`]).
//!
//! Longer than those is what shows the message you were brought to ([`found`]).

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::time::{Duration, Instant};

use gpui::{
    AnimationExt as _, AnyElement, Context, Div, ElementId, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Styled as _, Window, div, px,
};
use yapp_client_core::cache::MessageView;
use yapp_domain::{ChannelId, ReactionEmoji, UserId};

use crate::composer::ComposeTarget;
use crate::landing::coming_in;
use crate::motion::{LEAVING, NUMBER, SMALL};
use crate::shell::Shell;

mod found;
pub(crate) use self::found::Found;
pub(crate) mod glide;
#[cfg(test)]
mod tests;
pub(crate) mod turning;

/// How long something counts as having just happened: until the longest of them is at rest.
const JUST_NOW: Duration = Duration::from_millis(420);

/// How far each comes from.
const SETTLE_FROM: Pixels = px(8.0);
const STEP_FROM: Pixels = px(10.0);
const SLIDE_FROM: Pixels = px(28.0);

/// More new messages than this at once is catching up, not talking: they stand still.
const MOST_SETTLING: usize = 3;

/// What "just now" is told by: the time, which `look` holds still while it photographs a
/// frame, as it does GPUI's.
pub(crate) fn time() -> Instant {
    #[cfg(all(debug_assertions, any(test, feature = "drawing-bench")))]
    return crate::look::time();
    #[cfg(not(all(debug_assertions, any(test, feature = "drawing-bench"))))]
    return Instant::now();
}

/// Whether what happened `at` that time, by [`time`], did so within the last moment.
pub(crate) fn just_now(at: Instant) -> bool {
    time().saturating_duration_since(at) < JUST_NOW
}

/// What happened within the last moment.
#[derive(Debug)]
pub(crate) struct JustNow<K>(HashMap<K, Instant>);

impl<K> Default for JustNow<K> {
    fn default() -> Self {
        JustNow(HashMap::new())
    }
}

impl<K: Eq + Hash> JustNow<K> {
    pub(crate) fn note(&mut self, what: K, now: Instant) {
        self.0
            .retain(|_, at| now.saturating_duration_since(*at) < JUST_NOW);
        self.0.insert(what, now);
    }

    /// All of it, in no order.
    pub(crate) fn all(&self, now: Instant) -> impl Iterator<Item = &K> {
        let just = move |at: &Instant| now.saturating_duration_since(*at) < JUST_NOW;
        (self.0.iter()).filter_map(move |(what, at)| just(at).then_some(what))
    }

    pub(crate) fn has(&self, what: &K, now: Instant) -> bool {
        (self.0.get(what)).is_some_and(|at| now.saturating_duration_since(*at) < JUST_NOW)
    }
}

/// What just moved in a list of messages.
#[derive(Debug, Default)]
pub(crate) struct RowMoves {
    /// Messages that just came at its end, by their local id.
    settling: JustNow<i64>,
    /// The reactions as they were last read, to tell a number that changed.
    numbers: HashMap<(i64, ReactionEmoji), u32>,
    /// The numbers that just changed, and what they were.
    rolling: HashMap<(i64, ReactionEmoji), (u32, Instant)>,
}

impl RowMoves {
    /// The list went from `before` rows to `after`, `prepended` of them older ones, its
    /// end in view or not. The new ones at the end settle; `id` says which each is.
    pub(crate) fn grew(
        &mut self,
        [before, prepended, after]: [usize; 3],
        end_in_view: bool,
        mut id: impl FnMut(usize) -> Option<i64>,
    ) {
        let first = before + prepended;
        let new = after.saturating_sub(first);
        if !end_in_view || before == 0 || new == 0 || new > MOST_SETTLING {
            return;
        }
        let now = time();
        for ix in first..after {
            if let Some(id) = id(ix) {
                self.settling.note(id, now);
            }
        }
    }

    /// `rows` were read again: note the numbers that changed since they were last.
    pub(crate) fn read(&mut self, rows: &[MessageView]) {
        let now = time();
        (self.rolling).retain(|_, (_, at)| now.saturating_duration_since(*at) < JUST_NOW);
        for row in rows {
            for reaction in &row.reactions {
                let which = (row.local_id, reaction.emoji.clone());
                let was = self.numbers.insert(which.clone(), reaction.count);
                if let Some(was) = was.filter(|was| *was != reaction.count) {
                    self.rolling.insert(which, (was, now));
                }
            }
        }
    }

    /// The rows read so far were let go of: what they were like no longer counts.
    pub(crate) fn forget(&mut self) {
        self.numbers.clear();
    }

    pub(crate) fn settles(&self, row: i64) -> bool {
        self.settling.has(&row, time())
    }

    /// What the number of `emoji` on `row` was until just now, if it changed.
    pub(crate) fn rolled_from(&self, row: i64, emoji: &ReactionEmoji) -> Option<u32> {
        let (was, at) = self.rolling.get(&(row, emoji.clone()))?;
        (time().saturating_duration_since(*at) < JUST_NOW).then_some(*was)
    }
}

/// Who just stepped into your call, and out of it.
#[derive(Debug, Default)]
pub(crate) struct SteppedIn {
    call: Option<ChannelId>,
    people: HashSet<UserId>,
    just: JustNow<UserId>,
    left: JustNow<UserId>,
}

impl SteppedIn {
    /// Your call is `call` now, with `people` in it, or more if that isn't `complete`.
    /// Whoever was there when you came to it, or comes back after the server restarted,
    /// didn't step in.
    pub(crate) fn follow(
        &mut self,
        call: Option<ChannelId>,
        people: HashSet<UserId>,
        complete: bool,
    ) {
        if self.call == call && !complete {
            self.people.extend(people);
            return;
        }
        if self.call == call {
            let now = time();
            for person in people.difference(&self.people) {
                self.just.note(*person, now);
            }
            for person in self.people.difference(&people) {
                self.left.note(*person, now);
            }
        } else {
            self.left = JustNow::default();
        }
        self.call = call;
        self.people = people;
    }

    pub(crate) fn has(&self, user: UserId) -> bool {
        self.just.has(&user, time())
    }

    /// Who was in it until just now, and hasn't come back.
    pub(crate) fn just_left(&self) -> Vec<UserId> {
        let left = self.left.all(time()).copied();
        left.filter(|user| !self.people.contains(user)).collect()
    }
}

/// The panel at the side: whether it just opened where there was none.
#[derive(Debug, Default)]
pub(crate) struct SidePanel {
    /// Where the window was last, and whether a panel was open there.
    last: Option<(ChannelId, bool)>,
    opened: Option<Instant>,
}

impl SidePanel {
    /// `channel` is on screen now, with a panel or not. Coming to a channel that has one
    /// open isn't opening it.
    pub(crate) fn follow(&mut self, channel: Option<ChannelId>, open: bool) {
        let now = channel.map(|channel| (channel, open));
        if let (Some((was_at, false)), Some((at, true))) = (self.last, now)
            && was_at == at
        {
            self.opened = Some(time());
        }
        self.last = now;
    }

    /// What's open in `channel` came its own way (`beside_chat.rs`).
    pub(crate) fn is_there(&mut self, channel: Option<ChannelId>) {
        self.last = channel.map(|channel| (channel, true));
        self.opened = None;
    }

    pub(crate) fn just_opened(&self) -> bool {
        self.opened.is_some_and(just_now)
    }
}

impl Shell {
    /// What just moved in `pane`'s list.
    pub(crate) fn moves_in(&self, pane: ComposeTarget) -> Option<&RowMoves> {
        let list = match pane {
            ComposeTarget::Channel => self.list.as_ref(),
            ComposeTarget::Thread => self.thread.as_ref().map(|t| &t.list),
        };
        list.map(|list| &list.moves)
    }

    /// Keep up with who's in your call, to show someone joining step in.
    pub(crate) fn follow_joining(&mut self) {
        let call = self.client.voice_here();
        let people = call
            .map(|call| self.client.voice_in(call))
            .unwrap_or_default();
        let people = people.into_iter().map(|p| p.user_id).collect();
        (self.stepped_in).follow(call, people, self.client.voice_complete());
    }

    /// Row `ix` of `pane`'s list, settling into place when it just came.
    pub(crate) fn render_moving_row(
        &mut self,
        pane: ComposeTarget,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let drawn = self.render_row(pane, ix, window, cx);
        let Some(row) = self.list_of(pane).and_then(|list| list.row(ix)) else {
            return drawn;
        };
        let id = row.local_id;
        if let Some(landing) = self.landing(pane, &row, cx) {
            return coming_in(drawn, &landing, cx.background_executor().now());
        }
        // What landed is in its place.
        let settles = !self.has_landed(pane, id);
        match self.moves_in(pane).is_some_and(|m| m.settles(id)) && settles {
            true => settling(drawn, id),
            false => drawn,
        }
    }
}

/// A new message, coming the last few points up into its place.
pub(crate) fn settling(row: AnyElement, id: i64) -> AnyElement {
    let id = ElementId::NamedInteger("settling".into(), id as u64);
    div()
        .relative()
        .w_full()
        .child(row)
        .with_spring(id, SMALL.once(), |row, at| {
            row.top(SETTLE_FROM * (1.0 - at.0)).opacity(at.0.min(1.0))
        })
        .into_any_element()
}

/// Someone who just joined, coming in from the side.
pub(crate) fn stepping_in(who: AnyElement, user: UserId) -> AnyElement {
    div()
        .relative()
        .child(who)
        .with_spring(
            ElementId::Name(format!("stepping-in-{user}").into()),
            SMALL.once(),
            |who, at| who.left(-STEP_FROM * (1.0 - at.0)).opacity(at.0.min(1.0)),
        )
        .into_any_element()
}

/// `user`'s face in a row of them, which takes `wide` of it, as it `comes` or goes: those after
/// it make room, or close up.
pub(crate) fn making_room(
    face: impl IntoElement,
    user: UserId,
    wide: f32,
    comes: bool,
) -> AnyElement {
    let which = if comes { "comes" } else { "goes" };
    let id = ElementId::Name(format!("{which}-{user}").into());
    let by = if comes { SMALL } else { LEAVING };
    (div().flex_none().child(face))
        .with_spring(id, by.once(), move |place, at| {
            let at = at.0.min(1.0);
            let there = if comes { at } else { 1.0 - at };
            let place = place.w(px(wide * there)).opacity(there);
            // Once it's all there, its ring may reach out again.
            match there < 1.0 {
                true => place.overflow_hidden(),
                false => place,
            }
        })
        .into_any_element()
}

/// The next conversation to catch up on, coming in where the last one was.
pub(crate) fn dealing(card: Div, channel: ChannelId) -> AnyElement {
    let id = ElementId::Name(format!("dealing-{channel}").into());
    (card.relative())
        .with_spring(id, SMALL.once(), |card, at| {
            card.left(STEP_FROM * (1.0 - at.0)).opacity(at.0.min(1.0))
        })
        .into_any_element()
}

/// A panel that just opened, coming from the window's edge. It isn't faded: what's in it
/// is kept from one drawing to the next (`sections.rs`), faded or not. One that stands
/// still has the same id round it, so what's inside keeps its place when it stops.
pub(crate) fn sliding(panel: AnyElement, just_opened: bool) -> AnyElement {
    let panel = div().relative().flex_none().h_full().child(panel);
    let id = "side-panel";
    match just_opened {
        true => panel
            .with_spring(id, SMALL.once(), |panel, at| {
                panel.left(SLIDE_FROM * (1.0 - at.0))
            })
            .into_any_element(),
        false => panel.id(id).into_any_element(),
    }
}

/// The sidebar, laid over the page just now: it comes from the left, as [`sliding`] does from
/// the right.
pub(crate) fn sliding_over(sidebar: Div, just_opened: bool) -> AnyElement {
    let sidebar = sidebar.absolute().top_0().left_0();
    let id = "sidebar-slides";
    match just_opened {
        true => sidebar
            .with_spring(id, SMALL.once(), |sidebar, at| {
                sidebar.left(-SLIDE_FROM * (1.0 - at.0))
            })
            .into_any_element(),
        false => sidebar.id(id).into_any_element(),
    }
}

/// A number that was `was` until just now: the old one rolls out as the new comes in,
/// upward when it grew. `line` is a line's height.
pub(crate) fn rolling(was: u32, number: u32, line: Pixels) -> AnyElement {
    let from = match number > was {
        true => line,
        false => -line,
    };
    let id = |which: &str| ElementId::Name(format!("{which}-{was}-{number}").into());
    let old: Div = div().absolute().left_0().child(was.to_string());
    div()
        .relative()
        .h(line)
        .overflow_hidden()
        .child(
            old.with_spring(id("rolls-out"), NUMBER.once(), move |n, at| {
                n.top(-from * at.0).opacity(1.0 - at.0)
            }),
        )
        .child(div().relative().child(number.to_string()).with_spring(
            id("rolls-in"),
            NUMBER.once(),
            move |n, at| n.top(from * (1.0 - at.0)).opacity(at.0),
        ))
        .into_any_element()
}
