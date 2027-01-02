//! What people say at a game's table (`games.table.v1`,
//! docs/plans/2026-12-25-networked-games.md): who is connected to each, and what waits for each
//! of them. Who may be there is the hub's to say ([`crate::hub::TableSeat`]), and talking to
//! the connections is in [`super::table_line`].
//!
//! The hub's lock is never held here. A table has a lock of its own, and there's one for whose
//! turn it is, always taken before a table's. Both are held for as long as it takes to put lines
//! in queues: nothing is written to a connection, read from the database or waited for under
//! them. So one player's dead line fills that player's queue and no other.
//!
//! What may be sent in a second is limited, for each table and for all of them. Where that's too
//! little, it's shared by bytes ([`Tables::go`]): each table gets as much as any other, and each
//! player as much as any other at their table. Whoever needs less than that, such as people who
//! walk, hardly waits, however much the others say.
//!
//! The game's own program may be at a table too ([`program`]).
//!
//! What's said is in these queues and nowhere else: never read, stored or logged.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::{Notify, OwnedSemaphorePermit, oneshot};
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;
use yapp_domain::{
    AppId, ChannelId, GameId, GameLabel, GamePlayerId, GameTableId, ProgramTableId, UserId,
    WorkspaceId,
};
use yapp_protocol::game_program::ProgramHears;
use yapp_protocol::game_tables::{MOST_AT_A_TABLE, TableHere, TablePersonDto};
use yapp_web_game::link::talk::{Allowance, Heard, LONGEST_HEARD_LINE, Said, To, Who};
use yapp_web_game::waits::{TooMuch, Waits};

use self::program::{AtThisTable, ForPrograms};
use crate::hub::TableSeat;

mod program;

pub use program::{
    OTHERS, OURS, PROGRAM_SAYS, PROGRAM_SENDS, PROGRAM_WAITS, Program, ProgramHere, ProgramOver,
    Served, TO_ONE_SEAT, Whose,
};

/// How many tables may have more than one person, on the whole server. One person alone says
/// nothing to anybody, and doesn't count. As many again may have one person and a program: people
/// who play alone never keep friends from playing together.
pub const MOST_TABLES: usize = 20;
/// What may wait for one person whose line is slow, in bytes.
pub const MOST_WAITS: usize = 512 * 1024;
/// What a table sends in a second, to everybody at it together. Sixteen people who walk take a
/// fifth of it. Without this limit sixteen who say all they may would make it eight megabytes.
pub const TABLE_SENDS: usize = 2 * 1024 * 1024;
/// What all tables send in a second together. Ten people who walk are 88 to 160 KB/s, so
/// [`MOST_TABLES`] of those are 1.8 to 3 MB. This is more than that, no more than two tables
/// that do all they can, and 34 Mbit/s of a line that calls need too. Whoever runs the server
/// can set another number.
pub const ALL_SEND: usize = 4 * 1024 * 1024;
/// The least of it that works: the longest message to a full table has to fit in one second. A
/// program's is the longest.
pub const ALL_SEND_LEAST: usize = MOST_AT_A_TABLE * LONGEST_HEARD_LINE;

/// Less than this sooner isn't worth waking anybody for.
const A_LITTLE: Duration = Duration::from_millis(1);

/// All tables somebody is connected to.
#[derive(Debug)]
pub struct Tables {
    most: usize,
    a_table_sends: usize,
    held: Mutex<Held>,
    turns: Mutex<Turns>,
    for_programs: ForPrograms,
    /// Held to read by whoever learns a person's number at a program from the database until
    /// they're at the table by it, or until the program is told to forget it. And to write while
    /// one is taken back, until its person has got up: a program never hears a number again
    /// after it's to forget it.
    pub numbers: tokio::sync::RwLock<()>,
    /// Something may go sooner than whoever keeps going thought ([`Tables::keep_going`]).
    sooner: Notify,
}

/// Whose turn it is to have something passed on.
///
/// Each table has a mark: how far it has got, in bytes sent. The turn is with whoever's mark
/// would be lowest with the next line sent. One that has nothing waiting starts from where the
/// others are, and has saved up nothing; from then on its mark stays, whoever goes meanwhile.
/// The players at a table have such marks too.
///
/// The tables are kept in order, so a message looks at its own table and at whoever is first,
/// however many wait: the same processor carries people's calls.
#[derive(Debug)]
struct Turns {
    /// The tables where something waits: those only the limit of all holds back, whoever goes
    /// first in front. By the mark they'd have after it, and when that was said.
    in_turn: BTreeMap<(u64, u64), Arc<Table>>,
    /// Those that have sent all a table may, by when they may again.
    held_back: BTreeMap<(Instant, u64), Arc<Table>>,
    sends: Allowance,
    /// The mark of whoever went last, before they did.
    reached: u64,
    /// Goes up with everything said: of two with the same mark, the first to come goes first.
    came: u64,
    /// Until when somebody sleeps before they look again ([`Tables::keep_going`]), if anybody.
    sleeps_until: Option<Instant>,
}

/// Where a table is among the [`Turns`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    InTurn((u64, u64)),
    HeldBack((Instant, u64)),
}

impl Turns {
    /// Put `table` where it belongs with what's next there, or nowhere if nothing is.
    fn put_in_order(&mut self, table: &Arc<Table>, there: &mut There) {
        let next = there.next();
        let place = next.map(|next| (there.mark + next.bytes as u64, next.came));
        self.put_at(table, there, place.map(Place::InTurn));
    }

    fn put_at(&mut self, table: &Arc<Table>, there: &mut There, place: Option<Place>) {
        if there.place == place {
            return;
        }
        match std::mem::replace(&mut there.place, place) {
            Some(Place::InTurn(at)) => self.in_turn.remove(&at),
            Some(Place::HeldBack(at)) => self.held_back.remove(&at),
            None => None,
        };
        match place {
            Some(Place::InTurn(at)) => self.in_turn.insert(at, table.clone()),
            Some(Place::HeldBack(at)) => self.held_back.insert(at, table.clone()),
            None => None,
        };
    }
}

#[derive(Debug, Default)]
struct Held {
    tables: HashMap<GameTableId, Arc<Table>>,
    /// The programs that are connected.
    programs: HashMap<Served, Arc<Program>>,
    traffic: Traffic,
    next: u64,
}

/// What goes on at a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Company {
    /// One person, who says nothing to anybody.
    None,
    /// One person, and the program.
    Program,
    /// More than one person.
    People,
}

/// How many tables there's traffic at.
#[derive(Debug, Default)]
struct Traffic {
    /// Where one person has the program for company.
    alone: usize,
    /// Those with more than one person.
    shared: usize,
}

impl Traffic {
    fn count(&mut self, of: Company) -> Option<&mut usize> {
        match of {
            Company::None => None,
            Company::Program => Some(&mut self.alone),
            Company::People => Some(&mut self.shared),
        }
    }

    /// Whether a table where `was` goes on may come to have `is`, with `most` of each.
    fn has_room(&mut self, was: Company, is: Company, most: usize) -> bool {
        was == is || self.count(is).is_none_or(|count| *count < most)
    }

    fn changes(&mut self, was: Company, is: Company) {
        if let Some(count) = self.count(was) {
            *count -= 1;
        }
        if let Some(count) = self.count(is) {
            *count += 1;
        }
    }
}

