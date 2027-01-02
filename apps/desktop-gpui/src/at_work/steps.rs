//! The line on top and the steps under it: where each of them goes as it's told, and how it looks on
//! its way. The newest is on top, and the older ones gather in "9 steps done".

use std::collections::BTreeSet;
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Hsla, InteractiveElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use super::card::{CARD, Card};
use super::sheet::{BODY, HEAD, LABEL, LABEL_BOLD, Line, Out, R, SMALL, mix, part, r, tall, wide};
use super::springs::{Moment, Roll, Sp, all};
use super::{Ball, Is, OnPress, Press, Question, Says, Stands, Step};
use crate::ball::{State, ball};
use crate::icons::Icon;
use crate::motion::{lively, mix as blend, plain};
use crate::small_moves::turning::Turns;
use crate::ui::focus::reachable;

/// How high the head of the helpers' lane is.
const HEAD_OF_HELPERS: f32 = 38.0;
/// The middle of the helpers' lane, and where words begin with one lane and with two.
const HELPERS: f32 = 14.0;
const PAD: [f32; 2] = [0.0, 40.0];
const ROW: f32 = 36.0;
/// What a question has under its row.
const PLACE: f32 = 22.0;
/// How wide the small picture is, and how high.
const PICTURE: [f32; 2] = [190.0, 200.0];
const SLIM: f32 = 150.0;
/// Words get no longer lines than this.
const LINES: f32 = 640.0;
/// It gets no wider: what's made stays beside the steps.
const WIDEST: f32 = LINES + BESIDE + PICTURE[0];
/// Between the steps and the picture.
const BESIDE: f32 = 22.0;
/// How many that are done stay in sight while it works.
const LAST: usize = 2;
/// The row of the question; no step is called that, whose keys begin with "step-".
const QUESTION: &str = "question";
/// Between two frames of what only goes round, as the ball has it.
const FRAME: Duration = Duration::from_micros(33_333);

/// How a row stands: as its step, or it's the question.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Step(Is),
    Asking,
}

struct Row {
    key: String,
    kind: Kind,
    by: Option<u32>,
    /// The failed row that it goes past.
    round: Option<String>,
    name: Turns,
    title: String,
    count: Option<(Roll, Option<u32>)>,
    /// From the ball to its place.
    born: Sp,
    y: Sp,
    high: Sp,
    seen: Sp,
    full: Sp,
    check: Sp,
    bad: Sp,
    /// The rows it goes on from.
    after: Vec<String>,
    /// The plan has it no more.
    gone: bool,
}

/// The line on top, or one that's leaving.
struct Head {
    words: String,
    count: Option<Roll>,
    seen: Sp,
    y: Sp,
}

/// Which lane a row is in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lane {
    Agent,
    Helpers,
}

impl Row {
    fn lane(&self) -> Lane {
        match self.by {
            None => Lane::Agent,
            Some(_) => Lane::Helpers,
        }
    }

    /// Whether it lies with the others once newer ones came.
    fn is_done(&self) -> bool {
        self.kind == Kind::Step(Is::Done)
    }
}

/// An agent's work as it's drawn now.
pub(crate) struct Work {
    says: Says,
    rows: Vec<Row>,
    heads: Vec<Head>,
    far: Option<Roll>,
    far_wide: f32,
    card: Option<Card>,
    two: Sp,
    high: Sp,
    pile: Sp,
    pile_seen: Sp,
    piled: Roll,
    /// All steps are shown.
    all: bool,
    /// What came of it, in words: how much of that is there, and how high it is.
    words: Sp,
    words_high: [f32; 2],
    /// How far these words push down the helpers' head, which stands under them.
    pushed: Sp,
    width: f32,
    at: Moment,
    moves: bool,
    /// How much of it is there, where it comes as one looks.
    came: Sp,
    /// And then its name and its words are seen.
    named: Sp,
    /// It was laid out once.
    laid: bool,
}

impl Work {
    /// The work as it stands already: nothing of that comes as if it were new.
    pub(crate) fn new(says: Says, now: Instant) -> Work {
        let mut work = Work::empty(says.clone(), Moment { now, less: true });
        work.take(says);
        work
    }

    /// Work that begins as one looks: it comes in, and all that it says comes from the ball.
    pub(crate) fn comes(says: Says, now: Instant) -> Work {
        let at = Moment { now, less: false };
        let mut work = Work::empty(says.clone(), at);
        work.laid = true;
        work.came = Sp::part(0.0, at);
        work.came.go(1.0, plain(400.0), at);
        // Its ball gets there first.
        work.named = Sp::part(0.0, at);
        work.named.go_later(1.0, plain(240.0), 300, at);
        work.take(says);
        work
    }

    /// It goes, as nobody works on it any more and nothing was said, or it's there after all.
    pub(crate) fn stays(&mut self, stays: bool, now: Instant) {
        let at = Moment { now, less: false };
        let to = if stays { 1.0 } else { 0.0 };
        self.came.go(to, plain(300.0), at);
    }

