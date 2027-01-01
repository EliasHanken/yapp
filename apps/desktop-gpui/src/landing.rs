//! What comes into a list of messages from a place you can see: your own words, out of the field
//! you wrote them in. It's the thing itself that moves, to where its row is by then, wherever
//! that goes meanwhile. So it's right for a long message, in a thread, in a group, and when
//! another message comes at the same moment.
//!
//! - [`Landings`]: what left its place, and the rows that came of it.
//! - [`Landing`]: one on its way.
//! - [`coming_in`]: the row, which makes room for itself as the words come.
//! - [`aloft`]: the words, over all else.
//! - `note`: "Sending" with its Undo, which waits until nothing flies.
//!
//! Nobody waits for any of it: the row is there from the first frame, for a click, a key and a
//! screen reader, and the field is empty for what you write next.

use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, IntoElement, ParentElement as _, Pixels, Point, SharedString,
    Size, Styled as _, Window, canvas, div, point, px,
};
use yapp_client_core::cache::{MessageView, Timeline};

use crate::composer::ComposeTarget;
use crate::motion::{self, Movement, Moving, between};
use crate::reply_place::Goes;
use crate::shell::Shell;

mod flight;
mod note;
#[cfg(test)]
mod tests;
pub(crate) use self::flight::aloft;

/// Words whose row isn't there by then weren't sent, or went where you can't see them.
const COMES_WITHIN: Duration = Duration::from_secs(2);
/// With files, as long as those take.
const WITH_FILES_WITHIN: Duration = Duration::from_secs(600);
/// As many letters as may be in one line.
const SHORT: usize = 200;
/// The most that are kept, on their way or landed.
const MOST: usize = 8;
/// From this many points on it goes calmly: a lively spring would go too far past its place.
const LONG_WAY: f32 = 300.0;
/// It never goes further past its place than this, however far it came.
const MOST_PAST: f32 = 5.0;
/// The name, the picture and what else is round the words come after them: then, and this softly.
const ROUND_AFTER: Duration = Duration::from_millis(190);

/// What left its place, and the rows that came of it.
#[derive(Default)]
pub(crate) struct Landings {
    leaving: VecDeque<Leaving>,
    landed: VecDeque<((ComposeTarget, i64), Landing)>,
    note: Option<note::Note>,
    /// Where the two fields are, as last drawn.
    fields: [Rc<Cell<Bounds<Pixels>>>; 2],
}

/// Words that left the field, whose row isn't there yet.
struct Leaving {
    /// Where they were written, and where they go.
    of: Timeline,
    to: Timeline,
    body: String,
    /// The newest row before them.
    after: i64,
    from: Bounds<Pixels>,
    field: Bounds<Pixels>,
    lead: Option<SharedString>,
    /// The files that go first, or nothing: then the row comes at once.
    files: bool,
    since: Instant,
}

impl Leaving {
    fn may_come(&self, now: Instant) -> bool {
        let within = match self.files {
            true => WITH_FILES_WITHIN,
            false => COMES_WITHIN,
        };
        now.saturating_duration_since(self.since) < within
    }
}

impl Landings {
    /// What was sent from `timeline` isn't after all, or was taken back: its words stay.
    pub(crate) fn words_stay(&mut self, timeline: Timeline) {
        self.leaving.retain(|leaving| leaving.of != timeline);
    }

    /// Another channel is open, or something covers the chat: nothing there is on its way any
    /// more.
    pub(crate) fn cut_short(&mut self) {
        self.leaving.clear();
        self.landed.clear();
    }

    /// Tells where `target`'s field is, whose box this is in.
    pub(crate) fn field_is_here(&self, target: ComposeTarget) -> impl IntoElement {
        let field = self.fields[target as usize].clone();
        let here = canvas(move |at, _, _| field.set(at), |_, _, _, _| {});
        here.absolute().top_0().left_0().size_full()
    }

    fn leaves(&mut self, leaving: Leaving) {
        if self.leaving.len() == MOST {
            self.leaving.pop_front();
        }
        self.leaving.push_back(leaving);
    }

    fn of(&self, pane: ComposeTarget, row: i64) -> Option<&Landing> {
        let landed = self.landed.iter().rev();
        (landed.into_iter()).find_map(|(which, landing)| (*which == (pane, row)).then_some(landing))
    }

