//! Every game of one community, and who sits where: what comes in from the tables goes to
//! the right game, and each player hears how it stands.
//!
//! - **Who somebody is** comes with the seat, from the server, and never from a page. A page
//!   only asks ([`Asks`]); the [`Game`] decides.
//! - **Two sit down, and a game begins.** Whoever comes third at that table hears that it's
//!   taken, and nothing about the two.
//! - **A player belongs to their game, not to a table.** Tables are gone when the server
//!   starts again, so whoever comes back to any table of that channel finds the game.
//! - **Nobody has to be told anything twice, or could be forgotten:** after every call each
//!   seat's [`View`] is made anew, and sent if it isn't what that seat has.
//! - **A computer is a player like any,** always at the board. The desk says what there is to
//!   think about ([`Desk::thoughts`]), and whoever runs it lets the engine think.
//! - It knows no time of its own: each call says what time it is when it's handled.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use yapp_domain::{ChannelId, GamePlayerId, GameTableId};

use super::clock::{BEAT, Limit};
use super::engine::{Computer, Engines, Nobody, Opponent, Silent};
use super::game::{Game, Refused};
use super::position::{Move, Piece, Side};
use super::settings::{People, names};
use super::words::{Against, Asks, Gives, No, OneOfThem, Tells, Times, View};

/// So many who pressed *Play* are remembered over a stop, any others are asked again. And so
/// many of those who have to be asked: with more, everybody is.
pub(super) const MOST_READY: usize = 20;
/// Games at once. All of them have to fit one stored value ([`super::live`]).
pub const MOST_GAMES: usize = 20;
/// Places after those, for games whose end somebody still looks at while others play. They
/// aren't stored.
const MOST_ENDS: usize = 60;
/// If all those are taken too, the first of them goes once it was there for so long.
const READ_FOR: Duration = Duration::from_secs(60 * 60);
/// How long each has. A choice comes with the form.
const LIMIT: Limit = Limit::Ten;
/// If how it ended can't be kept, it's told after this all the same.
const TELL_ANYWAY: Duration = Duration::from_secs(10);
/// A bot that was away for longer leaves it to the players whether they go on.
const LONG_AWAY: Duration = Duration::from_secs(10 * 60);
/// For so long a game that ended is there for a player who wasn't.
const WAITS_TO_BE_SEEN: Duration = Duration::from_secs(10 * 60);
/// What a page may ask for in a second. Ours says two or three things a minute.
const ASKS_A_SECOND: u8 = 10;
/// How far a page's clock may be off before it's told again.
const MAY_BE_OFF: Duration = Duration::from_millis(500);
/// A longer name is cut: all games have to fit where they're kept.
const LONGEST_NAME: usize = 32;

/// How a guest's begins. The server's numbers are hexadecimal.
const GUEST: &str = "g-";
/// How a computer's begins.
const COMPUTER: &str = "computer-";
/// In the place of whoever was forgotten, in a game that's over.
const NOBODY: &str = "nobody";

/// Someone as this bot knows them: a number the server made up for them and this app alone.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct PlayerId(String);

impl PlayerId {
    /// Somebody the server has no number for: whoever is on that seat at that table.
    pub(super) fn guest(table: GameTableId, seat: u8) -> PlayerId {
        PlayerId(format!("{GUEST}{}-{seat}", table.as_uuid().simple()))
    }

    pub(super) fn is_guest(&self) -> bool {
        self.0.starts_with(GUEST)
    }

    fn of_computer(computer: Computer) -> PlayerId {
        PlayerId(format!("{COMPUTER}{}", computer.key()))
    }

    /// Which of the five it is, if it's one.
    pub(super) fn computer(&self) -> Option<Computer> {
        Computer::by_key(self.0.strip_prefix(COMPUTER)?)
    }

    pub(super) fn numbered(player: GamePlayerId) -> PlayerId {
        PlayerId(player.to_string())
    }

    /// `None` for a guest.
    pub(super) fn number(&self) -> Option<GamePlayerId> {
        self.0.parse().ok()
    }

    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PlayerId {
    type Error = &'static str;

    fn try_from(id: String) -> Result<PlayerId, Self::Error> {
        match (1..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic()) {
            true => Ok(PlayerId(id)),
            false => Err("not a player's number"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Someone {
    pub seat: u8,
    pub player: PlayerId,
    pub name: String,
}

/// What happens at the tables, as the server tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The bot is at its tables, for the first time or again. Who sits there follows.
    There,
    /// It lost them: its own line, or the server.
    Away,
    /// Who sits at a table now, whoever came first in front. Nobody: the table is gone.
    Here {
        table: GameTableId,
        channel: ChannelId,
        people: Vec<Someone>,
    },
    /// The same as nobody there.
    Gone { table: GameTableId },
    /// A page said this.
    Said {
        table: GameTableId,
        seat: u8,
        m: String,
    },
    /// They want to be forgotten here: nothing of theirs is kept. That's their own choice, so
    /// it counts as leaving a game that goes on. Whoever still sits there is nobody from now on,
    /// until the next [`Event::Here`] says who it is.
    Forgotten { player: PlayerId },
    /// Somebody can't play in that channel any more. `own_choice`: they left it, or want to
    /// be forgotten. Else they were taken out.
    Left {
        channel: ChannelId,
        player: PlayerId,
        own_choice: bool,
    },
}

/// Something for one seat's page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    pub table: GameTableId,
    pub seat: u8,
    pub m: String,
}

/// A game and its two players.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Going {
    pub(super) game: Game,
    pub(super) channel: ChannelId,
    /// White, then Black.
    pub(super) players: [Player; 2],
    /// So many half moves are kept on their own ([`Game::older`]).
    pub(super) older: usize,
    /// Told apart from another game at the same place, before or after it.
    pub(super) serial: u64,
    /// The bot was away for long, and nobody has moved since.
    pub(super) may_call_off: bool,
    pub(super) ended: Option<Ended>,
}

/// How far a game is that ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Ended {
    at: OffsetDateTime,
    /// Since when whoever wasn't there could come and see it.
    since: OffsetDateTime,
    pub(super) kept: bool,
    looks: [Looks; 2],
}

/// Whether a player saw how their game ended. It's there for them until they did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Looks {
    /// They weren't there. If they come back soon, they see it.
    NotYet,
    At(GameTableId),
    /// They got up, or want to play again.
    Seen,
}