/// Which game a table is of, and where. It stays that for as long as there is the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableOf {
    pub channel: ChannelId,
    pub game: GameId,
    pub name: GameLabel,
    /// The app whose program serves this game, if it has one.
    pub app: Option<AppId>,
    /// `None`: a conversation, where there are no apps.
    pub workspace: Option<WorkspaceId>,
}

impl TableOf {
    /// Whose program may come to it.
    pub(super) fn served_by(&self) -> Option<Served> {
        let (app, workspace) = self.app.zip(self.workspace)?;
        Some(Served { app, workspace })
    }
}

/// Somebody who comes to a table.
#[derive(Debug)]
pub struct Comes {
    pub seat: TableSeat,
    pub user: UserId,
    pub name: String,
    /// Their number at the game's program, if they said yes to one.
    pub player: Option<GamePlayerId>,
    /// Whether the game's program is YAPP's own and runs there, as of now.
    pub is_ours: bool,
    /// Whether the page they have open is the one that comes with that program.
    pub has_our_page: bool,
}

#[derive(Debug)]
struct Table {
    state: Mutex<There>,
}

#[derive(Debug)]
struct There {
    /// As its program knows it.
    id: ProgramTableId,
    of: TableOf,
    /// The game's program is YAPP's own, as it was when somebody last came: names are given only
    /// then, and only to its own page ([`There::tell_people`]).
    is_ours: bool,
    /// In the order they came: the first one leads.
    people: Vec<Person>,
    program: Option<AtThisTable>,
    sends: Allowance,
    /// This table's mark among all tables ([`Turns`]).
    mark: u64,
    /// As [`Turns::reached`], among those at this table.
    reached: u64,
    /// Changed only by [`Turns`], under its lock.
    place: Option<Place>,
}

/// Somebody connected to a table.
#[derive(Debug)]
struct Person {
    /// This connection's number.
    id: u64,
    seat: TableSeat,
    user: UserId,
    /// What they're called. Not every page may hear it.
    name: String,
    has_our_page: bool,
    player: Option<GamePlayerId>,
    waits: Waits<Who>,
    voice: Voice,
    /// What the program may send them.
    from_program: Allowance,
    /// Since when it waits for them, on and off: their line is slower than what it says.
    holds_up: Option<Instant>,
    line: Arc<Line>,
}

/// What somebody at a table says: a person, or the game's program.
#[derive(Debug, Default)]
struct Voice {
    /// What waits for its turn, in order.
    said: VecDeque<Waiting>,
    /// Their mark among those at their table ([`Turns`]).
    mark: u64,
}

/// Whose voice it is: that of the person at this place among the people, or the program's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Speaker {
    Person(usize),
    Program,
}

/// Something said that wasn't passed on yet.
#[derive(Debug)]
struct Waiting {
    came: u64,
    to: To,
    is_now: bool,
    line: Arc<str>,
    _done: Done,
}

/// Let go once something was passed on, or is to reach nobody any more: that's what is waited
/// for.
#[derive(Debug)]
enum Done {
    /// The one who said it waits.
    Tells {
        _tells: oneshot::Sender<()>,
    },
    /// There's room for more of the program's.
    Room {
        _room: OwnedSemaphorePermit,
    },
    Nobody,
}

/// What a person's connection waits for.
#[derive(Debug, Default)]
struct Line {
    something: Notify,
    replaced: CancellationToken,
    too_slow: CancellationToken,
}

/// Why somebody's connection to a table is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    /// They got up, may not sit there any more, or play on another device.
    GotUp,
    /// A later connection of theirs is at the table.
    Replaced,
    /// Too much waited for them.
    TooSlow,
}

