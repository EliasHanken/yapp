//! The games' own programs at their tables (`games.program.v1`,
//! docs/plans/2026-12-25-networked-games.md). One program serves every table of its game in one
//! community. Which tables it may serve is asked in [`crate::games::programs`], and talking to
//! its connection is in [`crate::games::program_line`].
//!
//! At a table it's one more who hears and is heard: what it says, and what's said to it, counts
//! in what the table and all tables may send, and waits for its turn like anybody's. Beside that
//! it has limits of its own.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::time::{Instant, sleep};
use tokio_util::sync::CancellationToken;
use yapp_domain::{
    AppId, ChannelId, GameId, GamePlayerId, InstallationId, ProgramTableId, UserId, WorkspaceId,
};
use yapp_protocol::game_program::{ProgramHears, ProgramPersonDto, ProgramSays, ProgramTo};
use yapp_protocol::game_tables::MOST_AT_A_TABLE;
use yapp_web_game::link::talk::{Allowance, Heard, LONGEST_HEARD_LINE, Message, To, Who};
use yapp_web_game::waits::{TooMuch, Waits};

use super::{Company, Done, MOST_WAITS, Speaker, Table, Tables, There, Voice, Waiting, lock};
use crate::places::{Place, Places};

/// What a program sends in a second to all it serves, in bytes: the longest message to a full
/// table. As many bytes again for what's read and reaches nobody.
pub const PROGRAM_SENDS: usize = MOST_AT_A_TABLE * LONGEST_HEARD_LINE;
/// How many messages it says in a second, however short: thirty for each table there can be.
pub const PROGRAM_SAYS: f64 = 600.0;
/// What it sends to one seat in a second, and at once.
pub const TO_ONE_SEAT: usize = 256 * 1024;
const AT_ONCE_TO_ONE_SEAT: Duration = Duration::from_secs(1);
/// What may wait for a person as the program says something to them, that included, in bytes. It
/// waits until there's room: whatever it says, it never throws anybody out by it. The other half
/// of what may wait for them ([`MOST_WAITS`]) is for what the others say.
const LEAVES_WAITING: usize = MOST_WAITS / 2;
/// For how long it waits for one person whose line doesn't keep up. Then their connection is
/// over: a program has one line for all its tables, and somebody could hold them all up.
const WAITS_FOR_ONE: Duration = Duration::from_secs(10);
/// How many connections programs may have, one of a kind.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub in_all: usize,
    /// For all communities of one owner: nobody shuts out the others' games.
    pub of_an_owner: usize,
}

/// Other people's programs. Each connection is looked at again and again.
pub const OTHERS: Limits = Limits {
    in_all: 50,
    of_an_owner: 10,
};
/// YAPP's own, which the server runs itself: one for each community that added such a bot.
pub const OURS: Limits = Limits {
    in_all: 200,
    of_an_owner: 20,
};
/// Of one app in one community: one is being replaced while the next comes.
pub const MOST_OF_ONE: usize = 3;
/// How often it's looked at again whether a program may be where it is, for what nobody told us
/// of, such as whoever runs the server at the command line.
const LOOKS_EVERY: Duration = Duration::from_secs(1);
/// While there's no table for it to be at: from so long to half as long again, each in a rhythm of
/// its own, so that all a server's bots don't ask the database in the same moment.
const LOOKS_IDLE: Duration = Duration::from_secs(10);
/// What may wait for a program whose line is slow, in bytes.
pub const PROGRAM_WAITS: usize = 1024 * 1024;
/// What it said that may wait for its turn, at all its tables together, in bytes. After that
/// nothing more is read from it.
const MAY_WAIT_FOR_ITS_TURN: usize = 256 * 1024;

/// An app in a community: its program serves all the tables of its games there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Served {
    pub app: AppId,
    pub workspace: WorkspaceId,
}

/// Whose places a program's connection takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Whose {
    /// It's one of YAPP's own bots, which the server runs itself.
    pub official: bool,
    /// Who owns the community it's for.
    pub owner: UserId,
}

/// Why a program's connection is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramOver {
    /// It may not serve any table any more: the token, the right, the app or its place there.
    Revoked,
    /// A later connection of the same app is there.
    Replaced,
    /// Too much waited for it.
    TooSlow,
    /// Whether it still may couldn't be read.
    TryAgain,
}

/// The places there are for programs' connections.
#[derive(Debug)]
pub(super) struct ForPrograms {
    others: OfAKind,
    ours: OfAKind,
    of_one: Arc<Places<Served>>,
}

impl Default for ForPrograms {
    fn default() -> ForPrograms {
        ForPrograms {
            others: OfAKind::with(OTHERS),
            ours: OfAKind::with(OURS),
            of_one: Places::new(MOST_OF_ONE),
        }
    }
}

#[derive(Debug)]
struct OfAKind {
    in_all: Arc<Semaphore>,
    of_an_owner: Arc<Places<UserId>>,
}

impl OfAKind {
    fn with(limits: Limits) -> OfAKind {
        OfAKind {
            in_all: Arc::new(Semaphore::new(limits.in_all)),
            of_an_owner: Places::new(limits.of_an_owner),
        }
    }
}

/// A place for one connection, for as long as this is held.
#[derive(Debug)]
pub struct ProgramPlace {
    _in_all: OwnedSemaphorePermit,
    _of_an_owner: Place<UserId>,
    _of_one: Place<Served>,
}