    /// How much room it has made for itself, and how much is seen of its name and its words,
    /// each from 0 to 1.
    pub(crate) fn came(&mut self, now: Instant, less: bool) -> [f32; 2] {
        let at = Moment { now, less };
        all([&mut self.came, &mut self.named], at);
        [part(self.came.v), part(self.named.v)]
    }

    fn empty(says: Says, at: Moment) -> Work {
        Work {
            rows: Vec::new(),
            heads: Vec::new(),
            far: None,
            far_wide: 0.0,
            card: None,
            two: Sp::part(0.0, at),
            high: Sp::px(56.0, at),
            pile: Sp::px(58.0, at),
            pile_seen: Sp::part(0.0, at),
            piled: Roll::new(0, at),
            all: false,
            words: Sp::part(0.0, at),
            words_high: [0.0; 2],
            pushed: Sp::part(0.0, at),
            width: LINES,
            at,
            moves: true,
            came: Sp::part(1.0, at),
            named: Sp::part(1.0, at),
            laid: false,
            says,
        }
    }

    /// What's said now. What's new of it comes from the ball, and what was there goes on from where
    /// it is.
    pub(crate) fn say(&mut self, says: Says, now: Instant) {
        self.at.now = now;
        self.take(says);
    }

    /// The picture of what's made, as it was said last.
    pub(crate) fn picture(&self) -> Option<super::Picture> {
        self.says.made.as_ref()?.picture.clone()
    }

    fn take(&mut self, says: Says) {
        let at = self.at;
        let (count, words) = &says.head;
        self.head(words, *count);
        match (says.far, &mut self.far) {
            (Some((done, _)), Some(roll)) => roll.set(done, at),
            (Some((done, _)), far) => *far = Some(Roll::new(done, at)),
            (None, far) => *far = None,
        }
        for step in &says.steps {
            self.step(step);
        }
        let stays = |row: &Row| match row.kind {
            Kind::Asking => says.question.is_some(),
            Kind::Step(_) => says.steps.iter().any(|step| step.key == row.key),
        };
        for row in &mut self.rows {
            row.gone = !stays(row);
        }
        if let Some(question) = &says.question {
            self.asks(question);
        }
        let helped = says.steps.iter().any(|step| step.by.is_some());
        self.two.go(f32::from(helped), lively(500.0), at);
        let done = says.stands == Stands::Done;
        match (&says.made, &mut self.card) {
            (Some(made), Some(card)) => card.shows(made, at),
            (Some(made), card) => *card = Some(Card::new(made, at)),
            (None, card) => *card = None,
        }
        if let Some(card) = &mut self.card
            && done
        {
            card.finish(at);
            for head in &mut self.heads {
                head.seen.go(0.0, plain(200.0), at);
            }
        }
        let has_words =
            says.stands.is_over() && (says.sentence.is_some() || says.not_checked.is_some());
        // They come where the steps were, once those are gone.
        if has_words && self.words.to < 0.5 {
            self.words.go_later(1.0, plain(400.0), 200, at);
        } else if !has_words {
            self.words.go(0.0, plain(400.0), at);
        }
        self.says = says;
        self.moves = true;
    }

    fn head(&mut self, words: &str, count: Option<u32>) {
        let at = self.at;
        if let Some(head) = self.heads.last_mut()
            && head.words == words
            && head.count.is_some() == count.is_some()
        {
            if let (Some(roll), Some(n)) = (&mut head.count, count) {
                roll.set(n, at);
            }
            return;
        }
        for head in &mut self.heads {
            head.seen.go(0.0, plain(160.0), at);
            head.y.go(-12.0, plain(200.0), at);
        }
        let first = self.heads.is_empty();
        let mut head = Head {
            words: words.to_owned(),
            count: count.map(|n| Roll::new(n, at)),
            seen: Sp::part(0.0, at),
            y: Sp::px(if first { 0.0 } else { 14.0 }, at),
        };
        head.seen.go(1.0, plain(260.0), at);
        head.y.go(0.0, lively(300.0), at);
        self.heads.push(head);
        if self.heads.len() > 3 {
            self.heads.remove(0);
        }
    }

