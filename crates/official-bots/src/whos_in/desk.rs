//! The open games of one workspace: people's answers as they come, kept in the bot's
//! storage before they're acknowledged, and [`Desk::keep`], which does everything that
//! happens by itself.
//!
//! - **Answers** to one game are taken one at a time, so the last place goes to one. Many
//!   at once are kept with one write.
//! - **The keeper** is one task a workspace. It alone changes cards and sends messages, so
//!   nothing is said twice; a message is noted in storage before it's sent, under an id
//!   the server takes once, so a restart in between doesn't say it twice either.
//! - **A card shows what's true within seconds.** Cards change one every [`PACE`] in a
//!   workspace, taking turns: the server allows 30 writes a minute, and the messages need
//!   some of them.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokio::sync::{Notify, watch};
use tokio::time::Instant;
use yapp_bot::types::{ChannelId, MessageId, UserId};
use yapp_bot::{Message, Result};

use super::game::{Answer, Game, Person, Refused};
use super::server::{Server, Trouble};
use super::words;

/// Between two changes of cards in one workspace.
const PACE: Duration = Duration::from_secs(3);
/// Between two looks at whether people are still there: nothing tells the bot.
const LOOK_EVERY: Duration = Duration::from_secs(2 * 60);
/// How long an answer waits for storage before it's acknowledged anyway: it counts, and
/// the keeper stores it.
const KEEP_WITHIN: Duration = Duration::from_secs(2);
/// Open games at once: one person's, and a workspace's.
pub const MOST_OF_ONE: usize = 3;
pub const MOST: usize = 20;
/// How often one person is told no, privately: each time is a message.
const TELL_EVERY: Duration = Duration::from_secs(10);
/// Where the list of open games is kept.
const INDEX: &str = "games";

/// A game as it's kept: the card it's on, and the game.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Kept {
    channel: ChannelId,
    message: MessageId,
    game: Game,
}

impl Kept {
    fn key(message: MessageId) -> String {
        format!("game:{message}")
    }
}

/// One open game.
struct Table {
    channel: ChannelId,
    message: MessageId,
    live: Mutex<Live>,
    /// The version in storage. Held while writing, so versions land in order.
    stored: tokio::sync::Mutex<u64>,
}

struct Live {
    game: Game,
    /// Counts changes.
    version: u64,
    /// What the card says; none when the bot doesn't know (it just started).
    shown: Option<Message>,
    /// When people were last looked at; none is due now.
    looked: Option<Instant>,
    /// It's over: nothing is kept of it any more.
    ended: bool,
}

impl Table {
    fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Change the game, noting that it changed.
    fn change(&self, change: impl FnOnce(&mut Game) -> bool) {
        let mut live = self.live();
        if change(&mut live.game) {
            live.version += 1;
        }
    }
}

pub struct Desk<S> {
    pub server: S,
    open: Mutex<BTreeMap<MessageId, Arc<Table>>>,
    /// Held while a game is added or removed, so limits hold and the list is right.
    listing: tokio::sync::Mutex<()>,
    /// The list in storage isn't what's open.
    unlisted: AtomicBool,
    /// Something changed: the keeper looks again.
    changed: Notify,
    /// The games from before are here.
    ready: watch::Sender<bool>,
    told: Mutex<HashMap<UserId, Instant>>,
}

impl<S: Server> Desk<S> {
    pub fn new(server: S) -> Desk<S> {
        Desk {
            server,
            open: Mutex::default(),
            listing: tokio::sync::Mutex::new(()),
            unlisted: AtomicBool::new(false),
            changed: Notify::new(),
            ready: watch::Sender::new(false),
            told: Mutex::default(),
        }
    }

