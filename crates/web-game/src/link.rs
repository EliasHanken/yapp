//! The app and the game's window. The app starts the window's program without a word and with
//! next to nothing in its environment, as other programs can read both. They talk over its
//! input and output, a line at a time: first [`Start`], and for a game the bytes of its
//! package right after that line. The window ends when its input does, so it never outlives
//! the app.
//!
//! The window is told nothing about the person. Of what the page in it says, only what it says
//! through `yapp` comes here, read word by word in the window first ([`talk`]).

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub mod inside;
pub mod later;
pub mod talk;

use inside::{PictureId, Place, ToPage};
use talk::{Heard, LONGEST_HEARD_LINE, LONGEST_SAID, Said};

/// Where a game keeps its things: a store of its own for each server, account and game, by a
/// name that tells none of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct StoreId(pub [u8; 16]);

impl fmt::Display for StoreId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

impl From<StoreId> for String {
    fn from(id: StoreId) -> String {
        id.to_string()
    }
}

impl TryFrom<String> for StoreId {
    type Error = &'static str;

    fn try_from(name: String) -> Result<StoreId, &'static str> {
        name.parse().map_err(|()| "not a store's name")
    }
}

impl FromStr for StoreId {
    type Err = ();

    fn from_str(s: &str) -> Result<StoreId, ()> {
        let mut id = [0; 16];
        if s.len() != 32 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(());
        }
        for (i, byte) in id.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).map_err(|_| ())?;
        }
        Ok(StoreId(id))
    }
}

/// What the window's program is started for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Start {
    Play(Play),
    /// Delete what the game with this store kept.
    Forget {
        store: StoreId,
        stores: PathBuf,
    },
}

/// A game to play.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Play {
    /// Of the package that follows, in bytes, and its digest.
    pub size: u64,
    pub digest: String,
    /// The game's name, for the window's title.
    pub name: String,
    pub store: StoreId,
    /// The folder with the stores of all games, where the system keeps none itself.
    pub stores: PathBuf,
    /// Its place inside the app's window. Without one it opens in a window of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<Place>,
    /// On Windows, the web views the walls have held in ([`crate::held`]): the first number of
    /// each. The game doesn't open in another one, so none means not at all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub web_views: Vec<u32>,
}

/// The oldest macOS a game opens on: the oldest where the window attacked itself and its walls
/// held (apps/game-window/trial). Some switches of the web view are missing on macOS 14, and
/// GitHub has no such Mac left to try it on. Lower this once somebody has.
pub const OLDEST_MACOS: isize = 15;

/// The longest line the window reads.
pub const LONGEST_START: u64 = 64 * 1024;
/// How long a window may take to close once it's asked to, or once the app is gone, before it's
/// ended.
pub const TO_LEAVE: Duration = Duration::from_secs(3);
/// The longest line the window reads after its start: every [`Ask`] is shorter. Only what a
/// page hears is anywhere near as long.
pub const LONGEST_ASK: usize = LONGEST_HEARD_LINE + 16;
/// The longest line the app reads: every [`Tell`] is shorter. Only what a page said is
/// anywhere near as long.
pub const LONGEST_TELL: usize = LONGEST_SAID + 16;

impl Start {
    /// The line that says it. An error if a folder's name isn't text.
    pub fn to_line(&self) -> serde_json::Result<String> {
        serde_json::to_string(self).map(|line| line + "\n")
    }

    pub fn from_line(line: &str) -> Option<Start> {
        serde_json::from_str(line).ok()
    }
}

/// What the app asks of the window.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    /// Come to the front.
    Show,
    /// Close.
    Leave,
    /// Out of the app's window and into one of its own, with its page as it is.
    Out,
    /// Into the app's window: answered with [`Tell::Picture`], or [`Tell::OwnWindow`].
    In(Place),
    /// Something for the page, inside the app. In a window of its own it changes nothing.
    Page(ToPage),
    /// Something the page hears through `yapp`.
    Hear(Heard),
}

/// Why a game's window closed, or never opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// Somebody closed it, or the app asked.
    Closed,
    /// The page didn't answer for too long.
    Stuck,
    /// The page took too much memory.
    TooBig,
    /// The game kept too much on this computer.
    TooFull,
    /// The page crashed.
    Crashed,
    /// This version of the system is too old for games.
    OldSystem,
    /// The system's web view isn't installed.
    NoWebView,
    /// It is, and too old for the walls: [`crate::held::OLDEST_WEBVIEW`].
    OldWebView,
    /// The walls haven't held in this computer's web view yet.
    Untried,
    /// The package isn't the one that was approved.
    WrongPackage,
    /// A wall around the page couldn't be put up, or something else went wrong. The window's
    /// own log says what.
    Failed,
}