    fn step(&mut self, step: &Step) {
        let at = self.at;
        if !self.rows.iter().any(|row| row.key == step.key) {
            // It goes on from the last one of the same hands, and a helper's first from the agent's.
            let same = self
                .rows
                .iter()
                .rfind(|row| row.by == step.by && row.kind != Kind::Asking && !row.gone);
            let agents = |row: &&Row| row.by.is_none() && row.kind != Kind::Asking && !row.gone;
            let after = same.or_else(|| self.rows.iter().rfind(agents));
            let after = after.map(|row| row.key.clone()).into_iter().collect();
            let row = self.new_row(&step.key, Kind::Step(step.is), step.by, after);
            self.rows.push(row);
        }
        // What's done for a failed one goes on from where that one did.
        let failed = step.round.as_ref();
        let failed = failed.and_then(|key| self.rows.iter().find(|row| row.key == *key));
        let from = failed.map(|row| row.after.clone());
        let Some(row) = self.rows.iter_mut().find(|row| row.key == step.key) else {
            return;
        };
        row.kind = Kind::Step(step.is);
        row.by = step.by;
        row.round.clone_from(&step.round);
        if let Some(from) = from {
            row.after = from;
        }
        row.title.clone_from(&step.name);
        row.name.say(&step.name, at.now);
        match (step.count, &mut row.count) {
            (Some((n, of)), Some((roll, all))) => {
                roll.set(n, at);
                *all = of;
            }
            (Some((n, of)), count) => *count = Some((Roll::new(n, at), of)),
            (None, count) => *count = None,
        }
        let full = match (step.is, step.count) {
            (Is::Done | Is::Failed, _) => 1.0,
            (_, Some((n, Some(of)))) if of > 0 => n as f32 / of as f32,
            _ => 0.0,
        };
        row.full.go(full, plain(300.0), at);
        row.check
            .go(f32::from(step.is == Is::Done), lively(340.0), at);
        row.bad
            .go(f32::from(step.is == Is::Failed), lively(340.0), at);
    }

    fn asks(&mut self, question: &Question) {
        let at = self.at;
        if !self.rows.iter().any(|row| row.kind == Kind::Asking) {
            let last = self.rows.iter().rfind(|row| row.by.is_none() && !row.gone);
            let after = last.map(|row| row.key.clone()).into_iter().collect();
            let row = self.new_row(QUESTION, Kind::Asking, None, after);
            self.rows.push(row);
        }
        if let Some(row) = self.rows.iter_mut().find(|row| row.kind == Kind::Asking) {
            row.title.clone_from(&question.asks);
            row.name.say(&question.asks, at.now);
        }
    }

    fn new_row(&self, key: &str, kind: Kind, by: Option<u32>, after: Vec<String>) -> Row {
        let at = self.at;
        let mut row = Row {
            key: key.to_owned(),
            kind,
            by,
            round: None,
            name: Turns::default(),
            title: String::new(),
            count: None,
            born: Sp::part(0.0, at),
            y: Sp::px(self.top(), at),
            high: Sp::px(0.0, at),
            seen: Sp::part(1.0, at),
            full: Sp::part(0.0, at),
            check: Sp::part(0.0, at),
            bad: Sp::part(0.0, at),
            after,
            gone: false,
        };
        row.born.go(1.0, lively(460.0), at);
        row
    }

    /// Shows all steps, or only the last ones again.
    pub(crate) fn turn_steps(&mut self, now: Instant) {
        self.at.now = now;
        self.all = !self.all;
        self.moves = true;
    }

    fn finished(&self) -> bool {
        self.card.as_ref().is_some_and(Card::finished)
    }

    /// Where what came of it in words begins, or the steps if there are no words.
    fn top(&self) -> f32 {
        match self.card.as_ref().filter(|card| card.finished()) {
            Some(card) => 4.0 + card.high.to + 10.0,
            None => 58.0,
        }
    }

    pub(super) fn high(&self) -> f32 {
        self.high.v
    }

    pub(super) fn width(&self) -> f32 {
        self.width
    }

    /// It's drawn `width` wide at this moment.
    pub(super) fn goes_on(&mut self, width: f32, at: Moment, window: &Window) {
        let width = width.min(WIDEST);
        self.width = width;
        // What it was already, it is at once.
        let first = !std::mem::replace(&mut self.laid, true);
        self.at = Moment {
            less: at.less || first,
            ..at
        };
        self.arrange(window);
        // The last bit of its coming is drawn too.
        let comes = self.came.v != self.came.to || self.named.v != self.named.to;
        self.moves = self.tick() | comes;
        self.at.less = at.less;
    }

