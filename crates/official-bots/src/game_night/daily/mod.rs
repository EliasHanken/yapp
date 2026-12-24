//! `/daily`: results of daily puzzles, played wherever they're played and pasted here. The
//! channel sees one card a puzzle, which changes with each result.
//!
//! - [`paste`]: reading a result. No game is known; the squares aren't kept.
//! - [`book`]: one game in one channel: which day it is, and who's ahead.
//! - [`shelf`]: which games there are.
//!
//! Nothing is remembered between two pastes but what's in the bot's storage, so a restart
//! loses nothing. A result is kept first and shown then. If the card can't change just now,
//! [`Daily::keep`] does it soon. It also forgets, once a day, what's too old and who left.
//!
//! A moderator takes a game away by deleting its card: a rude name would come back with the
//! next result otherwise.

mod book;
mod paste;
mod shelf;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use yapp_bot::types::{ChannelId, MessageId, UserId};
use yapp_bot::{Card, Message};

use super::desk::read;
use super::scores::counted;
use super::share::{List, Shares};
use super::words;
use crate::kit::server::{Server, Trouble};
use book::{Book, Refused, Standing, won_last_week};
use paste::{Found, Pasted, Unread};
use shelf::{NoRoom, REMOVED, Removed, SHELF, Shelf};

/// How long a change of the card may take before the person is answered without it: they
/// must be within three seconds.
const AT_ONCE: Duration = Duration::from_millis(1200);
/// The longest to wait before trying a card again.
const TRY_AGAIN: Duration = Duration::from_secs(60);
const A_DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// Between two games that are tidied up, so people who paste get their turn.
const BETWEEN: Duration = Duration::from_secs(2);
/// How many people one question about who can read a channel may name.
const ASK: usize = 100;
/// Games `/daily` lists, those played last.
const LISTED: usize = 3;
/// Lines the list may have about people, and people on it: within what a card holds.
const PEOPLE_LINES: usize = 26;
const PEOPLE: usize = 100;

pub struct Daily<S> {
    server: S,
    shares: Arc<Shares>,
    /// Held while results change, and until a new card is in its place: of two results at
    /// once the second finds the first one's card.
    books: tokio::sync::Mutex<()>,
    due: Mutex<VecDeque<Due>>,
    added: Notify,
}

/// A card that doesn't show the last results yet.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Due {
    channel: ChannelId,
    /// Where its game is kept.
    key: String,
    number: i32,
}

/// What came of a result that counts.
pub enum Taken<'a, S> {
    /// It's on the card in the channel, or will be soon.
    OnCard,
    /// It needs a new card.
    Post(Box<Post<'a, S>>),
}

/// A new card, about to be posted.
pub struct Post<'a, S> {
    /// What to post.
    pub message: Message,
    daily: &'a Daily<S>,
    _hold: tokio::sync::MutexGuard<'a, ()>,
    key: String,
    book: Book,
    number: i32,
}

impl<S: Server> Post<'_, S> {
    /// It was posted as `message`.
    pub async fn posted(mut self, message: MessageId) {
        let server = &self.daily.server;
        self.daily.shares.count_post();
        self.book.set_card(self.number, Some(message), server.now());
        if server.store(&self.key, &self.book).await.is_err() {
            // The next result gets a card of its own then.
            tracing::debug!("game night: can't keep where a daily card is");
        }
    }
}

impl<S: Server> Daily<S> {
    pub fn new(server: S, shares: Arc<Shares>) -> Daily<S> {
        Daily {
            server,
            shares,
            books: tokio::sync::Mutex::new(()),
            due: Mutex::default(),
            added: Notify::new(),
        }
    }

