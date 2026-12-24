//! The app and the box. The app starts the box's program with an empty environment, and they
//! talk over its input and output: a length, then a message in `postcard`. The box ends when
//! its input does. One that has stopped behaving is ended by the app; if the app is gone, by
//! the system, once it has computed for an hour (`apps/play/src/system`).
//!
//! 1. The box puts its wall up and says [`Tell::Ready`]. It has seen nothing of a game yet.
//! 2. The app hands it the game with [`Ask::Open`]; the box answers [`Tell::Opened`].
//! 3. Each time the app is about to draw it asks [`Ask::Draw`], one at a time, and the box
//!    answers with a [`Tell::Picture`].
//!
//! Why the box ended is its exit code, [`End`]: it can say that even when a game hangs. What
//! it writes to its error output is for whoever made the game, and as it comes: the app bounds
//! and cleans it.
//!
//! What the box says is a stranger's: the game may have got out of its first wall. The app
//! reads no more than [`MAX_TELL`] at a time and believes none of it unchecked.

use std::io::{self, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::picture::{Change, is_line};
use crate::pieces::MAX_HALF;

/// The version of what is said here. The app and the box have to have the same.
pub const VERSION: u16 = 1;
/// The longest message from the app: a game's two halves, and room for the rest.
pub const MAX_ASK: usize = 2 * MAX_HALF + 64 * 1024;
/// The longest message from the box.
pub const MAX_TELL: usize = 256 * 1024;
/// The most that can have happened between two pictures.
pub const MAX_HAPPENED: usize = 64;

/// Most changes in one picture: each layer cleared and added to a few times over.
pub const MAX_CHANGES: usize = 64;
const MAX_ALOUD: usize = 200;
/// How much a game may tell its maker with one picture, and in one second.
pub const MAX_LOG_LINES: usize = 10;
pub const MAX_LOG_CHARS: usize = 200;
const MAX_STANDINGS: usize = 16;

/// What the app asks of the box.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Ask {
    Open(Open),
    Draw(Draw),
}

/// A game to play alone on this computer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Open {
    pub rules: Vec<u8>,
    pub screen: Vec<u8>,
    /// How often the rules run in a second.
    pub ticks: u8,
    /// All the chance there is, for the rules and for the screen.
    pub seeds: [u64; 2],
    pub table: Table,
}