    /// Sets all goals by what was told.
    fn arrange(&mut self, window: &Window) {
        let at = self.at;
        let over = self.says.stands.is_over();
        let mut y = self.top();
        self.far_wide = self
            .says
            .far
            .map_or(0.0, |far| wide(&of_steps(far), SMALL, window));
        if over {
            let width = self.width.min(LINES);
            let high = |words: &Option<String>, inset: f32| {
                let words = words.as_ref();
                words.map_or(0.0, |words| tall(words, BODY, width - inset, window) + 10.0)
            };
            self.words_high = [
                high(&self.says.sentence, 0.0),
                high(
                    &self.says.not_checked.as_ref().map(|w| not_checked(w)),
                    24.0,
                ),
            ];
        }
        let words = match over {
            true => self.words_high.iter().sum::<f32>(),
            false => 0.0,
        };
        y += words;
        // Under its card there's no head of theirs.
        if !self.finished() {
            self.pushed.go(words, lively(360.0), at);
            y += mix(0.0, HEAD_OF_HELPERS, self.two.to);
        }
        let first = y;
        // What goes on and the last two that are done are seen, and the rest lies in the pile.
        let mut left = if over { 0 } else { LAST };
        let mut hidden = 0;
        let here: Vec<bool> = (self.rows.iter().rev())
            .map(|row| {
                if row.gone {
                    return false;
                }
                let stays = !row.is_done() || left > 0;
                left -= usize::from(row.is_done() && left > 0);
                hidden += usize::from(!stays);
                // Under its card only what was pressed is seen.
                (stays && !(over && self.finished())) || self.all
            })
            .collect();
        let under_card = over && self.finished();
        let gather = plain(if over { 400.0 } else { 340.0 });
        for (row, here) in self.rows.iter_mut().rev().zip(&here) {
            let high = match (row.kind, &self.says.question) {
                (Kind::Asking, Some(Question { place: Some(_), .. })) => ROW + PLACE,
                _ => ROW,
            };
            row.high.go(high, plain(300.0), at);
            row.seen.go(f32::from(*here), plain(240.0), at);
            if *here {
                row.y.go(y, lively(360.0), at);
                y += high;
            } else if under_card && !row.gone {
                row.y.go(first - 16.0, gather, at);
            }
        }
        // The gathered ones go to where the pile is.
        if !under_card && !self.all {
            for row in &mut self.rows {
                if row.seen.to < 0.5 && !row.gone {
                    row.y.go(y, gather, at);
                }
            }
        }
        self.piled.set(if self.all { 0 } else { hidden as u32 }, at);
        let pile = !self.finished() && hidden > 0;
        self.pile_seen.go(f32::from(pile), plain(240.0), at);
        self.pile.go(y, lively(360.0), at);
        if pile {
            y += ROW;
        }
        let least = match &self.card {
            Some(card) if card.finished() => card.high.to + 14.0,
            Some(card) if card.has_picture() => PICTURE[1] + 10.0,
            _ => 56.0,
        };
        self.high.go(y.max(least) + 4.0, plain(360.0), at);
    }

    fn tick(&mut self) -> bool {
        let at = self.at;
        let single = [
            &mut self.two,
            &mut self.high,
            &mut self.pile,
            &mut self.pile_seen,
            &mut self.words,
            &mut self.pushed,
        ];
        let mut moves = all(single, at) | self.piled.tick(at);
        for row in &mut self.rows {
            let springs = [
                &mut row.born,
                &mut row.y,
                &mut row.high,
                &mut row.seen,
                &mut row.full,
                &mut row.check,
                &mut row.bad,
            ];
            if at.less {
                row.name.stand(at.now);
            }
            moves |= all(springs, at) | row.name.goes_on(at.now);
            if let Some((roll, _)) = &mut row.count {
                moves |= roll.tick(at);
            }
        }
        self.rows.retain(|row| !row.gone || row.seen.v > 0.004);
        for head in &mut self.heads {
            moves |= all([&mut head.seen, &mut head.y], at);
            if let Some(roll) = &mut head.count {
                moves |= roll.tick(at);
            }
        }
        self.heads.retain(|h| h.seen.to > 0.5 || h.seen.v > 0.004);
        if let Some(far) = &mut self.far {
            moves |= far.tick(at);
        }
        if let Some(card) = &mut self.card {
            moves |= card.tick(at);
        }
        moves
    }

    /// When it has to be drawn again, if nothing new is said.
    pub(super) fn due(&self, now: Instant) -> Option<Instant> {
        if self.moves {
            return Some(now);
        }
        // A ring of which isn't known how long it takes goes round.
        let round =
            |row: &Row| row.kind == Kind::Step(Is::Going) && row.full.v < 0.01 && row.seen.v > 0.01;
        let goes = self.says.stands == Stands::Going && !self.at.less;
        (goes && self.rows.iter().any(round)).then(|| now + FRAME)
    }

    /// Where an agent's ball is.
    fn source(&self, lane: Lane, ball: Ball) -> [f32; 2] {
        match lane {
            Lane::Agent => ball.middle,
            Lane::Helpers => [HELPERS, 69.0 + self.pushed.v],
        }
    }

    /// The middle of a row's ring, from the work's corner.
    fn node(&self, row: &Row, ball: Ball) -> [f32; 2] {
        let own = match row.lane() {
            Lane::Agent => ball.middle[0],
            Lane::Helpers => HELPERS,
        };
        // One that goes into the pile goes to the pile's place.
        let home = [mix(ball.middle[0], own, row.seen.v), row.y.v + 18.0];
        let from = self.source(row.lane(), ball);
        let s = row.born.v;
        // It swings out a little on its way.
        let out = 10.0 * (part(s) * PI).sin();
        [mix(from[0], home[0], s) + out, mix(from[1], home[1], s)]
    }