/// What the window tells the app.
#[derive(Debug, Clone, PartialEq)]
pub enum Tell {
    /// The game is there to be seen.
    Opened,
    /// This is the game's picture, to show inside the app from now on.
    Picture(PictureId),
    /// The game is in a window of its own: it was asked out, or it can't be inside here.
    OwnWindow,
    /// The page hasn't answered for a while, and somebody is asked whether to wait or to close
    /// it; or it answers again. One that never does is [`End::Stuck`] in the end.
    Busy(bool),
    /// The page said this through `yapp`.
    Talk(Said),
    Ended(End),
    /// What a game kept is deleted.
    Forgotten,
}

macro_rules! words {
    ($type:ty { $($value:path => $word:literal),* $(,)? }) => {
        impl fmt::Display for $type {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(match self { $($value => $word),* })
            }
        }

        impl FromStr for $type {
            type Err = ();

            fn from_str(s: &str) -> Result<Self, ()> {
                match s { $($word => Ok($value),)* _ => Err(()) }
            }
        }

        impl $type {
            /// Every one there is.
            pub const ALL: &[$type] = &[$($value),*];
        }
    };
}

impl fmt::Display for Ask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let json = |f: &mut fmt::Formatter<'_>, word, said: serde_json::Result<String>| {
            write!(f, "{word} {}", said.map_err(|_| fmt::Error)?)
        };
        match self {
            Ask::Show => f.write_str("show"),
            Ask::Leave => f.write_str("leave"),
            Ask::Out => f.write_str("out"),
            Ask::In(place) => json(f, "in", serde_json::to_string(place)),
            Ask::Page(said) => json(f, "page", serde_json::to_string(said)),
            Ask::Hear(heard) => write!(f, "hear {}", heard.to_line()),
        }
    }
}

impl FromStr for Ask {
    type Err = ();

    fn from_str(s: &str) -> Result<Ask, ()> {
        match s.split_once(' ') {
            None if s == "show" => Ok(Ask::Show),
            None if s == "leave" => Ok(Ask::Leave),
            None if s == "out" => Ok(Ask::Out),
            Some(("in", place)) => serde_json::from_str(place).ok().map(Ask::In).ok_or(()),
            Some(("page", said)) => serde_json::from_str(said)
                .ok()
                .filter(ToPage::is_sound)
                .map(Ask::Page)
                .ok_or(()),
            Some(("hear", heard)) => Heard::read(heard).map(Ask::Hear).ok_or(()),
            _ => Err(()),
        }
    }
}

words!(End {
    End::Closed => "closed",
    End::Stuck => "stuck",
    End::TooBig => "too-big",
    End::TooFull => "too-full",
    End::Crashed => "crashed",
    End::OldSystem => "old-system",
    End::NoWebView => "no-web-view",
    End::OldWebView => "old-web-view",
    End::Untried => "untried",
    End::WrongPackage => "wrong-package",
    End::Failed => "failed",
});

/// The word before what a page said.
const TALK: &str = "talk";

impl Tell {
    /// What a page said, if `line` is one that passes that on: not read yet. The app reads it
    /// through a [`talk::Door`] of its own, which also counts it.
    pub fn said_in(line: &str) -> Option<&str> {
        line.strip_prefix(TALK)?.strip_prefix(' ')
    }

    /// The line that says it, for the pipe alone: a picture's number is in it. That's why
    /// there's no `Display`, which a log would take.
    pub fn to_line(&self) -> String {
        match self {
            Tell::Opened => "opened\n".into(),
            Tell::Picture(id) => format!("picture {}\n", id.expose()),
            Tell::OwnWindow => "own-window\n".into(),
            Tell::Busy(true) => "busy\n".into(),
            Tell::Busy(false) => "answers\n".into(),
            Tell::Talk(said) => format!("{TALK} {}\n", said.to_line()),
            Tell::Ended(end) => format!("ended {end}\n"),
            Tell::Forgotten => "forgotten\n".into(),
        }
    }
}

impl FromStr for Tell {
    type Err = ();