    /// `who` pasted `text` in `channel`: count the result in it, or say why not.
    pub async fn paste(
        &self,
        who: UserId,
        channel: ChannelId,
        text: &str,
    ) -> Result<Taken<'_, S>, &'static str> {
        let found = paste::read(text).map_err(|why| match why {
            Unread::None => words::NO_RESULT,
            Unread::Several => words::ONE_AT_A_TIME,
        })?;
        if !self.shares.paste(who) {
            return Err(words::PASTED_A_LOT);
        }
        let hold = self.books.lock().await;
        let now = self.server.now();
        let before: Option<Shelf> = read(&self.server, SHELF).await.map_err(not_kept)?;
        let before = before.unwrap_or_default();
        let pasted = (self.which(found, channel, &before).await).map_err(not_kept)?;
        let number = i32::try_from(pasted.number).map_err(|_| words::NO_RESULT)?;
        let removed: Option<Removed> = read(&self.server, REMOVED).await.map_err(not_kept)?;
        let removed = removed.unwrap_or_default();
        if removed.has(channel, &pasted.name, now.date()) {
            return Err(words::TAKEN_AWAY);
        }
        let mut shelf = before.clone();
        let entry = shelf
            .take(channel, &pasted.name, who, now.date(), &removed)
            .map_err(|why| match why {
                NoRoom::ForYou => words::STARTED_ENOUGH,
                NoRoom::ForMore => words::NO_ROOM_FOR_A_GAME,
            })?;
        let key = entry.key();
        let kept: Option<Book> = read(&self.server, &key).await.map_err(not_kept)?;
        let kept = kept.filter(|b| b.is_of(channel, &entry.name));
        let mut book = (kept.clone()).unwrap_or_else(|| Book::new(channel, &entry.name));

        let new = match book.paste(who, &pasted, now) {
            Ok(()) => true,
            // There, but maybe not on a card that people see.
            Err(Refused::Same) => false,
            Err(why) => {
                // What it says about the day counts all the same.
                if kept.is_some_and(|kept| kept != book)
                    && self.server.store(&key, &book).await.is_err()
                {
                    tracing::debug!("game night: can't keep what day someone says it is");
                }
                return Err(said(why));
            }
        };
        let card = book.card(number, now);
        // Everyone's share is only for what counts or needs a new card. Nobody else takes
        // from it meanwhile: the books are held.
        let counts = new || card.is_none();
        if counts && !self.shares.has_room_for_a_result() {
            return Err(words::MANY_RESULTS);
        }
        // Asked first: once a result is kept, it's shown.
        let there = self.readers(channel, book.people()).await;
        let there = there.map_err(not_kept)?;
        book.keep_only(&there);
        if shelf != before {
            for old in shelf.left_since(&before) {
                self.server.forget(&old).await.map_err(not_kept)?;
            }
            self.server.store(SHELF, &shelf).await.map_err(not_kept)?;
        }
        if kept.as_ref() != Some(&book) {
            self.server.store(&key, &book).await.map_err(not_kept)?;
        }
        if counts {
            self.shares.count_result();
        }

        // A new card brings the name back, so look whether the last one was deleted: that
        // only shows by changing it, to what it says already.
        let last = match (card, kept) {
            (Some(card), _) => Some((number, card, book.message(number, &there))),
            (None, Some(mut kept)) => {
                kept.turn(now);
                let last = kept.last_card();
                last.map(|(n, card)| (n, card, kept.message(n, &there)))
            }
            (None, None) => None,
        };
        let changed = match last {
            Some((number, card, message)) => {
                let due = Due {
                    channel,
                    key: key.clone(),
                    number,
                };
                self.change_now(due, card, message).await
            }
            None => Changed::Never,
        };
        match (changed, card) {
            (Changed::Gone(due), _) => {
                if self.take_away(&key).await.is_err() {
                    // Its card is still gone when the keeper tries it.
                    self.owe(due);
                }
                Err(words::TAKEN_AWAY)
            }
            (Changed::Done | Changed::Soon, Some(_)) if new => Ok(Taken::OnCard),
            (Changed::Done | Changed::Soon, Some(_)) => Err(words::SAME_RESULT),
            // No card, one too far up, or one that can't be changed.
            _ => Ok(Taken::Post(Box::new(Post {
                message: book.message(number, &there),
                daily: self,
                _hold: hold,
                key,
                book,
                number,
            }))),
        }
    }

