//! The message you were brought to, by a reply's quote, a search, a pin, a mention or For you: a
//! wash behind it and a mark at its left edge, which gets wider twice, and then both fade. Drawn
//! still for who asked for less motion, and gone as soon.

use std::f32::consts::PI;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Context, ElementId, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Styled as _, Task, div, px,
};

use crate::shell::Shell;
use crate::theme::Theme;

/// From when it's found until nothing of the mark is left.
pub(crate) const SHOWN: Duration = Duration::from_millis(2400);
/// How much of that goes by before it fades.
const STAYS: f32 = 0.55;
const PULSES: f32 = 2.0;
/// How wide the mark at the edge is, and how much wider it gets.
const MARK: f32 = 4.0;
const WIDER: f32 = 4.0;

/// The message you were brought to, for as long as it's marked.
pub(crate) struct Found {
    row: i64,
    /// Which one it is since the start, so that finding the same one again begins anew.
    nth: usize,
    _goes: Task<()>,
}

impl Shell {
    /// You were brought to the message `row`: mark it for a moment.
    pub(crate) fn mark_found(&mut self, row: i64, cx: &mut Context<Self>) {
        self.times_found += 1;
        self.found = Some(Found {
            row,
            nth: self.times_found,
            _goes: cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SHOWN).await;
                let _ = this.update(cx, |this, cx| {
                    this.found = None;
                    cx.notify();
                });
            }),
        });
        cx.notify();
    }

    /// The message that's marked as the one you were brought to.
    #[cfg(test)]
    pub(crate) fn found_row(&self) -> Option<i64> {
        self.found.as_ref().map(|found| found.row)
    }

    /// What marks `row` if it's that one, to lie behind its words.
    pub(crate) fn render_found_mark(&self, row: i64, cx: &App) -> Option<AnyElement> {
        let found = self.found.as_ref().filter(|found| found.row == row)?;
        let t = self.theme;
        if cx.reduce_motion() {
            return Some(marked(Look::STILL, &t).into_any_element());
        }
        let id = ElementId::NamedInteger("found".into(), found.nth as u64);
        let marks = div().absolute().inset_0();
        let marks = marks.with_animation(id, Animation::new(SHOWN), move |marks, passed| {
            marks.child(marked(Look::after(passed), &t))
        });
        Some(marks.into_any_element())
    }
}

/// How it's drawn at a moment.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    /// From 0, nothing, to 1.
    there: f32,
    /// The mark's width.
    mark: f32,
}

impl Look {
    const STILL: Look = Look {
        there: 1.0,
        mark: MARK,
    };

    /// With that share of its time gone.
    fn after(passed: f32) -> Look {
        if passed < STAYS {
            let wave = (passed / STAYS * PULSES * PI).sin().powi(2);
            return Look {
                there: 1.0,
                mark: MARK + WIDER * wave,
            };
        }
        let left = (1.0 - passed) / (1.0 - STAYS);
        Look {
            there: left.clamp(0.0, 1.0),
            ..Look::STILL
        }
    }
}

fn marked(look: Look, t: &Theme) -> gpui::Div {
    let c = t.colors;
    div()
        .debug_selector(|| "found-message".to_owned())
        .absolute()
        .inset_0()
        .opacity(look.there)
        .rounded(px(t.radius.md))
        .bg(c.accent_pill)
        .child(
            div()
                .debug_selector(|| "found-mark".to_owned())
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(look.mark))
                .rounded_r(px(t.radius.sm))
                .bg(c.accent_text),
        )
}

#[cfg(test)]
mod shell_tests;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_gets_wider_twice_and_then_all_of_it_fades() {
        let looks: Vec<Look> = (0..=100).map(|n| Look::after(n as f32 / 100.0)).collect();
        assert_eq!(looks[0], Look::STILL);
        let widest = |w: &[Look]| w[1].mark > w[0].mark && w[1].mark >= w[2].mark;
        assert_eq!(looks.windows(3).filter(|w| widest(w)).count(), 2);
        assert!(looks[..55].iter().all(|look| look.there == 1.0));
        assert!(looks[56..].windows(2).all(|w| w[1].there < w[0].there));
        assert_eq!(looks[100].there, 0.0);
    }
}