/// [`MOST_TABLES`] have more than one person already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooManyGames;

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Tables {
    /// At most `most` tables with more than one person, and as many with one and a program. All
    /// send `all_send` bytes a second together.
    pub fn new(most: usize, all_send: usize) -> Arc<Tables> {
        Tables::that_send(most, TABLE_SENDS, all_send)
    }

    fn that_send(most: usize, a_table_sends: usize, all_send: usize) -> Arc<Tables> {
        Arc::new(Tables {
            most,
            a_table_sends,
            held: Mutex::default(),
            turns: Mutex::new(Turns {
                in_turn: BTreeMap::new(),
                held_back: BTreeMap::new(),
                sends: sends(all_send),
                reached: 0,
                came: 0,
                sleeps_until: None,
            }),
            for_programs: ForPrograms::default(),
            numbers: tokio::sync::RwLock::default(),
            sooner: Notify::new(),
        })
    }

    /// Somebody is at `table`, which is one `of` a game, until what's returned is dropped.
    /// Everybody there is told.
    pub fn come(
        self: &Arc<Tables>,
        table: GameTableId,
        of: TableOf,
        who: Comes,
    ) -> Result<AtTable, TooManyGames> {
        let Comes {
            seat,
            user,
            name,
            player,
            is_ours,
            has_our_page,
        } = who;
        let mut held = lock(&self.held);
        let held = &mut *held;
        // Its game has another program than when the table was opened, or has one now: everybody
        // comes in afresh, and is known there as the program may know them.
        if let Some(before) = held.tables.get(&table)
            && lock(&before.state).of != of
        {
            held.close(table);
        }
        let there = held.tables.get(&table).cloned();
        let there = there.unwrap_or_else(|| Arc::new(Table::empty(of, self.a_table_sends)));
        let line = Arc::<Line>::default();
        let id = held.next;
        {
            let mut state = lock(&there.state);
            // Another connection of theirs, and whoever got up and is on their way out.
            let out = |p: &Person| {
                p.user == user || p.seat.number == seat.number || p.seat.over.is_cancelled()
            };
            let was = state.company();
            let others = state.people.iter().filter(|p| !out(p)).count();
            let is = state.company_of(others + 1);
            if !held.traffic.has_room(was, is, self.most) {
                return Err(TooManyGames);
            }
            state.remove(out);
            state.is_ours = is_ours;
            state.people.push(Person {
                id,
                seat: seat.clone(),
                user,
                name,
                has_our_page,
                player,
                waits: Waits::new(MOST_WAITS),
                voice: Voice::default(),
                from_program: program::to_one_seat(),
                holds_up: None,
                line: line.clone(),
            });
            state.tell_who_is_here();
            held.traffic.changes(was, is);
            if state.program.is_none()
                && let Some(served) = state.of.served_by()
                && let Some(program) = held.programs.get(&served)
            {
                program.look_soon();
            }
        }
        held.next += 1;
        held.tables.insert(table, there.clone());
        Ok(AtTable {
            tables: self.clone(),
            table,
            there,
            id,
            seat,
            line,
        })
    }

    /// The programs whose tables' pages may hear names, and where.
    pub(super) fn where_names_are_given(&self) -> HashSet<Served> {
        let held = lock(&self.held);
        let tables = held.tables.values().map(|table| lock(&table.state));
        tables
            .filter(|there| there.is_ours)
            .filter_map(|there| there.of.served_by())
            .collect()
    }

    /// The program that `served` there isn't YAPP's own any more, or doesn't run: from now on no
    /// page at its tables hears a name.
    pub(super) fn gives_no_names(&self, served: Served) {
        for table in lock(&self.held).tables.values() {
            let mut there = lock(&table.state);
            if there.of.served_by() == Some(served) && std::mem::take(&mut there.is_ours) {
                there.tell_people();
            }
        }
    }

    /// The connection `id` is gone from `table`, if it was still there.
    fn leave(self: &Arc<Self>, table: GameTableId, id: u64) {
        let there = {
            let mut held = lock(&self.held);
            let Some(there) = held.tables.get(&table).cloned() else {
                return;
            };
            let mut state = lock(&there.state);
            let was = state.company();
            if !state.remove(|p| p.id == id) {
                return;
            }
            let program = state.program.as_ref().map(|at| at.program.clone());
            if state.people.is_empty() {
                state.closes();
                held.tables.remove(&table);
            } else {
                state.tell_who_is_here();
            }
            // Of those who are alone with a program there may be more than new ones may become:
            // nobody's program goes because their friends did.
            held.traffic.changes(was, state.company());
            if let Some(program) = program {
                program.somebody_left();
            }
            drop(state);
            there
        };
        self.goes_on(&there);
    }

    /// Somebody at `table` has room again, or is gone: what the program said to them, and what
    /// it said after that, may have waited only for this.
    fn goes_on(self: &Arc<Self>, table: &Arc<Table>) {
        let until = {
            let turns = &mut *lock(&self.turns);
            {
                let there = &mut *lock(&table.state);
                let waits = (there.program.as_ref()).is_some_and(|at| !at.voice.said.is_empty());
                if !waits || there.place.is_some() {
                    return;
                }
                there.mark = there.mark.max(turns.reached);
                turns.put_in_order(table, there);
            }
            self.go(turns, Instant::now())
        };
        if let Some(until) = until {
            self.look_at(until);
        }
    }

    /// Pass on all that may go at `now`. If something is left, when more may.
    fn go(&self, turns: &mut Turns, now: Instant) -> Option<Instant> {
        while let Some((&(until, _), table)) = turns.held_back.first_key_value() {
            if until > now {
                break;
            }
            let table = table.clone();
            turns.put_in_order(&table, &mut lock(&table.state));
        }
        let all_wait_until = loop {
            let Some((&at, table)) = turns.in_turn.first_key_value() else {
                break None;
            };
            let table = table.clone();
            let there = &mut *lock(&table.state);
            // Somebody may have come or gone since it was put there.
            let Some(next) = there.next() else {
                turns.put_at(&table, there, None);
                continue;
            };
            let place = (there.mark + next.bytes as u64, next.came);
            if place != at {
                turns.put_at(&table, there, Some(Place::InTurn(place)));
                continue;
            }
            // What only its own table's limit holds back holds up no other table.
            if let Some(wait) = there.sends.until(next.bytes, now.into_std()) {
                let until = Place::HeldBack((now + wait, next.came));
                turns.put_at(&table, there, Some(until));
                continue;
            }
            if let Some(wait) = turns.sends.wait_for(next.bytes, now.into_std()) {
                break Some(now + wait);
            }
            turns.reached = there.mark.max(turns.reached);
            there.mark += next.bytes as u64;
            there.pass_on(&next, now);
            turns.put_in_order(&table, there);
        };
        let one_may_at = turns.held_back.keys().next().map(|(until, _)| *until);
        all_wait_until.into_iter().chain(one_may_at).min()
    }

    /// Pass on what waits, as soon as it may go, until nothing does.
    async fn keep_going(self: Arc<Self>) {
        loop {
            let until = {
                let mut turns = lock(&self.turns);
                let until = self.go(&mut turns, Instant::now());
                turns.sleeps_until = until;
                until
            };
            let Some(until) = until else {
                return;
            };
            tokio::select! {
                () = sleep_until(until) => {}
                () = self.sooner.notified() => {}
            }
        }
    }

    /// `said` waits for its turn at `table`, in the voice that is `whose`, and whatever may go at
    /// `now` goes. If something is left, when more may.
    fn put(
        &self,
        table: &Arc<Table>,
        mut said: Waiting,
        now: Instant,
        whose: impl for<'a> FnOnce(&'a mut There) -> Option<&'a mut Voice>,
    ) -> Option<Instant> {
        let turns = &mut *lock(&self.turns);
        {
            let there = &mut *lock(&table.state);
            let reached = there.reached;
            let voice = whose(there)?;
            said.came = turns.came;
            if voice.said.is_empty() {
                voice.mark = voice.mark.max(reached);
            }
            match (voice.said.iter_mut()).find(|w| said.is_now && w.is_now) {
                Some(older) => older.line = said.line,
                None => voice.said.push_back(said),
            }
            turns.came += 1;
            if there.place.is_none() {
                there.mark = there.mark.max(turns.reached);
            }
            turns.put_in_order(table, there);
        }
        self.go(turns, now)
    }

    /// Something may go at `until`: have whoever keeps going look then, if they'd sleep for longer.
    fn look_at(self: &Arc<Self>, until: Instant) {
        let mut turns = lock(&self.turns);
        match turns.sleeps_until {
            Some(sleeps) if sleeps <= until + A_LITTLE => return,
            Some(_) => self.sooner.notify_one(),
            None => drop(tokio::spawn(self.clone().keep_going())),
        }
        // Only now that they're told, so that nobody else has to: else many a little sooner
        // would add up, with nobody awake at any of them.
        turns.sleeps_until = Some(until);
    }

    /// How many tables somebody is connected to, and how many of them have more than one
    /// person (tests and diagnostics).
    pub fn count(&self) -> (usize, usize) {
        let held = lock(&self.held);
        (held.tables.len(), held.traffic.shared)
    }

    /// How many have one person and a program (tests and diagnostics).
    pub fn count_alone(&self) -> usize {
        lock(&self.held).traffic.alone
    }
}

/// So many bytes a second. As many messages as they like: each seat has its own limit for those.
fn sends(bytes: usize) -> Allowance {
    Allowance::of(Duration::from_secs(1), (1e9, bytes as f64))
}

impl Held {
    /// Everybody at `table` is out, and there's no such table any more.
    fn close(&mut self, table: GameTableId) {
        let Some(there) = self.tables.remove(&table) else {
            return;
        };
        let mut state = lock(&there.state);
        self.traffic.changes(state.company(), Company::None);
        state.remove(|_| true);
        state.closes();
    }
}

impl Table {
    fn empty(of: TableOf, sends_a_second: usize) -> Table {
        Table {
            state: Mutex::new(There {
                id: ProgramTableId::random(),
                of,
                is_ours: false,
                people: Vec::new(),
                program: None,
                sends: sends(sends_a_second),
                mark: 0,
                reached: 0,
                place: None,
            }),
        }
    }
}

impl Person {
    /// Whether they still are to hear, and to be heard. Their connection notices a moment later.
    fn is_here(&self) -> bool {
        #[cfg(test)]
        tests::LOOKS.with(|looks| looks.set(looks.get() + 1));
        !self.seat.over.is_cancelled() && !self.line.too_slow.is_cancelled()
    }