    /// The reading of `found` that people in `channel` play, if one can tell; the first one
    /// otherwise.
    async fn which(
        &self,
        found: Found,
        channel: ChannelId,
        shelf: &Shelf,
    ) -> Result<Pasted, Trouble> {
        let Some(or) = found.or else {
            return Ok(found.pasted);
        };
        for reading in [&found.pasted, &or] {
            let Some(game) = shelf.find(channel, &reading.name) else {
                continue;
            };
            let book: Option<Book> = read(&self.server, &game.key()).await?;
            let book = book.filter(|b| b.is_of(channel, &game.name));
            if book.is_some_and(|b| b.is_on(reading, self.server.now())) {
                return Ok(reading.clone());
            }
        }
        Ok(found.pasted)
    }

    /// Change a card now if there's room for it and the server is quick, or soon.
    async fn change_now(&self, due: Due, card: MessageId, new: Message) -> Changed {
        let change = self.change(due.channel, card, new);
        match tokio::time::timeout(AT_ONCE, change).await {
            Ok(Ok(())) => Changed::Done,
            Ok(Err(Trouble::Gone)) => Changed::Gone(due),
            Ok(Err(Trouble::Never)) => Changed::Never,
            Ok(Err(Trouble::Later(_))) | Err(_) => {
                self.owe(due);
                Changed::Soon
            }
        }
    }