    fn open(&self) -> MutexGuard<'_, BTreeMap<MessageId, Arc<Table>>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tables(&self) -> Vec<Arc<Table>> {
        self.open().values().cloned().collect()
    }

    /// All of them, going round from the one after `last`.
    fn tables_after(&self, last: Option<MessageId>) -> Vec<Arc<Table>> {
        let mut tables = self.tables();
        let first = tables.partition_point(|t| Some(t.message) <= last);
        tables.rotate_left(first);
        tables
    }

    /// Whether the games from before are here, waiting a moment if they aren't yet.
    async fn is_ready(&self) -> bool {
        let mut ready = self.ready.subscribe();
        let ready = ready.wait_for(|ready| *ready);
        tokio::time::timeout(KEEP_WITHIN, ready).await.is_ok()
    }

    // ---- what people do --------------------------------------------------------------

    /// Room for one more game of `asker`'s, or why there's none.
    pub async fn room(&self, asker: UserId) -> Result<Room<'_, S>, String> {
        if !self.is_ready().await {
            return Err(words::STARTING.into());
        }
        let hold = self.listing.lock().await;
        let now = self.server.now();
        let tables = self.tables();
        let open = || tables.iter().filter(|t| t.live().game.open(now));
        if open().filter(|t| t.live().game.asker == asker).count() >= MOST_OF_ONE {
            return Err(format!(
                "You have {MOST_OF_ONE} open already. Cancel one, or wait until it's over."
            ));
        }
        if open().count() >= MOST {
            return Err(format!(
                "There are {MOST} open here already. Try again when one is over."
            ));
        }
        Ok(Room { desk: self, hold })
    }

    /// `who` pressed `answer` on card `message`. What to tell them privately, if anything:
    /// that it counted shows on the card.
    pub async fn answer(
        &self,
        message: MessageId,
        who: Person,
        answer: Answer,
    ) -> Option<&'static str> {
        let id = who.id;
        self.press(message, id, |game, now| game.answer(who, answer, now))
            .await
    }

    /// `who` pressed Cancel on card `message`.
    pub async fn cancel(&self, message: MessageId, who: UserId) -> Option<&'static str> {
        self.press(message, who, |game, now| game.cancel(who, now))
            .await
    }

    async fn press(
        &self,
        message: MessageId,
        who: UserId,
        change: impl FnOnce(&mut Game, OffsetDateTime) -> Result<bool, Refused>,
    ) -> Option<&'static str> {
        if !self.is_ready().await {
            return self.tell(who, words::STARTING);
        }
        let Some(table) = self.open().get(&message).cloned() else {
            return self.tell(who, words::OVER);
        };
        let changed = {
            let mut live = table.live();
            let changed = change(&mut live.game, self.server.now());
            if changed == Ok(true) {
                live.version += 1;
            }
            changed
        };
        match changed {
            Ok(false) => None,
            Ok(true) => {
                if let Err(trouble) = self.keep_soon(&table).await {
                    tracing::warn!(?trouble, "who's in: an answer isn't stored yet");
                }
                self.changed.notify_one();
                None
            }
            Err(refused) => self.tell(
                who,
                match refused {
                    Refused::Over => words::OVER,
                    Refused::Full => words::FULL,
                    Refused::FullOfMaybes => words::FULL_OF_MAYBES,
                    Refused::NotYours => words::NOT_YOURS,
                },
            ),
        }
    }

    /// `what`, unless `who` was told something a moment ago: one person pressing on can't
    /// use up what the bot may send.
    fn tell(&self, who: UserId, what: &'static str) -> Option<&'static str> {
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        told.retain(|_, at| at.elapsed() < TELL_EVERY);
        told.insert(who, Instant::now()).is_none().then_some(what)
    }

    // ---- storage ---------------------------------------------------------------------

    /// Store `table`'s game, giving up after a moment: the keeper goes on.
    async fn keep_soon(&self, table: &Table) -> Result<(), Trouble> {
        tokio::time::timeout(KEEP_WITHIN, self.store(table))
            .await
            .unwrap_or(Err(Trouble::Later(KEEP_WITHIN)))
    }

    /// Store `table`'s game as it is now, unless it's stored already.
    async fn store(&self, table: &Table) -> Result<(), Trouble> {
        let mut stored = table.stored.lock().await;
        let (game, version) = {
            let live = table.live();
            if live.ended || live.version == *stored {
                return Ok(());
            }
            (live.game.clone(), live.version)
        };
        let kept = Kept {
            channel: table.channel,
            message: table.message,
            game,
        };
        self.server.store(&Kept::key(table.message), &kept).await?;
        *stored = version;
        Ok(())
    }

    /// Store which games are open. `_hold` is [`Self::listing`]'s.
    async fn list(&self, _hold: &tokio::sync::MutexGuard<'_, ()>) -> Result<(), Trouble> {
        self.unlisted.store(true, Ordering::Relaxed);
        let ids: Vec<MessageId> = self.open().keys().copied().collect();
        self.server.store(INDEX, &ids).await?;
        self.unlisted.store(false, Ordering::Relaxed);
        Ok(())
    }

    /// Take up the games from before.
    async fn load(&self) -> Result<(), Trouble> {
        let ids: Vec<MessageId> = self.server.stored(INDEX).await?.unwrap_or_default();
        for id in &ids {
            let kept = match self.server.stored::<Kept>(&Kept::key(*id)).await {
                Ok(kept) => kept,
                Err(yapp_bot::Error::Decode(e)) => {
                    tracing::warn!(error = e, "who's in: a stored game that can't be read");
                    None
                }
                Err(e) => return Err(e.into()),
            };
            match kept {
                Some(kept) => self.seat(kept.channel, kept.message, kept.game, None, 1),
                None => self.unlisted.store(true, Ordering::Relaxed),
            }
        }
        Ok(())
    }

    /// `game` is open on card `message`, which shows `shown`; `stored` is 1 if it's in
    /// storage, 0 if not yet.
    fn seat(
        &self,
        channel: ChannelId,
        message: MessageId,
        game: Game,
        shown: Option<Message>,
        stored: u64,
    ) {
        let looked = shown.is_some().then(Instant::now);
        let table = Table {
            channel,
            message,
            live: Mutex::new(Live {
                game,
                version: 1,
                shown,
                looked,
                ended: false,
            }),
            stored: tokio::sync::Mutex::new(stored),
        };
        self.open().insert(message, Arc::new(table));
    }

    /// Nothing is left to do about `table`'s game: keep nothing of it.
    async fn end(&self, table: &Table) -> Result<(), Trouble> {
        let hold = self.listing.lock().await;
        {
            // Whoever is storing it finishes first, and nobody starts after.
            let _stored = table.stored.lock().await;
            self.server.forget(&Kept::key(table.message)).await?;
            table.live().ended = true;
        }
        self.open().remove(&table.message);
        self.list(&hold).await
    }

    // ---- what happens by itself ------------------------------------------------------

    /// Keep the games, until dropped.
    pub async fn keep(self: Arc<Self>) {
        let mut wait = Duration::from_secs(1);
        while let Err(trouble) = self.load().await {
            tracing::info!(?trouble, "who's in: can't read the open games yet");
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(Duration::from_secs(30));
        }
        self.ready.send_replace(true);
        let mut turn = Turn::default();
        loop {
            let (next, held) = self.round(&mut turn).await;
            if held {
                // The server asked for patience: nothing hurries it.
                tokio::time::sleep(next).await;
                continue;
            }
            tokio::select! {
                () = tokio::time::sleep(next) => {}
                () = self.changed.notified() => {}
            }
        }
    }

    /// Do what's due, and change at most one card. How long until there's more, and
    /// whether to wait that long whatever happens.
    async fn round(&self, turn: &mut Turn) -> (Duration, bool) {
        if self.unlisted.load(Ordering::Relaxed) {
            let hold = self.listing.lock().await;
            if let Err(Trouble::Later(wait)) = self.list(&hold).await {
                return (wait, true);
            }
        }
        let mut next = LOOK_EVERY;
        for table in self.tables_after(turn.stuck) {
            match self.tend(&table).await {
                Ok(until) => next = next.min(until),
                Err(Trouble::Later(wait)) => {
                    // The others go first next time.
                    turn.stuck = Some(table.message);
                    return (wait, true);
                }
                Err(Trouble::Gone) => {
                    if let Err(Trouble::Later(wait)) = self.end(&table).await {
                        return (wait, true);
                    }
                }
                Err(Trouble::Never) => {}
            }
        }
        let pace = turn.pace();
        if !pace.is_zero() {
            // Look again when a card may change, if one has to.
            let waits = self.tables().iter().any(|t| self.outdated(t).is_some());
            return (if waits { next.min(pace) } else { next }, false);
        }
        let Some(table) = self.next_outdated(turn.last) else {
            return (next, false);
        };
        turn.took(table.message);
        match self.show(&table).await {
            Err(Trouble::Later(wait)) => (wait, true),
            Err(Trouble::Gone) => match self.end(&table).await {
                Err(Trouble::Later(wait)) => (wait, true),
                _ => (Duration::ZERO, false),
            },
            // Another may be waiting.
            _ => (next.min(PACE), false),
        }
    }

    /// Everything about one game but its card's turn. How long until there's more.
    async fn tend(&self, table: &Table) -> Result<Duration, Trouble> {
        let due_look = |live: &Live| live.looked.is_none_or(|at| at.elapsed() >= LOOK_EVERY);
        if due_look(&table.live()) {
            self.look(table).await?;
        }
        self.store(table).await?;
        let now = self.server.now();
        let to_say = {
            let live = table.live();
            live.game.due(now).is_some() || live.game.unsent(now).is_some()
        };
        if to_say {
            self.say(table).await?;
        }
        let now = self.server.now();
        let (open, next) = {
            let live = table.live();
            (live.game.open(now), live.game.next(now))
        };
        if !open {
            // Its last word, then nothing is kept of it.
            self.show(table).await?;
            self.end(table).await?;
            return Ok(LOOK_EVERY);
        }
        Ok(Duration::try_from(next - now)
            .unwrap_or_default()
            .max(Duration::from_millis(1)))
    }

    /// Leave out whoever can't see the game any more.
    async fn look(&self, table: &Table) -> Result<(), Trouble> {
        let people = table.live().game.people();
        // Nobody at all is worth asking too: it says whether the bot can see the channel.
        let there = self.server.readers(table.channel, &people).await?;
        // Someone who answered meanwhile wasn't asked about.
        let gone: Vec<UserId> = people.into_iter().filter(|p| !there.contains(p)).collect();
        table.live().looked = Some(Instant::now());
        table.change(|game| {
            let stay: Vec<UserId> = (game.people().into_iter())
                .filter(|p| !gone.contains(p))
                .collect();
            game.only(&stay)
        });
        Ok(())
    }

    /// Send the message that's due: once it's certain who is still there and that the
    /// card is too, noted before it goes out.
    async fn say(&self, table: &Table) -> Result<(), Trouble> {
        self.look(table).await?;
        self.show(table).await?;
        let now = self.server.now();
        table.change(
            |game| match game.unsent(now).is_none().then(|| game.due(now)).flatten() {
                Some(kind) => {
                    game.say(kind, now);
                    true
                }
                None => false,
            },
        );
        self.store(table).await?;
        let sending = {
            let live = table.live();
            (live.game.unsent(now)).map(|s| (s.id, words::telling(&live.game, s.kind, now)))
        };
        // Someone left, and it's one short again.
        let Some((id, message)) = sending else {
            return Ok(());
        };
        match self.server.post_once(table.channel, id, message).await {
            Ok(()) => {}
            Err(e) => match Trouble::from(e) {
                Trouble::Never => tracing::warn!("who's in: the server refused a message"),
                trouble => return Err(trouble),
            },
        }
        table.change(|game| {
            game.sent();
            true
        });
        self.store(table).await
    }

    /// What `table`'s card should say, if it says something else.
    fn outdated(&self, table: &Table) -> Option<Message> {
        let live = table.live();
        let new = words::message(&live.game, self.server.now());
        (live.shown.as_ref() != Some(&new)).then_some(new)
    }

    /// The first table after `last`, going round, whose card is outdated.
    fn next_outdated(&self, last: Option<MessageId>) -> Option<Arc<Table>> {
        (self.tables_after(last).into_iter()).find(|t| self.outdated(t).is_some())
    }

    /// Make `table`'s card say what's true, if it doesn't.
    async fn show(&self, table: &Table) -> Result<(), Trouble> {
        let Some(new) = self.outdated(table) else {
            return Ok(());
        };
        let edited = self.server.edit(table.channel, table.message, new.clone());
        match edited.await.map_err(Trouble::from) {
            Err(Trouble::Never) => {
                tracing::warn!("who's in: the server refused a card");
            }
            other => other?,
        }
        table.live().shown = Some(new);
        Ok(())
    }

    /// The phase of the game on `message`, while it's open here.
    #[cfg(test)]
    pub fn phase(&self, message: MessageId) -> Option<super::game::Phase> {
        let table = self.open().get(&message).cloned()?;
        let phase = table.live().game.phase(self.server.now());
        Some(phase)
    }
}