impl Ended {
    pub(super) fn new(at: OffsetDateTime, kept: bool, players: &[Player; 2]) -> Ended {
        Ended {
            at,
            since: at,
            kept,
            // A computer needn't see it.
            looks: players.each_ref().map(|one| match one.id.computer() {
                Some(_) => Looks::Seen,
                None => Looks::NotYet,
            }),
        }
    }

    /// Its players may hear of it: it's written, or that takes too long.
    fn is_told(&self, now: OffsetDateTime) -> bool {
        self.kept || now - self.at >= TELL_ANYWAY
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Player {
    pub(super) id: PlayerId,
    pub(super) name: String,
}

struct Table {
    channel: ChannelId,
    people: Vec<Someone>,
    /// Who had White in the last game here: the next time it's the other.
    white: Option<PlayerId>,
}

/// What a seat was told last, and when.
struct Told {
    tells: Tells,
    at: OffsetDateTime,
}

/// A computer's turn: [`Opponent::answer`] after `played`, and then [`Desk::has_thought`].
#[derive(Debug)]
pub struct Thought {
    pub opponent: Opponent,
    pub played: Vec<Move>,
    /// Of the game.
    pub serial: u64,
}

type Seat = (GameTableId, u8);

pub struct Desk {
    pub(super) games: [Option<Going>; MOST_GAMES + MOST_ENDS],
    /// Places that hold a game of a later program's, as it was read.
    pub(super) newer: BTreeMap<usize, Value>,
    tables: BTreeMap<GameTableId, Table>,
    told: BTreeMap<Seat, Told>,
    /// How often each seat asked in the second that began then.
    asked: BTreeMap<Seat, (OffsetDateTime, u8)>,
    words: Vec<Word>,
    /// Since when the bot isn't at its tables.
    pub(super) away: Option<OffsetDateTime>,
    serial: u64,
    /// Since when it's at its tables without games of which nobody knows whose they were:
    /// whoever comes now is asked before a game begins, for as long as an end waits to be seen.
    lost: Option<OffsetDateTime>,
    /// Who had a game that this bot doesn't know any more, or may have. They get another only
    /// when they ask for it, and only they have to.
    pub(super) unsure: Vec<(ChannelId, PlayerId)>,
    /// Who wants to be forgotten, until nothing that's kept has them any more.
    pub(super) forgets: Vec<PlayerId>,
    /// Who pressed *Play* and has no game yet, the last in the end: they aren't asked again
    /// after a stop.
    pub(super) ready: Vec<(ChannelId, PlayerId)>,
    /// When it was last back at its tables.
    back: OffsetDateTime,
    /// Something isn't kept yet that nobody should wait for: a game began, ended or is gone.
    pub(super) changed: bool,
    pub(super) people: People,
    engines: Engines,
    /// The computers of the games that go on, by their serial. `None`: it thinks.
    opponents: BTreeMap<u64, Option<Opponent>>,
    chance: fastrand::Rng,
}

impl Desk {
    /// One that isn't at its tables yet. `chance` decides who has White.
    pub fn new(now: OffsetDateTime, chance: fastrand::Rng) -> Desk {
        Desk {
            games: std::array::from_fn(|_| None),
            newer: BTreeMap::new(),
            tables: BTreeMap::new(),
            told: BTreeMap::new(),
            asked: BTreeMap::new(),
            words: Vec::new(),
            away: Some(now),
            serial: 0,
            lost: None,
            unsure: Vec::new(),
            forgets: Vec::new(),
            ready: Vec::new(),
            back: now,
            changed: false,
            people: People::default(),
            engines: Engines::new(None),
            opponents: BTreeMap::new(),
            chance,
        }
    }

    #[cfg(test)]
    pub fn chance_of(&mut self, seed: u64) {
        self.chance = fastrand::Rng::with_seed(seed);
    }

    /// Whom people can play when nobody's around. Before that: no computer.
    pub fn has_engines(&mut self, engines: Engines) {
        self.engines = engines;
    }

    /// Something happened. What the pages hear of it.
    pub fn handle(&mut self, event: Event, now: OffsetDateTime) -> Vec<Word> {
        match event {
            Event::There => self.there(now),
            Event::Away => self.gone_away(now),
            Event::Here {
                table,
                channel,
                people,
            } => self.here(table, channel, people, now),
            Event::Gone { table } => {
                if let Some(channel) = self.tables.get(&table).map(|t| t.channel) {
                    self.here(table, channel, Vec::new(), now);
                }
            }
            Event::Said { table, seat, m } => self.said((table, seat), &m, now),
            Event::Forgotten { player } => {
                for going in self.games.iter_mut().flatten() {
                    if let Some(side) = going.side_of(&player) {
                        // One that's over stays as it was.
                        let _ = going.game.leave(side, now);
                    }
                }
                self.ends(now);
                self.gets_up(&player);
                self.people.remove(&player);
                self.not_ready(|_, id| *id == player);
                self.unsure.retain(|(_, id)| *id != player);
                // A later program's game is over for them, and this one can't end it.
                self.newer.retain(|_, game| !names(game, &player));
                self.changed = true;
                self.not_named(&player);
                // It's said again with each new line.
                if !self.forgets.contains(&player) {
                    self.forgets.push(player);
                }
            }
            Event::Left {
                channel,
                player,
                own_choice,
            } => {
                self.not_ready(|at, id| (at, id) == (channel, &player));
                for going in self.games.iter_mut().flatten() {
                    if let Some(side) = going.side_in(channel, &player) {
                        // One that's over stays as it was.
                        let _ = match own_choice {
                            true => going.game.leave(side, now),
                            false => going.game.call_off(now),
                        };
                    }
                }
            }
        }
        self.tick(now)
    }

    /// Time went by. Call it at [`Desk::next`] at the latest.
    pub fn tick(&mut self, now: OffsetDateTime) -> Vec<Word> {
        self.computers(now);
        self.ends(now);
        self.look(now);
        self.begin(now);
        self.tell(now);
        std::mem::take(&mut self.words)
    }

    /// The computers of all games that go on are there, or their game is called off.
    fn computers(&mut self, now: OffsetDateTime) {
        let Desk {
            games,
            engines,
            opponents,
            ..
        } = self;
        let mut going_on = Vec::new();
        for going in games.iter_mut().flatten() {
            let Some((side, computer)) = going.computer() else {
                continue;
            };
            going.game.is_computers(side, now);
            if going.game.ended().is_some() {
                continue;
            }
            going_on.push(going.serial);
            if opponents.contains_key(&going.serial) {
                continue;
            }
            // After a stop.
            match engines.sit(computer) {
                Ok(opponent) => drop(opponents.insert(going.serial, Some(opponent))),
                Err(Nobody::AllBusy) => {}
                // One that ended meanwhile stays as it was.
                Err(Nobody::NotHere) => drop(going.game.call_off(now)),
            }
        }
        opponents.retain(|serial, _| going_on.contains(serial));
    }

    /// What the computers have to think about now. Each is told once.
    pub fn thoughts(&mut self) -> Vec<Thought> {
        if self.away.is_some() {
            return Vec::new();
        }
        let mut all = Vec::new();
        for going in self.games.iter().flatten() {
            let turn = going.computer().map(|(side, _)| side) == Some(going.game.turn());
            if turn
                && going.game.ended().is_none()
                && let Some(opponent) = self.opponents.get_mut(&going.serial).and_then(Option::take)
            {
                let played = going.game.played().iter().map(|p| p.mv).collect();
                all.push(Thought {
                    opponent,
                    played,
                    serial: going.serial,
                });
            }
        }
        all
    }

    /// What came of one of [`Desk::thoughts`]. Without a move the game is called off.
    pub fn has_thought(
        &mut self,
        thought: Thought,
        move_: Result<Move, Silent>,
        now: OffsetDateTime,
    ) -> Vec<Word> {
        let Thought {
            opponent,
            played,
            serial,
        } = thought;
        let mut games = self.games.iter_mut().flatten();
        if let Some(going) = games.find(|going| going.serial == serial)
            && let Some((side, _)) = going.computer()
        {
            // If it's over by now, or the bot isn't at its tables, nothing happens. Then it
            // thinks again once it's back.
            let _ = match move_ {
                Ok(mv) => {
                    let typed = mv.to_string();
                    let done = going.game.play(side, played.len(), &typed, now);
                    done.map(|_| ())
                }
                Err(Silent) => going.game.call_off(now),
            };
            if let Some(place) = self.opponents.get_mut(&serial) {
                *place = Some(opponent);
            }
        }
        self.tick(now)
    }

    fn ends(&mut self, now: OffsetDateTime) {
        for going in self.games.iter_mut().flatten() {
            going.game.tick(now);
            if going.game.ended().is_some() && going.ended.is_none() {
                going.ended = Some(Ended::new(now, false, &going.players));
                self.changed = true;
            }
        }
    }

    /// When something may happen by itself.
    pub fn next(&self, now: OffsetDateTime) -> Option<OffsetDateTime> {
        let games = self.games.iter().flatten();
        let next = |going: &Going| match going.ended {
            Some(ended) if !ended.kept => Some((ended.at + TELL_ANYWAY).max(now + BEAT)),
            Some(_) => None,
            None => going.game.next(now),
        };
        games.filter_map(next).min()
    }

    /// Whether settings have to be written. Away, another bot may keep them by now.
    pub(super) fn has_settings(&self) -> bool {
        self.away.is_none() && self.people.changed()
    }

    /// Whether a game goes on.
    pub fn plays(&self) -> bool {
        self.games.iter().flatten().any(|g| g.ended.is_none())
    }

    /// Some games that went on, or whose end was read, are gone.
    pub(super) fn lost_some(&mut self, now: OffsetDateTime) {
        self.lost = Some(now);
    }

    /// Whoever was forgotten is at no table under that number any more, or they'd be free for
    /// the next game: that they got up, or are a guest now, is told only later.
    fn gets_up(&mut self, player: &PlayerId) {
        for (at, table) in &mut self.tables {
            let sat = table.people.iter().filter(|p| p.player == *player);
            for seat in sat.map(|p| (*at, p.seat)) {
                self.told.remove(&seat);
                self.asked.remove(&seat);
            }
            table.people.retain(|p| p.player != *player);
        }
    }

    /// A game that's over stays for the other to look at, without them.
    fn not_named(&mut self, player: &PlayerId) {
        for table in self.tables.values_mut() {
            table.white = table.white.take().filter(|white| white != player);
        }
        for going in self.games.iter_mut().flatten() {
            let Some(ended) = &mut going.ended else {
                continue;
            };
            for (one, looks) in going.players.iter_mut().zip(&mut ended.looks) {
                if one.id == *player {
                    one.id = PlayerId(NOBODY.to_owned());
                    *looks = Looks::Seen;
                }
            }
        }
    }

    /// Whether a game has them.
    pub(super) fn has(&self, player: &PlayerId) -> bool {
        let games = self.games.iter().flatten();
        games
            .flat_map(|going| &going.players)
            .any(|one| one.id == *player)
    }

    /// Whom a bot that starts now has to ask, and whether that's everybody. The ends that are
    /// read at a place of [`MOST_ENDS`] aren't stored.
    pub(super) fn has_lost(&self) -> (Vec<(ChannelId, PlayerId)>, bool) {
        let mut whom = self.unsure.clone();
        for going in self.games[MOST_GAMES..].iter().flatten() {
            let looks = going.ended.map(|ended| ended.looks).into_iter().flatten();
            for (player, looks) in going.players.iter().zip(looks) {
                let one = (going.channel, player.id.clone());
                if looks != Looks::Seen && !whom.contains(&one) {
                    whom.push(one);
                }
            }
        }
        let too_many = whom.len() > MOST_READY;
        whom.truncate(MOST_READY);
        (whom, too_many || self.lost.is_some())
    }

    fn is_unsure(&self, channel: ChannelId, player: &PlayerId) -> bool {
        let mut all = self.unsure.iter();
        all.any(|(at, id)| (*at, id) == (channel, player))
    }

    /// They aren't waiting for a game any more.
    fn not_ready(&mut self, those: impl Fn(ChannelId, &PlayerId) -> bool) {
        let before = self.ready.len();
        self.ready.retain(|(channel, id)| !those(*channel, id));
        self.changed |= self.ready.len() != before;
    }

    fn is_ready(&self, channel: ChannelId, player: &PlayerId) -> bool {
        self.ready
            .iter()
            .any(|(at, id)| (*at, id) == (channel, player))
    }

    pub(super) fn next_serial(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }

    fn there(&mut self, now: OffsetDateTime) {
        let Some(since) = self.away.take() else {
            return;
        };
        // While it was away nobody could come.
        self.lost = self.lost.map(|lost| lost + (now - since));
        self.back = now;
        for going in self.games.iter_mut().flatten() {
            going.may_call_off |= now - since >= LONG_AWAY;
            going.game.go_on(now);
            if let Some(ended) = &mut going.ended {
                ended.since = now;
            }
        }
    }

    fn gone_away(&mut self, now: OffsetDateTime) {
        self.away.get_or_insert(now);
        for going in self.games.iter_mut().flatten() {
            going.game.stand_still(now);
            // They still read how it ended, and do so again once they're back.
            for looks in going.ended.iter_mut().flat_map(|ended| &mut ended.looks) {
                if let Looks::At(_) = looks {
                    *looks = Looks::NotYet;
                }
            }
        }
        // Who sits where comes anew.
        self.tables.clear();
        self.told.clear();
        self.asked.clear();
    }

    fn here(
        &mut self,
        table: GameTableId,
        channel: ChannelId,
        mut people: Vec<Someone>,
        now: OffsetDateTime,
    ) {
        if self.away.is_some() {
            return;
        }
        people.retain(|p| !self.forgets.contains(&p.player));
        // Another person at a seat has heard nothing yet.
        let sits = |seat: u8, before: &Table| {
            let was = before.people.iter().find(|p| p.seat == seat);
            was.is_some_and(|was| {
                people
                    .iter()
                    .any(|p| (p.seat, &p.player) == (seat, &was.player))
            })
        };
        let before = self.tables.get(&table);
        let stays = |(at, seat): &Seat| *at != table || before.is_some_and(|b| sits(*seat, b));
        self.told.retain(|seat, _| stays(seat));
        self.asked.retain(|seat, _| stays(seat));
        let before = self.tables.remove(&table);
        let (white, sat) = match before {
            Some(before) => (before.white, before.people),
            None => Default::default(),
        };
        if self.lost.is_some() {
            let new = people.iter().map(|p| &p.player);
            let new = new.filter(|player| !sat.iter().any(|p| p.player == **player));
            let new = new.filter(|id| {
                !self.knows(channel, id)
                    && !self.is_ready(channel, id)
                    && !self.is_unsure(channel, id)
            });
            let new: Vec<_> = new.map(|id| (channel, id.clone())).collect();
            self.unsure.extend(new);
        }
        // Whoever got up isn't waiting any more.
        let up = sat
            .iter()
            .filter(|p| !people.iter().any(|q| q.player == p.player));
        let up: Vec<PlayerId> = up.map(|p| p.player.clone()).collect();
        self.not_ready(|at, id| at == channel && up.contains(id));
        self.unsure
            .retain(|(at, id)| *at != channel || !up.contains(id));
        for id in &up {
            self.people.guest_left(id);
        }
        // A guest who comes back is another one. So nobody goes on with this game, and the computer
        // has somebody else to play.
        for going in self.games.iter_mut().flatten() {
            let guest = up.iter().filter(|id| id.is_guest());
            let mut guest = guest.filter_map(|id| going.side_in(channel, id));
            if going.computer().is_some()
                && let Some(side) = guest.next()
            {
                // One that's over stays as it was.
                let _ = going.game.leave(side, now);
            }
        }
        if !people.is_empty() {
            let new = Table {
                channel,
                people,
                white,
            };
            self.tables.insert(table, new);
        }
        let (tables, games) = (&self.tables, &mut self.games);
        for going in games.iter_mut().flatten() {
            if going.channel != channel || going.ended.is_some() {
                continue;
            }
            for side in Side::BOTH {
                let player = &mut going.players[side as usize];
                let there = tables.values().filter(|t| t.channel == channel);
                let mut there = there.flat_map(|t| &t.people);
                match there.find(|p| p.player == player.id) {
                    Some(someone) => {
                        // Another seat has another name.
                        *player = someone.into();
                        going.game.here(side, now);
                    }
                    None => going.game.gone(side, now),
                }
            }
        }
    }

    /// Whether `player` has a game in `channel`, or an end they haven't seen.
    fn knows(&self, channel: ChannelId, player: &PlayerId) -> bool {
        self.games.iter().flatten().any(|going| {
            let side = going.side_in(channel, player);
            side.is_some_and(|side| {
                going
                    .ended
                    .is_none_or(|ended| ended.looks[side as usize] != Looks::Seen)
            })
        })
    }

    fn someone(&self, (table, seat): Seat) -> Option<(&Table, &Someone)> {
        let table = self.tables.get(&table)?;
        let someone = table.people.iter().find(|p| p.seat == seat)?;
        Some((table, someone))
    }

    /// The game that whoever sits there plays, or whose end they still look at.
    fn game_of(&self, seat: Seat) -> Option<(usize, Side)> {
        let (table, someone) = self.someone(seat)?;
        let mut looks = None;
        for (place, going) in self.games.iter().enumerate() {
            let Some(going) = going else { continue };
            let Some(side) = going.side_in(table.channel, &someone.player) else {
                continue;
            };
            match going.ended {
                None => return Some((place, side)),
                Some(ended) if ended.looks[side as usize] == Looks::At(seat.0) => {
                    looks = Some((place, side));
                }
                Some(_) => {}
            }
        }
        looks
    }

    fn said(&mut self, seat: Seat, m: &str, now: OffsetDateTime) {
        // Nobody sits there: said before they got up.
        let Some((table, someone)) = self.someone(seat) else {
            return;
        };
        let player = someone.player.clone();
        let channel = table.channel;
        let (since, times) = self.asked.entry(seat).or_insert((now, 0));
        if (now - *since).unsigned_abs() >= Duration::from_secs(1) {
            (*since, *times) = (now, 0);
        }
        *times = times.saturating_add(1);
        if *times > ASKS_A_SECOND {
            return;
        }
        let Some(asks) = Asks::read(m) else {
            return;
        };
        match asks {
            // It's told everything as if it had just come.
            Asks::Hi => return drop(self.told.remove(&seat)),
            Asks::There => return self.word(seat, &Tells::There),
            Asks::Settings(chosen) => return self.people.choose(&player, &chosen, now),
            Asks::Computer(computer) => return self.sits_down(seat, computer, now),
            Asks::Again => {
                self.unsure.retain(|one| *one != (channel, player.clone()));
                let going = self
                    .game_of(seat)
                    .and_then(|(at, _)| self.games[at].as_ref());
                if going.is_none_or(|going| going.ended.is_some())
                    && !self.is_ready(channel, &player)
                {
                    if self.ready.len() >= MOST_READY {
                        self.ready.remove(0);
                    }
                    self.ready.push((channel, player));
                    self.changed = true;
                }
            }
            _ => {}
        }
        let Some((place, side)) = self.game_of(seat) else {
            return;
        };
        let Some(going) = &mut self.games[place] else {
            return;
        };
        if let Err(refused) = going.asks(side, asks, now) {
            self.word(seat, &Tells::No(No::from(refused)));
        }
    }

    /// A game against `computer` for whoever sits there, unless they have one. Until it's told how
    /// the last one ended they still do, or one seat's quick games would fill all places.
    fn sits_down(&mut self, seat: Seat, computer: Computer, now: OffsetDateTime) {
        let before = self.game_of(seat);
        let before = before.and_then(|(at, _)| self.games[at].as_ref());
        if before.is_some_and(|going| going.ended.is_none_or(|ended| !ended.is_told(now))) {
            return;
        }
        let opponent = match self.engines.sit(computer) {
            Ok(opponent) => opponent,
            Err(nobody) => return self.word(seat, &Tells::No(No::from(nobody))),
        };
        let Some((table, someone)) = self.someone(seat) else {
            return;
        };
        let player = Player::from(someone);
        let other = Player {
            id: PlayerId::of_computer(computer),
            name: computer.name().to_owned(),
        };
        let (channel, white) = (table.channel, table.white.clone());
        let Some(place) = self.free_place(now) else {
            return self.word(seat, &Tells::No(No::from(Nobody::AllBusy)));
        };
        // Its end may just have moved aside.
        if let Some((at, side)) = self.game_of(seat)
            && let Some(ended) = self.games[at].as_mut().and_then(|g| g.ended.as_mut())
        {
            ended.looks[side as usize] = Looks::Seen;
        }
        self.not_ready(|at, id| (at, id) == (channel, &player.id));
        self.unsure
            .retain(|one| *one != (channel, player.id.clone()));
        let serial = self.begins(place, channel, white.as_ref(), player, other, now);
        self.opponents.insert(serial, Some(opponent));
    }

    /// Whoever had White last has Black now. Else chance decides.
    fn begins(
        &mut self,
        place: usize,
        channel: ChannelId,
        white: Option<&PlayerId>,
        one: Player,
        other: Player,
        now: OffsetDateTime,
    ) -> u64 {
        let swap = match white {
            Some(before) if *before == one.id => true,
            Some(before) if *before == other.id => false,
            _ => self.chance.bool(),
        };
        let players = match swap {
            true => [other, one],
            false => [one, other],
        };
        let serial = self.next_serial();
        self.games[place] = Some(Going {
            game: Game::new(LIMIT, now),
            channel,
            players,
            older: 0,
            serial,
            may_call_off: false,
            ended: None,
        });
        self.changed = true;
        serial
    }

    /// Whoever is there as a game ends, or comes soon after, looks at it until they get up or
    /// say that they've seen it. Then the game is gone.
    fn look(&mut self, now: OffsetDateTime) {
        // Nobody can come.
        if self.away.is_some() {
            return;
        }
        self.lost = self.lost.filter(|since| now - *since < WAITS_TO_BE_SEEN);
        if now - self.back >= WAITS_TO_BE_SEEN {
            let sat: Vec<_> = self.tables.values().collect();
            let sits = |at: ChannelId, id: &PlayerId| {
                let mut here = sat.iter().filter(|t| t.channel == at);
                here.any(|t| t.people.iter().any(|p| p.player == *id))
            };
            let before = self.ready.len();
            self.ready.retain(|(at, id)| sits(*at, id));
            self.unsure.retain(|(at, id)| sits(*at, id));
            let anywhere = |id: &PlayerId| {
                let mut here = sat.iter().flat_map(|t| &t.people);
                here.any(|p| p.player == *id)
            };
            self.people.guests_are(anywhere);
            self.changed |= self.ready.len() != before;
        }
        for place in &mut self.games {
            let Some(going) = place else { continue };
            let Some(ended) = &mut going.ended else {
                continue;
            };
            let white = &going.players[0].id;
            for (player, looks) in going.players.iter().zip(&mut ended.looks) {
                let sits = |t: &Table| {
                    t.channel == going.channel && t.people.iter().any(|p| p.player == player.id)
                };
                match *looks {
                    Looks::NotYet => {
                        if let Some((at, table)) = self.tables.iter_mut().find(|(_, t)| sits(t)) {
                            // For the next game there: sides change, also after a restart.
                            table.white = Some(white.clone());
                            let ready = (going.channel, &player.id);
                            let ready = self.ready.iter().any(|(at, id)| (*at, id) == ready);
                            *looks = match ready {
                                true => Looks::Seen,
                                false => Looks::At(*at),
                            };
                        }
                    }
                    Looks::At(at) if !self.tables.get(&at).is_some_and(sits) => {
                        *looks = Looks::Seen;
                    }
                    Looks::At(_) | Looks::Seen => {}
                }
            }
            let waits = now - ended.since < WAITS_TO_BE_SEEN;
            let wanted = ended.looks.iter().any(|looks| match looks {
                Looks::NotYet => waits,
                Looks::At(_) => true,
                Looks::Seen => false,
            });
            if ended.kept && !wanted {
                *place = None;
                self.changed = true;
            }
        }
    }

    /// A game for the first two at each table who have none, unless one goes on there.
    fn begin(&mut self, now: OffsetDateTime) {
        let tables: Vec<GameTableId> = self.tables.keys().copied().collect();
        for at in tables {
            let Some((white, black)) = self.waiting(at) else {
                continue;
            };
            let Some(place) = self.free_place(now) else {
                continue;
            };
            let Some(table) = self.tables.get(&at) else {
                continue;
            };
            let (channel, had_white) = (table.channel, table.white.clone());
            let ids = [&white, &black].map(|player| player.id.clone());
            self.not_ready(|at, id| at == channel && ids.contains(id));
            self.begins(place, channel, had_white.as_ref(), white, black, now);
        }
    }

    /// The first two at `table` who have no game, if none goes on there.
    fn waiting(&self, table: GameTableId) -> Option<(Player, Player)> {
        if self.plays_at(table) {
            return None;
        }
        let mut free = self.free_at(table);
        Some((free.next()?.into(), free.next()?.into()))
    }

    fn plays_at(&self, table: GameTableId) -> bool {
        let people = self.tables.get(&table).map(|t| t.people.as_slice());
        let games = people.unwrap_or_default().iter();
        games
            .filter_map(|p| self.game_of((table, p.seat)))
            .any(|(place, _)| {
                self.games[place]
                    .as_ref()
                    .is_some_and(|g| g.ended.is_none())
            })
    }

    /// Who plays which computer at `table`, if no two play each other there.
    fn plays_a_computer_at(&self, table: GameTableId) -> Option<Against> {
        let people = self.tables.get(&table).map(|t| t.people.as_slice());
        let mut first = None;
        for someone in people.unwrap_or_default() {
            let going = self.game_of((table, someone.seat));
            let going = going.and_then(|(place, _)| self.games[place].as_ref());
            let Some(going) = going.filter(|g| g.ended.is_none()) else {
                continue;
            };
            let (_, computer) = going.computer()?;
            first.get_or_insert(Against {
                seat: someone.seat,
                name: computer.name(),
            });
        }
        first
    }

    fn is_asked(&self, table: GameTableId, someone: &Someone) -> bool {
        let table = self.tables.get(&table);
        table.is_some_and(|t| self.is_unsure(t.channel, &someone.player))
    }

    fn free_at(&self, table: GameTableId) -> impl Iterator<Item = &Someone> {
        let people = self.tables.get(&table).map(|t| t.people.as_slice());
        let people = people.unwrap_or_default().iter();
        people.filter(move |p| !self.is_asked(table, p) && self.game_of((table, p.seat)).is_none())
    }

    /// One nobody uses. If there's none, the game that ended first moves to a place that isn't
    /// stored: whoever reads how it ended goes on reading, and isn't free for another.
    fn free_place(&mut self, now: OffsetDateTime) -> Option<usize> {
        let places = (0..MOST_GAMES).filter(|place| !self.newer.contains_key(place));
        if let Some(free) = places.clone().find(|place| self.games[*place].is_none()) {
            return Some(free);
        }
        let over = |place: &usize| {
            let ended = self.games[*place].as_ref()?.ended?;
            ended.kept.then_some((ended.at, *place))
        };
        let (_, from) = places.filter_map(|place| over(&place)).min()?;
        let aside = (MOST_GAMES..self.games.len()).find(|place| self.games[*place].is_none());
        let aside = aside.or_else(|| self.free_aside(now))?;
        self.games.swap(from, aside);
        Some(from)
    }

    /// The place of the end that was read the longest, if that's long enough. Whoever still
    /// sits there is asked before they play again.
    fn free_aside(&mut self, now: OffsetDateTime) -> Option<usize> {
        let at = |place: usize| self.games[place].as_ref()?.ended.map(|ended| ended.at);
        let aside = (MOST_GAMES..self.games.len()).filter_map(|place| Some((at(place)?, place)));
        let (_, place) = aside.min().filter(|(at, _)| now - *at >= READ_FOR)?;
        let going = self.games[place].take()?;
        let looks = going.ended.map(|ended| ended.looks).into_iter().flatten();
        for (player, looks) in going.players.into_iter().zip(looks) {
            if let Looks::At(_) = looks {
                self.unsure.push((going.channel, player.id));
            }
        }
        Some(place)
    }

    fn word(&mut self, (table, seat): Seat, tells: &Tells) {
        let m = tells.to_json();
        self.words.push(Word { table, seat, m });
    }

    /// Each seat hears how things are, if that isn't what it has.
    fn tell(&mut self, now: OffsetDateTime) {
        let seats = self.tables.iter();
        let seats: Vec<Seat> = seats
            .flat_map(|(table, t)| t.people.iter().map(|p| (*table, p.seat)))
            .collect();
        for seat in seats {
            let mut tells = self.how_it_is(seat, now);
            if self
                .told
                .get(&seat)
                .is_some_and(|told| told.holds(&tells, now))
            {
                continue;
            }
            let told = Told {
                tells: tells.clone(),
                at: now,
            };
            let before = self.told.insert(seat, told).map(|told| told.tells);
            // First of all, so that its board looks right from the start.
            if before.is_none()
                && let Some((_, someone)) = self.someone(seat)
            {
                let player = someone.player.clone();
                let settings = self.people.of(&player, now);
                self.word(seat, &Tells::Settings(settings));
                if self.engines.are_here() {
                    let five = Computer::ALL.map(OneOfThem::from).to_vec();
                    self.word(seat, &Tells::Computers(five));
                }
            }
            // All moves only for a page that doesn't have them from this game.
            if let Tells::Game(view) = &mut tells
                && !matches!(before, Some(Tells::Game(before)) if before.ply + 1 >= view.ply
                    && before.ply <= view.ply && before.names == view.names)
                && let Some((place, _)) = self.game_of(seat)
                && let Some(going) = &self.games[place]
            {
                let played = going.game.played().iter();
                view.moves = Some(played.map(|p| p.said.clone()).collect());
            }
            self.word(seat, &tells);
        }
    }

    fn how_it_is(&self, seat: Seat, now: OffsetDateTime) -> Tells {
        if let Some((place, side)) = self.game_of(seat)
            && let Some(going) = &self.games[place]
        {
            let next = going.ended.and_then(|_| self.free_at(seat.0).next());
            let mut view = going.view(side, next.map(|someone| short(&someone.name)), now);
            view.next_seat = next.map(|someone| someone.seat);
            let people = self.tables.get(&seat.0).map(|t| t.people.as_slice());
            let people = people.unwrap_or_default();
            view.seats = Side::BOTH.map(|side| {
                let player = &going.players[side as usize].id;
                let sits = people.iter().find(|p| p.player == *player);
                sits.map(|p| p.seat)
            });
            return Tells::Game(Box::new(view));
        }
        match () {
            () if self
                .someone(seat)
                .is_some_and(|(_, p)| self.is_asked(seat.0, p)) =>
            {
                Tells::Over
            }
            () if self.plays_at(seat.0) => match self.plays_a_computer_at(seat.0) {
                Some(against) => Tells::Against(against),
                None => Tells::Full,
            },
            () if self.free_at(seat.0).count() >= 2 => Tells::Busy,
            () => Tells::Waiting,
        }
    }
}

impl Told {
    /// Whether a page that was told this knows `tells`, counting its clocks by itself.
    fn holds(&self, tells: &Tells, now: OffsetDateTime) -> bool {
        let (Tells::Game(told), Tells::Game(view)) = (&self.tells, tells) else {
            return self.tells == *tells;
        };
        let same = View {
            times: told.times,
            ..(**view).clone()
        };
        if same != **told || told.times.runs != view.times.runs {
            return false;
        }
        let gone = match told.times.runs {
            true => u64::try_from((now - self.at).whole_milliseconds()).unwrap_or(0),
            false => 0,
        };
        let close = |then: u64, is: u64| {
            Duration::from_millis(then.saturating_sub(gone).abs_diff(is)) < MAY_BE_OFF
        };
        let (then, is) = (told.times, view.times);
        let mover = told.turn as usize;
        match (then.first, is.first) {
            (Some(then), Some(is)) => close(then, is),
            _ => {
                then.left[1 - mover] == is.left[1 - mover]
                    && close(then.left[mover], is.left[mover])
            }
        }
    }
}

impl From<&Someone> for Player {
    fn from(someone: &Someone) -> Player {
        Player {
            id: someone.player.clone(),
            name: short(&someone.name),
        }
    }
}

fn short(name: &str) -> String {
    let signs = name.chars().filter(|c| !c.is_control());
    signs.take(LONGEST_NAME).collect()
}

impl Going {
    fn side_of(&self, player: &PlayerId) -> Option<Side> {
        let side = |side: &Side| self.players[*side as usize].id == *player;
        Side::BOTH.into_iter().find(side)
    }

    fn side_in(&self, channel: ChannelId, player: &PlayerId) -> Option<Side> {
        self.side_of(player).filter(|_| self.channel == channel)
    }

    /// Which side is a computer, and which one.
    fn computer(&self) -> Option<(Side, Computer)> {
        let of = |side: Side| Some((side, self.players[side as usize].id.computer()?));
        Side::BOTH.into_iter().find_map(of)
    }

    /// `side`'s page asks for something. The game decides.
    fn asks(&mut self, side: Side, asks: Asks, now: OffsetDateTime) -> Result<(), Refused> {
        let computer = self.computer().is_some();
        let game = &mut self.game;
        match asks {
            Asks::Hi | Asks::There | Asks::Settings(_) | Asks::Computer(_) => Ok(()),
            Asks::Move { typed, ply } => {
                game.play(side, ply, &typed, now)?;
                self.may_call_off = false;
                Ok(())
            }
            // It never agrees.
            Asks::Offer if computer => Err(Refused::TooSoon),
            Asks::Offer => game.offer(side, now),
            Asks::Accept => game.accept(side, now),
            Asks::Refuse => game.refuse(side, now),
            Asks::GiveUp => game.give_up(side, now),
            Asks::Claim => game.claim(side, now),
            Asks::CallOff if self.may_call_off => game.call_off(now),
            Asks::CallOff => Err(Refused::TooSoon),
            Asks::Again => {
                if let Some(ended) = &mut self.ended {
                    ended.looks[side as usize] = Looks::Seen;
                }
                Ok(())
            }
        }
    }

    fn view(&self, you: Side, next: Option<String>, now: OffsetDateTime) -> View {
        let game = &self.game;
        let last = game.played().last();
        let took = |side: Side| {
            let theirs = game.played().iter().skip(side as usize).step_by(2);
            theirs.filter_map(|p| p.took).map(letter).collect()
        };
        let millis = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
        let end = self.ended.filter(|ended| ended.is_told(now));
        let over = game.ended().is_some();
        let mine = !over && game.turn() == you;
        let computer = self.computer().map(|(_, computer)| computer);
        // It's never waited for.
        let thinks = computer.is_some() && !mine;
        View {
            you,
            names: Side::BOTH.map(|side| self.players[side as usize].name.clone()),
            computer: computer.map(Computer::key),
            seats: [None; 2],
            minutes: game.limit().minutes(),
            ply: game.ply(),
            moves: None,
            said: last.map(|p| p.said.clone()),
            last: last.map(|p| p.mv.to_string()),
            board: game.position().pieces(),
            turn: game.turn(),
            check: game.position().in_check(),
            took: Side::BOTH.map(took),
            times: Times {
                left: Side::BOTH.map(|side| millis(game.left(side))),
                first: game.first_move().map(millis),
                runs: game.runs(),
            },
            waits: !over && !game.runs() && !thinks,
            offer: game.offered(),
            may_offer: game.may_offer(you) && computer.is_none(),
            gone: !over && game.is_gone(you.other()),
            awaited: !over && game.is_awaited(you.other()) && computer.is_none(),
            claim: game.may_claim(you).then(|| match game.could_win(you) {
                true => Gives::Win,
                false => Gives::Draw,
            }),
            may_call_off: !over && self.may_call_off,
            may: match mine {
                true => game.moves().iter().map(ToString::to_string).collect(),
                false => Vec::new(),
            },
            over,
            end: end.and_then(|_| game.ended()).map(Into::into),
            next,
            next_seat: None,
        }
    }
}

fn letter(piece: Piece) -> char {
    match piece {
        Piece::Pawn => 'p',
        Piece::Knight => 'n',
        Piece::Bishop => 'b',
        Piece::Rook => 'r',
        Piece::Queen => 'q',
        Piece::King => 'k',
    }
}
