//! What a game's page says to the bot, and what it hears: JSON, inside the table's own
//! words (docs/plans/2026-12-26-chess.md, section 3).
//!
//! A page only asks. What comes back is always how the board stands ([`View`]), from the
//! reader's own side, so a page needs no rules and can't be out of step for long.

use serde::{Deserialize, Serialize};

use super::engine::{Computer, Nobody};
use super::game::{End, Refused, Why};
use super::notation::Unclear;
use super::position::Side;
use super::settings::Names;

/// Longer than anything a page of ours says.
const LONGEST: usize = 256;

/// What a page asks for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Asks {
    /// A new page, or one that missed something: the whole game, please.
    Hi,
    /// Is the bot there?
    There,
    /// A move by its squares or as people write it, for the board after `ply` half moves.
    Move {
        typed: String,
        ply: usize,
    },
    Offer,
    Accept,
    Refuse,
    GiveUp,
    Claim,
    /// The bot was away for so long that nobody has to go on.
    CallOff,
    /// What the reader chose for their board just now. Names that aren't known are left out.
    Settings(Names),
    /// Seen how it ended, and ready for another game at this table.
    Again,
    /// A game against one of the five, at once.
    Computer(Computer),
}

impl Asks {
    /// `None` for anything a page of ours doesn't say.
    pub fn read(m: &str) -> Option<Asks> {
        (m.len() <= LONGEST).then(|| serde_json::from_str(m).ok())?
    }
}

/// What a page hears.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tells {
    /// Nobody to play with is here yet.
    Waiting,
    /// Two others play at this table. Nothing about them.
    Full,
    /// Somebody plays a computer at this table. Nothing more about their game.
    Against(Against),
    /// As many games go on as fit.
    Busy,
    /// No game any more, and none begins before the reader says [`Asks::Again`].
    Over,
    /// The bot is there.
    There,
    Game(Box<View>),
    /// All of the reader's own, or nothing: the bot has none, and the page keeps what it has.
    Settings(Option<Names>),
    /// Whom the reader can play when nobody's around. Not said on a server without an engine.
    Computers(Vec<OneOfThem>),
    /// What was asked for wasn't done.
    No(No),
}

impl Tells {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct No {
    pub why: &'static str,
    /// The moves that could be meant, by their squares.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub which: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OneOfThem {
    /// What [`Asks::Computer`] calls it.
    pub id: &'static str,
    pub name: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Against {
    /// Where who plays it sits. YAPP tells the page who that is.
    pub seat: u8,
    /// The computer's.
    pub name: &'static str,
}

impl From<Computer> for OneOfThem {
    fn from(computer: Computer) -> OneOfThem {
        OneOfThem {
            id: computer.key(),
            name: computer.name(),
        }
    }
}

impl From<Nobody> for No {
    fn from(nobody: Nobody) -> No {
        let why = match nobody {
            Nobody::NotHere => "no_computers",
            Nobody::AllBusy => "computers_busy",
        };
        No {
            why,
            which: Vec::new(),
        }
    }
}

impl From<Refused> for No {
    fn from(refused: Refused) -> No {
        let mut which = Vec::new();
        let why = match refused {
            Refused::Over => "over",
            Refused::Still => "still",
            Refused::OtherBoard => "other_board",
            Refused::NotYourTurn => "not_your_turn",
            Refused::Move(Unclear::NotAMove) => "not_a_move",
            Refused::Move(Unclear::Impossible) => "impossible",
            Refused::Move(Unclear::WhichOne(moves)) => {
                which = moves.iter().map(ToString::to_string).collect();
                "which"
            }
            Refused::Move(Unclear::BecomesWhat) => "becomes",
            Refused::OfferedAlready => "offered_already",
            Refused::NoOffer => "no_offer",
            Refused::TooSoon => "too_soon",
        };
        No { why, which }
    }
}

/// The game as one of its players may know it. Pairs are White's and Black's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct View {
    /// The reader's side.
    pub you: Side,
    /// "Guest 3" for everybody: a name is never said to the bot. One of the five has its own.
    pub names: [String; 2],
    /// Which of the five the other is, if it's one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub computer: Option<&'static str>,
    /// Where they sit at the reader's table, if they're there. YAPP tells the page who that is.
    pub seats: [Option<u8>; 2],
    pub minutes: u8,
    /// How many half moves were played.
    pub ply: usize,
    /// All of them as people write them, for a page that has none yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moves: Option<Vec<String>>,
    /// The last one: as people write it, and by its squares.
    pub said: Option<String>,
    pub last: Option<String>,
    /// Where the pieces are, as the first part of a FEN.
    pub board: String,
    pub turn: Side,
    pub check: bool,
    /// What each has taken, a letter for each.
    pub took: [String; 2],
    #[serde(flatten)]
    pub times: Times,
    /// The bot was away, and the clocks wait for the players.
    pub waits: bool,
    /// Whose offer of a draw stands.
    pub offer: Option<Side>,
    pub may_offer: bool,
    /// The other isn't at the board.
    pub gone: bool,
    /// The bot was away, and the other isn't back at the board yet.
    pub awaited: bool,
    /// What claiming would give the reader, if they may.
    pub claim: Option<Gives>,
    pub may_call_off: bool,
    /// The reader's moves, by their squares, if it's their turn.
    pub may: Vec<String>,
    /// Nothing more happens on the board. How it ended comes once it's kept.
    pub over: bool,
    pub end: Option<Ended>,
    /// After the end: who wants to play the reader next.
    pub next: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_seat: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Times {
    /// What each has left, in milliseconds.
    pub left: [u64; 2],
    /// What the player to move has left for their first move, while it's that.
    pub first: Option<u64>,
    /// Whether the time of the player to move goes by.
    pub runs: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Gives {
    Win,
    /// The reader could never mate.
    Draw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Ended {
    pub why: Why,
    pub winner: Option<Side>,
    pub loser: Option<Side>,
}

impl From<End> for Ended {
    fn from(end: End) -> Ended {
        Ended {
            why: end.why,
            winner: end.winner,
            loser: end.loser,
        }
    }
}
