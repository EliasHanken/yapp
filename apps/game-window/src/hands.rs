//! What a game inside the app has in its hands: the keys and the buttons it was told are down.
//! Whatever takes them away, it hears of their release, or a figure would walk on for ever.

use yapp_web_game::link::inside::{Act, At, Button, Held, Key, Mouse, Press, Scroll, ToPage};

/// Something to give the page now.
#[derive(Debug, Clone, PartialEq)]
pub enum Give {
    Key(Key),
    /// `drags`: a move with this button down.
    Mouse {
        mouse: Mouse,
        drags: Option<Button>,
    },
    Scroll(Scroll),
}

#[derive(Debug)]
pub struct Hands {
    shown: bool,
    has_keys: bool,
    keys: Vec<Key>,
    buttons: Vec<Button>,
    at: At,
}

impl Default for Hands {
    fn default() -> Hands {
        Hands {
            shown: true,
            has_keys: false,
            keys: Vec::new(),
            buttons: Vec::new(),
            at: At { x: 0.0, y: 0.0 },
        }
    }
}

impl Hands {
    /// What the page hears of `said`. One that nobody sees, or that hasn't the keys, hears of
    /// no press, and nobody hears the end of a press they heard nothing of.
    pub fn take(&mut self, said: ToPage) -> Vec<Give> {
        match said {
            ToPage::Place(_) => Vec::new(),
            ToPage::Shown(shown) => {
                self.shown = shown;
                match shown {
                    true => Vec::new(),
                    false => self.let_go(),
                }
            }
            ToPage::Keys(has_keys) => {
                self.has_keys = has_keys;
                match has_keys {
                    true => Vec::new(),
                    false => self.let_go_of_keys(),
                }
            }
            ToPage::Key(key) => self.key(key).map(Give::Key).into_iter().collect(),
            ToPage::Mouse(mouse) => self.mouse(mouse).into_iter().collect(),
            ToPage::Scroll(scroll) if self.shown => vec![Give::Scroll(scroll)],
            ToPage::Scroll(_) => Vec::new(),
        }
    }

    /// Everything is released.
    pub fn let_go(&mut self) -> Vec<Give> {
        let mut gone = self.let_go_of_keys();
        for button in std::mem::take(&mut self.buttons) {
            let mouse = Mouse {
                act: Act::Up(button, 1),
                at: self.at,
                held: Held::default(),
            };
            gone.push(Give::Mouse { mouse, drags: None });
        }
        gone
    }

    fn let_go_of_keys(&mut self) -> Vec<Give> {
        let released = |key| {
            Give::Key(Key {
                press: Press::Up,
                held: Held::default(),
                ..key
            })
        };
        self.keys.drain(..).map(released).collect()
    }

    fn key(&mut self, mut key: Key) -> Option<Key> {
        let held = self.keys.iter().position(|k| k.code == key.code);
        match (key.press, held) {
            (Press::Up, Some(at)) => drop(self.keys.remove(at)),
            (Press::Down, None) if self.has_keys && self.shown => self.keys.push(key.clone()),
            (Press::Down | Press::Again, Some(_)) => key.press = Press::Again,
            _ => return None,
        }
        Some(key)
    }

