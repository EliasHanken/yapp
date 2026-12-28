//! A game shown inside YAPP's own window (ADR-0021). Its page stays in the window's program,
//! and so do the walls round it; the app shows the picture that program makes, and hands it
//! the keys and the pointer meant for that place. Of the page only its picture comes back.

use std::fmt;
use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};

/// The macOS versions on which somebody saw a game inside the app. Add one after looking: the
/// place can stay empty without any error. **Only the first number is asked, so look again at
/// each new 27.x** (docs/testing-on-screen.md) before it reaches people, or soon after.
const SEEN_ON: &[isize] = &[27];

/// Whether a game may be inside the app on this macOS. The app and the game's program both ask.
pub fn seen_on(macos: isize) -> bool {
    SEEN_ON.contains(&macos)
}

/// The system's number for a game's picture. **Whoever knows it can show the picture**, any
/// program of the same person's too. So it goes over the pipe alone, and nothing prints it:
/// it has no `Display`, and its `Debug` says nothing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PictureId(NonZeroU32);

impl PictureId {
    /// `None` for 0, which stands for no picture.
    pub fn new(number: u32) -> Option<PictureId> {
        NonZeroU32::new(number).map(PictureId)
    }

    /// The number itself: for the pipe, and for the system to show it. Nowhere else.
    pub fn expose(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Debug for PictureId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PictureId(secret)")
    }
}

/// The place a game gets in the app's window: its size in points, and how many pixels the
/// screen under it has for each. There is none that no screen could have.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Sizes")]
pub struct Place {
    width: f64,
    height: f64,
    scale: f64,
}

/// A [`Place`] as it's read, before anybody looked at the numbers.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sizes {
    width: f64,
    height: f64,
    scale: f64,
}

/// What the app says to the page of a game inside it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToPage {
    Place(Place),
    /// Whether anybody can see it. One that nobody sees stands still and is silent.
    Shown(bool),
    /// Whether the game has the keys. Those it holds are let go with them.
    Keys(bool),
    Key(Key),
    Mouse(Mouse),
    Scroll(Scroll),
}

/// The modifiers held with a key or a press. ⌘ isn't one of them: it's the app's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Held {
    pub shift: bool,
    pub control: bool,
    pub option: bool,
    pub caps_lock: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Press {
    Down,
    /// Still down, and typed once more.
    Again,
    Up,
}

/// A key, a modifier by itself too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub press: Press,
    /// The system's number for the key on the keyboard.
    pub code: u16,
    /// What it types, and what it would without the modifiers but Shift.
    pub text: String,
    pub plain: String,
    pub held: Held,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    /// With how many clicks this makes: 2 is a double click.
    Down(Button, u8),
    Up(Button, u8),
    Move,
}

/// A point in the place, in points from its upper left. A drag may leave the place.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct At {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mouse {
    pub act: Act,
    pub at: At,
    pub held: Held,
}

/// How far to scroll, in points, as the system says it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scroll {
    pub at: At,
    pub right: f64,
    pub down: f64,
    pub held: Held,
}

/// The largest place in points, and the most pixels each of them may have. More than any
/// screen, and a bound to what a wrong size could cost.
const WIDEST: f64 = 8192.0;
const SHARPEST: f64 = 4.0;
/// No point and no scroll is further away than this.
const FURTHEST: f64 = 65_536.0;
/// The last number a key has, and those of both ⌘ keys, which are the app's.
const LAST_KEY: u16 = 127;
const COMMAND: [u16; 2] = [54, 55];
/// The longest text one key types, in bytes.
const LONGEST_TEXT: usize = 32;

impl Place {
    /// `None` for one with nothing to see in it, or larger or sharper than any screen.
    pub fn new(width: f64, height: f64, scale: f64) -> Option<Place> {
        let sizes = 1.0..=WIDEST;
        let sound =
            sizes.contains(&width) && sizes.contains(&height) && (1.0..=SHARPEST).contains(&scale);
        sound.then_some(Place {
            width,
            height,
            scale,
        })
    }

    pub fn width(&self) -> f64 {
        self.width
    }

    pub fn height(&self) -> f64 {
        self.height
    }

    pub fn scale(&self) -> f64 {
        self.scale
    }
}

impl TryFrom<Sizes> for Place {
    type Error = &'static str;

    fn try_from(read: Sizes) -> Result<Place, Self::Error> {
        Place::new(read.width, read.height, read.scale).ok_or("no place has these sizes")
    }
}

impl At {
    fn is_sound(self) -> bool {
        near(self.x) && near(self.y)
    }
}

fn near(distance: f64) -> bool {
    distance.abs() <= FURTHEST
}

impl ToPage {
    /// Whether every number and text in it is one the window takes.
    pub fn is_sound(&self) -> bool {
        match self {
            ToPage::Place(_) | ToPage::Shown(_) | ToPage::Keys(_) => true,
            ToPage::Key(key) => {
                key.code <= LAST_KEY
                    && !COMMAND.contains(&key.code)
                    && key.text.len().max(key.plain.len()) <= LONGEST_TEXT
            }
            ToPage::Mouse(mouse) => mouse.at.is_sound(),
            ToPage::Scroll(scroll) => {
                scroll.at.is_sound() && near(scroll.right) && near(scroll.down)
            }
        }
    }

