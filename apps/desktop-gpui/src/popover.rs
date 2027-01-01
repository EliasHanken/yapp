//! A menu, a list or a card opened by a button, such as the Send ▾ menu.
//!
//! It closes on a press anywhere outside it, and that includes its own button: one press on
//! the button while it's open arrives first as "outside" (closing it) and then as the
//! button's click (which would open it again). So whoever closes something on a press outside
//! keeps that press ([`ClosingPress`]), and asks it at the button's click. [`PopoverToggle`]
//! does both, and a [`ContextMenu`](crate::ui::menu::ContextMenu) has one.

use crate::ui::grows::Opening;
use gpui::{ClickEvent, MouseButton, MouseDownEvent, Pixels, Point};

/// Where the press behind `click` went down (`None` from the keyboard), for
/// [`PopoverToggle::clicked`].
pub(crate) fn pressed_at(click: &ClickEvent) -> Option<Point<Pixels>> {
    match click {
        ClickEvent::Mouse(e) => Some(e.down.position),
        ClickEvent::Touch(e) => Some(e.position),
        ClickEvent::Keyboard(_) => None,
    }
}

/// Where `press` went down, if it can go on to click what's under it: only a left one does.
pub(crate) fn may_click(press: &MouseDownEvent) -> Option<Point<Pixels>> {
    (press.button == MouseButton::Left).then_some(press.position)
}

/// The press that last closed something from outside, and what that was (`K`: which card,
/// which page of a menu).
#[derive(Debug)]
pub(crate) struct ClosingPress<K = ()>(Option<(Point<Pixels>, K)>);

impl<K> Default for ClosingPress<K> {
    fn default() -> Self {
        ClosingPress(None)
    }
}

impl<K: PartialEq> ClosingPress<K> {
    /// A press outside `what` closed it; `at` as [`may_click`] says.
    pub(crate) fn closed(&mut self, at: Option<Point<Pixels>>, what: K) {
        self.0 = at.map(|at| (at, what));
    }

    /// Something else closed it since: Escape, a choice in it.
    pub(crate) fn forget(&mut self) {
        self.0 = None;
    }

    /// What opens `what` was clicked, the mouse going down at `pressed_at` (`None` from the
    /// keyboard): whether that very press just closed it, so that it's to stay closed.
    pub(crate) fn closed_it(&mut self, pressed_at: Option<Point<Pixels>>, what: &K) -> bool {
        self.closed_one(pressed_at, |closed| closed == what)
    }

    /// [`Self::closed_it`], for what opens any that are `its`.
    fn closed_one(&mut self, pressed_at: Option<Point<Pixels>>, its: impl Fn(&K) -> bool) -> bool {
        let last = self.0.take();
        last.is_some_and(|(at, closed)| Some(at) == pressed_at && its(&closed))
    }
}

/// Whether it's open, and for what (`K`) where more than one button opens it.
#[derive(Debug)]
pub(crate) struct PopoverToggle<K = ()> {
    open: Option<(K, Opening)>,
    closed_by: ClosingPress<K>,
}

impl<K> Default for PopoverToggle<K> {
    fn default() -> Self {
        PopoverToggle {
            open: None,
            closed_by: ClosingPress::default(),
        }
    }
}

impl<K: PartialEq> PopoverToggle<K> {
    pub(crate) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub(crate) fn open_for(&self) -> Option<&K> {
        self.open.as_ref().map(|(what, _)| what)
    }

    /// This time that it's open, for what is drawn of it: it goes back where it came from
    /// once that's over.
    pub(crate) fn opening(&self) -> Option<Opening> {
        self.open.as_ref().map(|(_, opening)| opening.clone())
    }

    /// What it was open for, closed now.
    fn take(&mut self) -> Option<K> {
        let (what, opening) = self.open.take()?;
        opening.close();
        Some(what)
    }

    fn set(&mut self, what: Option<K>) {
        self.take();
        self.open = what.map(|what| (what, Opening::new()));
    }

    /// Closed by something else: Escape, a choice in it, another view.
    pub(crate) fn close(&mut self) {
        self.take();
        self.closed_by.forget();
    }

    /// A press outside the popover; `at` as [`may_click`] says.
    pub(crate) fn pressed_outside(&mut self, at: Option<Point<Pixels>>) {
        if let Some(what) = self.take() {
            self.closed_by.closed(at, what);
        }
    }

