//! What people say at a game's table (`games.table.v1`,
//! docs/plans/2026-12-25-networked-games.md): who is connected to each, and what waits for each
//! of them. Who may be there is the hub's to say ([`crate::hub::TableSeat`]), and talking to
//! the connections is in [`super::table_line`].
//!
//! The hub's lock is never held here. A table has a lock of its own, held for as long as it
//! takes to put a line in 15 queues: nothing is written to a connection, read from the database
//! or waited for under it. So one player's dead line fills that player's queue and no other.
//!
//! What may be sent in a second is limited, for each table and for all of them. Whoever has to
//! wait for that waits in turn ([`AtTable::pass`]): one message of each player's, and one of
//! each table's, so a large one isn't kept back by many small ones of others.
//!
//! What's said is in these queues and nowhere else: never read, stored or logged.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::Notify;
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
/// What all tables send in a second together. Ten people who walk are 88 KB/s, so [`MOST_TABLES`]
/// of those are 1.8 MB: this is twice that, no more than two tables that do all they can, and
/// 34 Mbit/s of a line that calls need too. Whoever runs the server can set another number.
pub const ALL_SEND: usize = 4 * 1024 * 1024;
/// The least of it that works: the longest message to a full table has to fit in one second.
pub const ALL_SEND_LEAST: usize = 256 * 1024;

/// What waits for its turn to be passed on. A newer one may take its place until then.
pub type Slot = Mutex<Option<Said>>;

/// All tables somebody is connected to.
#[derive(Debug)]
pub struct Tables {
    most: usize,
    a_table_sends: usize,
    held: Mutex<Held>,
    sends: Mutex<Allowance>,
    /// Held by whoever passes something on, first come, first served.
    turn: tokio::sync::Mutex<()>,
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
    /// As [`Tables::turn`], for those at this table.
    turn: tokio::sync::Mutex<()>,
}

#[derive(Debug)]
struct There {
    /// In the order they came: the first one leads.
    people: Vec<Person>,
    sends: Allowance,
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
    line: Arc<Line>,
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
            sends: Mutex::new(sends(all_send)),
            turn: tokio::sync::Mutex::default(),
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
            }),
            turn: tokio::sync::Mutex::default(),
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

impl There {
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
    /// Pass on what's in `slot`, the newest there is once it's their turn. It's their turn after
    /// those at this table who came before, and then after the tables that did.
    pub async fn pass(&self, slot: &Slot) {
        let _turn = self.there.turn.lock().await;
        // What only this table waits for holds up no other.
        while let Some(wait) = self.has_to_wait(slot, false) {
            sleep(wait).await;
        }
        let _turn = self.tables.turn.lock().await;
        while let Some(wait) = self.has_to_wait(slot, true) {
            sleep(wait).await;
        }
    }

    /// How long what's in `slot` has to wait. If it hasn't, and it's to `go`, it went.
    fn has_to_wait(&self, slot: &Slot, go: bool) -> Option<Duration> {
        let mut slot = lock(slot);
        let wait = self.say(slot.as_ref()?, go, Instant::now()).err();
        if go && wait.is_none() {
            *slot = None;
        }
        wait
    }

    /// Whether anybody else is at the table.
    pub fn has_company(&self) -> bool {
        lock(&self.there.state).people.len() > 1
    }

    /// Pass `said` on to whoever it's for, if it's to `go`, or only see whether the table would
    /// let it. If too much was sent just now, nobody got it, and this is how long to wait
    /// before trying again.
    fn say(&self, said: &Said, go: bool, now: Instant) -> Result<(), Duration> {
        let number = self.seat.number;
        let from = Who::Seat(number);
        let (to, heard) = match said {
            Said::Say { to, m } => (*to, Heard::Say { from, m: m.clone() }),
            Said::Now { m } => (To::All, Heard::Now { from, m: m.clone() }),
            _ => return Ok(()),
        };
        let is_now = heard.now_from().is_some();
        let line: Arc<str> = heard.to_line().into();
        let mut there = lock(&self.there.state);
        let there = &mut *there;
        if !there.people.iter().any(|p| p.id == self.id && p.is_here()) {
            return Ok(());
        }
        let lead = there.people.iter().find(|p| p.is_here()).map(|p| p.id);
        let is_for = |p: &Person| {
            p.is_here()
                && match to {
                    To::All => p.id != self.id,
                    To::Lead => Some(p.id) == lead,
                    To::Seat(seat) => p.seat.number == seat,
                    // None sits at a table yet.
                    To::Program => false,
                }
        };
        let hear_it = there.people.iter().filter(|p| is_for(p)).count();
        if hear_it == 0 {
            return Ok(());
        }
        let bytes = hear_it * line.len();
        if let Some(wait) = there.sends.until(bytes, now) {
            return Err(wait);
        }
        if !go {
            return Ok(());
        }
        if let Some(wait) = lock(&self.tables.sends).wait_for(bytes, now) {
            return Err(wait);
        }
        there.sends.take(bytes, now);
        for person in there.people.iter_mut().filter(|p| is_for(p)) {
            let line = line.clone();
            person.hear(|waits| match is_now {
                true => waits.now(number, line),
                false => waits.say(line),
            });
        }
        Ok(())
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
            assert_eq!(
                self.at.say(&Said::Say { to, m }, true, Instant::now()),
                Ok(())
            );
        }

        fn stands(&self, json: &str) {
            let m = Message::new(json).unwrap();
            assert_eq!(self.at.say(&Said::Now { m }, true, Instant::now()), Ok(()));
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
        let talks = &people[0].at;
        for _ in 0..fit {
            assert_eq!(talks.say(&said(To::All), true, start), Ok(()), "just below");
            people.iter().for_each(|p| drop(p.at.take(usize::MAX)));
        }
        let wait = talks.say(&said(To::All), true, start).unwrap_err();
        assert!(wait <= Duration::from_secs(1), "{wait:?}");
        assert_eq!(people[1].hears(), [""; 0], "nobody got it");
        // To one it still fits, and to all again after that wait.
        assert_eq!(talks.say(&said(To::Seat(2)), true, start), Ok(()));
        let later = start + wait * 2 + Duration::from_millis(20);
        assert_eq!(talks.say(&said(To::All), true, later), Ok(()));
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
        let slot = |size: usize| {
            let m = Message::new(&format!("\"{}\"", "x".repeat(size - 2))).unwrap();
            Mutex::new(Some(Said::Say { to: To::All, m }))
        };
        let small = crowd.iter().map(|one| async {
            loop {
                one.at.pass(&slot(500)).await;
                drop(one.at.take(usize::MAX));
                tokio::task::yield_now().await;
            }
        });
        let start = Instant::now();
        let one = async {
            // Whatever could go at once is gone by then.
            sleep(Duration::from_millis(300)).await;
            large.at.pass(&slot(LONGEST_SAY)).await;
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
        assert!(took.is_some_and(|t| t < Duration::from_secs(3)), "{took:?}");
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
        let goes = |n: usize, at| two[n % 2][0].at.say(&said, true, at);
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
}
