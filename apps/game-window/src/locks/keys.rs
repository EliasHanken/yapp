//! What the keys of the window itself do on Windows, whoever has them: the page, which never
//! hears them, or the question over it. By the system's numbers for the keys.

use super::Answer;
use crate::window::Event;

const TAB: u16 = 0x09;
const RETURN: u16 = 0x0d;
const ESCAPE: u16 = 0x1b;
const LEFT: u16 = 0x25;
const RIGHT: u16 = 0x27;
const W: u16 = 0x57;
const F11: u16 = 0x7a;

/// Ctrl+W closes a window anywhere, F11 fills the screen with it or not, and Escape always
/// leaves the full screen.
pub fn of_the_window(key: u16, control: bool, fills: bool) -> Option<Event> {
    match key {
        W if control => Some(Event::Leave),
        F11 => Some(Event::FullScreen(!fills)),
        ESCAPE if fills => Some(Event::FullScreen(false)),
        _ => None,
    }
}

/// What a key does to a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressed {
    /// The other button is chosen.
    Other,
    /// The chosen button is pressed.
    Chosen,
    Is(Answer),
}

pub fn of_the_question(key: u16) -> Option<Pressed> {
    match key {
        TAB | LEFT | RIGHT => Some(Pressed::Other),
        RETURN => Some(Pressed::Chosen),
        ESCAPE => Some(Pressed::Is(Answer::Wait)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPACE: u16 = 0x20;

    #[test]
    fn a_window_can_always_be_closed_and_left() {
        for fills in [true, false] {
            assert!(matches!(of_the_window(W, true, fills), Some(Event::Leave)));
            assert!(of_the_window(W, false, fills).is_none(), "a letter");
            let f11 = of_the_window(F11, false, fills);
            assert!(matches!(f11, Some(Event::FullScreen(to)) if to != fills));
        }
        let left = of_the_window(ESCAPE, false, true);
        assert!(matches!(left, Some(Event::FullScreen(false))));
        assert!(of_the_window(ESCAPE, false, false).is_none(), "the page's");
    }

    #[test]
    fn a_question_hears_its_keys_and_no_others() {
        for key in [TAB, LEFT, RIGHT] {
            assert_eq!(of_the_question(key), Some(Pressed::Other));
        }
        assert_eq!(of_the_question(RETURN), Some(Pressed::Chosen));
        let waits = Some(Pressed::Is(Answer::Wait));
        assert_eq!(of_the_question(ESCAPE), waits);
        for key in [SPACE, W, F11] {
            assert_eq!(of_the_question(key), None);
        }
    }
}