/// A game's program, while it's connected.
pub struct Program {
    pub served: Served,
    pub installation: InstallationId,
    /// Goes up with every one that comes: of two, the later one stays.
    came: u64,
    /// The app's bot, whose eyes the program has.
    pub bot: UserId,
    /// Looked up again and again, never shown.
    token: String,
    tables: Arc<Tables>,
    /// The tables it's at.
    at: Mutex<HashMap<ProgramTableId, Arc<Table>>>,
    waits: Mutex<Waits<()>>,
    /// What was said before it had heard who is at every table, and its bytes. `None`: it has.
    at_first: Mutex<Option<(Vec<Arc<str>>, usize)>>,
    something: Notify,
    /// Whether it may be where it is has to be looked at again.
    look: Notify,
    /// Held while that's read and done: an older answer never comes after a newer one.
    pub looking: tokio::sync::Mutex<()>,
    sends: Mutex<Allowance>,
    room: Arc<Semaphore>,
    /// The players it was told to forget, and hasn't said it did.
    forgets: Mutex<HashSet<GamePlayerId>>,
    /// Somebody it's to forget is still at a table: it's told once they're gone.
    forgets_later: AtomicBool,
    over: CancellationToken,
    why: OnceLock<ProgramOver>,
}

impl fmt::Debug for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Program({:?})", self.served)
    }
}

/// A program at a table.
#[derive(Debug)]
pub(super) struct AtThisTable {
    pub(super) program: Arc<Program>,
    pub(super) voice: Voice,
}

/// A program's connection. Dropped, it's at no table any more.
#[derive(Debug)]
pub struct ProgramHere(Arc<Program>);

impl std::ops::Deref for ProgramHere {
    type Target = Arc<Program>;

    fn deref(&self) -> &Arc<Program> {
        &self.0
    }
}

impl ProgramHere {
    /// It may be here, as was read since it came: the one before it goes. It's at no table until
    /// it's said which it may serve ([`Program::serves`]).
    ///
    /// If a later one is there already, that one stays and this one goes: what was read for this
    /// one may be old, such as that its token counts.
    pub fn takes_its_place(&self) {
        let before = {
            let mut held = lock(&self.0.tables.held);
            let there = held.programs.get(&self.0.served);
            if there.is_some_and(|there| there.came > self.0.came) {
                drop(held);
                return self.0.goes(ProgramOver::Replaced);
            }
            held.programs.insert(self.0.served, self.0.clone())
        };
        if let Some(before) = before {
            before.goes(ProgramOver::Replaced);
        }
    }
}

impl Drop for ProgramHere {
    fn drop(&mut self) {
        self.0.goes(ProgramOver::Replaced);
        let mut held = lock(&self.0.tables.held);
        let mine = held.programs.get(&self.0.served);
        if mine.is_some_and(|program| Arc::ptr_eq(program, &self.0)) {
            held.programs.remove(&self.0.served);
        }
    }
}

/// How much a program may send to one seat.
pub(super) fn to_one_seat() -> Allowance {
    Allowance::of(AT_ONCE_TO_ONE_SEAT, (1e9, TO_ONE_SEAT as f64))
}

impl Tables {
    /// A place for one more connection of `served`'s program, if there's any.
    pub fn place_for(&self, served: Served, whose: Whose) -> Option<ProgramPlace> {
        let of_one = self.for_programs.of_one.take(served)?;
        let kind = match whose.official {
            true => &self.for_programs.ours,
            false => &self.for_programs.others,
        };
        let of_an_owner = kind.of_an_owner.take(whose.owner)?;
        Some(ProgramPlace {
            _in_all: kind.in_all.clone().try_acquire_owned().ok()?,
            _of_an_owner: of_an_owner,
            _of_one: of_one,
        })
    }

    /// A program connected with `token`. It's nowhere yet, and the one that was there before
    /// stays, until it takes its place ([`ProgramHere::takes_its_place`]).
    pub fn program(
        self: &Arc<Tables>,
        served: Served,
        installation: InstallationId,
        bot: UserId,
        token: String,
    ) -> ProgramHere {
        let came = {
            let mut held = lock(&self.held);
            held.next += 1;
            held.next
        };
        ProgramHere(Arc::new(Program {
            served,
            installation,
            came,
            bot,
            token,
            tables: self.clone(),
            at: Mutex::default(),
            waits: Mutex::new(Waits::new(PROGRAM_WAITS)),
            at_first: Mutex::new(Some(Default::default())),
            something: Notify::new(),
            look: Notify::new(),
            looking: tokio::sync::Mutex::default(),
            sends: Mutex::new(Allowance::of(
                Duration::from_secs(1),
                (PROGRAM_SAYS, PROGRAM_SENDS as f64),
            )),
            room: Arc::new(Semaphore::new(MAY_WAIT_FOR_ITS_TURN)),
            forgets: Mutex::default(),
            forgets_later: AtomicBool::new(false),
            over: CancellationToken::new(),
            why: OnceLock::new(),
        }))
    }

    /// The programs that are connected.
    pub fn programs(&self) -> Vec<Arc<Program>> {
        lock(&self.held).programs.values().cloned().collect()
    }
}

impl Program {
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Whether it still is to hear, and to be heard.
    pub(super) fn is_here(&self) -> bool {
        !self.over.is_cancelled()
    }

    /// It's over, for the first reason that was given: from now on it hears nothing, and nobody
    /// hears it.
    pub fn end(&self, why: ProgramOver) {
        let _ = self.why.set(why);
        self.over.cancel();
    }

    /// [`Self::end`], and those at its tables are told now.
    pub fn goes(self: &Arc<Self>, why: ProgramOver) {
        self.end(why);
        self.serves(&HashSet::new());
    }

    /// Returns once it's over.
    pub async fn over(&self) -> ProgramOver {
        self.over.cancelled().await;
        self.why.get().copied().unwrap_or(ProgramOver::Revoked)
    }

