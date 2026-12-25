//! What the app says of a game's place while nobody can act on it yet: its package is still
//! being fetched, or its window is still leaving the full screen. The latest word of each kind
//! counts then. What only meant that moment, a press or a move, is gone.

use super::Ask;
use super::inside::ToPage;

/// The words to say once somebody can act on them, in order.
#[derive(Debug, Default)]
pub struct Later(Vec<Ask>);

impl Later {
    pub fn keep(&mut self, ask: Ask) {
        let is_place = |ask: &Ask| matches!(ask, Ask::In(_) | Ask::Page(ToPage::Place(_)));
        match &ask {
            Ask::Show | Ask::Leave => return,
            Ask::Page(ToPage::Key(_) | ToPage::Mouse(_) | ToPage::Scroll(_)) => return,
            // Not of its place: what a page hears never waits here, where only the latest
            // counts. It has a road of its own.
            Ask::Hear(_) => return,
            // Out and in again, it starts anew: shown, and without the keys.
            Ask::In(_) if self.0.contains(&Ask::Out) => self.0.clear(),
            _ => {}
        }
        let same = |before: &Ask| match (&ask, before) {
            (Ask::Page(ToPage::Shown(_)), Ask::Page(ToPage::Shown(_)))
            | (Ask::Page(ToPage::Keys(_)), Ask::Page(ToPage::Keys(_)))
            | (Ask::Page(ToPage::Place(_)), Ask::Page(ToPage::Place(_)))
            | (Ask::Out, Ask::In(_) | Ask::Out) => true,
            (Ask::In(_), before) => is_place(before),
            _ => false,
        };
        // Where the first of them stood: what was said after it still comes after it.
        let at = self.0.iter().position(same);
        self.0.retain(|before| !same(before));
        self.0.insert(at.unwrap_or(self.0.len()), ask);
    }
}

/// Takes them out, the first one first.
impl Iterator for Later {
    type Item = Ask;

    fn next(&mut self) -> Option<Ask> {
        (!self.0.is_empty()).then(|| self.0.remove(0))
    }
}

#[cfg(test)]
mod tests {
    use super::super::inside::{Act, At, Button, Held, Mouse, Place};
    use super::*;

    fn place(width: f64) -> Place {
        Place::new(width, 300.0, 2.0).unwrap()
    }

    const HIDDEN: Ask = Ask::Page(ToPage::Shown(false));
    const SHOWN: Ask = Ask::Page(ToPage::Shown(true));
    const KEYS: Ask = Ask::Page(ToPage::Keys(true));

    fn resized(width: f64) -> Ask {
        Ask::Page(ToPage::Place(place(width)))
    }

    fn left_of(said: &[Ask]) -> Vec<Ask> {
        let mut later = Later::default();
        said.iter().for_each(|ask| later.keep(ask.clone()));
        later.collect()
    }

    #[test]
    fn the_latest_of_each_kind_is_left() {
        let said = [HIDDEN, KEYS, resized(1.0), SHOWN, resized(2.0), HIDDEN];
        assert_eq!(left_of(&said), [HIDDEN, KEYS, resized(2.0)]);
    }

    #[test]
    fn what_only_meant_that_moment_is_gone() {
        let pressed = |act| {
            let at = At { x: 1.0, y: 1.0 };
            let held = Held::default();
            Ask::Page(ToPage::Mouse(Mouse { act, at, held }))
        };
        let down = pressed(Act::Down(Button::Left, 1));
        let heard = Ask::Hear(crate::link::talk::Heard::Missed);
        let said = [Ask::Show, pressed(Act::Move), down, HIDDEN, heard, Ask::Out];
        assert_eq!(left_of(&said), [HIDDEN, Ask::Out]);
    }

    #[test]
    fn another_place_takes_the_place_of_the_first() {
        // The rest was said of a game that is inside, so it still comes after "in".
        let said = [
            Ask::In(place(1.0)),
            HIDDEN,
            resized(2.0),
            Ask::In(place(3.0)),
        ];
        assert_eq!(left_of(&said), [Ask::In(place(3.0)), HIDDEN]);
        let said = [Ask::In(place(1.0)), resized(2.0)];
        assert_eq!(left_of(&said), said);
    }

    #[test]
    fn out_and_in_again_starts_anew() {
        let said = [HIDDEN, KEYS, Ask::Out, Ask::In(place(1.0))];
        assert_eq!(left_of(&said), [Ask::In(place(1.0))]);
        let said = [Ask::In(place(1.0)), KEYS, Ask::Out];
        assert_eq!(left_of(&said), [Ask::Out, KEYS]);
    }
}