    /// The button that opens it for `what` was clicked; `pressed_at` is where the mouse went
    /// down (`None` from the keyboard). Open for something else, it's for `what` now.
    pub(crate) fn clicked_for(&mut self, what: K, pressed_at: Option<Point<Pixels>>) {
        let closes = self.closes(pressed_at, |open| *open == what);
        self.set((!closes).then_some(what));
    }

    /// [`Self::clicked_for`], by a button that also closes others than `what` it opens it
    /// for: all that are `its`.
    pub(crate) fn clicked_by_owner(
        &mut self,
        what: K,
        pressed_at: Option<Point<Pixels>>,
        its: impl Fn(&K) -> bool,
    ) {
        let closes = self.closes(pressed_at, its);
        self.set((!closes).then_some(what));
    }

    fn closes(&mut self, pressed_at: Option<Point<Pixels>>, its: impl Fn(&K) -> bool) -> bool {
        let stays_closed = self.closed_by.closed_one(pressed_at, &its);
        stays_closed || self.open_for().is_some_and(its)
    }
}

impl PopoverToggle {
    /// Its one button was clicked.
    pub(crate) fn clicked(&mut self, pressed_at: Option<Point<Pixels>>) {
        self.clicked_for((), pressed_at);
    }
}

#[cfg(test)]
mod tests {
    use super::{ClosingPress, PopoverToggle};
    use gpui::{point, px};

    #[test]
    fn a_click_on_the_button_opens_it() {
        let mut menu = PopoverToggle::default();
        menu.clicked(Some(point(px(10.), px(10.))));
        assert!(menu.is_open());
    }

    #[test]
    fn a_click_on_the_button_while_open_closes_it() {
        let mut menu = PopoverToggle::default();
        menu.clicked(Some(point(px(10.), px(10.))));

        // One press on the button: outside the popover first, then the button's click.
        let at = point(px(12.), px(11.));
        menu.pressed_outside(Some(at));
        menu.clicked(Some(at));

        assert!(!menu.is_open());
    }

    #[test]
    fn after_a_press_elsewhere_closed_it_the_button_opens_it_again() {
        let mut menu = PopoverToggle::default();
        menu.clicked(Some(point(px(10.), px(10.))));
        menu.pressed_outside(Some(point(px(400.), px(300.))));
        assert!(!menu.is_open());

        menu.clicked(Some(point(px(10.), px(10.))));
        assert!(menu.is_open());
    }

    #[test]
    fn the_keyboard_toggles_it() {
        let mut menu = PopoverToggle::default();
        menu.clicked(None);
        assert!(menu.is_open());
        menu.clicked(None);
        assert!(!menu.is_open());
    }

    #[test]
    fn the_press_that_closed_it_for_one_opens_it_for_another() {
        let at = point(px(10.), px(10.));
        let mut menu = PopoverToggle::default();
        menu.clicked_for("a", Some(at));
        menu.pressed_outside(Some(at));
        menu.clicked_for("b", Some(at));
        assert_eq!(menu.open_for(), Some(&"b"));
        // By keyboard there's no press outside: it's for the other at once.
        menu.clicked_for("a", None);
        assert_eq!(menu.open_for(), Some(&"a"));
        menu.clicked_for("a", None);
        assert!(!menu.is_open());
    }

    #[test]
    fn only_the_press_that_closed_it_keeps_it_closed_and_only_once() {
        let (here, there) = (point(px(10.), px(20.)), point(px(400.), px(300.)));
        let mut press = ClosingPress::default();
        press.closed(Some(here), "alice");
        assert!(press.closed_it(Some(here), &"alice"), "the same press");
        assert!(!press.closed_it(Some(here), &"alice"), "the next one");
        press.closed(Some(here), "alice");
        assert!(!press.closed_it(Some(here), &"bob"), "someone else's");
        press.closed(Some(there), "alice");
        assert!(!press.closed_it(Some(here), &"alice"), "a press elsewhere");
        press.closed(Some(here), "alice");
        assert!(!press.closed_it(None, &"alice"), "the keyboard");
        press.closed(Some(here), "alice");
        press.forget();
        assert!(!press.closed_it(Some(here), &"alice"), "Escape since");
    }

    #[test]
    fn a_press_that_clicks_nothing_is_not_kept() {
        let at = point(px(10.), px(10.));
        let mut menu = PopoverToggle::default();
        menu.clicked(Some(at));
        menu.pressed_outside(None);
        assert!(!menu.is_open());
        menu.clicked(Some(at));
        assert!(menu.is_open());
    }
}