    /// Where the games of `channel` stand, for `who` to have posted; or why not.
    pub async fn standings(
        &self,
        who: UserId,
        channel: ChannelId,
    ) -> Result<Message, &'static str> {
        let now = self.server.now();
        let shelf: Option<Shelf> = read(&self.server, SHELF).await.map_err(not_read)?;
        let shelf = shelf.unwrap_or_default();
        let entries = shelf.here(channel);
        let mut books = Vec::new();
        for entry in entries.iter().take(LISTED) {
            let book: Option<Book> = read(&self.server, &entry.key()).await.map_err(not_read)?;
            if let Some(mut book) = book.filter(|b| b.is_of(channel, &entry.name)) {
                book.turn(now);
                self.look_at_card(channel, &entry.key(), &book);
                books.push(book);
            }
        }
        let mut people: Vec<UserId> = books.iter().flat_map(Book::people).collect();
        people.sort_unstable();
        people.dedup();
        let there = self.readers(channel, people).await.map_err(not_read)?;
        let games = books.iter().map(|b| Game::of(b, &there, now));
        let games: Vec<Game> = games.filter(|g| !g.is_empty()).collect();
        if games.is_empty() {
            return Err(words::NO_DAILY);
        }
        if !self.shares.list(who, channel, List::Daily) {
            return Err(words::SCORES_ABOVE);
        }
        self.shares.count_post();
        Ok(list(&games, entries.len().saturating_sub(LISTED)))
    }

    /// Which of `people` can still read `channel`, however many they are.
    async fn readers(
        &self,
        channel: ChannelId,
        people: Vec<UserId>,
    ) -> Result<Vec<UserId>, Trouble> {
        let mut there = Vec::new();
        for some in people.chunks(ASK) {
            there.extend(self.server.readers(channel, some).await?);
        }
        Ok(there)
    }

    /// Change a card, if there's room for it now. Games that are being played go first.
    async fn change(
        &self,
        channel: ChannelId,
        card: MessageId,
        new: Message,
    ) -> Result<(), Trouble> {
        (self.shares.change(channel, false)).map_err(Trouble::Later)?;
        Ok(self.server.edit(channel, card, new).await?)
    }

    // ---- cards that couldn't change at once ------------------------------------------

    fn due(&self) -> MutexGuard<'_, VecDeque<Due>> {
        self.due.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Have [`Self::keep`] change a card: once, however many results wait for it.
    fn owe(&self, card: Due) {
        let mut due = self.due();
        if !due.contains(&card) {
            due.push_back(card);
        }
        self.added.notify_one();
    }

    /// Change the cards that couldn't at once, and tidy up once a day, until dropped.
    pub async fn keep(self: Arc<Self>) {
        tokio::join!(self.keep_cards(), self.keep_tidy());
    }

    async fn keep_cards(&self) {
        loop {
            let next = self.due().pop_front();
            let Some(card) = next else {
                self.added.notified().await;
                continue;
            };
            if let Err(Trouble::Later(wait)) = self.catch_up(&card).await {
                self.owe(card);
                tokio::time::sleep(wait.min(TRY_AGAIN)).await;
            }
        }
    }

    /// Show on `card` what's kept.
    async fn catch_up(&self, card: &Due) -> Result<(), Trouble> {
        let _hold = self.books.lock().await;
        let now = self.server.now();
        let Some(mut book) = read::<_, Book>(&self.server, &card.key).await? else {
            return Ok(());
        };
        book.turn(now);
        let Some(message) = book.any_card(card.number) else {
            return Ok(());
        };
        let there = self.readers(card.channel, book.people()).await?;
        let new = book.message(card.number, &there);
        match self.change(card.channel, message, new).await {
            Err(Trouble::Gone) => self.take_away(&card.key).await,
            other => other,
        }
    }

    // ---- what goes by itself ---------------------------------------------------------

    /// Tidy up at the start and once a day, whether or not anyone plays.
    async fn keep_tidy(&self) {
        loop {
            let wait = match self.tidy().await {
                Err(Trouble::Later(wait)) => wait.min(TRY_AGAIN),
                _ => A_DAY,
            };
            tokio::time::sleep(wait).await;
        }
    }

    /// Forget what's too old, who left, and games with nothing left of them.
    async fn tidy(&self) -> Result<(), Trouble> {
        let shelf: Shelf = read(&self.server, SHELF).await?.unwrap_or_default();
        // One that fails doesn't keep the others from their turn.
        let mut failed = Ok(());
        for game in shelf.all() {
            if let Err(why @ Trouble::Later(_)) = self.tidy_game(&game.key()).await {
                failed = Err(why);
            }
            tokio::time::sleep(BETWEEN).await;
        }
        let _hold = self.books.lock().await;
        let kept: Removed = read(&self.server, REMOVED).await?.unwrap_or_default();
        let mut removed = kept.clone();
        removed.turn(self.server.now().date());
        if removed != kept {
            self.server.store(REMOVED, &removed).await?;
        }
        failed
    }

    async fn tidy_game(&self, key: &str) -> Result<(), Trouble> {
        let _hold = self.books.lock().await;
        let now = self.server.now();
        let before: Shelf = read(&self.server, SHELF).await?.unwrap_or_default();
        let Some(game) = before.at(key).cloned() else {
            return Ok(());
        };
        let kept: Option<Book> = read(&self.server, key).await?;
        let kept = kept.filter(|b| b.is_of(game.channel, &game.name));
        let mut book = (kept.clone()).unwrap_or_else(|| Book::new(game.channel, &game.name));
        book.turn(now);
        let mut asked = book.people();
        asked.extend(game.starter().filter(|who| !asked.contains(who)));
        let there = match self.readers(game.channel, asked.clone()).await {
            // The channel is gone, or the bot can't see it any more.
            Err(Trouble::Gone) => Vec::new(),
            Err(Trouble::Never) => asked,
            there => there?,
        };
        book.keep_only(&there);
        let mut shelf = before.clone();
        if book.is_empty() {
            // The results first: a game without any is found again.
            self.server.forget(key).await?;
            shelf.remove(&game);
            return Ok(self.server.store(SHELF, &shelf).await?);
        }
        if kept.as_ref() != Some(&book) {
            self.server.store(key, &book).await?;
        }
        if game.starter().is_some_and(|who| !there.contains(&who)) {
            shelf.starter_left(&game);
            self.server.store(SHELF, &shelf).await?;
        }
        // Whether its card is still there only shows by changing it.
        self.look_at_card(game.channel, key, &book);
        Ok(())
    }

    /// Have [`Self::keep`] change the last card of `book`, kept under `key`: if it was
    /// deleted, the game goes.
    fn look_at_card(&self, channel: ChannelId, key: &str, book: &Book) {
        if let Some((number, _)) = book.last_card() {
            self.owe(Due {
                channel,
                key: key.to_owned(),
                number,
            });
        }
    }

    /// Take the game under `key` away: a moderator deleted its card, so its name doesn't
    /// come back there for a while. The books are held.
    async fn take_away(&self, key: &str) -> Result<(), Trouble> {
        let mut shelf: Shelf = read(&self.server, SHELF).await?.unwrap_or_default();
        let Some(game) = shelf.at(key).cloned() else {
            return Ok(());
        };
        let removed: Option<Removed> = read(&self.server, REMOVED).await?;
        let mut removed = removed.unwrap_or_default();
        removed.add(&game, self.server.now().date());
        self.server.store(REMOVED, &removed).await?;
        self.server.forget(key).await?;
        shelf.remove(&game);
        Ok(self.server.store(SHELF, &shelf).await?)
    }
}

