//! Words that change where they stand: those that go leave upwards, and the new ones come from
//! below, while what's beside them makes room. Said to a screen reader as what they are now.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, ElementId, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString, Styled as _,
    Window, div, px,
};

use crate::motion::{LEAVING, Moving, WORDS, between};

/// How far they come from, and go.
const FAR: f32 = 8.0;

/// `words`, which are kept by `id` from one frame to the next.
pub(super) fn soft_words(id: impl Into<SharedString>, words: impl Into<SharedString>) -> SoftWords {
    SoftWords {
        id: id.into(),
        words: words.into(),
    }
}

#[derive(IntoElement)]
pub(super) struct SoftWords {
    id: SharedString,
    words: SharedString,
}

/// What was there, and what comes.
#[derive(Clone)]
struct Change {
    was: SharedString,
    now: SharedString,
    comes: Moving,
    goes: Moving,
}

impl Change {
    fn none(words: SharedString, now: Instant) -> Self {
        Change {
            was: words.clone(),
            now: words,
            comes: Moving::share(1.0, now),
            goes: Moving::share(0.0, now),
        }
    }

    fn to(&mut self, words: SharedString, still: bool, now: Instant) {
        if self.now == words {
            return;
        }
        if still {
            *self = Self::none(words, now);
            return;
        }
        self.was = std::mem::replace(&mut self.now, words);
        self.comes.stand(0.0, now);
        self.comes.go(1.0, WORDS, now);
        self.goes.stand(1.0, now);
        self.goes.go(0.0, LEAVING, now);
    }
}

fn width(words: &SharedString, window: &Window) -> Pixels {
    let style = window.text_style();
    let size = style.font_size.to_pixels(window.rem_size());
    let run = style.to_run(words.len());
    let line = (window.text_system()).shape_line(words.clone(), size, &[run], None);
    line.width()
}

impl RenderOnce for SoftWords {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let now = cx.background_executor().now();
        let still = cx.reduce_motion();
        let first = self.words.clone();
        let kept = window.use_keyed_state(ElementId::Name(self.id), cx, |_, _| {
            Rc::new(Cell::new(Some(Change::none(first, now))))
        });
        // Read as it's drawn: a change of it has nobody else to tell.
        let kept = kept.read(cx).clone();
        let mut change = (kept.take()).unwrap_or_else(|| Change::none(self.words.clone(), now));
        change.to(self.words, still, now);
        kept.set(Some(change.clone()));
        let words = div().min_w_0().truncate().child(change.now.clone());
        if !change.comes.moves(now) {
            return div().min_w_0().child(words);
        }
        window.request_animation_frame();
        let share = change.comes.at(now);
        let left = change.goes.at(now).clamp(0.0, 1.0);
        let wide = between(
            width(&change.was, window).into(),
            width(&change.now, window).into(),
            share,
        );
        div()
            .relative()
            .min_w_0()
            .w(px(wide.max(0.0).ceil()))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(-FAR * (1.0 - left)))
                    .opacity(left)
                    .whitespace_nowrap()
                    .child(change.was),
            )
            .child(
                words
                    .relative()
                    .top(px(FAR * (1.0 - share)))
                    .opacity(share.clamp(0.0, 1.0)),
            )
    }
}