    fn mouse(&mut self, mouse: Mouse) -> Option<Give> {
        let pressed = |button| self.buttons.iter().position(|b| *b == button);
        match mouse.act {
            Act::Down(button, _) if self.shown && pressed(button).is_none() => {
                self.buttons.push(button);
            }
            Act::Up(button, _) => drop(self.buttons.remove(pressed(button)?)),
            Act::Move if self.shown => {}
            Act::Down(..) | Act::Move => return None,
        }
        self.at = mouse.at;
        let drags = (mouse.act == Act::Move).then(|| self.buttons.first().copied());
        Some(Give::Mouse {
            mouse,
            drags: drags.flatten(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u16 = 13;
    const SHIFT: u16 = 56;

    fn key(press: Press, code: u16) -> Key {
        Key {
            press,
            code,
            text: "w".into(),
            plain: "w".into(),
            held: Held::default(),
        }
    }

    fn mouse(act: Act, x: f64) -> ToPage {
        ToPage::Mouse(Mouse {
            act,
            at: At { x, y: 2.0 },
            held: Held::default(),
        })
    }

    /// Hands with the keys, after `said`.
    fn after(said: impl IntoIterator<Item = ToPage>) -> Hands {
        let mut hands = Hands::default();
        for said in [ToPage::Keys(true)].into_iter().chain(said) {
            hands.take(said);
        }
        hands
    }

    fn keys_of(given: &[Give]) -> Vec<(Press, u16)> {
        let key = |give: &Give| match give {
            Give::Key(key) => (key.press, key.code),
            other => panic!("{other:?}"),
        };
        given.iter().map(key).collect()
    }

    #[test]
    fn whatever_takes_the_keys_releases_them() {
        for taken in [ToPage::Keys(false), ToPage::Shown(false)] {
            let held = [W, SHIFT].map(|code| ToPage::Key(key(Press::Down, code)));
            let mut hands = after(held);
            let released = hands.take(taken.clone());
            assert_eq!(
                keys_of(&released),
                [(Press::Up, W), (Press::Up, SHIFT)],
                "{taken:?}"
            );
            assert_eq!(hands.take(taken), [], "only once");
            // Its real end comes later, and is no news.
            assert_eq!(hands.take(ToPage::Key(key(Press::Up, W))), []);
        }
    }

    #[test]
    fn leaving_the_place_releases_keys_and_buttons() {
        let mut hands = after([
            ToPage::Key(key(Press::Down, W)),
            mouse(Act::Down(Button::Right, 1), 1.0),
            mouse(Act::Move, 7.0),
        ]);
        let released = hands.let_go();
        assert_eq!(keys_of(&released[..1]), [(Press::Up, W)]);
        let ToPage::Mouse(up) = mouse(Act::Up(Button::Right, 1), 7.0) else {
            unreachable!()
        };
        let up = Give::Mouse {
            mouse: up,
            drags: None,
        };
        assert_eq!(released[1..], [up]);
        assert_eq!(hands.let_go(), []);
    }

    #[test]
    fn a_game_without_the_keys_hears_none() {
        let mut hands = Hands::default();
        for press in [Press::Down, Press::Again, Press::Up] {
            assert_eq!(hands.take(ToPage::Key(key(press, W))), [], "{press:?}");
        }
        // Held since before it got them: neither its repeats nor its end are the game's.
        hands.take(ToPage::Keys(true));
        assert_eq!(hands.take(ToPage::Key(key(Press::Again, W))), []);
        assert_eq!(hands.take(ToPage::Key(key(Press::Up, W))), []);
    }

    #[test]
    fn a_key_pressed_twice_is_a_repeat() {
        let mut hands = after([ToPage::Key(key(Press::Down, W))]);
        let given = hands.take(ToPage::Key(key(Press::Down, W)));
        assert_eq!(keys_of(&given), [(Press::Again, W)]);
        let given = hands.take(ToPage::Key(key(Press::Up, W)));
        assert_eq!(keys_of(&given), [(Press::Up, W)]);
    }

    #[test]
    fn a_move_with_a_button_down_is_a_drag_of_it() {
        let mut hands = Hands::default();
        let mut drags = |said| match hands.take(said).pop() {
            Some(Give::Mouse { drags, .. }) => drags,
            other => panic!("{other:?}"),
        };
        assert_eq!(drags(mouse(Act::Move, 1.0)), None);
        assert_eq!(drags(mouse(Act::Down(Button::Middle, 1), 1.0)), None);
        assert_eq!(drags(mouse(Act::Move, -9.0)), Some(Button::Middle));
        assert_eq!(drags(mouse(Act::Up(Button::Middle, 1), -9.0)), None);
        assert_eq!(drags(mouse(Act::Move, 1.0)), None);
    }

    #[test]
    fn one_nobody_sees_hears_of_no_press() {
        let scroll = ToPage::Scroll(Scroll {
            at: At { x: 1.0, y: 1.0 },
            right: 0.0,
            down: 1.0,
            held: Held::default(),
        });
        let mut hands = after([ToPage::Shown(false)]);
        for said in [
            ToPage::Key(key(Press::Down, W)),
            mouse(Act::Down(Button::Left, 1), 1.0),
            mouse(Act::Up(Button::Left, 1), 1.0),
            mouse(Act::Move, 1.0),
            scroll.clone(),
        ] {
            assert_eq!(hands.take(said.clone()), [], "{said:?}");
        }
        hands.take(ToPage::Shown(true));
        assert_eq!(hands.take(scroll).len(), 1);
    }
}