    /// `row` of `timeline` is drawn, and it's yours: if it's what left a field, it lands.
    fn lands(&mut self, pane: ComposeTarget, timeline: Timeline, row: &MessageView, now: Instant) {
        self.leaving.retain(|leaving| leaving.may_come(now));
        let is_it = |leaving: &Leaving| {
            leaving.to == timeline
                && row.local_id > leaving.after
                && leaving.body == row.body.trim()
        };
        let Some(at) = self.leaving.iter().position(is_it) else {
            return;
        };
        let Some(leaving) = self.leaving.remove(at) else {
            return;
        };
        if self.landed.len() == MOST {
            self.landed.pop_front();
        }
        let landing = Landing {
            from: leaving.from,
            field: leaving.field,
            lead: leaving.lead,
            words: leaving.body.into(),
            rises: pane == ComposeTarget::Channel,
            way: Way::begins(now),
            shared: Rc::default(),
        };
        (self.landed).push_back(((pane, row.local_id), landing));
    }
}

/// Something on its way from one place to another.
#[derive(Clone)]
pub(crate) struct Landing {
    from: Bounds<Pixels>,
    /// The whole field it leaves.
    field: Bounds<Pixels>,
    /// What's put before the words as they're sent: whom they ask. The words themselves set
    /// out from where they were.
    lead: Option<SharedString>,
    words: SharedString,
    /// The words end at the foot of the list, which goes up as their row makes room.
    rises: bool,
    way: Way,
    shared: Rc<Cell<Shared>>,
}

/// What's known once it's drawn.
#[derive(Clone, Copy, Default)]
struct Shared {
    is_measured: bool,
    /// How it flies, if it's a long way.
    long_way: Option<Moving>,
    lead_wide: Pixels,
    /// How wide the words are, unless they're many.
    words_wide: Option<Pixels>,
    /// How high its row is.
    height: Pixels,
}

/// The ways of the words, of the room for them, and of what's round them.
#[derive(Clone, Copy)]
struct Way {
    began: Instant,
    flies: Moving,
    grows: Moving,
    round: Moving,
}

impl Way {
    fn begins(now: Instant) -> Self {
        Way {
            began: now,
            flies: Self::goes(motion::FLIGHT, now),
            grows: Self::goes(motion::ROOM, now),
            round: Self::goes(motion::LET_GO, now + ROUND_AFTER),
        }
    }

    /// From 0 to 1.
    fn goes(by: Movement, at: Instant) -> Moving {
        let mut way = Moving::share(0.0, at);
        way.go(1.0, by, at);
        way
    }
}

impl Landing {
    /// How far the words have come, from 0 to 1 and a little past it.
    fn flown(&self, now: Instant) -> f32 {
        self.flies().at(now)
    }

    fn flies(&self) -> Moving {
        self.shared.get().long_way.unwrap_or(self.way.flies)
    }

    fn is_over(&self, now: Instant) -> bool {
        let Way { grows, round, .. } = self.way;
        ![self.flies(), grows, round]
            .iter()
            .any(|way| way.moves(now))
    }

    /// How wide the lead and the words are, and how far they go, as it sets out to `to`.
    fn measure(&self, to: Bounds<Pixels>, window: &Window) {
        let mut shared = self.shared.get();
        if std::mem::replace(&mut shared.is_measured, true) {
            return;
        }
        let style = window.text_style();
        let size = style.font_size.to_pixels(window.rem_size());
        let wide = |line: SharedString| {
            let run = style.to_run(line.len());
            let line = (window.text_system()).shape_line(line, size, &[run], None);
            line.width()
        };
        // Of more than one line the others have nothing before them: those set out as they are.
        let one_line = to.size.height < size * 2.0;
        let lead = self.lead.clone().filter(|_| one_line);
        shared.lead_wide = lead.map_or(px(0.0), wide);
        // Of a text that fills its column anyway there's nothing to measure.
        shared.words_wide = (self.words.len() <= SHORT).then(|| {
            let lines = self.words.lines().map(|line| wide(line.to_owned().into()));
            lines.fold(px(0.0), Pixels::max)
        });
        self.shared.set(shared);
        // Its row has no height yet.
        let mut lies = to.origin;
        if self.rises {
            lies.y -= to.size.height;
        }
        let far = (lies - self.start(to.size)).magnitude() as f32;
        shared.long_way = (far > LONG_WAY).then(|| Way::goes(motion::trip(far), self.way.began));
        self.shared.set(shared);
    }

    /// Where words of this size set out.
    fn start(&self, words: Size<Pixels>) -> Point<Pixels> {
        let mut from = self.from.origin;
        from.x -= self.shared.get().lead_wide;
        // Of a long text the field showed the end.
        if words.height > self.from.size.height {
            from.y = self.from.bottom() - words.height;
        }
        from
    }