    fn from_str(s: &str) -> Result<Tell, ()> {
        match s.split_once(' ') {
            None if s == "opened" => Ok(Tell::Opened),
            None if s == "own-window" => Ok(Tell::OwnWindow),
            None if s == "busy" => Ok(Tell::Busy(true)),
            None if s == "answers" => Ok(Tell::Busy(false)),
            _ if Tell::said_in(s).is_some() => {
                let said = Tell::said_in(s).map(Said::read);
                said.and_then(Result::ok).map(Tell::Talk).ok_or(())
            }
            None if s == "forgotten" => Ok(Tell::Forgotten),
            Some(("picture", id)) if id.bytes().all(|b| b.is_ascii_digit()) => id
                .parse()
                .ok()
                .and_then(PictureId::new)
                .map(Tell::Picture)
                .ok_or(()),
            Some(("ended", end)) => end.parse().map(Tell::Ended),
            _ => Err(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(name: &str) -> Start {
        Start::Play(Play {
            size: 5,
            digest: "ab".repeat(32),
            name: name.into(),
            store: StoreId([7; 16]),
            stores: "/tmp/a folder".into(),
            inside: None,
            web_views: vec![158, 159],
        })
    }

    /// `play`, in a place this wide.
    fn inside(width: f64) -> Start {
        let Start::Play(mut game) = play("2048") else {
            unreachable!()
        };
        game.inside = Place::new(width, 300.0, 2.0);
        Start::Play(game)
    }

    fn forget() -> Start {
        Start::Forget {
            store: StoreId([0xfe; 16]),
            stores: "/tmp/stores".into(),
        }
    }

    #[test]
    fn a_start_is_one_line_and_comes_out_as_it_went_in() {
        for start in [play("Ada's -game: \"2\"\nleave"), inside(520.0), forget()] {
            let line = start.to_line().unwrap();
            assert_eq!(line.find('\n'), Some(line.len() - 1), "{line}");
            assert_eq!(Start::from_line(&line), Some(start));
        }
    }

    #[test]
    fn half_a_start_is_none() {
        let line = play("2048").to_line().unwrap();
        for odd in ["", "{}", "play", &line[..line.len() - 3]] {
            assert_eq!(Start::from_line(odd), None, "{odd}");
        }
        let nothing_to_see = inside(520.0).to_line().unwrap().replace("520.0", "0.0");
        assert_eq!(Start::from_line(&nothing_to_see), None);
        let other = line.replace("0707", "07.7");
        assert_eq!(Start::from_line(&other), None);
    }

    #[test]
    fn a_stores_name_is_exactly_32_hex_digits() {
        let id = StoreId([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 255]);
        assert_eq!(id.to_string(), "000102030405060708090a0b0c0d0eff");
        assert_eq!(id.to_string().parse(), Ok(id));
        for odd in [
            "",
            "00",
            "+00102030405060708090a0b0c0d0eff",
            "é".repeat(16).as_str(),
        ] {
            assert_eq!(odd.parse::<StoreId>(), Err(()), "{odd}");
        }
    }

    #[test]
    fn every_word_is_understood_and_nothing_else() {
        for ask in [Ask::Show, Ask::Leave, Ask::Out] {
            assert_eq!(ask.to_string().parse(), Ok(ask));
        }
        for odd in ["", "Show", "show ", "leave now", "in", "in {}", "page out"] {
            assert_eq!(odd.parse::<Ask>(), Err(()), "{odd}");
        }
        let ends = End::ALL.iter().map(|end| Tell::Ended(*end));
        let picture = PictureId::new(u32::MAX).map(Tell::Picture);
        let busy = [Tell::Busy(true), Tell::Busy(false)];
        let others = [Tell::Opened, Tell::OwnWindow, Tell::Forgotten];
        for tell in ends.chain(others).chain(busy).chain(picture) {
            let line = tell.to_line();
            assert!(line.len() < 64);
            let said = line.strip_suffix('\n').unwrap();
            assert_eq!(said.parse(), Ok(tell));
        }
        for odd in [
            "",
            "ended",
            "ended ",
            "ended well",
            "opened now",
            "Opened",
            "picture",
            "picture 0",
            "picture -1",
            "picture +1",
            "picture 4294967296",
            "busy now",
            "Busy",
            "answers ",
        ] {
            assert_eq!(odd.parse::<Tell>(), Err(()), "{odd}");
        }
    }

    fn message(size: usize) -> talk::Message {
        talk::Message::new(&format!("\"{}\"", "x".repeat(size - 2))).unwrap()
    }

    #[test]
    fn what_a_page_says_and_hears_fits_a_line_of_the_pipe() {
        let said = Said::Say {
            to: talk::To::Seat(255),
            m: message(talk::LONGEST_SAY),
        };
        let tell = Tell::Talk(said);
        let line = tell.to_line();
        assert_eq!(line.find('\n'), Some(line.len() - 1));
        assert!(line.len() <= LONGEST_TELL, "{}", line.len());
        assert_eq!(line.trim_end().parse(), Ok(tell));
        let heard = Heard::Now {
            from: talk::Who::Seat(255),
            m: message(talk::LONGEST_HEARD),
        };
        let ask = Ask::Hear(heard);
        let line = ask.to_string();
        assert!(
            !line.contains('\n') && line.len() < LONGEST_ASK,
            "{}",
            line.len()
        );
        assert_eq!(line.parse(), Ok(ask));
    }

    #[test]
    fn a_page_cant_write_a_word_of_the_windows() {
        // Whatever a page says stands behind "talk", on one line, or isn't said at all.
        for odd in [
            "talk",
            "talk ",
            "talk ended closed",
            "talk {}",
            r#"talk "listens""#,
            r#"talk {"say":{"to":"all","m":1}} "#,
            r#"talk  {"say":{"to":"all","m":1}}"#,
            r#"hear {"say":{"to":"all","m":1}}"#,
        ] {
            assert_eq!(odd.parse::<Tell>(), Err(()), "{odd}");
        }
        for odd in ["hear", "hear {}", r#"hear "afresh""#, r#"hear  "missed""#] {
            assert_eq!(odd.parse::<Ask>(), Err(()), "{odd}");
        }
        assert_eq!(r#"hear "missed""#.parse(), Ok(Ask::Hear(Heard::Missed)));
    }
}
