//! Words that change: the old go up and fade as the new come from below. Words that come back
//! while they're leaving turn round where they are. The one way words do that in the app.

use std::time::Instant;

use gpui::{
    App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce,
    SharedString, Styled as _, Window, div, px,
};

use crate::motion::{LEAVING, Moving, WORDS, between};

/// How far they come from, and go, in points.
const FAR: f32 = 8.0;
/// Words that change faster than they can go don't pile up.
const MOST: usize = 3;

/// `words` in one line, cut where there's no room, and kept by `id` from one frame to the next.
/// What's beside them makes room as they change.
pub(crate) fn turning(id: impl Into<ElementId>, words: impl Into<SharedString>) -> Turning {
    Turning {
        id: id.into(),
        words: words.into(),
        at_the_right: false,
    }
}

#[derive(IntoElement)]
pub(crate) struct Turning {
    id: ElementId,
    words: SharedString,
    at_the_right: bool,
}

impl Turning {
    /// The line ends at the right, where nothing stands beside it: no room is made.
    pub(crate) fn at_the_right(self) -> Self {
        Turning {
            at_the_right: true,
            ..self
        }
    }
}

struct Words {
    words: SharedString,
    seen: Moving,
    down: Moving,
}

/// The words now and those that are leaving.
#[derive(Default)]
pub(crate) struct Turns {
    /// Those now are last. Nothing at all before the first.
    words: Vec<Words>,
    /// Those before, whose room the line has until the new ones are there.
    before: Option<SharedString>,
}

impl Turns {
    /// These are the words from now on. The first ones stand there at once.
    pub(crate) fn say(&mut self, words: &str, now: Instant) {
        if self.words.last().is_some_and(|last| last.words == words) {
            return;
        }
        for old in &mut self.words {
            old.seen.go(0.0, LEAVING, now);
            old.down.go(-FAR, LEAVING, now);
        }
        self.before = self.words.last().map(|last| last.words.clone());
        let (seen, down) = match self.words.is_empty() {
            true => (1.0, 0.0),
            false => (0.0, FAR),
        };
        let back = self.words.iter().position(|old| old.words == words);
        let mut new = match back {
            Some(at) => self.words.remove(at),
            None => Words {
                words: words.to_owned().into(),
                seen: Moving::share(seen, now),
                down: Moving::points(down, now),
            },
        };
        new.seen.go(1.0, WORDS, now);
        new.down.go(0.0, WORDS, now);
        self.words.push(new);
        let too_many = self.words.len().saturating_sub(MOST);
        self.words.drain(..too_many);
    }

    /// The last ones stand there at once, for who wants less motion.
    pub(crate) fn stand(&mut self, now: Instant) {
        self.words.drain(..self.words.len().saturating_sub(1));
        self.before = None;
        for last in &mut self.words {
            last.seen.stand(1.0, now);
            last.down.stand(0.0, now);
        }
    }

    /// Lets go of what has left. Whether anything still moves.
    pub(crate) fn goes_on(&mut self, now: Instant) -> bool {
        (self.words).retain(|one| one.seen.goal() > 0.0 || one.seen.moves(now));
        (self.words.iter()).any(|one| one.seen.moves(now) || one.down.moves(now))
    }

    /// The words, how much of them is seen, and how far down they are. Those that stay are last.
    pub(crate) fn seen(&self, now: Instant) -> impl Iterator<Item = (&SharedString, f32, f32)> {
        let seen = move |one: &Words| one.seen.at(now).clamp(0.0, 1.0);
        (self.words.iter()).map(move |one| (&one.words, seen(one), one.down.at(now)))
    }

    /// How wide the line is on its way from the words before to those now.
    fn wide(&self, now: Instant, window: &Window) -> Option<Pixels> {
        let last = self.words.last().filter(|last| last.seen.moves(now))?;
        let before = self.before.as_ref()?;
        let (from, to) = (width(before, window), width(&last.words, window));
        let wide = between(from.into(), to.into(), last.seen.at(now));
        Some(px(wide.max(0.0).ceil()))
    }
}

fn width(words: &SharedString, window: &Window) -> Pixels {
    let style = window.text_style();
    let size = style.font_size.to_pixels(window.rem_size());
    let run = style.to_run(words.len());
    let line = (window.text_system()).shape_line(words.clone(), size, &[run], None);
    line.width()
}

