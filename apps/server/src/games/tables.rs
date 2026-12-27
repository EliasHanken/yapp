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
//! What's said is in these queues and nowhere else: never read, stored or logged.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::{Notify, oneshot};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use yapp_domain::{GameTableId, UserId};
use yapp_protocol::game_tables::{TableHere, TablePersonDto};
use yapp_web_game::link::talk::{Allowance, Heard, Said, To, Who};
use yapp_web_game::waits::{TooMuch, Waits};

use crate::hub::TableSeat;

/// How many tables may have more than one person, on the whole server. One person alone says
/// nothing to anybody, and doesn't count.
pub const MOST_TABLES: usize = 20;
/// What may wait for one person whose line is slow, in bytes.
pub const MOST_WAITS: usize = 512 * 1024;
/// What a table sends in a second, to everybody at it together. Sixteen people who walk take a
/// fifth of it. Without this limit sixteen who say all they may would make it eight megabytes.
pub const TABLE_SENDS: usize = 2 * 1024 * 1024;
/// What all tables send in a second together. Ten people who walk are 88 to 150 KB/s, so
/// [`MOST_TABLES`] of those are 1.8 to 3 MB. This is more than that, no more than two tables
/// that do all they can, and 34 Mbit/s of a line that calls need too. Whoever runs the server
/// can set another number.
pub const ALL_SEND: usize = 4 * 1024 * 1024;
/// The least of it that works: the longest message to a full table has to fit in one second.
pub const ALL_SEND_LEAST: usize = 256 * 1024;

/// All tables somebody is connected to.
#[derive(Debug)]
pub struct Tables {
    most: usize,
    a_table_sends: usize,
    held: Mutex<Held>,
    turns: Mutex<Turns>,
}

/// Whose turn it is to have something passed on.
///
/// Each table has a mark: how far it has got, in bytes sent. The turn is with whoever's mark
/// would be lowest with the next line sent. One that has nothing waiting starts from where the
/// others are, and has saved up nothing; from then on its mark stays, whoever goes meanwhile. The players at a table have such marks too.
#[derive(Debug)]
struct Turns {
    /// The tables where something waits.
    tables: Vec<Arc<Table>>,
    sends: Allowance,
    /// The mark of whoever went last, before they did.
    reached: u64,
    /// Goes up with everything said: of two with the same mark, the first to come goes first.
    came: u64,
    /// Somebody looks again once more may be sent ([`Tables::keep_going`]).
    looks_again: bool,
}

#[derive(Debug, Default)]
struct Held {
    tables: HashMap<GameTableId, Arc<Table>>,
    /// How many have more than one person.
    shared: usize,
    next: u64,
}

#[derive(Debug)]
struct Table {
    state: Mutex<There>,
}

#[derive(Debug)]
struct There {
    /// In the order they came: the first one leads.
    people: Vec<Person>,
    sends: Allowance,
    /// This table's mark among all tables ([`Turns`]).
    mark: u64,
    /// As [`Turns::reached`], among those at this table.
    reached: u64,
}

/// Somebody connected to a table.
#[derive(Debug)]
struct Person {
    /// This connection's number.
    id: u64,
    seat: TableSeat,
    user: UserId,
    name: String,
    waits: Waits<u8>,
    /// What they said that waits for its turn, in order.
    said: VecDeque<Waiting>,
    /// Their mark among those at their table ([`Turns`]).
    mark: u64,
    line: Arc<Line>,
}

/// Something said that wasn't passed on yet.
#[derive(Debug)]
struct Waiting {
    came: u64,
    to: To,
    is_now: bool,
    line: Arc<str>,
    /// Let go once it was passed on, or is to reach nobody any more: that's what is waited for.
    _done: oneshot::Sender<()>,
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
    /// At most `most` tables with more than one person, which send `all_send` bytes a second
    /// together.
    pub fn new(most: usize, all_send: usize) -> Arc<Tables> {
        Tables::that_send(most, TABLE_SENDS, all_send)
    }