    /// Where what will be at `to` is now.
    fn at(&self, to: Bounds<Pixels>, now: Instant) -> Point<Pixels> {
        let from = self.start(to.size);
        let lies = to.origin;
        let share = self.flown(now);
        let past = between(from.y.into(), lies.y.into(), share) - f32::from(lies.y);
        let past = match share > 1.0 {
            // The name stands there.
            true => past.signum() * MOST_PAST * (1.0 - (-past.abs() / MOST_PAST).exp()),
            false => past,
        };
        let across = between(from.x.into(), lies.x.into(), share);
        point(px(across), lies.y + px(past))
    }
}

/// `row`, which makes room for itself as the words that belong in it land. Those aren't faded
/// with it.
pub(crate) fn coming_in(row: AnyElement, landing: &Landing, now: Instant) -> AnyElement {
    let grown = landing.way.grows.at(now).clamp(0.0, 1.0);
    let round = landing.way.round.at(now).clamp(0.0, 1.0);
    let shared = landing.shared.clone();
    // The words go to where they'll lie once there's room: what's round them is there already, or
    // the name would come up through them.
    let high = landing.shared.get().height;
    let low = match landing.rises {
        true => high * (1.0 - grown),
        false => px(0.0),
    };
    div()
        .relative()
        .w_full()
        .h(high * grown)
        .opacity(round)
        .child(
            div()
                .absolute()
                .top(-low)
                .left_0()
                .w_full()
                .child(row)
                .child(
                    canvas(
                        move |bounds, window, _| {
                            let height = bounds.size.height;
                            shared.set(Shared {
                                height,
                                ..shared.get()
                            });
                            window.request_animation_frame();
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                ),
        )
        .into_any_element()
}

impl Shell {
    /// What's in `target`'s field is sent as `body`, where it `goes`: its words leave for their row, and
    /// you see them land.
    pub(crate) fn words_leave(
        &mut self,
        target: ComposeTarget,
        goes: Goes,
        body: &str,
        files: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(of) = self.timeline_of(target) else {
            return;
        };
        let channel = of.channel();
        let to = match goes.thread_root {
            Some(root) => Timeline::Thread { channel, root },
            None => Timeline::Channel(channel),
        };
        let pane = [ComposeTarget::Channel, ComposeTarget::Thread]
            .into_iter()
            .find(|pane| self.timeline_of(*pane) == Some(to));
        if let Some(list) = pane.and_then(|pane| self.list_of(pane)) {
            list.state.scroll_to_end();
            list.state.set_follow_mode(gpui::FollowMode::Tail);
        }
        let from = (self.composer(target)).and_then(|c| c.input.read(cx).drawn_at());
        let Some(from) = from.filter(|_| !cx.reduce_motion()) else {
            return;
        };
        // Where you can't see them come, they don't set out.
        let Some(list) = pane.and_then(|pane| self.list_of(pane)) else {
            return;
        };
        // A list that just opened hasn't read its end yet.
        if let Some(last) = list.len().checked_sub(1) {
            list.row(last);
        }
        let newest = list.loaded_rows().map(|row| row.local_id).max();
        self.landings.leaves(Leaving {
            of,
            to,
            body: body.trim().to_owned(),
            after: newest.unwrap_or(i64::MIN),
            from,
            field: self.landings.fields[target as usize].get(),
            lead: self.put_before(target, body, cx),
            files,
            since: cx.background_executor().now(),
        });
    }

    /// How `row` of `pane` lands, while it does.
    pub(crate) fn landing(
        &mut self,
        pane: ComposeTarget,
        row: &MessageView,
        cx: &App,
    ) -> Option<Landing> {
        // They'd be drawn over that too.
        if self.window_covered() {
            self.landings.cut_short();
        }
        let now = cx.background_executor().now();
        if !self.landings.leaving.is_empty()
            && row.author.id == self.client.user_id()
            && let Some(timeline) = self.timeline_of(pane)
        {
            self.landings.lands(pane, timeline, row, now);
        }
        let landing = self.landings.of(pane, row.local_id)?;
        (!landing.is_over(now)).then(|| landing.clone())
    }

    /// Whether `row` of `pane` came in this way, so it doesn't settle as well.
    pub(crate) fn has_landed(&self, pane: ComposeTarget, row: i64) -> bool {
        self.landings.of(pane, row).is_some()
    }
}