    /// Returns when it has to be looked at again what it may do.
    pub async fn looks(&self) {
        self.look.notified().await;
    }

    /// How long until it's looked at again without that.
    pub fn looks_again_in(&self) -> Duration {
        if !self.could_serve().is_empty() {
            return LOOKS_EVERY;
        }
        let half = LOOKS_IDLE.as_millis() as u64 / 2;
        LOOKS_IDLE + Duration::from_millis(self.came.wrapping_mul(997) % half)
    }

    pub fn look_soon(&self) {
        self.look.notify_one();
    }

    /// The tables of its games in its community, those it isn't at too: where, and which game.
    pub fn could_serve(&self) -> Vec<(ProgramTableId, ChannelId, GameId)> {
        let held = lock(&self.tables.held);
        let all = held.tables.values().map(|table| lock(&table.state));
        let its = all.filter(|there| there.of.served_by() == Some(self.served));
        its.map(|there| (there.id, there.of.channel, there.of.game))
            .collect()
    }

    /// It's at `these` of its tables from now on, and at no other.
    pub fn serves(self: &Arc<Self>, these: &HashSet<ProgramTableId>) {
        let held = &mut *lock(&self.tables.held);
        for table in held.tables.values() {
            let there = &mut *lock(&table.state);
            let is_there = there.is_served_by(self);
            let may = these.contains(&there.id) && there.of.served_by() == Some(self.served);
            let was = there.company();
            match (is_there, may && self.is_here()) {
                // As many play alone with a program as may: it's looked at again soon.
                (false, true)
                    if was == Company::None
                        && !held
                            .traffic
                            .has_room(was, Company::Program, self.tables.most) =>
                {
                    continue;
                }
                (false, true) => {
                    there.program = Some(AtThisTable {
                        program: self.clone(),
                        voice: Voice::default(),
                    });
                    lock(&self.at).insert(there.id, table.clone());
                    there.tell_who_is_here();
                }
                (true, false) => {
                    there.program = None;
                    lock(&self.at).remove(&there.id);
                    self.hears(&ProgramHears::Gone { table: there.id });
                    for person in &mut there.people {
                        person.waits.forget(&Who::Program);
                        person.holds_up = None;
                    }
                    there.tell_people();
                }
                (true, true) | (false, false) => continue,
            }
            held.traffic.changes(was, there.company());
        }
    }

    /// Whoever it has waited for too long at `now` is out: they can come in afresh.
    pub fn waits_no_longer(&self, now: Instant) {
        let at: Vec<_> = lock(&self.at).values().cloned().collect();
        for table in at {
            for person in &lock(&table.state).people {
                let since = person.holds_up;
                if since.is_some_and(|since| now.duration_since(since) >= WAITS_FOR_ONE) {
                    person.line.too_slow.cancel();
                }
            }
        }
    }

    /// Tell it that it has heard of every table now, and then what was said meanwhile.
    pub fn tell_all_tables(&self) {
        // Nobody comes or goes meanwhile.
        let _held = lock(&self.tables.held);
        let mut all: Vec<_> = lock(&self.at).keys().copied().collect();
        all.sort();
        let mut at_first = lock(&self.at_first);
        self.hears(&ProgramHears::Tables(all));
        for line in at_first.take().unwrap_or_default().0 {
            self.hears_line(line);
        }
    }

    /// Tell it to forget `players`, those it wasn't told of yet. No others are waited for.
    ///
    /// Whoever is still on their way out of a table comes later: it hears first that they left.
    pub fn is_to_forget(&self, players: Vec<GamePlayerId>) {
        // Nobody comes or goes meanwhile.
        let _held = lock(&self.tables.held);
        let still_there = self.players();
        let later = players.iter().any(|player| still_there.contains(player));
        self.forgets_later.store(later, Ordering::Relaxed);
        lock(&self.forgets).retain(|player| players.contains(player));
        for player in players {
            if !still_there.contains(&player) && lock(&self.forgets).insert(player) {
                self.hears_later(line(&ProgramHears::Forget { player }));
            }
        }
    }

    /// The players at its tables, as it last heard.
    fn players(&self) -> HashSet<GamePlayerId> {
        let at: Vec<_> = lock(&self.at).values().cloned().collect();
        let mut players = HashSet::new();
        for table in at {
            players.extend(lock(&table.state).people.iter().filter_map(|p| p.player));
        }
        players
    }

    /// Somebody left one of its tables.
    pub(super) fn somebody_left(&self) {
        if self.forgets_later.load(Ordering::Relaxed) {
            self.look_soon();
        }
    }

    /// Whether it was told to forget `player`, and hasn't yet.
    pub fn was_to_forget(&self, player: GamePlayerId) -> bool {
        lock(&self.forgets).contains(&player)
    }

    /// It forgot `player`. There may be more of them.
    pub fn forgot(&self, player: GamePlayerId) {
        let mut forgets = lock(&self.forgets);
        forgets.remove(&player);
        if forgets.is_empty() {
            self.look_soon();
        }
    }

    fn hears(&self, word: &ProgramHears<Message>) {
        self.hears_line(line(word));
    }

    /// It hears `line` once it has heard who is at every table.
    pub(super) fn hears_later(&self, line: Arc<str>) {
        let mut at_first = lock(&self.at_first);
        let Some((later, bytes)) = &mut *at_first else {
            return self.hears_line(line);
        };
        *bytes += line.len();
        later.push(line);
        if *bytes >= PROGRAM_WAITS {
            self.end(ProgramOver::TooSlow);
        }
    }