impl RenderOnce for Turning {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (now, less) = (cx.background_executor().now(), cx.reduce_motion());
        let kept = window.use_keyed_state(self.id.clone(), cx, |_, _| Turns::default());
        let moves = kept.update(cx, |kept, _| {
            kept.say(&self.words, now);
            if less {
                kept.stand(now);
            }
            kept.goes_on(now)
        });
        if moves {
            window.request_animation_frame();
        }
        let right = self.at_the_right;
        let kept = kept.read(cx);
        let wide = kept.wide(now, window).filter(|_| !right);
        let last = kept.words.len() - 1;
        let lines = kept.seen(now).enumerate().map(|(at, (words, seen, down))| {
            let line = match (at == last, right) {
                (true, _) => div().relative().truncate(),
                // It takes no room any more.
                (false, true) => div().absolute().right_0().whitespace_nowrap(),
                (false, false) => div().absolute().left_0().whitespace_nowrap(),
            };
            line.top(px(down)).opacity(seen).child(words.clone())
        });
        let line = div().id(self.id).relative().min_w_0().children(lines);
        match wide {
            Some(wide) => line.w(wide),
            None => line,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn shown(turns: &Turns, now: Instant) -> Vec<(String, f32, f32)> {
        let seen = turns.seen(now);
        seen.map(|(words, seen, down)| (words.to_string(), seen, down))
            .collect()
    }

    fn says(words: &str, now: Instant) -> Turns {
        let mut turns = Turns::default();
        turns.say(words, now);
        turns
    }

    #[test]
    fn the_old_goes_up_as_the_new_comes_from_below() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let mut turns = says("Ready", t);
        assert!(!turns.goes_on(t), "the first stand");
        turns.say("Reading", t);
        assert!(turns.goes_on(at(60)));
        let both = shown(&turns, at(60));
        assert_eq!([&*both[0].0, &*both[1].0], ["Ready", "Reading"]);
        let ((_, old, up), (_, new, down)) = (&both[0], &both[1]);
        let (old, up, new, down) = (*old, *up, *new, *down);
        assert!(old < 1.0 && up < 0.0 && new > 0.0 && down > 0.0);
        assert!(!turns.goes_on(at(900)));
        assert_eq!(shown(&turns, at(900)), [("Reading".into(), 1.0, 0.0)]);
    }

    #[test]
    fn what_comes_back_on_its_way_out_turns_round() {
        let t = Instant::now();
        let mut turns = says("Reading", t);
        turns.say("Editing", t);
        let on_its_way = t + Duration::from_millis(40);
        let before = shown(&turns, on_its_way)[0].clone();
        turns.say("Reading", on_its_way);
        assert_eq!(shown(&turns, on_its_way)[1], before);
        for word in ["a", "b", "c", "d"] {
            turns.say(word, on_its_way);
        }
        assert_eq!(turns.words.len(), MOST);
    }

    #[test]
    fn with_less_motion_the_new_words_are_there_at_once() {
        let t = Instant::now();
        let mut turns = says("Reading", t);
        turns.say("Editing", t);
        turns.stand(t);
        assert!(!turns.goes_on(t));
        assert_eq!(shown(&turns, t), [("Editing".into(), 1.0, 0.0)]);
    }

    /// The old are gone before the new are there. What's beside them doesn't hop then.
    #[gpui::test]
    fn the_line_has_its_room_until_the_new_words_are_there(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let t = Instant::now();
        let mut turns = says("Read", t);
        turns.say("Writing the start page", t);
        let mut before = None::<Pixels>;
        for ms in (0..=600).step_by(8) {
            let now = t + Duration::from_millis(ms);
            turns.goes_on(now);
            let wide = cx.update(|window, _| {
                let whole = width(&turns.words.last().expect("words").words, window);
                turns.wide(now, window).unwrap_or(whole)
            });
            let hop = before.map_or(px(0.0), |before| (wide - before).abs());
            // By then it's nearly there.
            let most = px(if ms > 150 { 4.0 } else { 16.0 });
            assert!(hop < most, "{hop:?} at once after {ms} ms");
            before = Some(wide);
        }
    }
}
