//! What a game inside YAPP hears of your keys and the pointer ([`super::real`]). Its program
//! makes them into what a page knows; here is only what goes over, and what doesn't: nothing
//! with ⌘, and no end of a press it never heard.

use gpui::{Capslock, Modifiers, MouseButton, Pixels, Point, ScrollDelta, px};
use yapp_client_core::game_inside::{Act, At, Button, Held, Key, Mouse, Press, Scroll, ToPage};

/// A key as the system named it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Struck {
    pub press: Press,
    /// The key's place on the keyboard, whatever it types.
    pub code: u16,
    pub text: String,
    pub plain: String,
    pub held: Held,
    /// With ⌘, or ⌘ itself.
    pub command: bool,
}

/// Shift, Control, Option and Caps Lock, left and right.
const MODIFIERS: std::ops::RangeInclusive<u16> = 56..=62;
/// The longest text one key types that a game's program takes.
const LONGEST: usize = 32;
/// A line of a wheel that scrolls by lines.
const LINE: Pixels = px(16.0);

/// What the game was told is down.
#[derive(Default)]
pub(super) struct Hands {
    keys: Vec<Key>,
    buttons: Vec<Button>,
    /// The pointer is over it, as far as it knows.
    over: bool,
}

impl Hands {
    /// Nobody sees the game any more. Its program ends the presses it
    /// knows of by itself.
    pub fn let_go(&mut self) {
        *self = Hands::default();
    }

    /// The game hasn't the keys any more, and the pointer goes on.
    pub fn let_go_of_keys(&mut self) {
        self.keys.clear();
    }

    /// Nothing is kept of ⌘ and what's pressed with it. macOS says nothing of the end of a
    /// press while ⌘ is down, so what was down before ends here.
    pub fn key(&mut self, struck: Struck) -> Vec<ToPage> {
        if struck.command {
            let ended = std::mem::take(&mut self.keys).into_iter();
            let ended = ended.map(|key| Key {
                press: Press::Up,
                held: Held::default(),
                ..key
            });
            return ended.map(ToPage::Key).collect();
        }
        let down = self.keys.iter().position(|key| key.code == struck.code);
        let press = match (struck.press, down) {
            (_, down) if MODIFIERS.contains(&struck.code) => {
                match (is_held(struck.code, struck.held), down) {
                    (true, None) => Press::Down,
                    (_, Some(_)) => Press::Up,
                    (false, None) => return Vec::new(),
                }
            }
            (Press::Up, None) => return Vec::new(),
            (Press::Up, Some(_)) => Press::Up,
            (_, Some(_)) => Press::Again,
            (Press::Down, None) => Press::Down,
            // It was pressed for YAPP.
            (Press::Again, None) => return Vec::new(),
        };
        let fits = |text: String| match text.len() <= LONGEST {
            true => text,
            false => String::new(),
        };
        let key = Key {
            press,
            code: struck.code,
            text: fits(struck.text),
            plain: fits(struck.plain),
            held: struck.held,
        };
        match (press, down) {
            (Press::Down, _) => self.keys.push(key.clone()),
            (Press::Up, Some(at)) => drop(self.keys.remove(at)),
            _ => {}
        }
        vec![ToPage::Key(key)]
    }

    pub fn pressed(
        &mut self,
        button: MouseButton,
        clicks: usize,
        at: At,
        held: Held,
    ) -> Option<ToPage> {
        let button = named(button)?;
        if !self.buttons.contains(&button) {
            self.buttons.push(button);
        }
        let act = Act::Down(button, clicks.clamp(1, 255) as u8);
        Some(ToPage::Mouse(Mouse { act, at, held }))
    }

    /// `clicks`: as it was pressed. It may come up anywhere.
    pub fn came_up(
        &mut self,
        button: MouseButton,
        clicks: usize,
        at: At,
        held: Held,
    ) -> Option<ToPage> {
        let button = named(button)?;
        let down = self.buttons.iter().position(|b| *b == button)?;
        self.buttons.remove(down);
        let act = Act::Up(button, clicks.clamp(1, 255) as u8);
        Some(ToPage::Mouse(Mouse { act, at, held }))
    }

    /// The pointer moved, `over` the game or not. One that leaves is said once, so nothing
    /// stays lit there; one that drags is followed wherever it goes.
    pub fn moved(&mut self, over: bool, at: At, held: Held) -> Option<ToPage> {
        let was = std::mem::replace(&mut self.over, over);
        let hears = over || was || !self.buttons.is_empty();
        let act = Act::Move;
        hears.then_some(ToPage::Mouse(Mouse { act, at, held }))
    }
}