    /// Too much that waits ends its connection, at every table: it's one line.
    fn hears_line(&self, line: Arc<str>) {
        let kept: Result<(), TooMuch> = lock(&self.waits).say(line);
        if kept.is_err() {
            self.end(ProgramOver::TooSlow);
        }
        self.something.notify_one();
    }

    /// Something waits for it, or did a moment ago.
    pub async fn something(&self) {
        self.something.notified().await;
    }

    /// The next of what waits for it, `most` bytes or a single line that is longer.
    pub fn take(&self, most: usize) -> Vec<Arc<str>> {
        match self.is_here() {
            true => lock(&self.waits).take(most),
            false => Vec::new(),
        }
    }

    /// Pass on what it says, once it may. What's for a table or a seat that isn't there is gone,
    /// and counts as if one had heard it. Returns before a `say` had its turn, unless too many
    /// wait already: a table that's busy holds up no other.
    pub async fn pass(&self, said: ProgramSays<Message>) {
        let from = Who::Program;
        let (table, to, is_now, heard) = match said {
            ProgramSays::Say { table, to, m } => {
                let to = match to {
                    ProgramTo::All => To::All,
                    ProgramTo::Seat(seat) => To::Seat(seat),
                };
                (table, to, false, Heard::Say { from, m })
            }
            ProgramSays::Now { table, m } => (table, To::All, true, Heard::Now { from, m }),
            ProgramSays::Forgot { .. } => return,
        };
        let line: Arc<str> = heard.to_line().into();
        while let Some(wait) = self.wait_for(table, to, line.len(), Instant::now()) {
            sleep(wait).await;
        }
        let Some(there) = self.table(table) else {
            return;
        };
        let done = match is_now {
            // Of these only the newest waits at each table.
            true => Done::Nobody,
            false => {
                let bytes = u32::try_from(line.len()).unwrap_or(u32::MAX);
                // Never closed, and never for more than there is.
                match self.room.clone().acquire_many_owned(bytes).await {
                    Ok(room) => Done::Room { _room: room },
                    Err(_) => return,
                }
            }
        };
        let said = Waiting {
            came: 0,
            to,
            is_now,
            line,
            _done: done,
        };
        let until = (self.tables).put(&there, said, Instant::now(), |there| {
            let at = there.program.as_mut();
            let mine = at.filter(|at| std::ptr::eq(&*at.program, self));
            mine.map(|at| &mut at.voice)
        });
        if let Some(until) = until {
            self.tables.look_at(until);
        }
    }

    fn table(&self, table: ProgramTableId) -> Option<Arc<Table>> {
        lock(&self.at).get(&table).cloned()
    }

    /// How long until it may send a line of `bytes` to those it's for. `None`: it just did.
    fn wait_for(
        &self,
        table: ProgramTableId,
        to: To,
        bytes: usize,
        now: Instant,
    ) -> Option<Duration> {
        let table = self.table(table);
        let mut there = table.as_ref().map(|table| lock(&table.state));
        let who: Vec<usize> = there.as_ref().map_or(Vec::new(), |there| {
            there
                .who_hears(&there.here(), Speaker::Program, to)
                .collect()
        });
        let mut seats: Vec<&mut Allowance> = Vec::new();
        if let Some(there) = &mut there {
            let people = there.people.iter_mut().enumerate();
            let hear = people.filter(|(i, _)| who.contains(i));
            seats.extend(hear.map(|(_, person)| &mut person.from_program));
        }
        let mut sends = lock(&self.sends);
        let now = now.into_std();
        // Nothing is taken unless all of it may go.
        let for_seats = seats.iter_mut().filter_map(|seat| seat.until(bytes, now));
        let wait = for_seats.max();
        let wait = wait.max(sends.until(bytes * who.len().max(1), now));
        if wait.is_none() {
            seats.iter_mut().for_each(|seat| {
                seat.take(bytes, now);
            });
            sends.take(bytes * who.len().max(1), now);
        }
        wait
    }
}

impl There {
    /// Whether everybody of those `here` who hears what the program says `to` somebody has room
    /// for `bytes` more. If not, it waits for them from now on.
    pub(super) fn have_room(&mut self, here: &[usize], to: To, bytes: usize) -> bool {
        let who: Vec<_> = self.who_hears(here, Speaker::Program, to).collect();
        let mut all = true;
        for i in who {
            let person = &mut self.people[i];
            if !person.waits.has_room(bytes, LEAVES_WAITING) {
                person.holds_up.get_or_insert_with(Instant::now);
                all = false;
            }
        }
        all
    }

    pub(super) fn is_served_by(&self, program: &Arc<Program>) -> bool {
        let at = self.program.as_ref();
        at.is_some_and(|at| Arc::ptr_eq(&at.program, program))
    }

    /// Tell the program, if there's one, who is here. Nobody any more: the table is gone.
    pub(super) fn tell_program(&self) {
        let Some(AtThisTable { program, .. }) = &self.program else {
            return;
        };
        let table = self.id;
        if self.people.is_empty() {
            return program.hears(&ProgramHears::Gone { table });
        }
        // Somebody whose seat ended a moment ago may just have taken their number back.
        let here = self.people.iter().filter(|p| p.is_here());
        let people = here.map(|p| ProgramPersonDto {
            seat: p.seat.number,
            player: p.player,
        });
        program.hears(&ProgramHears::Here {
            table,
            game: self.of.name.clone(),
            people: people.collect(),
        });
    }

    /// Everybody left: its program isn't at this table any more.
    pub(super) fn closes(&mut self) {
        self.tell_program();
        if let Some(at) = self.program.take() {
            lock(&at.program.at).remove(&self.id);
        }
    }
}