    pub(super) fn draw(&mut self, out: &mut Out, ball: Ball, on_press: &OnPress) {
        let c = out.colors();
        let width = self.width;
        let pad = mix(PAD[0], PAD[1], self.two.v);
        let gone = self
            .card
            .as_ref()
            .map_or(1.0, |card| 1.0 - card.card_part());
        let slim = self
            .card
            .as_ref()
            .is_some_and(|card| card.has_picture() && !card.finished());
        let shown = if width > 620.0 { PICTURE[0] } else { SLIM };
        // In a narrow place the steps need all of the room.
        let shown = if width > 380.0 { shown } else { 0.0 };
        if let Some(card) = &mut self.card {
            card.picture = r(width - shown, 6.0, shown, PICTURE[1]);
            card.place = r(0.0, 4.0, width.min(CARD[0]), card.high.v);
        }
        let right = (width - if slim { shown + BESIDE } else { 0.0 }).min(LINES);
        let ink = match self.says.stands {
            Stands::Ended { trouble: true } => c.warning,
            _ => c.text,
        };
        for head in &self.heads {
            let color = ink.opacity(part(head.seen.v));
            let (mut left, top) = (0.0, head.y.v);
            if let Some(roll) = &head.count {
                left += out.roll([left, top], roll, HEAD, color) + 6.0;
            }
            out.text([left, top], right - left, &head.words, HEAD, color);
        }
        self.draw_who(out, right, gone, on_press);
        self.draw_helpers(out, ball, pad, gone);
        self.draw_lines(out, ball, gone);
        for row in &self.rows {
            self.draw_row(out, row, ball, [pad, right]);
        }
        let seen = part(self.pile_seen.v);
        if seen > 0.01 {
            self.draw_pile(out, ball, [pad, right], seen, on_press);
        }
        self.draw_words(out, width.min(LINES));
        if let Some(card) = &self.card {
            card.draw(out, &self.says, self.all, on_press);
        }
    }

    /// Which job it is and how far, under the large line.
    fn draw_who(&self, out: &mut Out, right: f32, gone: f32, on_press: &OnPress) {
        let c = out.colors();
        let says = &self.says;
        let color = c.muted.opacity(gone);
        let mut left = 0.0;
        if let (Some(roll), Some(far)) = (&self.far, says.far) {
            left += out.roll([0.0, 29.0], roll, SMALL, color) + 3.0;
            out.text([left, 29.0], right - left, &of_steps(far), SMALL, color);
            left += self.far_wide;
        }
        let who = match left > 0.0 {
            true if says.who.is_empty() => String::new(),
            true => format!(" · {}", says.who),
            false => says.who.clone(),
        };
        out.text([left, 29.0], right - left, &who, SMALL, color);
        let far = says.far.map_or(String::new(), |far| {
            format!("{} {}. ", far.0, of_steps(far))
        });
        let head = match says.head.0 {
            Some(n) => format!("{n} {}", says.head.1),
            None => says.head.1.clone(),
        };
        // Only as it stands otherwise is it read out by itself, and not with each kind of work.
        let stands = match says.stands {
            Stands::Going => format!("{} is at work", says.agent),
            Stands::Sent => head.clone(),
            _ => format!("{}: {head}", says.agent),
        };
        let status = Out::named(r(0.0, 0.0, 1.0, 1.0), "work-stands");
        out.add(
            status
                .role(Role::Status)
                .aria_label(SharedString::from(stands)),
        );
        let heading = Out::named(r(0.0, 0.0, right, 26.0), "work-head");
        out.add(
            heading
                .role(Role::Heading)
                .aria_label(SharedString::from(head)),
        );
        if gone > 0.5 && says.has_page {
            let at = r(-8.0, 28.0, right.min(left + 320.0) + 8.0, 22.0);
            let label = format!("{far}{}. Open its page", says.who);
            out.add(pressed_line(
                at,
                "work-job",
                label,
                Press::Job,
                on_press,
                &out.t,
            ));
        }
    }

    /// What the helpers' ball shows. Once none of them has anything to do it waits for the agent, and
    /// stays there until the job is over.
    pub(super) fn helpers_do(&self) -> State {
        let steps = &self.says.steps;
        let works = (steps.iter()).any(|step| step.by.is_some() && step.is == Is::Going);
        match self.says.stands {
            Stands::Done => State::Finished,
            Stands::Going if works => State::Working,
            Stands::Going | Stands::Waits => State::Waiting,
            _ => State::Idle,
        }
    }