    /// Whether the next one of its kind makes up for losing this one, when the window doesn't
    /// keep up. A press or its end never is.
    pub fn may_be_lost(&self) -> bool {
        match self {
            ToPage::Mouse(mouse) => mouse.act == Act::Move,
            ToPage::Key(key) => key.press == Press::Again,
            ToPage::Scroll(_) => true,
            ToPage::Place(_) | ToPage::Shown(_) | ToPage::Keys(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Ask;
    use super::*;

    const PLACE: Place = Place {
        width: 520.5,
        height: 300.0,
        scale: 2.0,
    };
    const AT: At = At { x: -3.25, y: 299.0 };
    const HELD: Held = Held {
        shift: true,
        control: false,
        option: true,
        caps_lock: false,
    };

    fn key(text: &str) -> Key {
        Key {
            press: Press::Down,
            code: 14,
            text: text.into(),
            plain: "e".into(),
            held: HELD,
        }
    }

    fn mouse(act: Act, at: At) -> ToPage {
        ToPage::Mouse(Mouse {
            act,
            at,
            held: HELD,
        })
    }

    fn scroll(down: f64) -> ToPage {
        ToPage::Scroll(Scroll {
            at: AT,
            right: 0.5,
            down,
            held: Held::default(),
        })
    }

    #[test]
    fn games_are_inside_only_where_somebody_looked() {
        let seen: Vec<isize> = (0..40).filter(|macos| seen_on(*macos)).collect();
        assert_eq!(seen, [27]);
    }

    #[test]
    fn what_is_said_to_a_page_is_one_short_line_and_arrives_as_it_was() {
        let all = [
            ToPage::Place(PLACE),
            ToPage::Shown(false),
            ToPage::Keys(true),
            ToPage::Key(key("é\n\u{f700} \"leave\"")),
            // The longest there is: every byte written as an escape.
            ToPage::Key(Key {
                plain: "\u{1}".repeat(LONGEST_TEXT),
                ..key(&"\u{1}".repeat(LONGEST_TEXT))
            }),
            mouse(Act::Down(Button::Right, 2), AT),
            mouse(Act::Up(Button::Middle, 1), AT),
            mouse(Act::Move, AT),
            scroll(-120.0),
        ];
        for ask in all.map(Ask::Page).into_iter().chain([Ask::In(PLACE)]) {
            let line = ask.to_string();
            assert!(!line.contains('\n') && line.len() < 1024, "{line}");
            assert_eq!(line.parse(), Ok(ask), "{line}");
        }
    }

    #[test]
    fn what_no_app_of_ours_says_is_refused() {
        let sound = |ask: ToPage| Ask::Page(ask).to_string().parse::<Ask>().is_ok();
        assert!(sound(ToPage::Place(PLACE)));
        for (width, height, scale) in [
            (0.0, 300.0, 2.0),
            (-520.0, 300.0, 2.0),
            (520.0, 8193.0, 2.0),
            (520.0, 300.0, 0.0),
            (520.0, 300.0, 5.0),
            (f64::NAN, 300.0, 2.0),
            (f64::INFINITY, 300.0, 2.0),
        ] {
            let sizes = format!("{width} {height} {scale}");
            assert_eq!(Place::new(width, height, scale), None, "{sizes}");
            let place = format!(r#"{{"width":{width},"height":{height},"scale":{scale}}}"#);
            assert!(format!("in {place}").parse::<Ask>().is_err(), "{sizes}");
            let line = format!(r#"page {{"place":{place}}}"#);
            assert!(line.parse::<Ask>().is_err(), "{sizes}");
        }
        for code in [54, 55, 128, u16::MAX] {
            let key = Key { code, ..key("") };
            assert!(!sound(ToPage::Key(key)), "{code}");
        }
        let last = Key {
            code: 127,
            ..key("")
        };
        assert!(sound(ToPage::Key(last)));
        assert!(sound(ToPage::Key(key(&"e".repeat(32)))));
        assert!(!sound(ToPage::Key(key(&"e".repeat(33)))));
        assert!(!sound(mouse(Act::Move, At { x: 1e6, y: 0.0 })));
        assert!(!sound(scroll(1e6)));
    }

    #[test]
    fn a_line_with_more_or_less_in_it_is_refused() {
        let line = Ask::Page(ToPage::Key(key("e"))).to_string();
        assert!(line.parse::<Ask>().is_ok(), "{line}");
        for odd in [
            line.replace("\"shift\"", "\"command\""),
            line.replace("\"code\":14", "\"code\":-1"),
            line.replace("\"code\":14", "\"code\":14,\"more\":1"),
            line.replace("\"code\":14,", ""),
            line.replace("down", "held"),
            line.replace("page ", "page"),
            format!("{line} {line}"),
        ] {
            assert_eq!(odd.parse::<Ask>(), Err(()), "{odd}");
        }
    }

    #[test]
    fn a_press_and_its_end_are_never_lost() {
        assert!(mouse(Act::Move, AT).may_be_lost());
        assert!(scroll(1.0).may_be_lost());
        let again = Key {
            press: Press::Again,
            ..key("e")
        };
        assert!(ToPage::Key(again).may_be_lost());
        for kept in [
            ToPage::Place(PLACE),
            ToPage::Shown(true),
            ToPage::Keys(false),
            ToPage::Key(key("e")),
            mouse(Act::Up(Button::Left, 1), AT),
        ] {
            assert!(!kept.may_be_lost(), "{kept:?}");
        }
    }

    #[test]
    fn a_pictures_number_isnt_printed() {
        let id = PictureId::new(0x1234_5678).unwrap();
        assert_eq!(id.expose(), 305_419_896);
        assert_eq!(format!("{id:?} {:?}", Some(id)), {
            "PictureId(secret) Some(PictureId(secret))"
        });
        assert_eq!(PictureId::new(0), None);
    }
}
