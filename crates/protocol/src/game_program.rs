//! A game's own program (`games.program.v1`, docs/plans/2026-12-25-networked-games.md): it runs
//! on its host's computer and calls us, as a bot does. It serves the tables ([`crate::game_tables`])
//! of its game in the one community its app was added to.
//!
//! `GET /v1/bot/games` is a WebSocket, with the app's token in the opening request's
//! `Authorization: Bearer` header. The app needs the right `games`, and whoever runs the server
//! must have named it as the game's program. Text only, both ways, as JSON. What the server says
//! ([`ProgramHears`]) is a word on each line, and what gathered for a moment comes as one
//! message of several lines. The program says one word a message ([`ProgramSays`]).
//!
//! 1. **Each time it connects,** it hears who is at every table of its game, one
//!    [`ProgramHears::Here`] each, also where nobody moved while it was away, and then which
//!    tables those were ([`ProgramHears::Tables`]). Nothing else comes before `Tables`, but
//!    [`ProgramHears::Gone`] for a table that ends in that moment.
//!
//!    **What it may rely on:** it's at the tables in `Tables` and at no other. Every table of its
//!    game with two people or more is among them, if it may serve it. One where somebody plays
//!    alone can be missing: the server carries only so many of those. It comes with a `Here` of
//!    its own once there's room, and has the name it had before. So a table that's missing is
//!    over, or waits: nobody at it hears the program, and what it knew of it may be needed again.
//! 2. After that, who is there each time that changes, and [`ProgramHears::Gone`].
//! 3. What a page says to `"program"` arrives in order, from its seat. What pages say to each
//!    other it doesn't hear.
//! 4. It says something to everybody at a table, or to one seat, with `say`; `now` is for
//!    everybody, and only the newest counts. What's for a table or a seat that isn't there any
//!    more is gone.
//!
//! **Who somebody is, it isn't told:** no account, no name, no channel. A person is a seat, and
//! has a number of their own ([`GamePlayerId`]) only once they said yes to that. The number is
//! random for each person, app and community. When they take it back, the program hears
//! [`ProgramHears::Forget`], each time it connects, until it has said [`ProgramSays::Forgot`] or
//! 30 days are over. If they were at a table, the `Here` without them, or the table's `Gone`, comes
//! before the `Forget`. From the first `Forget` on it never hears that number again. A yes counts
//! from when they next sit down: who sits there as a guest stays one. `Forget` can come long after
//! somebody was last seen, up to a week later, and says nothing about when they decided it.
//!
//! **Naming a player** is ours: on a panel of its app ([`crate::panels`]) the program writes the number
//! where a person's id goes, and people read who it is, if that person was told so as they said
//! yes ([`crate::version::GAMES_NAMES`]) and can read that channel.
//!
//! **How fast:** what it says beyond its limits waits, and everything after it. One message more
//! than there's room for, for somebody whose line is slow, waits at that table; the other tables
//! go on until 256 KB wait. After ten seconds that person is cut off, and comes in afresh.
//! Everything the program sends counts, `forgot` too.
//!
//! **A dead line:** a WebSocket ping comes every 5 seconds, also when there's no table. A program
//! that got nothing for 12 seconds, no word and no ping, should connect again: its new
//! connection takes the old one's place at once. One that doesn't answer pings is taken for gone
//! after 15 seconds, and the players are told.
//!
//! One connection for each community's app: a later one replaces it. It ends as soon as the app
//! may not do this any more, with [`crate::bot_gateway::close`]'s codes and
//! [`crate::game_tables::close::TOO_SLOW`]; also once no game names the app. The later one takes
//! the place only when it's known that it may be there. An app that is no game's program is
//! refused with `403`, and with `429` when there are as many programs as the server takes, in all or
//! for the communities of one owner.

use serde::{Deserialize, Serialize};
use yapp_domain::{AppId, GameLabel, GamePlayerId, ProgramTableId, WorkspaceId};

/// What the program hears. `M` is what a page said, as the game wrote it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgramHears<M> {
    /// Who is at a table now, whoever has been there the longest first.
    Here {
        table: ProgramTableId,
        /// The game's name, for a program of several.
        game: GameLabel,
        people: Vec<ProgramPersonDto>,
    },
    /// Once each time the program connects, after a `Here` for each: these are all the tables it's
    /// at. Of those where somebody plays alone some may come later (above). What pages said
    /// meanwhile comes after it.
    Tables(Vec<ProgramTableId>),
    /// Everybody left it, or the program may not serve it any more.
    Gone { table: ProgramTableId },
    /// Somebody's page said it.
    Say {
        table: ProgramTableId,
        /// Their seat.
        from: u8,
        m: M,
    },
    /// This player took their yes back, or deleted their account: delete all there is about them.
    Forget { player: GamePlayerId },
}

/// Somebody at a table, as the program knows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramPersonDto {
    /// Theirs until they get up.
    pub seat: u8,
    /// `None`: a guest. Next time they're somebody new.
    pub player: Option<GamePlayerId>,
}

/// What the program says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ProgramSays<M> {
    /// Arrives, in order.
    Say {
        table: ProgramTableId,
        to: ProgramTo,
        m: M,
    },
    /// To everybody there. Only the newest counts.
    Now { table: ProgramTableId, m: M },
    /// It let go of a player ([`ProgramHears::Forget`]).
    Forgot { player: GamePlayerId },
}

/// Who the program says something to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgramTo {
    All,
    Seat(u8),
}

/// `GET /v1/games/players`: which apps know the person who asks, by a number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamePlayersResponse {
    pub known_to: Vec<KnownToDto>,
}

/// An app that knows somebody. `PUT /v1/workspaces/{id}/apps/{app}/player` is their yes, and
/// answers with this; `DELETE` takes it back, from outside the community too. The number itself
/// is nobody's to know but the program's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownToDto {
    pub workspace_id: WorkspaceId,
    pub app_id: AppId,
    /// The app's name.
    pub name: String,
    #[serde(with = "time::serde::rfc3339")]
    pub since: time::OffsetDateTime,
}