    /// The head of the helpers' lane: their ball, at work while one of their steps is. Who they are
    /// isn't known, only which number each has.
    fn draw_helpers(&self, out: &mut Out, ball_at: Ball, pad: f32, gone: f32) {
        let c = out.colors();
        let two = part(self.two.v) * gone;
        if two < 0.01 {
            return;
        }
        let steps = || self.says.steps.iter().filter(|step| step.by.is_some());
        let who: BTreeSet<u32> = steps().filter_map(|step| step.by).collect();
        let words = match (who.len(), who.first()) {
            (1, Some(n)) => format!("Helper {n}"),
            (many, _) => format!("{many} helpers"),
        };
        let state = self.helpers_do();
        let [x, y] = self.source(Lane::Helpers, ball_at);
        out.mark("helpers", [x, y]);
        let side = 28.0 * self.two.v.max(0.0);
        let dots = ball("work-helpers", self.says.helpers, Some(state), side, &c);
        let place = Out::place(r(x - side / 2.0, y - side / 2.0, side, side));
        out.add(place.opacity(two).child(dots));
        out.text([pad, y - 10.0], 300.0, &words, SMALL, c.muted.opacity(two));
    }

    fn draw_lines(&self, out: &mut Out, ball: Ball, gone: f32) {
        let c = out.colors();
        let mut lines = vec![];
        let mut join = |a: [f32; 2], b: [f32; 2], bulge: f32, seen: f32, dashed: bool| {
            if seen < 0.02 || (b[1] - a[1]).abs() < 2.0 {
                return;
            }
            let half = (b[1] - a[1]) / 2.0;
            let curve = |n: u8| {
                let t = f32::from(n) / 16.0;
                let u = 1.0 - t;
                let [p, q, r, s] = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                [
                    p * a[0] + q * (a[0] + bulge) + r * (b[0] + bulge) + s * b[0],
                    p * a[1] + q * (a[1] + half) + r * (b[1] - half) + s * b[1],
                ]
            };
            lines.push(Line {
                to: (0..=16).map(curve).collect(),
                wide: 1.6,
                color: c.text.opacity(0.34 * seen),
                dashed,
            });
        };
        let mut above: Vec<Lane> = Vec::new();
        for row in self.rows.iter().rev().filter(|row| !row.gone) {
            let [nx, ny] = self.node(row, ball);
            let seen = part(row.seen.v) * part(row.born.v * 1.4);
            let lane = row.lane();
            let stopped = row.kind == Kind::Step(Is::Stopped);
            if !above.contains(&lane) && !self.says.stands.is_over() && !stopped {
                // From the ball down to what it does now.
                let [bx, by] = self.source(lane, ball);
                let low = match lane {
                    Lane::Agent => ball.half + 6.0,
                    Lane::Helpers => 17.0,
                };
                if ny - 12.0 > by + low {
                    let dashed = row.kind == Kind::Asking;
                    join([bx, by + low], [nx, ny - 12.0], 0.0, seen * gone, dashed);
                }
                above.push(lane);
            }
            for before in &row.after {
                let Some(before) = self.rows.iter().find(|row| row.key == *before) else {
                    continue;
                };
                let [px, py] = self.node(before, ball);
                let bulge = if row.round.is_some() { -24.0 } else { 0.0 };
                // One in the pile is where the pile is, and the line ends there.
                join([nx, ny + 12.0], [px, py - 12.0], bulge, seen, false);
            }
        }
        out.draw(lines);
    }

    fn draw_row(&self, out: &mut Out, row: &Row, ball: Ball, [pad, right]: [f32; 2]) {
        let c = out.colors();
        let (seen, born) = (part(row.seen.v), row.born.v);
        if seen < 0.01 {
            return;
        }
        let node @ [nx, ny] = self.node(row, ball);
        out.mark(format!("node {}", row.key), node);
        let from = self.source(row.lane(), ball);
        if born < 0.97 && row.born.to > 0.5 {
            // Dots leave the ball and become the ring.
            let dots = (0..12u8).map(|n| {
                let n = f32::from(n);
                let (sin, cos) = (n * 2.4).sin_cos();
                let q = part(born * 1.5 - 0.035 * n);
                let wide = 11.0 * (q * PI).sin() + 9.0 * q;
                [
                    mix(from[0], nx, q) + wide * cos,
                    mix(from[1], ny, q) + wide * sin,
                    1.5,
                    part(q * 6.0) * part((0.97 - born) * 5.0) * seen,
                ]
            });
            out.dots(dots, c.text);
        }
        self.draw_ring(out, row, node, seen * part((born - 0.55) / 0.3));
        let words = seen * part((born - 0.5) / 0.4);
        let (left, top) = (pad, ny - 11.0);
        let color = match row.kind {
            Kind::Step(Is::Stopped) => c.muted,
            Kind::Step(Is::Done) => blend(c.text, c.muted, part(row.check.v)),
            _ => c.text,
        };
        let mut end = right;
        if let Some((roll, of)) = &row.count {
            let dim = c.muted.opacity(words);
            let of = of.map_or(String::new(), |of| format!("of {of}"));
            end -= of.len() as f32 * 7.4;
            out.text([end + 2.0, top + 1.0], 200.0, &of, LABEL, dim);
            end -= roll.wide() * 9.0 + 3.0;
            out.roll([end, top + 1.0], roll, LABEL, dim);
        }
        // Which of them, where there are several.
        let several = self.rows.iter().any(|r| r.by.is_some() && r.by != row.by);
        let who = row.by.filter(|_| several).map(|n| format!("Helper {n}"));
        if let Some(who) = &who {
            end -= 58.0;
            let dim = c.muted.opacity(words * 0.9);
            out.text([end, top + 1.0], 58.0, who, SMALL, dim);
        }
        let most = end - 12.0 - left;
        for (name, seen, down) in row.name.seen(self.at.now) {
            let color = color.opacity(words * seen);
            out.text([left, top + down], most, name, BODY, color);
        }
        let place = self
            .says
            .question
            .as_ref()
            .filter(|_| row.kind == Kind::Asking);
        let place = place.and_then(|question| question.place.as_ref());
        if let Some(place) = place {
            let low = [left, top + 23.0];
            out.text(low, right - left, place, SMALL, c.muted.opacity(words));
        }
        if seen > 0.5 && !row.gone {
            let said = self.row_said(row, who, place);
            let at = r(
                left - 8.0,
                row.y.v + 2.0,
                right - left + 8.0,
                row.high.v.max(4.0) - 4.0,
            );
            let named = Out::named(at, format!("work-{}", row.key));
            out.add(
                named
                    .role(Role::ListItem)
                    .aria_label(SharedString::from(said)),
            );
        }
    }