    /// Something for them. If too much waits, their connection is over, and what waited is let
    /// go now.
    fn hear(&mut self, put: impl FnOnce(&mut Waits<Who>) -> Result<(), TooMuch>) {
        if put(&mut self.waits).is_err() {
            self.line.too_slow.cancel();
        }
        self.line.something.notify_one();
    }
}

/// Whose turn it is at a table, and with what.
struct Next {
    from: Speaker,
    came: u64,
    /// What it takes to pass it on to all who hear it.
    bytes: usize,
}

impl There {
    /// Where those are who are here, among the people. The first of them leads.
    fn here(&self) -> Vec<usize> {
        let all = 0..self.people.len();
        all.filter(|i| self.people[*i].is_here()).collect()
    }

    fn company(&self) -> Company {
        self.company_of(self.people.len())
    }

    /// What goes on here with so many `people`.
    fn company_of(&self, people: usize) -> Company {
        match people {
            0 => Company::None,
            1 if self.program.is_some() => Company::Program,
            1 => Company::None,
            _ => Company::People,
        }
    }

    fn voice(&mut self, of: Speaker) -> Option<&mut Voice> {
        match of {
            Speaker::Person(i) => self.people.get_mut(i).map(|p| &mut p.voice),
            Speaker::Program => self.program.as_mut().map(|at| &mut at.voice),
        }
    }

    /// Whether `from` still is to be heard, with those `here`.
    fn is_heard(&self, here: &[usize], from: Speaker) -> bool {
        match from {
            Speaker::Person(i) => here.contains(&i),
            Speaker::Program => self.program_is_here(),
        }
    }

    fn program_is_here(&self) -> bool {
        self.program.as_ref().is_some_and(|at| at.program.is_here())
    }

    /// Who of those `here` hears what `from` says `to` somebody.
    fn who_hears(&self, here: &[usize], from: Speaker, to: To) -> impl Iterator<Item = usize> {
        let is_heard = self.is_heard(here, from);
        let lead = here.first().copied();
        here.iter().copied().filter(move |i| {
            is_heard
                && match to {
                    To::All => Speaker::Person(*i) != from,
                    To::Lead => Some(*i) == lead,
                    To::Seat(seat) => self.people[*i].seat.number == seat,
                    To::Program => false,
                }
        })
    }

    /// Whether the program hears it.
    fn program_hears(&self, here: &[usize], from: Speaker, to: To) -> bool {
        to == To::Program && self.program_is_here() && self.is_heard(here, from)
    }

    /// Whose turn it is. What nobody is to hear is let go.
    fn next(&mut self) -> Option<Next> {
        let here = self.here();
        let program = self.program.is_some().then_some(Speaker::Program);
        let people = (0..self.people.len()).map(Speaker::Person);
        let mut first: Option<(u64, Next)> = None;
        for from in people.chain(program) {
            loop {
                let voice = self.voice(from);
                let said = voice.and_then(|voice| Some((voice.said.front()?, voice.mark)));
                let Some((said, mark)) = said else {
                    break;
                };
                let (to, came, length) = (said.to, said.came, said.line.len());
                if from == Speaker::Program && !self.have_room(&here, to, length) {
                    break;
                }
                let hear = self.who_hears(&here, from, to).count();
                let hear = hear + usize::from(self.program_hears(&here, from, to));
                let bytes = hear * length;
                if bytes == 0 {
                    self.voice(from).map(|voice| voice.said.pop_front());
                    continue;
                }
                let mark = mark + bytes as u64;
                let lowest = first.as_ref();
                if lowest.is_none_or(|(lowest, next)| (mark, came) < (*lowest, next.came)) {
                    first = Some((mark, Next { from, came, bytes }));
                }
                break;
            }
        }
        first.map(|(_, next)| next)
    }

    /// Put it in the queue of everybody who is to hear it.
    fn pass_on(&mut self, next: &Next, now: Instant) {
        let Some(voice) = self.voice(next.from) else {
            return;
        };
        let Some(said) = voice.said.pop_front() else {
            return;
        };
        let mark = voice.mark;
        voice.mark += next.bytes as u64;
        self.reached = mark.max(self.reached);
        self.sends.take(next.bytes, now.into_std());
        let here = self.here();
        if self.program_hears(&here, next.from, said.to)
            && let Some(at) = &self.program
        {
            return at.program.hears_later(said.line);
        }
        let from = match next.from {
            Speaker::Person(i) => Who::Seat(self.people[i].seat.number),
            Speaker::Program => Who::Program,
        };
        let who: Vec<_> = self.who_hears(&here, next.from, said.to).collect();
        for i in who {
            let line = said.line.clone();
            self.people[i].hear(|waits| match said.is_now {
                true => waits.now(from, line),
                false => waits.say(line),
            });
        }
    }

    /// Take out everybody `out` says. Returns whether there was anybody.
    fn remove(&mut self, out: impl Fn(&Person) -> bool) -> bool {
        let (gone, stay): (Vec<_>, _) = self.people.drain(..).partition(|p| out(p));
        self.people = stay;
        for person in &gone {
            person.line.replaced.cancel();
            for other in &mut self.people {
                other.waits.forget(&Who::Seat(person.seat.number));
            }
        }
        !gone.is_empty()
    }

    fn tell_who_is_here(&mut self) {
        self.tell_people();
        self.tell_program();
    }

    /// What one of the maker's pages knows, their program can learn: so where the game has one,
    /// pages hear of guests. But for our own page with our own program, which are one party with
    /// this server.
    fn tell_people(&mut self) {
        let Some(lead) = self.people.first().map(|p| p.seat.number) else {
            return;
        };
        let people = self.people.iter().map(|p| TablePersonDto {
            seat: p.seat.number,
            user_id: p.user,
            name: p.name.clone(),
        });
        let named: Vec<_> = people.collect();
        let mut guests = named.clone();
        for guest in &mut guests {
            guest.name = format!("Guest {}", guest.seat);
        }
        let of = |people| TableHere {
            me: 0,
            lead,
            people,
            program: self.program_is_here(),
        };
        let (mut named, mut guests) = (of(named), of(guests));
        let (no_program, is_ours) = (self.of.app.is_none(), self.is_ours);
        for person in &mut self.people {
            let here = match no_program || is_ours && person.has_our_page {
                true => &mut named,
                false => &mut guests,
            };
            here.me = person.seat.number;
            let line = here.to_line().into();
            person.hear(|waits| waits.state(line));
        }
    }
}

/// Somebody's connection to a table. Dropped, they aren't there any more.
#[derive(Debug)]
pub struct AtTable {
    tables: Arc<Tables>,
    table: GameTableId,
    there: Arc<Table>,
    id: u64,
    seat: TableSeat,
    line: Arc<Line>,
}

impl AtTable {
    /// Pass `said` on to whoever it's for, once it's its turn. Of where they stand only the
    /// newest is kept until then, and nobody waits for it: this returns at once.
    pub async fn pass(&self, said: Said) {
        let is_now = matches!(said, Said::Now { .. });
        let (done, passed) = oneshot::channel();
        if let Some(until) = self.put(said, done, Instant::now()) {
            self.tables.look_at(until);
        }
        if !is_now {
            let _ = passed.await;
        }
    }

    /// Whether anybody else is at the table, the program too.
    pub fn has_company(&self) -> bool {
        lock(&self.there.state).company() != Company::None
    }