/// Who plays, and how they want things to look.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Table {
    pub name: String,
    pub dark: bool,
    /// Less motion.
    pub calm: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draw {
    /// Milliseconds since the last picture was asked for.
    pub passed: u32,
    pub happened: Vec<Happened>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Happened {
    /// The control with this number in the game's note was pressed or let go.
    Control { number: u8, down: bool },
}

/// What the box tells the app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Tell {
    Ready { version: u16 },
    Opened,
    Picture(Picture),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Picture {
    /// For a [`Canvas`](crate::picture::Canvas).
    pub changes: Vec<Change>,
    /// For screen readers.
    pub aloud: Option<String>,
    /// How the round ended, if it did.
    pub finished: Option<Vec<Standing>>,
    /// For whoever made the game.
    pub log: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Standing {
    pub seat: u8,
    pub place: u8,
    pub points: i32,
}

impl Picture {
    /// Without what isn't to be shown or said, or nothing at all if it has too many changes.
    /// What is in those is the canvas's to check.
    fn checked(mut self) -> Result<Picture, Nonsense> {
        if self.changes.len() > MAX_CHANGES {
            return Err(Nonsense);
        }
        let short = |text: &str, most| text.chars().count() <= most && is_line(text);
        self.aloud = self.aloud.filter(|text| short(text, MAX_ALOUD));
        self.finished = self.finished.filter(|all| all.len() <= MAX_STANDINGS);
        self.log.truncate(MAX_LOG_LINES);
        self.log.retain(|line| short(line, MAX_LOG_CHARS));
        Ok(self)
    }
}

/// Why the box ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The app closed it.
    Closed,
    /// The wall around it couldn't be put up here, so it took no game.
    NoWall,
    /// What it was given isn't a game it can play.
    NotAGame,
    /// The game took too long, or too much memory, to get ready.
    NotReady,
    /// A picture took too long.
    Stuck,
    /// The game's rules did too much at once.
    TooMuch,
    /// Too much memory.
    TooBig,
    /// The game made a mistake it couldn't go on from.
    Broke,
    /// The program itself ended, by a signal or an unknown code.
    Crashed,
}

impl End {
    const CODES: [(End, i32); 8] = [
        (End::Closed, 0),
        (End::NoWall, 20),
        (End::NotAGame, 21),
        (End::NotReady, 22),
        (End::Stuck, 23),
        (End::TooMuch, 24),
        (End::TooBig, 25),
        (End::Broke, 26),
    ];

    /// The box's exit code for it.
    pub fn code(self) -> i32 {
        let found = Self::CODES.iter().find(|(end, _)| *end == self);
        found.map_or(1, |(_, code)| *code)
    }

    /// What an exit code says; a signal leaves none.
    pub fn of(code: Option<i32>) -> End {
        let found = Self::CODES.iter().find(|(_, known)| Some(*known) == code);
        found.map_or(End::Crashed, |(end, _)| *end)
    }
}

#[derive(Debug, thiserror::Error)]
#[error("a message that makes no sense")]
pub struct Nonsense;

/// `message` as it goes over the link.
pub fn packed(message: &impl Serialize) -> Vec<u8> {
    // Nothing here can fail to be written: no maps, no lengths that aren't known.
    let body = postcard::to_stdvec(message).unwrap_or_default();
    let length = u32::try_from(body.len()).unwrap_or(u32::MAX);
    [&length.to_le_bytes()[..], &body].concat()
}

/// How long the message is that begins with `head`, if it's at most `most`.
pub fn length(head: [u8; 4], most: usize) -> Result<usize, Nonsense> {
    let length = usize::try_from(u32::from_le_bytes(head)).map_err(|_| Nonsense)?;
    match length <= most {
        true => Ok(length),
        false => Err(Nonsense),
    }
}

fn read<T: DeserializeOwned>(body: &[u8]) -> Result<T, Nonsense> {
    match postcard::take_from_bytes(body) {
        Ok((message, [])) => Ok(message),
        _ => Err(Nonsense),
    }
}

impl Tell {
    /// What the box said, with nothing in it that isn't to be shown.
    pub fn read(body: &[u8]) -> Result<Tell, Nonsense> {
        Ok(match read(body)? {
            Tell::Picture(picture) => Tell::Picture(picture.checked()?),
            other => other,
        })
    }

    pub fn write(&self, mut to: impl Write) -> io::Result<()> {
        to.write_all(&packed(self))?;
        to.flush()
    }
}

impl Ask {
    /// The app's next message, or `None` once it's gone.
    pub fn read(mut from: impl Read) -> io::Result<Option<Ask>> {
        let mut head = [0; 4];
        match from.read_exact(&mut head) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            read => read?,
        }
        let length = length(head, MAX_ASK).map_err(io::Error::other)?;
        let mut body = vec![0; length];
        from.read_exact(&mut body)?;
        read(&body).map(Some).map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::picture::{Align, Area, Block, Colour, Ink, Item, Text};

    fn picture() -> Picture {
        let at = Area {
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
        };
        let block = Item::Block(Block {
            at,
            radius: 1.0,
            fill: Colour::Rgba(7),
        });
        let text = Item::Text(Text {
            at,
            size: 12.0,
            bold: true,
            align: Align::End,
            colour: Colour::Theme(Ink::Accent),
            words: "2 – 1".into(),
        });
        Picture {
            changes: vec![Change {
                layer: 1,
                add: true,
                items: vec![block, text],
            }],
            aloud: Some("You scored".into()),
            finished: Some(vec![Standing {
                seat: 0,
                place: 1,
                points: -3,
            }]),
            log: vec!["fine".into()],
        }
    }

    fn body(message: &impl Serialize) -> Vec<u8> {
        packed(message)[4..].to_vec()
    }

    #[test]
    fn what_is_said_is_heard() {
        let draw = Ask::Draw(Draw {
            passed: 17,
            happened: vec![Happened::Control {
                number: 1,
                down: true,
            }],
        });
        let bytes = [packed(&draw), packed(&draw)].concat();
        let mut from = &bytes[..];
        assert_eq!(Ask::read(&mut from).unwrap(), Some(draw.clone()));
        assert_eq!(Ask::read(&mut from).unwrap(), Some(draw));
        assert_eq!(Ask::read(&mut from).unwrap(), None);

        let mut to = Vec::new();
        Tell::Picture(picture()).write(&mut to).unwrap();
        let head = to[..4].try_into().unwrap();
        assert_eq!(length(head, MAX_TELL).unwrap(), to.len() - 4);
        assert_eq!(Tell::read(&to[4..]).unwrap(), Tell::Picture(picture()));
    }

    #[test]
    fn a_length_over_the_limit_is_refused_before_anything_is_read() {
        let most = u32::try_from(MAX_TELL).unwrap();
        assert_eq!(length(most.to_le_bytes(), MAX_TELL).unwrap(), MAX_TELL);
        assert!(length((most + 1).to_le_bytes(), MAX_TELL).is_err());
        assert!(length([0xff; 4], MAX_TELL).is_err());
    }

    /// Every message cut short, with something after it, or with any one byte changed is
    /// either read as something else or refused: never a crash, never a huge list.
    #[test]
    fn a_spoilt_message_does_no_harm() {
        let whole = body(&Tell::Picture(picture()));
        for end in 0..whole.len() {
            assert!(Tell::read(&whole[..end]).is_err(), "{end}");
        }
        assert!(Tell::read(&[&whole[..], &[0]].concat()).is_err());
        for at in 0..whole.len() {
            for to in 0..=u8::MAX {
                let mut spoilt = whole.clone();
                spoilt[at] = to;
                if let Ok(Tell::Picture(picture)) = Tell::read(&spoilt) {
                    let _ = crate::picture::Canvas::default().change(picture.changes);
                }
            }
        }
        // A list said to be as long as can be, of which nothing follows.
        assert!(Tell::read(&[2, 0xff, 0xff, 0xff, 0xff, 0x0f]).is_err());
    }

    /// Each change is small and does nothing, and there are as many as fit in a message.
    #[test]
    fn a_picture_of_countless_changes_is_refused() {
        let empty = Change {
            layer: 0,
            add: true,
            items: vec![],
        };
        let of = |many| {
            let changes = vec![empty.clone(); many];
            body(&Tell::Picture(Picture {
                changes,
                ..Picture::default()
            }))
        };
        let most = MAX_TELL / 3 - 10;
        assert!((MAX_TELL - 100..=MAX_TELL).contains(&of(most).len()));
        assert!(Tell::read(&of(most)).is_err());
        assert!(Tell::read(&of(MAX_CHANGES + 1)).is_err());
        assert!(Tell::read(&of(MAX_CHANGES)).is_ok());
    }

    #[test]
    fn nothing_is_said_or_written_down_that_hides_something() {
        let said = Picture {
            aloud: Some("two\nlines".into()),
            finished: Some(vec![picture().finished.unwrap()[0]; 17]),
            log: [
                vec!["\u{1b}[31mred".into(), "a".repeat(201), "fine".into()],
                vec!["more".into(); 20],
            ]
            .concat(),
            changes: vec![],
        };
        let heard = Tell::read(&body(&Tell::Picture(said))).unwrap();
        let expected = Picture {
            log: [vec!["fine".into()], vec!["more".into(); 7]].concat(),
            ..Picture::default()
        };
        assert_eq!(heard, Tell::Picture(expected));
    }

    #[test]
    fn an_exit_code_says_why() {
        for (end, code) in End::CODES {
            assert_eq!((end.code(), End::of(Some(code))), (code, end));
        }
        for odd in [None, Some(1), Some(101), Some(-9)] {
            assert_eq!(End::of(odd), End::Crashed);
        }
    }
}