    fn row_said(&self, row: &Row, who: Option<String>, place: Option<&String>) -> String {
        let is = match row.kind {
            Kind::Asking => None,
            Kind::Step(Is::Going) if self.says.stands == Stands::Waits => Some("waits"),
            Kind::Step(Is::Going) if self.says.stands == Stands::Quiet => Some("begun"),
            Kind::Step(Is::Going) => Some("going on"),
            Kind::Step(Is::Done) => Some("done"),
            Kind::Step(Is::Failed) => Some("didn't work"),
            Kind::Step(Is::Stopped) => Some("not finished"),
        };
        let count = row.count.as_ref().map(|(roll, of)| match of {
            Some(of) => format!("{} of {of}", roll.n()),
            None => roll.n().to_string(),
        });
        let parts = [is.map(str::to_owned), count, who, place.cloned()];
        let parts = [Some(row.title.clone())].into_iter().chain(parts);
        parts.flatten().collect::<Vec<_>>().join(", ")
    }

    fn draw_ring(&self, out: &mut Out, row: &Row, [x, y]: [f32; 2], seen: f32) {
        if seen < 0.01 {
            return;
        }
        let c = out.colors();
        let arc = |from: f32, long: f32, color: Hsla| {
            let on = |n: u8| {
                let (sin, cos) = (from + long * f32::from(n) / 28.0).sin_cos();
                [x + 9.1 * cos, y + 9.1 * sin]
            };
            Line {
                to: (0..=28).map(on).collect(),
                wide: 2.0,
                color,
                dashed: false,
            }
        };
        let full = part(row.full.v);
        let mut lines = vec![arc(0.0, TAU, c.text.opacity(0.22 * seen))];
        if full > 0.01 {
            lines.push(arc(-FRAC_PI_2, TAU * full, c.text.opacity(seen)));
        } else if row.kind == Kind::Step(Is::Going) && self.says.stands == Stands::Going {
            // It isn't known how long it takes: a piece of the ring goes round.
            let turn = self.at.now.saturating_duration_since(began()).as_secs_f64();
            let from = if self.at.less {
                0.0
            } else {
                (turn * 0.8).fract() as f32 * TAU
            };
            lines.push(arc(from, 1.5, c.text.opacity(seen)));
        }
        out.draw(lines);
        let (check, bad) = (row.check.v.max(0.0), row.bad.v.max(0.0));
        let disc = |t: f32| r(x - 11.0 * t, y - 11.0 * t, 22.0 * t, 22.0 * t);
        if check > 0.01 {
            out.box_(disc(check), 99.0, c.text.opacity(seen));
            let mark = disc(check).less(4.5 * check);
            let there = seen * part(check * 2.0 - 1.0);
            out.icon(Icon::Check, mark, c.bg.opacity(there));
        }
        if bad > 0.01 {
            out.box_(disc(bad), 99.0, c.warning.opacity(seen));
            let there = seen * part(bad * 2.0 - 1.0);
            out.text_in(disc(bad), "!", LABEL_BOLD, c.bg.opacity(there));
        }
        match row.kind {
            Kind::Step(Is::Stopped) => {
                out.box_(r(x - 3.5, y - 3.5, 7.0, 7.0), 2.0, c.muted.opacity(seen));
            }
            Kind::Asking => {
                let inner = r(x - 6.0, y - 6.0, 12.0, 12.0);
                out.icon(Icon::PrivateChannel, inner, c.text.opacity(seen));
            }
            Kind::Step(_) => {}
        }
    }

