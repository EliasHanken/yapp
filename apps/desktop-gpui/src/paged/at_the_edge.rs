//! For the tests of the pages with a save bar: what has the keys stays in sight as it comes.

use gpui::{Bounds, Entity, Focusable as _, Pixels, ScrollHandle, VisualTestContext};
use gpui::{KeyUpEvent, Keystroke, point, px, size};

use crate::text_input::TextInput;
use crate::ui::in_view::place_with_keys;

/// A page in the smallest window, where something with the keys is brought to the lower edge.
pub(crate) struct AtTheEdge<'a> {
    page: ScrollHandle,
    cx: &'a mut VisualTestContext,
}

impl<'a> AtTheEdge<'a> {
    pub(crate) fn new(page: ScrollHandle, cx: &'a mut VisualTestContext) -> Self {
        cx.simulate_resize(size(px(crate::NARROWEST_WINDOW), px(400.0)));
        cx.run_until_parked();
        AtTheEdge { page, cx }
    }

    /// Write in `field`, which brings the bar, go to its ends and look elsewhere.
    pub(crate) fn writes_in_sight(mut self, field: Entity<TextInput>) {
        self.cx
            .update(|window, cx| window.focus(&field.focus_handle(cx), cx));
        self.cx.run_until_parked();
        let drawn = move |cx: &mut VisualTestContext| {
            field.read_with(cx, |f, _| f.drawn_at()).expect("drawn")
        };
        self.scroll_to_edge(&drawn);
        let before = self.page.bounds().size.height;
        for letter in ["L", "u", "n", "c", "h"] {
            self.cx.simulate_input(letter);
            self.assert_in_sight(&drawn, letter);
        }
        assert!(self.page.bounds().size.height < before, "the bar is there");
        for key in ["home", "end", "backspace"] {
            self.cx.simulate_keystrokes(key);
            self.assert_in_sight(&drawn, key);
        }
        // Looking elsewhere on the page is up to you, until you write on.
        self.scroll_by(200.0);
        let away = self.page.offset();
        self.scroll_by(0.0);
        assert_eq!(self.page.offset(), away);
        self.cx.simulate_input("h");
        self.assert_in_sight(&drawn, "back to it");
    }

    /// Tab to what's drawn as `name` and turn it with Space, which brings the bar, and back
    /// and again.
    pub(crate) fn turns_in_sight(mut self, name: &'static str) {
        let drawn = move |cx: &mut VisualTestContext| cx.debug_bounds(name).expect("drawn");
        let has_keys = |cx: &mut VisualTestContext| {
            let at = Some(drawn(cx));
            cx.update(|_, cx| place_with_keys(cx)) == at
        };
        let reached = (0..100).any(|_| {
            self.cx.simulate_keystrokes("tab");
            self.cx.run_until_parked();
            has_keys(self.cx)
        });
        assert!(reached, "Tab gets to {name}");
        self.assert_in_sight(&drawn, "reached");
        self.scroll_to_edge(&drawn);
        let before = self.page.bounds().size.height;
        for when in ["turned", "turned back", "turned again"] {
            self.cx.simulate_keystrokes("space");
            let keystroke = Keystroke::parse("space").expect("a key");
            self.cx.simulate_event(KeyUpEvent { keystroke });
            self.cx.run_until_parked();
            self.assert_in_sight(&drawn, when);
        }
        assert!(self.page.bounds().size.height < before, "the bar is there");
    }

    fn scroll_to_edge(&mut self, drawn: &impl Fn(&mut VisualTestContext) -> Bounds<Pixels>) {
        let down = self.page.bounds().bottom() - drawn(self.cx).bottom();
        self.scroll_by(f32::from(down) - 2.0);
        let gap = self.page.bounds().bottom() - drawn(self.cx).bottom();
        assert!(gap > px(0.0) && gap < px(6.0), "at the edge: {gap:?}");
    }

    /// As the wheel does, and then drawn a few times more.
    fn scroll_by(&mut self, by: f32) {
        let now = self.page.offset();
        self.page.set_offset(point(now.x, now.y + px(by)));
        for _ in 0..3 {
            self.cx.update(|window, _| window.refresh());
            self.cx.run_until_parked();
        }
    }

    fn assert_in_sight(
        &mut self,
        drawn: &impl Fn(&mut VisualTestContext) -> Bounds<Pixels>,
        when: &str,
    ) {
        let (area, drawn) = (self.page.bounds(), drawn(self.cx));
        assert!(
            drawn.top() >= area.top() && drawn.bottom() <= area.bottom(),
            "{when}: {drawn:?} in {area:?}"
        );
    }
}