/// What came of changing a card at once.
enum Changed {
    Done,
    /// Soon, by [`Daily::keep`].
    Soon,
    /// It was deleted.
    Gone(Due),
    /// The server won't have it.
    Never,
}

/// Storage or the server failed: what the person is told.
fn not_kept<E>(_: E) -> &'static str {
    words::NOT_KEPT
}

fn not_read<E>(_: E) -> &'static str {
    words::STARTING
}

fn said(why: Refused) -> &'static str {
    match why {
        Refused::TooOld => words::TOO_OLD,
        Refused::AnotherDay => words::ANOTHER_DAY,
        Refused::Same => words::SAME_RESULT,
        Refused::Stays => words::FIRST_STAYS,
        Refused::Full => words::GAME_FULL,
    }
}

/// One game on the list.
struct Game {
    title: String,
    latest: Vec<(String, Vec<UserId>)>,
    week: Vec<Standing>,
    month: Vec<Standing>,
    month_name: String,
    last_week: Option<Standing>,
}

impl Game {
    fn of(book: &Book, there: &[UserId], now: time::OffsetDateTime) -> Game {
        let latest = book.latest(there);
        Game {
            title: match latest {
                Some(number) => format!("{} {number}", book.name()),
                None => book.name().to_owned(),
            },
            latest: latest.map_or_else(Vec::new, |number| book.results(number, there)),
            week: book.this_week(there, now),
            month: book.this_month(there, now),
            month_name: super::scores::When::of(now).name(),
            last_week: book.last_week(there, now),
        }
    }

    fn is_empty(&self) -> bool {
        self.latest.is_empty()
            && self.week.is_empty()
            && self.month.is_empty()
            && self.last_week.is_none()
    }

    /// Its lines: what each says, and who it's about.
    fn lines(&self, places: usize) -> Vec<(String, &[UserId])> {
        let standing =
            |when: &str, s: &Standing| format!("{when}: {}. {}", s.0, counted(s.1, "point"));
        let latest = self.latest.iter().map(|(s, who)| (s.clone(), &who[..]));
        let week = self
            .week
            .iter()
            .map(|s| (standing("This week", s), &s.2[..]));
        let month = self
            .month
            .iter()
            .map(|s| (standing(&self.month_name, s), &s.2[..]));
        let last = self
            .last_week
            .iter()
            .map(|s| (won_last_week(s.1), &s.2[..]));
        (latest.take(places))
            .chain(week.take(places))
            .chain(month.take(places))
            .chain(last)
            .collect()
    }
}

/// The games as a message, and that there are `more`.
fn list(games: &[Game], more: usize) -> Message {
    // Each has three lists and last week's winner.
    let places = (PEOPLE_LINES / games.len() - 1) / 3;
    let a_line = PEOPLE / PEOPLE_LINES;
    let mut card = Card::new();
    for (n, game) in games.iter().enumerate() {
        card = if n > 0 { card.divider() } else { card };
        card = card.heading(game.title.clone());
        for (label, who) in game.lines(places) {
            let label = match who.len() > a_line {
                true => format!("{label} ({} people)", who.len()),
                false => label,
            };
            card = card.people(label, who.iter().take(a_line).copied());
        }
    }
    let names: Vec<&str> = games.iter().map(|g| g.title.as_str()).collect();
    let more = match more {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    Message::text(format!(
        "Daily scores in this channel: {}{more}.",
        names.join(", ")
    ))
    .card(card)
    .note("As pasted. The fewer tries, the more points; a miss or a day off gives none.")
}
