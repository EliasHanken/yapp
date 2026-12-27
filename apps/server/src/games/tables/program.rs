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
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio::sync::{Notify, Semaphore};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use yapp_domain::{AppId, ChannelId, GameId, GamePlayerId, ProgramTableId, UserId, WorkspaceId};
use yapp_protocol::game_program::{ProgramHears, ProgramPersonDto, ProgramSays, ProgramTo};
use yapp_protocol::game_tables::MOST_AT_A_TABLE;
use yapp_web_game::link::talk::{Allowance, Heard, LONGEST_HEARD_LINE, Message, To, Who};
use yapp_web_game::waits::{TooMuch, Waits};

use super::{Done, Speaker, Table, Tables, There, Voice, Waiting, lock};

/// What a program sends in a second to all it serves, in bytes: the longest message to a full
/// table. As many bytes again for what's read and reaches nobody.
pub const PROGRAM_SENDS: usize = MOST_AT_A_TABLE * LONGEST_HEARD_LINE;
/// How many messages it says in a second, however short: thirty for each table there can be.
pub const PROGRAM_SAYS: f64 = 600.0;
/// What it sends to one seat in a second, and at once.
const TO_ONE_SEAT: usize = 256 * 1024;
const AT_ONCE_TO_ONE_SEAT: Duration = Duration::from_secs(4);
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

/// A game's program, while it's connected.
pub struct Program {
    pub served: Served,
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
    /// `served`'s program came, with `token`. It's at no table until it's said which it may
    /// serve ([`Program::serves`]). One that was there before goes.
    pub fn program_comes(
        self: &Arc<Tables>,
        served: Served,
        bot: UserId,
        token: String,
    ) -> ProgramHere {
        let program = Arc::new(Program {
            served,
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
            over: CancellationToken::new(),
            why: OnceLock::new(),
        });
        let before = lock(&self.held).programs.insert(served, program.clone());
        if let Some(before) = before {
            before.goes(ProgramOver::Replaced);
        }
        ProgramHere(program)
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
            let was_shared = there.is_shared();
            match (is_there, may && self.is_here()) {
                // As many games go on as the server carries: it's looked at again soon.
                (false, true) if !was_shared && held.shared >= self.tables.most => continue,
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
                    }
                    there.tell_people();
                }
                (true, true) | (false, false) => continue,
            }
            held.shared = held.shared + usize::from(there.is_shared()) - usize::from(was_shared);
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

    /// Tell it to forget `players`, those it wasn't told of yet.
    pub fn is_to_forget(&self, players: impl IntoIterator<Item = GamePlayerId>) {
        for player in players {
            if lock(&self.forgets).insert(player) {
                self.hears_later(line(&ProgramHears::Forget { player }));
            }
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

    /// How many it was told to forget and hasn't yet.
    pub fn still_to_forget(&self) -> usize {
        lock(&self.forgets).len()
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
            let program = tables.program_comes(served, UserId::new(), "token".into());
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

    #[test]
    fn one_person_and_the_program_are_traffic_like_two_people() {
        let night = Night::new(Tables::new(1, ALL_SEND));
        let [one, other] = [(); 2].map(|()| GameTableId::new());
        let first = night.comes(one, 1);
        let _second = night.comes(other, 1);
        assert_eq!(night.tables.count(), (2, 0));
        night.serves_all();
        assert_eq!(
            night.tables.count(),
            (2, 1),
            "as many as the server carries"
        );
        assert_eq!(night.its_tables().len(), 1);
        // Nor can two people share the other one.
        let is_first = night.its_tables() == [lock(&first.at.there.state).id];
        let without = if is_first { other } else { one };
        let who = who(2, UserId::new());
        let more = night.tables.come(without, night.of.clone(), who);
        assert_eq!(more.unwrap_err(), TooManyGames);
        night.program.goes(ProgramOver::Revoked);
        assert_eq!(night.tables.count(), (2, 0));
        drop(first);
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
        // To one seat: a megabyte at once, and then 256 KB a second.
        let later = Duration::from_secs(10);
        let fits = 1024 * 1024 / line;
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
    #[tokio::test]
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

    /// Only so much of what it says waits for a turn. Then nothing more is read from it.
    #[tokio::test]
    async fn only_so_much_of_what_it_says_waits() {
        let night = Night::new(Tables::that_send(MOST_TABLES, 1, ALL_SEND));
        let _ada = night.comes(GameTableId::new(), 1);
        night.serves_all();
        let taken = (0..1000).take_while(|_| night.says(ProgramTo::All, &message(1000)));
        assert_eq!(taken.count(), MAY_WAIT_FOR_ITS_TURN / 1031);
        // Of where things stand only the newest does.
        let (table, m) = (night.its_tables()[0], message(1000));
        let now = night.program.pass(ProgramSays::Now { table, m });
        assert!(now.now_or_never().is_some());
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
        night.program.is_to_forget([GamePlayerId::random()]);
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