/// A word to the program, on one line.
pub(super) fn line(word: &ProgramHears<Message>) -> Arc<str> {
    serde_json::to_string(word).unwrap_or_default().into()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use futures_util::FutureExt as _;
    use yapp_domain::{GameLabel, GameTableId};
    use yapp_web_game::link::talk::{LONGEST_HEARD, LONGEST_SAY, Said};

    use super::super::tests::{Player, comes_to, who};
    use super::super::{ALL_SEND, MOST_TABLES, TABLE_SENDS, TableOf, TooManyGames};
    use super::*;

    fn message(size: usize) -> Message {
        Message::new(&format!("\"{}\"", "x".repeat(size - 2))).unwrap()
    }

    fn one_of(tables: &Arc<Tables>, served: Served) -> ProgramHere {
        tables.program(served, InstallationId::new(), UserId::new(), "token".into())
    }

    /// A game with a program, and that.
    struct Night {
        tables: Arc<Tables>,
        of: TableOf,
        program: ProgramHere,
    }

    impl Night {
        fn new(tables: Arc<Tables>) -> Night {
            let served = Served {
                app: AppId::new(),
                workspace: WorkspaceId::new(),
            };
            let of = TableOf {
                channel: ChannelId::new(),
                game: GameId::new(),
                name: GameLabel::parse("Blocks").unwrap(),
                app: Some(served.app),
                workspace: Some(served.workspace),
            };
            let program = one_of(&tables, served);
            program.takes_its_place();
            Night {
                tables,
                of,
                program,
            }
        }

        fn comes(&self, table: GameTableId, number: u8) -> Player {
            let who = who(number, UserId::new());
            comes_to(&self.tables, table, self.of.clone(), who)
        }

        /// It's at every table it could be at.
        fn serves_all(&self) {
            let all = self.program.could_serve();
            let all = all.into_iter().map(|(table, ..)| table).collect();
            self.program.serves(&all);
        }

        fn its_tables(&self) -> Vec<ProgramTableId> {
            lock(&self.program.at).keys().copied().collect()
        }

        fn says(&self, to: ProgramTo, m: &Message) -> bool {
            let (table, m) = (self.its_tables()[0], m.clone());
            let word = ProgramSays::Say { table, to, m };
            // However much it says in one go, tokio doesn't make it pause.
            let passes = tokio::task::unconstrained(self.program.pass(word));
            passes.now_or_never().is_some()
        }
    }

    #[test]
    fn it_never_shows_its_token() {
        let night = Night::new(Tables::new(MOST_TABLES, ALL_SEND));
        assert!(!format!("{:?}", night.program).contains("token"));
    }

    /// Whoever plays alone never keeps friends from playing together.
    #[test]
    fn those_alone_with_a_program_are_counted_apart() {
        let night = Night::new(Tables::new(1, ALL_SEND));
        let tables = &night.tables;
        let counts = || (tables.count(), tables.count_alone());
        let [one, other] = [(); 2].map(|()| GameTableId::new());
        let first = night.comes(one, 1);
        let second = night.comes(other, 1);
        assert_eq!(counts(), ((2, 0), 0));
        night.serves_all();
        assert_eq!(counts(), ((2, 0), 1), "one of them, as many as may");
        assert_eq!(night.its_tables().len(), 1);
        // Two share a table all the same, the one with the program or the other.
        let served_first = night.its_tables() == [lock(&first.at.there.state).id];
        let (with, without) = if served_first {
            (one, other)
        } else {
            (other, one)
        };
        let friend = night.comes(without, 2);
        assert_eq!(counts(), ((2, 1), 1));
        night.serves_all();
        assert_eq!(night.its_tables().len(), 2, "it's with them too");
        assert_eq!(counts(), ((2, 1), 1));
        let who = who(2, UserId::new());
        let more = tables.come(with, night.of.clone(), who);
        assert_eq!(more.unwrap_err(), TooManyGames, "a second table of friends");
        // Her friend goes, and the program stays with whoever is left.
        drop(friend);
        assert_eq!(counts(), ((2, 0), 2));
        // The next one alone has to wait until there are fewer again.
        let third = night.comes(GameTableId::new(), 1);
        night.serves_all();
        assert_eq!(counts(), ((3, 0), 2));
        drop(first);
        night.serves_all();
        assert_eq!(counts(), ((2, 0), 1));
        drop(second);
        night.serves_all();
        assert_eq!(counts(), ((1, 0), 1), "the third one's turn");
        night.program.goes(ProgramOver::Revoked);
        assert_eq!(counts(), ((1, 0), 0));
        drop(third);
    }

    #[tokio::test]
    async fn once_its_over_it_hears_nothing_and_nobody_hears_it() {
        let night = Night::new(Tables::new(MOST_TABLES, ALL_SEND));
        let table = GameTableId::new();
        let ada = night.comes(table, 1);
        night.serves_all();
        ada.at.take(usize::MAX);
        night.program.end(ProgramOver::Revoked);
        // Nobody noticed yet.
        assert!(night.says(ProgramTo::All, &message(10)));
        let (to, m) = (To::Program, message(10));
        ada.at.pass(Said::Say { to, m }).await;
        assert!(ada.at.take(usize::MAX).is_empty());
        assert!(night.program.take(usize::MAX).is_empty());
        assert!(night.program.waits.lock().unwrap().say("x".into()).is_ok());
        assert_eq!(night.program.over().await, ProgramOver::Revoked);
    }

    #[tokio::test]
    async fn it_sends_so_much_to_one_seat_and_to_all_it_serves() {
        let night = Night::new(Tables::new(MOST_TABLES, ALL_SEND));
        let table = GameTableId::new();
        let people: Vec<_> = (1..=16).map(|n| night.comes(table, n)).collect();
        night.serves_all();

        let (table, start) = (night.its_tables()[0], Instant::now());
        let line = LONGEST_HEARD + 40;
        let waits = |to, at| night.program.wait_for(table, to, line, start + at);
        // The longest message to a full table fits, and is all of a second.
        assert_eq!(waits(To::All, Duration::ZERO), None);
        let wait = waits(To::Seat(1), Duration::ZERO).expect("just above");
        assert!(wait <= Duration::from_secs(1), "{wait:?}");
        // To one seat: 256 KB at once, and as much a second.
        let later = Duration::from_secs(10);
        let fits = 256 * 1024 / line;
        for n in 0..fits {
            assert_eq!(waits(To::Seat(1), later), None, "{n}");
        }
        let wait = waits(To::Seat(1), later).expect("just above");
        assert_eq!(
            wait,
            waits(To::Seat(1), later).unwrap(),
            "and nothing is taken"
        );
        assert_eq!(waits(To::Seat(2), later + Duration::from_millis(100)), None);
        let soon = |ms| later + Duration::from_millis(ms);
        assert_eq!(waits(To::Seat(1), soon(200)), None);
        assert!(waits(To::Seat(1), soon(210)).is_some());
        assert_eq!(waits(To::Seat(1), soon(500)), None);
        // Nobody there: it costs what it takes to read it.
        let last = later + Duration::from_secs(10);
        let read = (0..100).take_while(|_| waits(To::Seat(99), last).is_none());
        assert_eq!(read.count(), PROGRAM_SENDS / line);
        // Short ones are counted too.
        let last = start + last + Duration::from_secs(10);
        let says = |_: &usize| {
            night
                .program
                .wait_for(table, To::Seat(1), 10, last)
                .is_none()
        };
        assert_eq!((0..1000).take_while(says).count(), 600);
        drop(people);
    }

    /// What it says is in what its table may send, and waits for its turn like anybody's.
    /// The clock stands still but for the sleeps, so nothing gathers while a slow machine works.
    #[tokio::test(start_paused = true)]
    async fn what_it_says_counts_at_the_table() {
        let tables = Tables::that_send(MOST_TABLES, 100 * 1024, ALL_SEND);
        let night = Night::new(tables);
        let table = GameTableId::new();
        let [ada, bo] = [1, 2].map(|n| night.comes(table, n));
        night.serves_all();
        let heard = |player: &Player| {
            let all = player.at.take(usize::MAX);
            all.iter()
                .filter(|line| line.contains("program\",\"m"))
                .count()
        };
        // 40 KB to two, and then there's no room for that again. It doesn't wait itself.
        assert!(night.says(ProgramTo::All, &message(40 * 1024)));
        assert!(night.says(ProgramTo::All, &message(40 * 1024)));
        assert_eq!((heard(&ada), heard(&bo)), (1, 1));
        // Nor does it hold up another table.
        let other = night.comes(GameTableId::new(), 1);
        night.serves_all();
        let there = lock(&other.at.there.state).id;
        let (to, m) = (ProgramTo::All, message(40 * 1024));
        let word = ProgramSays::Say {
            table: there,
            to,
            m,
        };
        assert!(night.program.pass(word).now_or_never().is_some());
        assert_eq!(heard(&other), 1);
        // What a page says to the program counts as well.
        let (to, m) = (To::Program, message(LONGEST_SAY));
        let page = Said::Say { to, m };
        assert!(ada.at.pass(page.clone()).now_or_never().is_some());
        assert!(ada.at.pass(page).now_or_never().is_none(), "it waits");
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(
            (heard(&ada), heard(&bo)),
            (1, 1),
            "the second one's turn came"
        );
        const { assert!(TABLE_SENDS > PROGRAM_SENDS) };
    }

    /// What it says to one seat at `table`, once its limits allow it.
    async fn says_at(night: &Night, table: &Player, m: Message) {
        let (table, to) = (lock(&table.at.there.state).id, ProgramTo::Seat(1));
        night.program.pass(ProgramSays::Say { table, to, m }).await;
    }

    fn from_it(player: &Player) -> usize {
        let all = player.at.take(usize::MAX);
        let its = all.iter().filter(|line| line.contains("program\",\"m"));
        its.count()
    }

    /// Whatever it says within its limits, it throws nobody out: it waits until there's room.
    #[tokio::test(start_paused = true)]
    async fn it_waits_for_somebody_whose_line_is_slow() {
        let night = Night::new(Tables::new(MOST_TABLES, ALL_SEND));
        let ada = night.comes(GameTableId::new(), 1);
        let bo = night.comes(GameTableId::new(), 1);
        night.serves_all();
        let is_here = || lock(&ada.at.there.state).people[0].is_here();
        let longest = || message(LONGEST_HEARD);
        // Ada reads nothing. What she has no room for holds up no other table.
        for _ in 0..5 {
            says_at(&night, &ada, longest()).await;
        }
        says_at(&night, &bo, message(10)).await;
        assert_eq!(from_it(&bo), 1);
        // More than may wait for anybody.
        let all = MOST_WAITS / LONGEST_HEARD + 1;
        let says = async {
            for _ in 5..all {
                says_at(&night, &ada, longest()).await;
            }
        };
        let reads = async {
            sleep(Duration::from_secs(4)).await;
            assert!(is_here(), "she's still there");
            let mut heard = 0;
            while heard < all {
                let more = from_it(&ada);
                assert!(more <= LEAVES_WAITING / LONGEST_HEARD, "{more}");
                heard += more;
                sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(heard, all, "all of it, once she reads");
        };
        let both = async { tokio::join!(says, reads) };
        tokio::time::timeout(Duration::from_secs(20), both)
            .await
            .expect("all of it arrives");
        assert!(lock(&ada.at.there.state).people[0].holds_up.is_none());

        // Not forever: it has one line for all its tables.
        for _ in 0..5 {
            says_at(&night, &ada, longest()).await;
        }
        let soon = Instant::now() + WAITS_FOR_ONE - Duration::from_secs(3);
        night.program.waits_no_longer(soon);
        assert!(is_here());
        night
            .program
            .waits_no_longer(Instant::now() + WAITS_FOR_ONE);
        assert!(!is_here());
        // What waited for her makes room for the others' as she goes.
        drop(ada);
        assert_eq!(
            night.program.room.available_permits(),
            MAY_WAIT_FOR_ITS_TURN
        );
    }

    /// Whoever comes with a token that doesn't count any more doesn't take the place of the one
    /// that does, however late it's noticed.
    #[tokio::test]
    async fn the_one_that_came_last_stays() {
        let night = Night::new(Tables::new(MOST_TABLES, ALL_SEND));
        let ada = night.comes(GameTableId::new(), 1);
        night.serves_all();
        let served = night.program.served;
        let its = |program: &ProgramHere| {
            let programs = night.tables.programs();
            programs.len() == 1 && Arc::ptr_eq(&programs[0], program)
        };
        // One comes, and isn't let in.
        let stranger = one_of(&night.tables, served);
        assert!(night.program.is_here() && its(&night.program));
        stranger.goes(ProgramOver::Revoked);
        drop(stranger);
        assert!(night.program.is_here() && its(&night.program));
        assert_eq!(night.its_tables().len(), 1);
        // Two come, and what's read for the first of them takes longer.
        let old = one_of(&night.tables, served);
        let new = one_of(&night.tables, served);
        new.takes_its_place();
        assert_eq!(night.program.over().await, ProgramOver::Replaced);
        old.takes_its_place();
        assert_eq!(old.over().now_or_never(), Some(ProgramOver::Replaced));
        assert!(new.is_here() && its(&new));
        drop((old, ada));
        assert!(its(&new));
    }

    #[test]
    fn there_are_so_many_places_for_programs() {
        for (official, limits) in [(false, OTHERS), (true, OURS)] {
            let tables = Tables::new(MOST_TABLES, ALL_SEND);
            let served = || Served {
                app: AppId::new(),
                workspace: WorkspaceId::new(),
            };
            let of = |owner| Whose { official, owner };
            let (one, ada) = (served(), of(UserId::new()));
            let mut places: Vec<_> = (0..MOST_OF_ONE)
                .map(|_| tables.place_for(one, ada).unwrap())
                .collect();
            assert!(tables.place_for(one, ada).is_none(), "of one");
            // However many communities somebody owns, there's room for those of others.
            while places.len() < limits.of_an_owner {
                places.push(tables.place_for(served(), ada).unwrap());
            }
            assert!(tables.place_for(served(), ada).is_none(), "of an owner");
            while places.len() < limits.in_all {
                places.push(tables.place_for(served(), of(UserId::new())).unwrap());
            }
            let another = of(UserId::new());
            assert!(tables.place_for(served(), another).is_none(), "in all");
            // YAPP's own and others' never take each other's.
            let other_kind = Whose {
                official: !official,
                ..another
            };
            assert!(tables.place_for(served(), other_kind).is_some());
            places.pop();
            assert!(tables.place_for(served(), another).is_some());
        }
    }

    /// Hundreds of programs with nobody at their games cost the database next to nothing.
    #[test]
    fn without_a_table_its_looked_at_less_often() {
        let night = Night::new(Tables::new(MOST_TABLES, ALL_SEND));
        let idle = |program: &Program| {
            let wait = program.looks_again_in();
            assert!(wait >= LOOKS_IDLE && wait <= LOOKS_IDLE * 3 / 2, "{wait:?}");
            wait
        };
        let first = idle(&night.program);
        let another = one_of(&night.tables, night.program.served);
        assert_ne!(idle(&another), first);
        // Somebody sits down: at once, and then every second, also before it may be there.
        let ada = night.comes(GameTableId::new(), 1);
        assert!(night.program.looks().now_or_never().is_some());
        assert_eq!(night.program.looks_again_in(), LOOKS_EVERY);
        night.serves_all();
        assert_eq!(night.program.looks_again_in(), LOOKS_EVERY);
        drop(ada);
        idle(&night.program);
    }

    /// Whoever took their yes back may still be on their way out. The program hears first that
    /// they're gone, and then whom to forget: it never has a player at a table it has forgotten.
    #[test]
    fn it_hears_that_somebody_left_before_it_is_to_forget_them() {
        let night = Night::new(Tables::new(MOST_TABLES, ALL_SEND));
        let (table, [adas, other]) = (GameTableId::new(), [(); 2].map(|()| GamePlayerId::random()));
        let mut who = who(1, UserId::new());
        who.player = Some(adas);
        let ada = comes_to(&night.tables, table, night.of.clone(), who);
        let _bo = night.comes(table, 2);
        night.serves_all();
        night.program.tell_all_tables();
        let hears = || {
            let lines = night.program.take(usize::MAX);
            lines
                .iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
        };
        assert!(hears().iter().any(|line| line.contains(&adas.to_string())));

        night.program.is_to_forget(vec![adas, other]);
        assert_eq!(hears(), [format!(r#"{{"forget":{{"player":"{other}"}}}}"#)]);
        assert!(!night.program.was_to_forget(adas));
        drop(ada);
        // It's looked at again at once, not only at the next second.
        assert!(night.program.looks().now_or_never().is_some());
        night.program.is_to_forget(vec![adas, other]);
        let heard = hears();
        assert_eq!(heard.len(), 2, "{heard:?}");
        assert!(heard[0].starts_with(r#"{"here""#) && !heard[0].contains(&adas.to_string()));
        assert_eq!(heard[1], format!(r#"{{"forget":{{"player":"{adas}"}}}}"#));
    }

    /// One it's not asked for any more, after so long without an answer, makes room for others.
    #[test]
    fn it_forgets_whom_it_is_asked_to_and_nobody_else() {
        let night = Night::new(Tables::new(MOST_TABLES, ALL_SEND));
        let [old, new] = [(); 2].map(|()| GamePlayerId::random());
        night.program.is_to_forget(vec![old]);
        assert!(night.program.was_to_forget(old));
        night.program.is_to_forget(vec![new]);
        assert!(!night.program.was_to_forget(old));
        assert!(night.program.was_to_forget(new));
    }

    /// Only so much of what it says waits for a turn. Then nothing more is read from it.
    #[tokio::test]
    async fn only_so_much_of_what_it_says_waits() {
        let night = Night::new(Tables::that_send(MOST_TABLES, 1, ALL_SEND));
        let _ada = night.comes(GameTableId::new(), 1);
        night.serves_all();
        let taken = (0..1000).take_while(|_| night.says(ProgramTo::All, &message(1000)));
        assert_eq!(taken.count(), MAY_WAIT_FOR_ITS_TURN / 1031);
        // Of where things stand only the newest does: it needs no such room, which there won't be.
        // It may wait a moment, as so much went to one seat.
        let (table, m) = (night.its_tables()[0], message(1000));
        let now = night.program.pass(ProgramSays::Now { table, m });
        let passed = tokio::time::timeout(Duration::from_secs(5), now).await;
        assert!(passed.is_ok());
        // When everybody has left, there's room again.
        night.program.serves(&HashSet::new());
        assert_eq!(
            night.program.room.available_permits(),
            MAY_WAIT_FOR_ITS_TURN
        );
    }

    #[tokio::test]
    async fn too_much_that_waits_for_it_ends_it_and_nobody_else() {
        let night = Night::new(Tables::new(MOST_TABLES, ALL_SEND));
        let table = GameTableId::new();
        let [ada, bo] = [1, 2].map(|n| night.comes(table, n));
        night.serves_all();
        let large = Said::Say {
            to: To::Program,
            m: message(LONGEST_SAY),
        };
        let mut said = 0;
        while night.program.is_here() {
            ada.at.pass(large.clone()).await;
            said += 1;
            assert!(said * LONGEST_SAY <= PROGRAM_WAITS, "just above");
        }
        assert!(
            (said + 1) * (LONGEST_SAY + 256) > PROGRAM_WAITS,
            "just below: {said}"
        );
        assert_eq!(night.program.over().await, ProgramOver::TooSlow);
        bo.at.take(usize::MAX);
        let (to, m) = (To::All, message(10));
        ada.at.pass(Said::Say { to, m }).await;
        assert_eq!(bo.at.take(usize::MAX).len(), 1);
    }

    /// A program forgets who sat where while its line was gone. So it's told of every table first,
    /// whatever somebody says at one meanwhile.
    #[tokio::test]
    async fn it_hears_who_is_at_every_table_before_anything_else() {
        let night = Night::new(Tables::new(MOST_TABLES, ALL_SEND));
        let [one, other] = [(); 2].map(|()| GameTableId::new());
        let ada = night.comes(one, 1);
        night.serves_all();
        let (to, m) = (To::Program, message(10));
        ada.at.pass(Said::Say { to, m }).await;
        night.program.is_to_forget(vec![GamePlayerId::random()]);
        let _bo = night.comes(other, 1);
        night.serves_all();
        night.program.tell_all_tables();
        let heard = night.program.take(usize::MAX);
        let words = heard.iter().map(|line| line.split('"').nth(1).unwrap());
        let words: Vec<_> = words.collect();
        assert_eq!(words, ["here", "here", "tables", "say", "forget"]);
        // From then on as it comes, and what may wait before that has the same limit.
        let (to, m) = (To::Program, message(10));
        ada.at.pass(Said::Say { to, m }).await;
        assert_eq!(night.program.take(usize::MAX).len(), 1);
        let new = Night::new(Tables::new(MOST_TABLES, ALL_SEND));
        let line: Arc<str> = "x".repeat(PROGRAM_WAITS / 2).into();
        new.program.hears_later(line.clone());
        assert!(new.program.is_here());
        new.program.hears_later(line);
        assert!(!new.program.is_here());
    }

    /// Somebody whose seat has just ended may have taken their number back.
    #[test]
    fn whoever_just_got_up_isnt_named_any_more() {
        let night = Night::new(Tables::new(MOST_TABLES, ALL_SEND));
        let table = GameTableId::new();
        let _bo = night.comes(table, 2);
        night.serves_all();
        let mut ada = who(1, UserId::new());
        ada.player = Some(GamePlayerId::random());
        let number = ada.player.unwrap().to_string();
        ada.seat.over.cancel();
        let _ada = comes_to(&night.tables, table, night.of.clone(), ada);
        let heard = night.program.take(usize::MAX).join("\n");
        assert!(heard.contains("\"seat\":2"), "{heard}");
        assert!(!heard.contains(&number), "{heard}");
    }
}
