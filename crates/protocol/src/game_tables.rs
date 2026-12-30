//! A game's table (`games.table.v1`, docs/plans/2026-12-25-networked-games.md): people who sit
//! at the same game in a channel ([`crate::game_seats`]), and what their games' pages say to
//! each other. The server passes it on. It never reads it, keeps it or writes it down.
//!
//! `GET /v1/games/table` is a WebSocket of its own, apart from the gateway's, for as long as a
//! page talks. Text only, both ways:
//!
//! 1. The app says [`TableHello`], for the table its seat names. It has to be the device that
//!    holds the seat. Any other table, and one that isn't there, is [`close::NOT_YOUR_SEAT`],
//!    without a difference.
//! 2. The server says who is there, [`TableHere`], and again each time that changes. It comes
//!    in order with the rest: a seat is never heard of before it's named.
//! 3. The app sends what the page says, one word a message and exactly as
//!    `yapp_web_game::link::talk::Said` writes it: `{"say":{"to":"all","m":…}}`, where `to` is
//!    `all` (the others), `lead` (whoever leads, also oneself), `{"seat":2}` or `program`, and
//!    `{"now":{"m":…}}`, for the others. What's said to somebody who isn't there is gone.
//! 4. The server sends what the others said, as `yapp_web_game::link::talk::Heard` writes it,
//!    with the seat it knows them by: `{"say":{"from":{"seat":1},"m":…}}`. What gathered in a
//!    30th of a second comes as one message with a line for each. An app passes over a line it
//!    doesn't know.
//!
//! `say` arrives in order. Of `now` only the newest from each counts: an older one that still
//! waits is replaced. Whoever takes nothing for too long is cut off
//! ([`close::TOO_SLOW`]) and comes back to a table as it is then: nothing is said again.

use std::fmt;

use serde::{Deserialize, Serialize};
use yapp_domain::{GameDigest, GameTableId, UserId};

/// Close codes, beside [`crate::gateway::close`]'s, which mean the same here.
pub mod close {
    /// This device holds no seat at that table, or not any more.
    pub const NOT_YOUR_SEAT: u16 = 4010;
    /// The same person's table was opened again, by a later connection.
    pub const REPLACED: u16 = 4011;
    /// As many games with more than one person go on as the server carries: try again later.
    pub const TOO_MANY_GAMES: u16 = 4012;
    /// Too much waited for this connection: come in afresh.
    pub const TOO_SLOW: u16 = 4013;
}

/// The most people at one table, watchers included.
pub const MOST_AT_A_TABLE: usize = 16;

/// The first thing an app says.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableHello {
    pub protocol: u32,
    pub token: String,
    pub table: GameTableId,
    /// The package their window plays, for a page that came with the server
    /// ([`crate::games::GameDto::comes_with_server`]): with a program that is YAPP's own such a
    /// page hears names, others "Guest 3". The server compares it each time. Only to a server
    /// that said so of the package: others don't know this field, and refuse it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<GameDigest>,
}

impl fmt::Debug for TableHello {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TableHello({})", self.table)
    }
}

impl TableHello {
    pub fn read(text: &str) -> Option<TableHello> {
        serde_json::from_str(text).ok()
    }

    pub fn to_line(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Who is at the table now, those whose apps are connected to it. For the app: a page is told
/// seats and names, never an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableHere {
    /// The reader's own seat.
    pub me: u8,
    /// Whose page leads, where no program does: whoever has been connected the longest.
    pub lead: u8,
    /// In that order.
    pub people: Vec<TablePersonDto>,
    /// The game's own program ([`crate::game_program`]) is at the table too.
    #[serde(default)]
    pub program: bool,
}

/// Someone at a table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TablePersonDto {
    /// Theirs until they get up, a dropped line included. The next person gets another number.
    pub seat: u8,
    pub user_id: UserId,
    /// As they were called when they came. In a game that has a program, "Guest 3", but for the
    /// server's own page ([`TableHello::page`]): what one of its pages knows, the program can
    /// learn.
    pub name: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Word<T> {
    Here(T),
}

impl TableHere {
    /// `None` for any other word.
    pub fn read(line: &str) -> Option<TableHere> {
        let Word::Here(here) = serde_json::from_str(line).ok()?;
        Some(here)
    }

    /// Always one line: the signs between U+007F and U+009F, which JSON leaves as they are,
    /// are written out.
    pub fn to_line(&self) -> String {
        let line = serde_json::to_string(&Word::Here(self)).unwrap_or_default();
        if !line.contains(char::is_control) {
            return line;
        }
        let written = |sign: char| match sign.is_control() {
            true => format!("\\u{:04x}", u32::from(sign)),
            false => sign.to_string(),
        };
        line.chars().map(written).collect()
    }
}