    fn draw_pile(
        &self,
        out: &mut Out,
        ball: Ball,
        [left, right]: [f32; 2],
        seen: f32,
        on_press: &OnPress,
    ) {
        let c = out.colors();
        let y = self.pile.v;
        let [cx, cy] = [ball.middle[0], y + 18.0];
        // Two edges behind a check: there's more below.
        for (down, strong) in [(7.0, 0.16), (3.5, 0.3)] {
            let disc = r(cx - 9.0, cy - 9.0 + down, 18.0, 18.0);
            out.edge(disc, 99.0, c.text.opacity(strong * seen));
        }
        let disc = r(cx - 11.0, cy - 11.0, 22.0, 22.0);
        out.box_(disc, 99.0, blend(out.ground, c.text, 0.24).opacity(seen));
        out.icon(Icon::Check, disc.less(4.5), c.text.opacity(seen));
        let color = c.muted.opacity(seen);
        let (said, end) = match self.all {
            true => {
                let words = "Only the last ones";
                out.text([left, y + 7.0], right, words, BODY, color);
                (words.to_owned(), left + 130.0)
            }
            false => {
                let n = out.roll([left, y + 7.0], &self.piled, BODY, color);
                let words = match self.piled.n() {
                    1 => "step done",
                    _ => "steps done",
                };
                out.text([left + n + 5.0, y + 7.0], right, words, BODY, color);
                (format!("{} {words}", self.piled.n()), left + n + 82.0)
            }
        };
        let glyph = if self.all { Icon::Fold } else { Icon::Unfold };
        out.icon(glyph, r(end, y + 11.0, 14.0, 14.0), color);
        out.mark("pile", [left, y]);
        if seen > 0.5 {
            let at = r(left - 8.0, y + 2.0, end - left + 28.0, ROW - 4.0);
            let line = pressed_line(at, "work-steps", said, Press::Steps, on_press, &out.t);
            out.add(line.aria_expanded(self.all));
        }
    }

    /// What came of it in the agent's words, and what nobody checked.
    fn draw_words(&self, out: &mut Out, width: f32) {
        let c = out.colors();
        let seen = part(self.words.v);
        if seen < 0.01 {
            return;
        }
        let mut y = self.top() + 6.0 * (1.0 - seen);
        let [sentence, _] = self.words_high;
        if let Some(words) = &self.says.sentence {
            out.lines([0.0, y], width, words, BODY, c.text.opacity(seen));
            let at = r(0.0, y, width, sentence - 10.0);
            let named = Out::named(at, "work-sentence").role(Role::Note);
            out.add(named.aria_label(SharedString::from(words.clone())));
            y += sentence;
        }
        if let Some(words) = &self.says.not_checked {
            let words = not_checked(words);
            let mark = r(0.0, y + 3.0, 16.0, 16.0);
            out.icon(Icon::Unsure, mark, c.warning.opacity(seen));
            out.lines([24.0, y], width - 24.0, &words, BODY, c.soft.opacity(seen));
            let at = r(0.0, y, width, self.words_high[1] - 10.0);
            let named = Out::named(at, "work-not-checked").role(Role::Note);
            out.add(named.aria_label(SharedString::from(words)));
        }
    }
}

fn not_checked(words: &str) -> String {
    format!("Not checked yet: {words}")
}

fn of_steps((_, all): (u32, u32)) -> String {
    format!("of {all} steps done")
}

/// Since when the rings go round: all of them together.
fn began() -> Instant {
    static BEGAN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *BEGAN.get_or_init(Instant::now)
}

/// The same, of words without a ground of their own: it has one under the pointer.
pub(super) fn pressed_line(
    at: R,
    id: &'static str,
    says: String,
    what: Press,
    on_press: &OnPress,
    t: &crate::theme::Theme,
) -> Stateful<gpui::Div> {
    let over = t.colors.text;
    let line = pressed(at, id, says, what, on_press, t);
    line.hover(|s| s.bg(over.opacity(0.07)))
        .active(|s| s.bg(over.opacity(0.12)))
}

/// A place on the sheet that's pressed, with the mouse or the keys.
pub(super) fn pressed(
    at: R,
    id: &'static str,
    says: String,
    what: Press,
    on_press: &OnPress,
    t: &crate::theme::Theme,
) -> Stateful<gpui::Div> {
    let (on_press, c) = (on_press.clone(), t.colors);
    Out::named(at, id)
        .role(Role::Button)
        .aria_label(SharedString::from(says))
        .map(reachable)
        .rounded(px(10.0))
        .cursor_pointer()
        .focus_visible(|s| s.shadow(crate::ui::focus::ring_around(&c)))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_press(what, window, cx);
        })
        .child(div())
}