    fn that_send(most: usize, a_table_sends: usize, all_send: usize) -> Arc<Tables> {
        Arc::new(Tables {
            most,
            a_table_sends,
            held: Mutex::default(),
            turns: Mutex::new(Turns {
                tables: Vec::new(),
                sends: sends(all_send),
                reached: 0,
                came: 0,
                looks_again: false,
            }),
        })
    }

    /// `user`, called `name`, is at `table` with their `seat` until what's returned is
    /// dropped. Everybody there is told.
    pub fn come(
        self: &Arc<Tables>,
        table: GameTableId,
        seat: TableSeat,
        user: UserId,
        name: String,
    ) -> Result<AtTable, TooManyGames> {
        let mut held = lock(&self.held);
        let held = &mut *held;
        let there = held.tables.get(&table).cloned();
        let there = there.unwrap_or_else(|| Arc::new(Table::empty(self.a_table_sends)));
        let line = Arc::<Line>::default();
        let id = held.next;
        {
            let mut state = lock(&there.state);
            // Another connection of theirs, and whoever got up and is on their way out.
            let out = |p: &Person| {
                p.user == user || p.seat.number == seat.number || p.seat.over.is_cancelled()
            };
            let was_shared = state.people.len() > 1;
            let shared = state.people.iter().any(|p| !out(p));
            if shared && !was_shared && held.shared >= self.most {
                return Err(TooManyGames);
            }
            state.remove(out);
            state.people.push(Person {
                id,
                seat: seat.clone(),
                user,
                name,
                waits: Waits::new(MOST_WAITS),
                said: VecDeque::new(),
                mark: 0,
                line: line.clone(),
            });
            state.tell_who_is_here();
            held.shared = held.shared + usize::from(shared) - usize::from(was_shared);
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

    /// The connection `id` is gone from `table`, if it was still there.
    fn leave(&self, table: GameTableId, id: u64) {
        let mut held = lock(&self.held);
        let Some(there) = held.tables.get(&table).cloned() else {
            return;
        };
        let mut state = lock(&there.state);
        let was_shared = state.people.len() > 1;
        if !state.remove(|p| p.id == id) {
            return;
        }
        state.tell_who_is_here();
        held.shared -= usize::from(was_shared && state.people.len() < 2);
        if state.people.is_empty() {
            held.tables.remove(&table);
        }
    }

    /// Pass on all that may go at `now`. If something is left, how long until more may.
    fn go(&self, turns: &mut Turns, now: Instant) -> Option<Duration> {
        loop {
            // What only its own table's limit holds back holds up no other table.
            let mut wait: Option<Duration> = None;
            let mut first: Option<((u64, u64), Arc<Table>, usize)> = None;
            turns.tables.retain(|table| {
                let mut there = lock(&table.state);
                let Some(next) = there.next() else {
                    return false;
                };
                if let Some(longer) = there.sends.until(next.bytes, now) {
                    wait = Some(wait.map_or(longer, |wait| wait.min(longer)));
                    return true;
                }
                let mark = (there.mark + next.bytes as u64, next.came);
                if first.as_ref().is_none_or(|(lowest, ..)| mark < *lowest) {
                    first = Some((mark, table.clone(), next.bytes));
                }
                true
            });
            let Some((_, table, bytes)) = first else {
                return wait;
            };
            if let Some(longer) = turns.sends.wait_for(bytes, now) {
                return Some(wait.map_or(longer, |wait| wait.min(longer)));
            }
            let mut there = lock(&table.state);
            turns.reached = there.mark.max(turns.reached);
            there.mark += bytes as u64;
            // Somebody may have come or gone in between, so it's looked at again.
            if let Some(next) = there.next() {
                there.pass_on(&next, now);
            }
        }
    }

    /// Pass on what waits, as soon as it may go, until nothing does.
    async fn keep_going(self: Arc<Self>) {
        loop {
            let wait = {
                let mut turns = lock(&self.turns);
                let wait = self.go(&mut turns, Instant::now());
                turns.looks_again = wait.is_some();
                wait
            };
            let Some(wait) = wait else {
                return;
            };
            sleep(wait).await;
        }
    }

    /// How many tables somebody is connected to, and how many of them have more than one
    /// person (tests and diagnostics).
    pub fn count(&self) -> (usize, usize) {
        let held = lock(&self.held);
        (held.tables.len(), held.shared)
    }
}

/// So many bytes a second. As many messages as they like: each seat has its own limit for those.
fn sends(bytes: usize) -> Allowance {
    Allowance::of(Duration::from_secs(1), (1e9, bytes as f64))
}

impl Table {
    fn empty(sends_a_second: usize) -> Table {
        Table {
            state: Mutex::new(There {
                people: Vec::new(),
                sends: sends(sends_a_second),
                mark: 0,
                reached: 0,
            }),
        }
    }
}

impl Person {
    /// Whether they still are to hear, and to be heard. Their connection notices a moment later.
    fn is_here(&self) -> bool {
        !self.seat.over.is_cancelled() && !self.line.too_slow.is_cancelled()
    }

    /// Something for them. If too much waits, their connection is over, and what waited is let
    /// go now.
    fn hear(&mut self, put: impl FnOnce(&mut Waits<u8>) -> Result<(), TooMuch>) {
        if put(&mut self.waits).is_err() {
            self.line.too_slow.cancel();
        }
        self.line.something.notify_one();
    }
}

/// Whose turn it is at a table, and with what.
struct Next {
    /// Where they are among the people.
    from: usize,
    came: u64,
    /// What it takes to pass it on to all who hear it.
    bytes: usize,
}

impl There {
    /// Whether the one at `i` hears what the one at `from` says `to` somebody.
    fn hears(&self, i: usize, from: usize, to: To) -> bool {
        let person = &self.people[i];
        self.people[from].is_here()
            && person.is_here()
            && match to {
                To::All => i != from,
                To::Lead => self.people.iter().position(Person::is_here) == Some(i),
                To::Seat(seat) => person.seat.number == seat,
                // None sits at a table yet.
                To::Program => false,
            }
    }

    fn who_hears(&self, from: usize, to: To) -> impl Iterator<Item = usize> {
        (0..self.people.len()).filter(move |i| self.hears(*i, from, to))
    }

    /// Whose turn it is. What nobody is to hear is let go.
    fn next(&mut self) -> Option<Next> {
        let mut first: Option<(u64, Next)> = None;
        for from in 0..self.people.len() {
            while let Some(said) = self.people[from].said.front() {
                let bytes = self.who_hears(from, said.to).count() * said.line.len();
                let came = said.came;
                if bytes == 0 {
                    self.people[from].said.pop_front();
                    continue;
                }
                let mark = self.people[from].mark + bytes as u64;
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
        let Some(said) = self.people[next.from].said.pop_front() else {
            return;
        };
        self.sends.take(next.bytes, now);
        let who: Vec<_> = self.who_hears(next.from, said.to).collect();
        let person = &mut self.people[next.from];
        self.reached = person.mark.max(self.reached);
        person.mark += next.bytes as u64;
        let number = person.seat.number;
        for i in who {
            let line = said.line.clone();
            self.people[i].hear(|waits| match said.is_now {
                true => waits.now(number, line),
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
                other.waits.forget(&person.seat.number);
            }
        }
        !gone.is_empty()
    }

    fn tell_who_is_here(&mut self) {
        let Some(lead) = self.people.first().map(|p| p.seat.number) else {
            return;
        };
        let people = self.people.iter().map(|p| TablePersonDto {
            seat: p.seat.number,
            user_id: p.user,
            name: p.name.clone(),
        });
        let mut here = TableHere {
            me: 0,
            lead,
            people: people.collect(),
        };
        for person in &mut self.people {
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
        if self.put(&said, done, Instant::now()).is_some() {
            let looks = std::mem::replace(&mut lock(&self.tables.turns).looks_again, true);
            if !looks {
                tokio::spawn(self.tables.clone().keep_going());
            }
        }
        if !is_now {
            let _ = passed.await;
        }
    }

    /// Whether anybody else is at the table.
    pub fn has_company(&self) -> bool {
        lock(&self.there.state).people.len() > 1
    }

    /// `said` waits for its turn, and whatever may go at `now` goes. If something is left, how
    /// long until more may.
    fn put(&self, said: &Said, done: oneshot::Sender<()>, now: Instant) -> Option<Duration> {
        let from = Who::Seat(self.seat.number);
        let (to, is_now, heard) = match said {
            Said::Say { to, m } => (*to, false, Heard::Say { from, m: m.clone() }),
            Said::Now { m } => (To::All, true, Heard::Now { from, m: m.clone() }),
            _ => return None,
        };
        let mut waiting = Waiting {
            came: 0,
            to,
            is_now,
            line: heard.to_line().into(),
            _done: done,
        };
        let mut turns = lock(&self.tables.turns);
        {
            let mut there = lock(&self.there.state);
            let reached = there.reached;
            let me = there.people.iter_mut().find(|p| p.id == self.id)?;
            waiting.came = turns.came;
            if me.said.is_empty() {
                me.mark = me.mark.max(reached);
            }
            match me.said.iter_mut().find(|w| is_now && w.is_now) {
                Some(older) => older.line = waiting.line,
                None => me.said.push_back(waiting),
            }
        }
        turns.came += 1;
        if !turns.tables.iter().any(|t| Arc::ptr_eq(t, &self.there)) {
            let mut there = lock(&self.there.state);
            there.mark = there.mark.max(turns.reached);
            turns.tables.push(self.there.clone());
        }
        self.tables.go(&mut turns, now)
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
        let me = me.filter(|me| me.is_here());
        me.map(|me| me.waits.take(most)).unwrap_or_default()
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
    use yapp_web_game::link::talk::{LONGEST_NOW, LONGEST_SAY, Message};

    use super::*;

    /// Somebody at a table, their seat, and what they've heard.
    struct Player {
        at: AtTable,
        seat: CancellationToken,
        user: UserId,
    }

    fn seat(number: u8) -> TableSeat {
        TableSeat {
            number,
            over: CancellationToken::new(),
        }
    }

    fn comes(tables: &Arc<Tables>, table: GameTableId, number: u8) -> Player {
        let (seat, user) = (seat(number), UserId::new());
        let over = seat.over.clone();
        let at = tables
            .come(table, seat, user, format!("P{number}"))
            .unwrap();
        Player {
            at,
            seat: over,
            user,
        }
    }

    impl Player {
        /// They say it at `now`. If it may not go then, nobody hears it, and it's how long to
        /// wait.
        fn tries(&self, said: &Said, now: Instant) -> Result<(), Duration> {
            let wait = self.at.put(said, oneshot::channel().0, now);
            let mut there = lock(&self.at.there.state);
            let me = there.people.iter_mut().find(|p| p.id == self.at.id);
            // Somebody whose connection was replaced is there no more.
            me.into_iter().for_each(|me| me.said.clear());
            wait.map_or(Ok(()), Err)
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
        // Nobody's seat, and no program yet.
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
        let again = tables.come(table, seat(2), b.user, "P2".into()).unwrap();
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
        let more = || tables.come(ids[2], seat(2), UserId::new(), "P2".into());
        assert_eq!(more().unwrap_err(), TooManyGames);
        assert_eq!(tables.count(), (3, 2));
        // One more at a table that has two, and one who comes again, are no new table.
        let _third = comes(&tables, ids[1], 3);
        let _again = tables.come(ids[0], seat(2), first.user, "P2".into());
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
    #[tokio::test]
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
}