    /// `said` waits for its turn, and whatever may go at `now` goes. If something is left, when
    /// more may.
    fn put(&self, said: Said, done: oneshot::Sender<()>, now: Instant) -> Option<Instant> {
        let seat = self.seat.number;
        let from = Who::Seat(seat);
        let (to, is_now, line) = match said {
            Said::Say { to: To::Program, m } => {
                let table = lock(&self.there.state).id;
                let from = seat;
                let line = program::line(&ProgramHears::Say { table, from, m });
                (To::Program, false, line)
            }
            Said::Say { to, m } => (to, false, Heard::Say { from, m }.to_line().into()),
            Said::Now { m } => (To::All, true, Heard::Now { from, m }.to_line().into()),
            Said::Score { .. } | Said::Afresh | Said::Listens => return None,
        };
        let said = Waiting {
            came: 0,
            to,
            is_now,
            line,
            _done: Done::Tells { _tells: done },
        };
        self.tables.put(&self.there, said, now, |there| {
            let mut people = there.people.iter_mut();
            people.find(|p| p.id == self.id).map(|me| &mut me.voice)
        })
    }

    /// Something waits for them, or did a moment ago.
    pub async fn something(&self) {
        self.line.something.notified().await;
    }

    /// The next of what waits for them, `most` bytes or a single line that is longer. Empty:
    /// nothing does.
    pub fn take(&self, most: usize) -> Vec<Arc<str>> {
        let mut there = lock(&self.there.state);
        let me = there.people.iter_mut().find(|p| p.id == self.id);
        let Some(me) = me.filter(|me| me.is_here()) else {
            return Vec::new();
        };
        let taken = me.waits.take(most);
        if me.holds_up.is_some() {
            if me.waits.is_empty() {
                me.holds_up = None;
            }
            drop(there);
            self.tables.goes_on(&self.there);
        }
        taken
    }

    /// Returns once they aren't to be here any more.
    pub async fn over(&self) -> Over {
        tokio::select! {
            biased;
            () = self.seat.over.cancelled() => Over::GotUp,
            () = self.line.replaced.cancelled() => Over::Replaced,
            () = self.line.too_slow.cancelled() => Over::TooSlow,
        }
    }
}

