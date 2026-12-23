//! `/daily`: results of daily puzzles, played wherever they're played and pasted here. The
//! channel sees one card a puzzle, which changes with each result.
//!
//! - [`paste`]: reading a result. No game is known; the squares aren't kept.
//! - [`book`]: one game in one channel: which day it is, and who's ahead.
//! - [`shelf`]: which games there are.
//!
//! Nothing is remembered between two pastes but what's in the bot's storage, so a restart
//! loses nothing. A result is kept first and shown then. If the card can't change just now,
//! [`Daily::keep`] does it soon.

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
use paste::Unread;
use shelf::{NoRoom, SHELF, Shelf};

/// How long a change of the card may take before the person is answered without it: they
/// must be within three seconds.
const AT_ONCE: Duration = Duration::from_millis(1200);
/// The longest to wait before trying a card again.
const TRY_AGAIN: Duration = Duration::from_secs(60);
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
        let pasted = paste::read(text).map_err(|why| match why {
            Unread::None => words::NO_RESULT,
            Unread::Several => words::ONE_AT_A_TIME,
        })?;
        let number = i32::try_from(pasted.number).map_err(|_| words::NO_RESULT)?;
        if !self.shares.paste(who) {
            return Err(words::PASTED_A_LOT);
        }
        let hold = self.books.lock().await;
        let now = self.server.now();
        let before: Shelf = (read(&self.server, SHELF).await)
            .map_err(not_kept)?
            .unwrap_or_default();
        let mut shelf = before.clone();
        let entry =
            shelf
                .take(channel, &pasted.name, who, now.date())
                .map_err(|why| match why {
                    NoRoom::ForYou => words::STARTED_ENOUGH,
                    NoRoom::ForMore => words::NO_ROOM_FOR_A_GAME,
                })?;
        let key = entry.key();
        let kept: Option<Book> = read(&self.server, &key).await.map_err(not_kept)?;
        let kept = kept.filter(|b| b.is_of(channel, &entry.name));
        let mut book = (kept.clone()).unwrap_or_else(|| Book::new(channel, &entry.name));

        match book.paste(who, &pasted, now) {
            Ok(()) => {}
            // There, but the card may be gone or far up.
            Err(Refused::Same) if book.card(number, now).is_none() => {}
            Err(why) => {
                // What it says about the day counts all the same.
                if kept.is_some_and(|kept| kept != book)
                    && self.server.store(&key, &book).await.is_err()
                {
                    tracing::debug!("game night: can't keep what day someone says it is");
                }
                return Err(said(why));
            }
        }
        // Everyone's share is only for what counts. Nobody else takes from it meanwhile:
        // the books are held.
        if !self.shares.has_room_for_a_result() {
            return Err(words::MANY_RESULTS);
        }
        // Asked first: once a result is kept, it's shown.
        let there = self.readers(channel, book.people()).await;
        let there = there.map_err(not_kept)?;
        if shelf != before {
            for old in shelf.left_since(&before) {
                self.server.forget(&old).await.map_err(not_kept)?;
            }
            self.server.store(SHELF, &shelf).await.map_err(not_kept)?;
        }
        self.server.store(&key, &book).await.map_err(not_kept)?;
        self.shares.count_result();

        if let Some(card) = book.card(number, now) {
            let change = self.change(channel, card, book.message(number, &there));
            match tokio::time::timeout(AT_ONCE, change).await {
                Ok(Ok(())) => return Ok(Taken::OnCard),
                // It was deleted, or can't be changed: a new one, then.
                Ok(Err(Trouble::Gone | Trouble::Never)) => {}
                Ok(Err(Trouble::Later(_))) | Err(_) => {
                    self.owe(Due {
                        channel,
                        key,
                        number,
                    });
                    return Ok(Taken::OnCard);
                }
            }
        }
        Ok(Taken::Post(Box::new(Post {
            message: book.message(number, &there),
            daily: self,
            _hold: hold,
            key,
            book,
            number,
        })))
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

    /// Change the cards that couldn't at once, until dropped.
    pub async fn keep(self: Arc<Self>) {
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
        let Some(message) = book.card(card.number, now) else {
            return Ok(());
        };
        let there = self.readers(card.channel, book.people()).await?;
        let new = book.message(card.number, &there);
        self.change(card.channel, message, new).await
    }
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
