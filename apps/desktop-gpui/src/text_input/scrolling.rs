//! Scrolling a text taller than its input, with a wheel or trackpad, and one wider than its
//! one-line field, to the caret. The input goes back to the caret when the caret, the text
//! or the input's size changes, not at every frame.

use gpui::{Bounds, Context, Pixels, Point, ScrollEvent, SharedString, Size, Window, px};

use super::TextInput;
use crate::text_model::reveal;

/// What the input showed when it last brought its caret into view.
#[derive(Clone, PartialEq)]
pub(super) struct Revealed {
    pub caret: usize,
    pub text: SharedString,
    pub size: Size<Pixels>,
}

/// How far a text `content` tall or wide can scroll in an input `viewport` tall or wide.
fn furthest(content: Pixels, viewport: Pixels) -> Pixels {
    (content - viewport).max(px(0.))
}

impl TextInput {
    pub(super) fn on_scroll(
        &mut self,
        event: &ScrollEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(layout), Some(bounds)) = (&self.last_layout, self.last_bounds) else {
            return;
        };
        let by = event.delta.pixel_delta(layout.line_height).y;
        let to = (self.scroll.y - by)
            .min(furthest(layout.height, bounds.size.height))
            .max(px(0.));
        // At either end the event goes on, to a page the input may be in.
        if to != self.scroll.y {
            self.scroll.y = to;
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Where a text this big (`content`) is scrolled to in this frame, `caret` being where
    /// the caret is in it: up with several rows, sideways with one. A one-line field without
    /// the keys shows its beginning.
    pub(super) fn scroll_to_show(
        &mut self,
        now: Revealed,
        caret: Bounds<Pixels>,
        content: Size<Pixels>,
        has_keys: bool,
    ) -> Point<Pixels> {
        if !self.multiline && !has_keys {
            self.revealed = None;
            self.scroll = Point::default();
            return self.scroll;
        }
        let viewport = now.size;
        let moved = self.revealed.as_ref() != Some(&now);
        let along = |scroll: Pixels, from: Pixels, to: Pixels, viewport: Pixels| match moved {
            true => px(reveal(
                scroll.into(),
                from.into(),
                to.into(),
                viewport.into(),
            )),
            false => scroll,
        };
        if self.multiline {
            let y = along(self.scroll.y, caret.top(), caret.bottom(), viewport.height);
            self.scroll.y = y.min(furthest(content.height, viewport.height));
        } else {
            let x = along(self.scroll.x, caret.left(), caret.right(), viewport.width);
            self.scroll.x = x.min(furthest(content.width, viewport.width));
        }
        self.revealed = Some(now);
        self.scroll
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use gpui::{Entity, ScrollDelta, TestAppContext, VisualTestContext, point};

    use super::super::tests::message_input;
    use super::*;

    /// Ten rows in an input five rows tall, its caret at the end.
    fn ten_rows(cx: &mut TestAppContext) -> (Entity<TextInput>, &mut VisualTestContext) {
        let (input, cx) = message_input(cx, "0\n1\n2\n3\n4\n5\n6\n7\n8\n9");
        cx.run_until_parked();
        assert_eq!(top_row(&input, cx), 5., "it starts at the caret");
        (input, cx)
    }

    /// The first row in view.
    fn top_row(input: &Entity<TextInput>, cx: &mut VisualTestContext) -> f32 {
        input.read_with(cx, |i, _| {
            i.scroll.y / i.last_layout.as_ref().unwrap().line_height
        })
    }

    /// Turns the wheel over the input: up is positive.
    fn wheel(input: &Entity<TextInput>, cx: &mut VisualTestContext, rows: f32) {
        let position = input.read_with(cx, |i, _| i.last_bounds.unwrap().center());
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., rows)),
            ..Default::default()
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_wheel_scrolls_a_long_text_and_it_stays_there(cx: &mut TestAppContext) {
        let (input, cx) = ten_rows(cx);
        wheel(&input, cx, 3.);
        assert_eq!(top_row(&input, cx), 2.);
        input.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(top_row(&input, cx), 2., "drawn again, still there");
        wheel(&input, cx, 30.);
        assert_eq!(top_row(&input, cx), 0., "no further than the first row");
        wheel(&input, cx, -30.);
        assert_eq!(top_row(&input, cx), 5., "nor than the last");
    }

    #[gpui::test]
    fn typing_or_moving_goes_back_to_the_caret(cx: &mut TestAppContext) {
        let (input, cx) = ten_rows(cx);
        wheel(&input, cx, 5.);
        cx.simulate_input("x");
        cx.run_until_parked();
        assert_eq!(top_row(&input, cx), 5., "typing");
        wheel(&input, cx, 5.);
        cx.simulate_keystrokes("left");
        cx.run_until_parked();
        assert_eq!(top_row(&input, cx), 5., "an arrow");
        cx.simulate_keystrokes("right");
        wheel(&input, cx, 5.);
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        assert_eq!(top_row(&input, cx), 5., "an arrow with nowhere to go");
    }

    #[gpui::test]
    fn a_click_lands_on_the_row_scrolled_to(cx: &mut TestAppContext) {
        let (input, cx) = ten_rows(cx);
        wheel(&input, cx, 5.);
        let at = input.read_with(cx, |i, _| i.last_bounds.unwrap().origin) + point(px(1.), px(2.));
        cx.simulate_click(at, Default::default());
        assert_eq!(input.read_with(cx, |i, _| i.cursor()), 0);
        cx.run_until_parked();
        assert_eq!(top_row(&input, cx), 0., "and the text doesn't jump");
    }
}