impl Drop for AtTable {
    fn drop(&mut self) {
        self.tables.leave(self.table, self.id);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use futures_util::FutureExt as _;
    use tokio::time::sleep;
    use yapp_web_game::link::talk::{LONGEST_NOW, LONGEST_SAY, Message};

    use super::*;

    /// What all tables may send in a second, in tests of a small limit.
    const LEAST: usize = 256 * 1024;

    thread_local! {
        /// How often anybody was looked at, to see whether they're here.
        pub(super) static LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Somebody at a table, their seat, and what they've heard.
    pub(super) struct Player {
        pub(super) at: AtTable,
        seat: CancellationToken,
        user: UserId,
    }

    fn seat(number: u8) -> TableSeat {
        TableSeat {
            number,
            channel: ChannelId::new(),
            game: GameId::new(),
            since: time::OffsetDateTime::now_utc(),
            over: CancellationToken::new(),
        }
    }

    /// A game that no program serves.
    pub(super) fn pong() -> TableOf {
        static PONG: std::sync::LazyLock<TableOf> = std::sync::LazyLock::new(|| TableOf {
            channel: ChannelId::new(),
            game: GameId::new(),
            name: GameLabel::parse("Pong").unwrap(),
            app: None,
            workspace: None,
        });
        PONG.clone()
    }

    pub(super) fn who(number: u8, user: UserId) -> Comes {
        Comes {
            seat: seat(number),
            user,
            name: format!("P{number}"),
            player: None,
            is_ours: false,
            has_our_page: false,
        }
    }

    pub(super) fn comes(tables: &Arc<Tables>, table: GameTableId, number: u8) -> Player {
        comes_to(tables, table, pong(), who(number, UserId::new()))
    }

    pub(super) fn comes_to(
        tables: &Arc<Tables>,
        table: GameTableId,
        of: TableOf,
        who: Comes,
    ) -> Player {
        let (over, user) = (who.seat.over.clone(), who.user);
        let at = tables.come(table, of, who).unwrap();
        Player {
            at,
            seat: over,
            user,
        }
    }

    impl Player {
        /// They say it at `now`. If it may not go then, nobody hears it, and it's how long to
        /// wait.
        pub(super) fn tries(&self, said: &Said, now: Instant) -> Result<(), Duration> {
            let wait = self.at.put(said.clone(), oneshot::channel().0, now);
            let mut there = lock(&self.at.there.state);
            let me = there.people.iter_mut().find(|p| p.id == self.at.id);
            // Somebody whose connection was replaced is there no more.
            me.into_iter().for_each(|me| me.voice.said.clear());
            wait.map_or(Ok(()), |until| Err(until - now))
        }

        /// What waits for them, without who is here.
        fn hears(&self) -> Vec<String> {
            let all = self.at.take(usize::MAX);
            let said = all.iter().filter(|line| TableHere::read(line).is_none());
            said.map(ToString::to_string).collect()
        }

        /// The latest of who is here: who leads, and all seats.
        fn sees(&self) -> Option<(u8, Vec<u8>)> {
            let all = self.at.take(usize::MAX);
            let here = all.iter().rev().find_map(|line| TableHere::read(line))?;
            Some((here.lead, here.people.iter().map(|p| p.seat).collect()))
        }

        fn says(&self, to: To, json: &str) {
            let m = Message::new(json).unwrap();
            assert_eq!(self.tries(&Said::Say { to, m }, Instant::now()), Ok(()));
        }

        fn stands(&self, json: &str) {
            let m = Message::new(json).unwrap();
            assert_eq!(self.tries(&Said::Now { m }, Instant::now()), Ok(()));
        }

        fn over(&self) -> Option<Over> {
            self.at.over().now_or_never()
        }
    }

    fn say(from: u8, json: &str) -> String {
        format!(r#"{{"say":{{"from":{{"seat":{from}}},"m":{json}}}}}"#)
    }

    fn now(from: u8, json: &str) -> String {
        format!(r#"{{"now":{{"from":{{"seat":{from}}},"m":{json}}}}}"#)
    }

    /// Three at one table, who have heard who is there.
    fn three() -> (Arc<Tables>, GameTableId, [Player; 3]) {
        let (tables, table) = (Tables::new(MOST_TABLES, ALL_SEND), GameTableId::new());
        let three = [1, 2, 3].map(|number| comes(&tables, table, number));
        three.iter().for_each(|p| drop(p.at.take(usize::MAX)));
        (tables, table, three)
    }

    #[test]
    fn said_to_all_to_the_leader_or_to_one_seat() {
        let (_tables, _, [a, b, c]) = three();
        let none: [String; 0] = [];
        b.says(To::All, "1");
        assert_eq!(a.hears(), [say(2, "1")]);
        assert_eq!(b.hears(), none, "to the others");
        assert_eq!(c.hears(), [say(2, "1")]);
        b.says(To::Lead, "2");
        assert_eq!(a.hears(), [say(2, "2")]);
        assert_eq!((b.hears(), c.hears()), (vec![], vec![]));
        // A game needn't ask itself whether it leads.
        a.says(To::Lead, "3");
        assert_eq!(a.hears(), [say(1, "3")]);
        a.says(To::Seat(3), "4");
        assert_eq!(c.hears(), [say(1, "4")]);
        // Nobody's seat, and no program.
        a.says(To::Seat(9), "5");
        a.says(To::Program, "6");
        for player in [&a, &b, &c] {
            assert_eq!(player.hears(), none);
        }
    }

    #[test]
    fn of_where_somebody_stands_only_the_newest_waits() {
        let (_tables, _, [a, b, c]) = three();
        a.stands("[1]");
        a.says(To::All, "\"door\"");
        b.stands("[7]");
        a.stands("[2]");
        a.stands("[3]");
        let heard = [say(1, "\"door\""), now(2, "[7]"), now(1, "[3]")];
        assert_eq!(c.hears(), heard);
        assert_eq!(b.hears(), [say(1, "\"door\""), now(1, "[3]")]);
        assert_eq!(a.hears(), [now(2, "[7]")]);
    }

    #[test]
    fn many_a_little_sooner_are_worth_waking_for() {
        let tables = Tables::new(MOST_TABLES, ALL_SEND);
        let sleeps = Instant::now() + Duration::from_secs(1);
        lock(&tables.turns).sleeps_until = Some(sleeps);
        tables.look_at(sleeps - A_LITTLE / 2);
        assert!(tables.sooner.notified().now_or_never().is_none());
        // Whoever sleeps wasn't told, so they still wake up when they would have.
        assert_eq!(lock(&tables.turns).sleeps_until, Some(sleeps));
        let sooner = sleeps - A_LITTLE * 3 / 2;
        tables.look_at(sooner);
        assert!(tables.sooner.notified().now_or_never().is_some());
        assert_eq!(lock(&tables.turns).sleeps_until, Some(sooner));
    }

    #[test]
    fn another_table_hears_nothing() {
        let (tables, _, [a, b, _c]) = three();
        let other = comes(&tables, GameTableId::new(), 1);
        assert_eq!(other.sees(), Some((1, vec![1])), "nor who is there");
        a.says(To::All, "1");
        a.says(To::Lead, "1");
        a.stands("1");
        assert_eq!(other.hears(), [""; 0]);
        assert_eq!(b.hears().len(), 2);
    }

    #[test]
    fn whoever_came_first_leads_and_then_the_next() {
        let (tables, table, [a, b, c]) = three();
        a.stands("[1]");
        a.says(To::All, "\"bye\"");
        drop(a);
        // What a said stays, where they stood goes with them.
        assert_eq!(b.hears(), [say(1, "\"bye\"")]);
        assert_eq!(c.sees(), Some((2, vec![2, 3])));
        c.says(To::Lead, "1");
        assert_eq!(b.hears(), [say(3, "1")]);
        // Back in their old seat, a comes after those who stayed.
        let a = comes(&tables, table, 1);
        assert_eq!(a.sees(), Some((2, vec![2, 3, 1])));
        assert_eq!(b.sees(), Some((2, vec![2, 3, 1])));
    }

    #[test]
    fn the_app_is_told_who_is_who() {
        let (tables, table) = (Tables::new(MOST_TABLES, ALL_SEND), GameTableId::new());
        let (a, b) = (comes(&tables, table, 4), comes(&tables, table, 5));
        let heard = b.at.take(usize::MAX);
        assert_eq!(heard.len(), 1);
        let here = TableHere::read(&heard[0]).unwrap();
        assert_eq!((here.me, here.lead), (5, 4));
        let who = |p: &TablePersonDto| (p.seat, p.user_id, p.name.clone());
        let people: Vec<_> = here.people.iter().map(who).collect();
        assert_eq!(people, [(4, a.user, "P4".into()), (5, b.user, "P5".into())]);
    }

    #[test]
    fn whoever_got_up_hears_nothing_more_and_isnt_heard() {
        let (_tables, _, [a, b, c]) = three();
        assert_eq!(b.over(), None);
        // The seat ended a moment ago. The connection hasn't noticed yet.
        b.seat.cancel();
        a.says(To::All, "1");
        a.says(To::Seat(2), "2");
        b.says(To::All, "3");
        b.stands("4");
        assert_eq!(b.hears(), [""; 0]);
        assert_eq!(a.hears(), [""; 0]);
        assert_eq!(c.hears(), [say(1, "1")]);
        assert_eq!(b.over(), Some(Over::GotUp));
        // One who led and got up leads nobody.
        a.seat.cancel();
        c.says(To::Lead, "5");
        assert_eq!((a.hears(), c.hears()), (vec![], vec![say(3, "5")]));
    }

    #[test]
    fn a_later_connection_of_the_same_person_takes_the_place() {
        let (tables, table, [a, b, c]) = three();
        let again = tables.come(table, pong(), who(2, b.user)).unwrap();
        assert_eq!(b.over(), Some(Over::Replaced));
        assert_eq!(c.sees(), Some((1, vec![1, 3, 2])));
        a.says(To::Seat(2), "1");
        b.says(To::All, "\"still me\"");
        assert_eq!(again.take(usize::MAX).len(), 2);
        assert_eq!(b.hears(), [""; 0]);
        assert_eq!(c.hears(), [""; 0]);
        // The old one goes, and takes nothing of the new one's with it.
        drop(b);
        assert_eq!(c.sees(), None);
    }

    #[test]
    fn a_dead_line_fills_its_own_queue_and_nobody_elses() {
        let (_tables, _, [a, b, dead]) = three();
        let long = format!("\"{}\"", "x".repeat(LONGEST_SAY - 2));
        let fit = MOST_WAITS / (LONGEST_SAY + 128);
        for _ in 0..fit {
            a.says(To::All, &long);
            assert_eq!(b.hears().len(), 1);
        }
        assert_eq!(dead.over(), None, "just below");
        a.says(To::All, &long);
        a.says(To::All, &long);
        assert_eq!(dead.over(), Some(Over::TooSlow), "just above");
        assert_eq!(b.hears().len(), 2);
        // All of it is let go at once, not when the connection is gone.
        assert_eq!(dead.hears(), [""; 0]);
    }

    #[test]
    fn where_people_stand_never_makes_a_line_too_slow() {
        let (_tables, _, [a, b, dead]) = three();
        let long = format!("\"{}\"", "x".repeat(LONGEST_NOW - 2));
        // Far more in all than may wait.
        const { assert!(2 * 400 * LONGEST_NOW > MOST_WAITS) };
        for _ in 0..400 {
            a.stands(&long);
            b.stands(&long);
        }
        assert_eq!(dead.over(), None);
        assert_eq!(dead.hears().len(), 2);
    }

    #[test]
    fn a_table_sends_only_so_much_in_a_second() {
        let (tables, table) = (Tables::new(MOST_TABLES, ALL_SEND), GameTableId::new());
        let people: Vec<_> = (1..=16).map(|n| comes(&tables, table, n)).collect();
        let m = Message::new(&format!("\"{}\"", "x".repeat(LONGEST_SAY - 2))).unwrap();
        let said = |to| Said::Say { to, m: m.clone() };
        let size = say(1, m.text()).len();
        let start = Instant::now();
        let fit = TABLE_SENDS / (15 * size);
        let talks = &people[0];
        for _ in 0..fit {
            assert_eq!(talks.tries(&said(To::All), start), Ok(()), "just below");
            people.iter().for_each(|p| drop(p.at.take(usize::MAX)));
        }
        let wait = talks.tries(&said(To::All), start).unwrap_err();
        assert!(wait <= Duration::from_secs(1), "{wait:?}");
        assert_eq!(people[1].hears(), [""; 0], "nobody got it");
        // To one it still fits, and to all again after that wait.
        assert_eq!(talks.tries(&said(To::Seat(2)), start), Ok(()));
        let later = start + wait * 2 + Duration::from_millis(20);
        assert_eq!(talks.tries(&said(To::All), later), Ok(()));
        assert_eq!(people[1].hears().len(), 2);
    }

    #[test]
    fn only_so_many_tables_have_more_than_one_person() {
        let tables = Tables::new(2, ALL_SEND);
        let ids = [(); 3].map(|()| GameTableId::new());
        // Alone at one doesn't count.
        let _alone = ids.map(|id| comes(&tables, id, 1));
        let first = comes(&tables, ids[0], 2);
        let _second = comes(&tables, ids[1], 2);
        assert_eq!(tables.count(), (3, 2));
        let more = || tables.come(ids[2], pong(), who(2, UserId::new()));
        assert_eq!(more().unwrap_err(), TooManyGames);
        assert_eq!(tables.count(), (3, 2));
        // One more at a table that has two, and one who comes again, are no new table.
        let _third = comes(&tables, ids[1], 3);
        let _again = tables.come(ids[0], pong(), who(2, first.user));
        assert!(_again.is_ok());
        assert_eq!(tables.count(), (3, 2));
        drop(first);
        assert_eq!(tables.count(), (3, 2), "it was replaced");
        drop(_again);
        assert_eq!(tables.count(), (3, 1));
        assert!(more().is_ok());
    }

    #[test]
    fn a_table_nobody_is_at_is_gone() {
        let (tables, _, three) = three();
        assert_eq!(tables.count(), (1, 1));
        drop(three);
        assert_eq!(tables.count(), (0, 0));
    }

    /// A message of 16 KB for everybody, while others say small ones without end: how long it
    /// took. `crowd` and `large` are at the same table, or at two.
    async fn goes_through(crowd: &[Player], large: &Player) -> Option<Duration> {
        let says = |size: usize| {
            let m = Message::new(&format!("\"{}\"", "x".repeat(size - 2))).unwrap();
            Said::Say { to: To::All, m }
        };
        let small = crowd.iter().map(|one| async {
            loop {
                one.at.pass(says(500)).await;
                drop(one.at.take(usize::MAX));
                tokio::task::yield_now().await;
            }
        });
        let start = Instant::now();
        let one = async {
            // Whatever could go at once is gone by then.
            sleep(Duration::from_millis(300)).await;
            large.at.pass(says(LONGEST_SAY)).await;
        };
        tokio::select! {
            _ = futures_util::future::join_all(small) => None,
            () = one => Some(start.elapsed()),
            () = sleep(Duration::from_secs(8)) => None,
        }
    }

    #[tokio::test]
    async fn at_a_table_everybody_has_their_turn() {
        let (tables, table) = (
            Tables::that_send(2, 64 * 1024, ALL_SEND),
            GameTableId::new(),
        );
        let [large, crowd @ ..] = [1, 2, 3, 4].map(|n| comes(&tables, table, n));
        let took = goes_through(&crowd, &large).await;
        // 48 KB with a quarter of 64 KB a second: three seconds.
        assert!(took.is_some_and(|t| t < Duration::from_secs(4)), "{took:?}");
    }

    #[tokio::test]
    async fn every_table_has_its_turn() {
        let tables = Tables::that_send(2, TABLE_SENDS, 48 * 1024);
        let [one, other] = [(); 2].map(|()| GameTableId::new());
        let crowd = [1, 2, 3].map(|n| comes(&tables, one, n));
        let [large, _hears, _too] = [1, 2, 3].map(|n| comes(&tables, other, n));
        let took = goes_through(&crowd, &large).await;
        assert!(took.is_some_and(|t| t < Duration::from_secs(3)), "{took:?}");
    }

    #[test]
    fn all_tables_together_send_only_so_much_in_a_second() {
        let m = Message::new(&format!("\"{}\"", "x".repeat(LONGEST_SAY - 2))).unwrap();
        let size = say(1, m.text()).len();
        let tables = Tables::new(MOST_TABLES, 100 * size + 10);
        let two = [(); 2].map(|()| {
            let table = GameTableId::new();
            [1, 2].map(|n| comes(&tables, table, n))
        });
        let start = Instant::now();
        let said = Said::Say { to: To::All, m };
        let goes = |n: usize, at| two[n % 2][0].tries(&said, at);
        for n in 0..100 {
            assert_eq!(goes(n, start), Ok(()), "just below");
            drop(two[n % 2][1].at.take(usize::MAX));
        }
        for (n, table) in two.iter().enumerate() {
            assert!(goes(n, start).is_err(), "just above, at either table");
            assert_eq!(table[1].hears(), [""; 0]);
        }
        assert_eq!(goes(0, start + Duration::from_millis(50)), Ok(()));
    }

    #[test]
    fn the_longest_message_to_a_full_table_fits_in_the_least_a_server_may_send() {
        const { assert!((LONGEST_SAY + 64) * 15 <= ALL_SEND_LEAST) };
        const { assert!(LONGEST_HEARD_LINE * 16 <= ALL_SEND_LEAST) };
        // As the server's own option has it, in KB.
        assert_eq!(ALL_SEND_LEAST, 1025 * 1024);
    }

    /// `large` say 16 KB without end, and of ten who `walk` each says 20 times a second where
    /// they stand: which part of that the others at their table hear, in two seconds.
    async fn walkers_are_heard(large: &[Player], walk: &[Player]) -> f64 {
        let message = |size: usize| Message::new(&format!("\"{}\"", "x".repeat(size - 2))).unwrap();
        let heard = std::cell::Cell::new(0);
        let counts = std::cell::Cell::new(false);
        let drains = async {
            loop {
                for player in large.iter().chain(walk) {
                    let lines = player.at.take(usize::MAX);
                    if counts.get() && walk.iter().any(|w| w.user == player.user) {
                        let theirs = lines.iter().filter(|line| line.starts_with("{\"now\""));
                        heard.set(heard.get() + theirs.count());
                    }
                }
                sleep(Duration::from_millis(2)).await;
            }
        };
        let all_say = large.iter().map(|one| async {
            loop {
                let (to, m) = (To::All, message(LONGEST_SAY));
                one.at.pass(Said::Say { to, m }).await;
                tokio::task::yield_now().await;
            }
        });
        let all_walk = walk.iter().map(|one| async {
            let mut step = tokio::time::interval(Duration::from_millis(50));
            step.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                step.tick().await;
                one.at.pass(Said::Now { m: message(60) }).await;
            }
        });
        let watch = async {
            // Whatever could go at once is gone by then.
            sleep(Duration::from_millis(1500)).await;
            counts.set(true);
            sleep(Duration::from_secs(2)).await;
        };
        tokio::select! {
            () = drains => {}
            _ = futures_util::future::join_all(all_say) => {}
            _ = futures_util::future::join_all(all_walk) => {}
            () = watch => {}
        }
        heard.get() as f64 / (2 * 20 * walk.len() * (walk.len() - 1)) as f64
    }

    /// Large ones cost what they cost: a turn each would leave the small ones a few a second.
    #[tokio::test]
    async fn a_table_that_walks_is_heard_beside_full_tables_that_say_all_they_can() {
        let tables = Tables::new(MOST_TABLES, ALL_SEND);
        let full = [(); 3].map(|()| GameTableId::new());
        let large = full
            .iter()
            .flat_map(|t| (1..=16).map(|n| comes(&tables, *t, n)));
        let large: Vec<_> = large.collect();
        let table = GameTableId::new();
        let walk: Vec<_> = (1..=10).map(|n| comes(&tables, table, n)).collect();
        let part = walkers_are_heard(&large, &walk).await;
        assert!(part > 0.9, "{part}");
    }

    #[tokio::test]
    async fn whoever_walks_is_heard_beside_others_at_the_table_who_say_all_they_can() {
        let (tables, table) = (Tables::new(MOST_TABLES, ALL_SEND), GameTableId::new());
        let walk: Vec<_> = (1..=10).map(|n| comes(&tables, table, n)).collect();
        let large: Vec<_> = (11..=16).map(|n| comes(&tables, table, n)).collect();
        let part = walkers_are_heard(&large, &walk).await;
        assert!(part > 0.9, "{part}");
    }

    /// What waited for its turn goes with whoever said it, and holds up nobody after that.
    /// The clock stands still but for the wait, so nothing gathers while a slow machine works.
    #[tokio::test(start_paused = true)]
    async fn whoever_goes_takes_what_they_were_about_to_say_along() {
        let table = GameTableId::new();
        let tables = Tables::that_send(2, 40 * 1024, ALL_SEND);
        let [a, b, c] = [1, 2, 3].map(|n| comes(&tables, table, n));
        let m = Message::new(&format!("\"{}\"", "x".repeat(LONGEST_SAY - 2))).unwrap();
        let large = || Said::Say {
            to: To::All,
            m: m.clone(),
        };
        a.at.pass(large()).await;
        assert!(a.at.pass(large()).now_or_never().is_none(), "it waits");
        drop(a);
        b.hears();
        c.hears();
        b.at.pass(large()).await;
        // Time enough for one more, if it still waited.
        sleep(Duration::from_secs(5)).await;
        assert_eq!((b.hears().len(), c.hears().len()), (0, 1));
    }

    /// Of where somebody stands only the newest waits, and what they say after it comes after.
    #[tokio::test]
    async fn only_the_newest_place_waits_for_its_turn() {
        let table = GameTableId::new();
        let tables = Tables::that_send(2, 20 * 1024, ALL_SEND);
        let [a, b] = [1, 2].map(|n| comes(&tables, table, n));
        let m = Message::new(&format!("\"{}\"", "x".repeat(LONGEST_SAY - 2))).unwrap();
        let to = To::All;
        a.at.pass(Said::Say { to, m: m.clone() }).await;
        let stands = |n: &str| Said::Now {
            m: Message::new(&format!("\"{n}{}\"", "x".repeat(LONGEST_NOW - 3))).unwrap(),
        };
        for n in ["1", "2", "3", "4", "5", "6"] {
            a.at.pass(stands(n)).await;
        }
        a.at.pass(Said::Say { to, m }).await;
        let heard = b.hears();
        assert_eq!(heard.len(), 3);
        assert!(heard[1].contains("\"6xx"), "{}", heard[1]);
        assert!(heard[2].starts_with("{\"say"));
    }

    /// What one more message is looked at for, while everybody at so many full tables waits.
    fn looks_with(full: usize) -> usize {
        // So little that nothing ever goes.
        let tables = Tables::that_send(MOST_TABLES, TABLE_SENDS, 1);
        let m = Message::new(&format!("\"{}\"", "x".repeat(LONGEST_NOW - 2))).unwrap();
        let said = Said::Now { m };
        let tables: Vec<Vec<_>> = (0..full)
            .map(|_| {
                let table = GameTableId::new();
                (1..=16).map(|n| comes(&tables, table, n)).collect()
            })
            .collect();
        let now = Instant::now();
        let put = |player: &Player| {
            player
                .at
                .put(said.clone(), oneshot::channel().0, now)
                .is_some()
        };
        assert!(tables.iter().flatten().all(put), "all of them wait");
        let before = LOOKS.get();
        assert!(put(&tables[full - 1][15]));
        LOOKS.get() - before
    }

    #[test]
    fn a_message_costs_no_more_the_more_people_wait() {
        let (one, all) = (looks_with(1), looks_with(MOST_TABLES));
        assert!(
            all <= one + 40,
            "{all} looks with 320 who wait, {one} with 16"
        );
        assert!(one <= 100, "{one} looks with 16 who wait");
    }

    /// Whoever could go sooner than what waits already isn't kept until that goes.
    #[tokio::test]
    async fn a_small_one_that_may_go_sooner_does() {
        let tables = Tables::new(2, LEAST);
        let [one, other] = [(); 2].map(|()| GameTableId::new());
        let full: Vec<_> = (1..=16).map(|n| comes(&tables, one, n)).collect();
        let two: Vec<_> = (1..=2).map(|n| comes(&tables, other, n)).collect();
        let message = |size: usize| Message::new(&format!("\"{}\"", "x".repeat(size - 2))).unwrap();
        let says = |size| Said::Say {
            to: To::All,
            m: message(size),
        };
        // All that may go in the first second is gone.
        full[0].at.pass(says(LONGEST_SAY)).await;
        two[0].at.pass(says(14_000)).await;
        let large = full[1].at.pass(says(LONGEST_SAY));
        let small = async {
            sleep(Duration::from_millis(20)).await;
            let start = Instant::now();
            two[0].at.pass(says(12_000)).await;
            start.elapsed()
        };
        let (_, took) = tokio::join!(large, small);
        assert!(took < Duration::from_millis(400), "{took:?}");
    }

    /// Messages come from many connections at once, and the moment one was said isn't always
    /// after the one before it.
    #[test]
    fn the_limit_holds_when_moments_come_out_of_order() {
        let tables = Tables::new(2, LEAST);
        let table = GameTableId::new();
        let [a, b] = [1, 2].map(|n| comes(&tables, table, n));
        let m = Message::new(&format!("\"{}\"", "x".repeat(1022))).unwrap();
        let said = Said::Say { to: To::All, m };
        let start = Instant::now();
        let mut heard = 0;
        // Ten seconds, and every other one is said 20 ms before the last.
        for n in 0..10_000_u64 {
            let back = if n % 2 == 0 { 0 } else { 20 };
            let at = Duration::from_millis(20 + n - back);
            let _ = a.tries(&said, start + at);
            heard += b.hears().iter().map(String::len).sum::<usize>();
        }
        let seconds = heard as f64 / LEAST as f64;
        assert!(
            (9.0..=11.1).contains(&seconds),
            "what may go in {seconds} went in ten"
        );
    }
}
