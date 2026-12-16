//! A popover opened by a button, such as the status menu over the user card.
//!
//! The popover closes on a press anywhere outside it, and that includes its own button:
//! one press on the button while the popover is open arrives first as "outside" (closing
//! it) and then as a click on the button (which would open it again). The toggle
//! remembers where the press that closed it went down, so the button's click from that
//! same press leaves it closed.

use gpui::{ClickEvent, Pixels, Point};

/// Where the press behind `click` went down (`None` from the keyboard), for
/// [`PopoverToggle::clicked`].
pub(crate) fn pressed_at(click: &ClickEvent) -> Option<Point<Pixels>> {
    match click {
        ClickEvent::Mouse(e) => Some(e.down.position),
        ClickEvent::Touch(e) => Some(e.position),
        ClickEvent::Keyboard(_) => None,
    }
}

#[derive(Debug, Default)]
pub(crate) struct PopoverToggle {
    open: bool,
    /// Where the press that last closed it from outside went down.
    closed_by: Option<Point<Pixels>>,
}

impl PopoverToggle {
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    /// Closed by something else: Escape, a choice in it, another view.
    pub(crate) fn close(&mut self) {
        self.open = false;
        self.closed_by = None;
    }

    /// A press outside the popover, going down at `at`.
    pub(crate) fn pressed_outside(&mut self, at: Point<Pixels>) {
        if self.open {
            self.open = false;
            self.closed_by = Some(at);
        }
    }

    /// Its button was clicked; `pressed_at` is where the mouse went down (`None` from the
    /// keyboard).
    pub(crate) fn clicked(&mut self, pressed_at: Option<Point<Pixels>>) {
        let closed_by_this_press = pressed_at.is_some() && self.closed_by.take() == pressed_at;
        if !closed_by_this_press {
            self.open = !self.open;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PopoverToggle;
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
        menu.pressed_outside(at);
        menu.clicked(Some(at));

        assert!(!menu.is_open());
    }

    #[test]
    fn after_a_press_elsewhere_closed_it_the_button_opens_it_again() {
        let mut menu = PopoverToggle::default();
        menu.clicked(Some(point(px(10.), px(10.))));
        menu.pressed_outside(point(px(400.), px(300.)));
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
}