pub(super) fn scrolled(delta: ScrollDelta, at: At, held: Held) -> ToPage {
    let far = delta.pixel_delta(LINE);
    ToPage::Scroll(Scroll {
        at,
        right: f32::from(far.x).into(),
        down: f32::from(far.y).into(),
        held,
    })
}

/// `position` of the window as a point of the place that begins at `corner`.
pub(super) fn at(position: Point<Pixels>, corner: Point<Pixels>) -> At {
    let from = position - corner;
    At {
        x: f32::from(from.x).into(),
        y: f32::from(from.y).into(),
    }
}

pub(super) fn held(modifiers: Modifiers, caps_lock: Capslock) -> Held {
    Held {
        shift: modifiers.shift,
        control: modifiers.control,
        option: modifiers.alt,
        caps_lock: caps_lock.on,
    }
}

fn named(button: MouseButton) -> Option<Button> {
    match button {
        MouseButton::Left => Some(Button::Left),
        MouseButton::Right => Some(Button::Right),
        MouseButton::Middle => Some(Button::Middle),
        MouseButton::Navigate(_) => None,
    }
}

/// Whether the modifier with this `code` is among those held.
fn is_held(code: u16, held: Held) -> bool {
    match code {
        56 | 60 => held.shift,
        57 => held.caps_lock,
        58 | 61 => held.option,
        _ => held.control,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u16 = 13;
    const SHIFT: u16 = 56;
    const AT: At = At { x: 3.0, y: 4.0 };

    fn struck(press: Press, code: u16) -> Struck {
        Struck {
            press,
            code,
            text: "w".into(),
            plain: "w".into(),
            held: Held::default(),
            command: false,
        }
    }

    fn said(told: &[ToPage]) -> Vec<(Press, u16)> {
        let key = |said: &ToPage| match said {
            ToPage::Key(key) => (key.press, key.code),
            other => panic!("{other:?}"),
        };
        told.iter().map(key).collect()
    }

    #[test]
    fn a_press_is_heard_to_its_end_and_no_other() {
        let mut hands = Hands::default();
        let mut key = |press| said(&hands.key(struck(press, W)));
        assert_eq!(key(Press::Up), [], "it was pressed for YAPP");
        assert_eq!(key(Press::Again), [], "and held for it");
        assert_eq!(key(Press::Down), [(Press::Down, W)]);
        assert_eq!(key(Press::Again), [(Press::Again, W)]);
        assert_eq!(key(Press::Up), [(Press::Up, W)]);
    }

    #[test]
    fn with_command_everything_ends_and_nothing_begins() {
        let mut hands = Hands::default();
        hands.key(struck(Press::Down, W));
        let command = |press, code| Struck {
            command: true,
            ..struck(press, code)
        };
        assert_eq!(said(&hands.key(command(Press::Down, 55))), [(Press::Up, W)]);
        for press in [Press::Down, Press::Again, Press::Up] {
            assert_eq!(hands.key(command(press, 8)), []);
        }
        assert_eq!(hands.key(struck(Press::Again, W)), [], "still down");
        assert_eq!(hands.key(struck(Press::Up, W)), []);
    }

    #[test]
    fn a_modifier_is_down_while_the_system_says_so() {
        let mut hands = Hands::default();
        let mut flags = |shift| {
            let held = Held {
                shift,
                ..Held::default()
            };
            said(&hands.key(Struck {
                held,
                ..struck(Press::Down, SHIFT)
            }))
        };
        assert_eq!(flags(false), [], "it was down before");
        assert_eq!(flags(true), [(Press::Down, SHIFT)]);
        assert_eq!(flags(false), [(Press::Up, SHIFT)]);
    }

    /// Its program would drop the whole line, and the key would never have been down.
    #[test]
    fn a_text_longer_than_a_key_types_stays_out() {
        let long = Struck {
            text: "w".repeat(LONGEST + 1),
            ..struck(Press::Down, W)
        };
        let told = Hands::default().key(long);
        assert!(told[0].is_sound(), "{told:?}");
    }

    #[test]
    fn the_pointer_is_followed_while_it_drags_and_said_once_as_it_leaves() {
        let none = Held::default();
        let mut hands = Hands::default();
        assert_eq!(hands.moved(false, AT, none), None);
        assert!(hands.moved(true, AT, none).is_some());
        assert!(hands.moved(false, AT, none).is_some(), "it left");
        assert_eq!(hands.moved(false, AT, none), None);
        assert!(hands.came_up(MouseButton::Left, 1, AT, none).is_none());
        assert!(hands.pressed(MouseButton::Left, 1, AT, none).is_some());
        assert!(hands.moved(false, AT, none).is_some());
        assert!(hands.moved(false, AT, none).is_some());
        assert!(hands.came_up(MouseButton::Left, 1, AT, none).is_some());
        assert_eq!(hands.moved(false, AT, none), None);
    }
}