/// Room for a game that's about to be asked.
pub struct Room<'a, S> {
    desk: &'a Desk<S>,
    hold: tokio::sync::MutexGuard<'a, ()>,
}

impl<S: Server> Room<'_, S> {
    /// `game` was asked on card `message`, which shows `shown`.
    pub async fn take(self, channel: ChannelId, message: MessageId, game: Game, shown: Message) {
        let desk = self.desk;
        desk.seat(channel, message, game, Some(shown), 0);
        // The list first: a game on it that isn't there is left out, one that's there
        // and not on it would stay for ever.
        let listed = desk.list(&self.hold).await;
        let table = desk.open().get(&message).cloned();
        if let Some(table) = table
            && let Err(trouble) = listed.and(desk.store(&table).await)
        {
            tracing::warn!(?trouble, "who's in: a new game isn't stored yet");
        }
        desk.changed.notify_one();
    }
}

/// Whose card changed last, and when; and which game held up the last round.
#[derive(Default)]
struct Turn {
    last: Option<MessageId>,
    at: Option<Instant>,
    stuck: Option<MessageId>,
}

impl Turn {
    /// How long until the next card may change.
    fn pace(&self) -> Duration {
        self.at
            .map_or(Duration::ZERO, |at| PACE.saturating_sub(at.elapsed()))
    }

    fn took(&mut self, message: MessageId) {
        self.last = Some(message);
        self.at = Some(Instant::now());
    }
}
