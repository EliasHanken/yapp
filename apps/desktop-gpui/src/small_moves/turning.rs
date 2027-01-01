//! Words that change: the old go up and fade as the new come from below. Words that come back
//! while they're leaving turn round where they are.

use std::time::Instant;

use gpui::{
    App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    SharedString, Styled as _, Window, div, px,
};

use crate::motion::{LEAVING, Moving, NUMBER};

/// How far they come from, and go, in points.
const FAR: f32 = 8.0;
/// Words that change faster than they can go don't pile up.
const MOST: usize = 3;

/// `words` in one line that ends at the right, cut where there's no room.
pub(crate) fn turning(id: impl Into<ElementId>, words: impl Into<SharedString>) -> Turning {
    Turning {
        id: id.into(),
        words: words.into(),
    }
}

#[derive(IntoElement)]
pub(crate) struct Turning {
    id: ElementId,
    words: SharedString,
}

struct Words {
    words: SharedString,
    seen: Moving,
    down: Moving,
}

/// The words now, last, and those that are leaving.
struct Kept(Vec<Words>);

impl Kept {
    fn new(words: SharedString, now: Instant) -> Self {
        let (seen, down) = (Moving::share(1.0, now), Moving::points(0.0, now));
        Kept(vec![Words { words, seen, down }])
    }

    fn say(&mut self, words: &SharedString, now: Instant) {
        if self.0.last().is_some_and(|last| last.words == *words) {
            return;
        }
        for old in &mut self.0 {
            old.seen.go(0.0, LEAVING, now);
            old.down.go(-FAR, LEAVING, now);
        }
        let back = self.0.iter().position(|old| old.words == *words);
        let mut new = match back {
            Some(at) => self.0.remove(at),
            None => Words {
                words: words.clone(),
                seen: Moving::share(0.0, now),
                down: Moving::points(FAR, now),
            },
        };
        new.seen.go(1.0, NUMBER, now);
        new.down.go(0.0, NUMBER, now);
        self.0.push(new);
        let too_many = self.0.len().saturating_sub(MOST);
        self.0.drain(..too_many);
    }

    /// Lets go of what has left. Whether anything still moves.
    fn goes_on(&mut self, now: Instant) -> bool {
        (self.0).retain(|one| one.seen.goal() > 0.0 || one.seen.moves(now));
        (self.0.iter()).any(|one| one.seen.moves(now) || one.down.moves(now))
    }
}

impl RenderOnce for Turning {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (now, less) = (cx.background_executor().now(), cx.reduce_motion());
        let first = self.words.clone();
        let kept = window.use_keyed_state(self.id.clone(), cx, |_, _| Kept::new(first, now));
        let moves = kept.update(cx, |kept, _| {
            kept.say(&self.words, now);
            if less {
                *kept = Kept::new(self.words.clone(), now);
            }
            kept.goes_on(now)
        });
        if moves {
            window.request_animation_frame();
        }
        let words = &kept.read(cx).0;
        let last = words.len() - 1;
        let line = |(at, one): (usize, &Words)| {
            let line = match at == last {
                true => div().relative(),
                // It takes no room any more.
                false => div().absolute().right_0().whitespace_nowrap(),
            };
            line.top(px(one.down.at(now)))
                .opacity(one.seen.at(now).clamp(0.0, 1.0))
                .child(one.words.clone())
        };
        let lines = words.iter().enumerate().map(|(at, one)| {
            let shown = line((at, one));
            if at == last { shown.truncate() } else { shown }
        });
        div().id(self.id).relative().min_w_0().children(lines)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn shown(kept: &Kept, now: Instant) -> Vec<(SharedString, f32, f32)> {
        let one = |one: &Words| (one.seen.at(now), one.down.at(now));
        (kept.0.iter())
            .map(|w| (w.words.clone(), one(w).0, one(w).1))
            .collect()
    }

    #[test]
    fn the_old_goes_up_as_the_new_comes_from_below() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let mut kept = Kept::new("Ready".into(), t);
        assert!(!kept.goes_on(t), "the first stand");
        kept.say(&"Reading".into(), t);
        assert!(kept.goes_on(at(60)));
        let both = shown(&kept, at(60));
        assert_eq!([&*both[0].0, &*both[1].0], ["Ready", "Reading"]);
        let ((_, old, up), (_, new, down)) = (&both[0], &both[1]);
        let (old, up, new, down) = (*old, *up, *new, *down);
        assert!(old < 1.0 && up < 0.0 && new > 0.0 && down > 0.0);
        assert!(!kept.goes_on(at(900)));
        assert_eq!(shown(&kept, at(900)), [("Reading".into(), 1.0, 0.0)]);
    }

    #[test]
    fn what_comes_back_on_its_way_out_turns_round() {
        let t = Instant::now();
        let mut kept = Kept::new("Reading".into(), t);
        kept.say(&"Editing".into(), t);
        let on_its_way = t + Duration::from_millis(40);
        let before = shown(&kept, on_its_way)[0].clone();
        kept.say(&"Reading".into(), on_its_way);
        assert_eq!(shown(&kept, on_its_way)[1], before);
        for word in ["a", "b", "c", "d"] {
            kept.say(&word.into(), on_its_way);
        }
        assert_eq!(kept.0.len(), MOST);
    }
}
