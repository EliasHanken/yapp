//! `/daily`: results of daily puzzles, played wherever they're played and pasted here. The
//! channel sees one card a puzzle, which changes with each result.
//!
//! - [`paste`]: reading a result. No game is known; the squares aren't kept.
//! - [`book`]: one game in one channel: which day it is, and who's ahead.
//! - [`shelf`]: which games there are.
//!
//! Nothing is remembered between two pastes but what's in the bot's storage, so a restart
//! loses nothing. A result is kept first and shown then. If the card can't change just now,
//! [`Daily::keep`] does it soon. It also forgets, once a day, what's too old. Who can't read
//! the channel now is only left out: they may be back tomorrow, and so may the bot.
//!
//! A moderator hides a game for a week by deleting its card: a rude name would come back
//! with the next result otherwise. The results stay. So a new card only comes once the server
//! answered whether the last one is there; until then the result counts without one.

mod book;
mod paste;
mod shelf;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use time::{Date, OffsetDateTime};
use tokio::sync::Notify;
use tokio::time::Instant;
use yapp_bot::types::{ChannelId, MessageId, UserId};
use yapp_bot::{Card, Message};

use super::desk::{read, readers};
use super::panel::News;
use super::scores::counted;
use super::seed::value;
use super::share::{List, Shares};
use super::words;
use crate::kit::server::{Server, Trouble};
use book::{Book, Refused, Standing, won_last_week};
use paste::{Found, Pasted, Score, Unread};
use shelf::{Entry, NoRoom, SHELF, Shelf};

/// How long a change of the card may take before the person is answered without it.
const AT_ONCE: Duration = Duration::from_millis(1200);
/// How long to look for the last card before a new one. An answer may take two minutes, but
/// other results wait meanwhile.
const LOOK_FOR: Duration = Duration::from_secs(5);
/// The longest to wait before trying a card again.
const TRY_AGAIN: Duration = Duration::from_secs(60);
const A_DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// Between two games that are tidied up, so people who paste get their turn.
const BETWEEN: Duration = Duration::from_secs(2);
/// How often a card is looked at for the panel, in case it was deleted.
const LOOK_EVERY: Duration = Duration::from_secs(60 * 60);
/// Games `/daily` lists, those played last.
const LISTED: usize = 3;
/// Lines the list may have about people, and people on it: within what a card holds.
const PEOPLE_LINES: usize = 26;
const PEOPLE: usize = 100;

pub struct Daily<S> {
    server: S,
    shares: Arc<Shares>,
    /// For the panel: other results show now.
    news: News,
    /// When the panel last had a card looked at.
    looked: Mutex<HashMap<MessageId, Instant>>,
    /// Held while results change, and until a new card is in its place: of two results at
    /// once the second finds the first one's card.
    books: tokio::sync::Mutex<()>,
    due: Mutex<VecDeque<Due>>,
    added: Notify,
}

/// The games of a channel that were played last.
struct Books {
    /// Each with where it's kept.
    last: Vec<(String, Book)>,
    /// Those with results who can read the channel.
    there: Vec<UserId>,
    /// How many more games there are.
    more: usize,
}

/// How the last puzzle of a game went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Latest {
    /// The game, and the puzzle's number.
    pub title: String,
    /// Each score, the best first, and who had it.
    pub results: Vec<(String, Vec<UserId>)>,
}

/// Something to do about a card, soon.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Due {
    channel: ChannelId,
    /// Where its game is kept.
    key: String,
    what: What,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    /// The card of this puzzle doesn't show the last results yet.
    Show(i32),
    /// See whether this card is still there.
    Look(MessageId),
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
        self.book.set_card(self.number, message, server.now());
        if server.store(&self.key, &self.book).await.is_err() {
            // The next result gets a card of its own then.
            tracing::debug!("game night: can't keep where a daily card is");
        }
    }
}

impl<S: Server> Daily<S> {
    pub fn new(server: S, shares: Arc<Shares>, news: News) -> Daily<S> {
        Daily {
            server,
            shares,
            news,
            looked: Mutex::default(),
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
    ) -> Result<Taken<'_, S>, Cow<'static, str>> {
        let found = paste::read(text).map_err(|why| match why {
            Unread::None => words::NO_RESULT,
            Unread::Several => words::ONE_AT_A_TIME,
        })?;
        if !self.shares.paste(who) {
            return Err(words::PASTED_A_LOT.into());
        }
        let hold = self.books.lock().await;
        let now = self.server.now();
        let before: Option<Shelf> = read(&self.server, SHELF).await.map_err(not_kept)?;
        let before = before.unwrap_or_default();
        let pasted = (self.which(found, channel, &before).await).map_err(not_kept)?;
        let number = i32::try_from(pasted.number).map_err(|_| words::NO_RESULT)?;
        let known = before.find(channel, &pasted.name);
        if let Some(until) = known.and_then(|game| game.hidden_until(now.date())) {
            return Err(words::hidden(until).into());
        }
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
                return Err(said(why).into());
            }
        };
        let card = book.card(number, now);
        // Everyone's share is only for what counts or needs a new card. Nobody else takes
        // from it meanwhile: the books are held.
        let counts = new || card.is_none();
        if counts && !self.shares.has_room_for_a_result() {
            return Err(words::MANY_RESULTS.into());
        }
        // Asked first: once a result is kept, it's shown.
        let there = readers(&self.server, channel, &book.people()).await;
        let there = there.map_err(not_kept)?;
        if shelf != before {
            for old in shelf.left_since(&before) {
                self.server.forget(&old).await.map_err(not_kept)?;
            }
            self.server.store(SHELF, &shelf).await.map_err(not_kept)?;
        }
        if kept.as_ref() != Some(&book) {
            self.server.store(&key, &book).await.map_err(not_kept)?;
            self.news.of(channel);
        }
        if counts {
            self.shares.count_result();
        }

        // A new card brings the name back, so look whether the last one was deleted.
        let due = |what| Due {
            channel,
            key: key.clone(),
            what,
        };
        let changed = match (card, book.last_card()) {
            (Some(card), _) => {
                let change = self.change(channel, card, book.message(number, &there));
                self.within(AT_ONCE, due(What::Show(number)), change).await
            }
            (None, Some(last)) => {
                let look = self.is_there_soon(channel, last);
                self.within(LOOK_FOR, due(What::Look(last)), look).await
            }
            (None, None) => Changed::Never,
        };
        match (changed, card) {
            (Changed::Gone(due), _) => {
                let hidden = self.hide(channel, &key, kept.as_ref()).await;
                if hidden.is_err() {
                    // Its card is still gone when the keeper tries it.
                    self.owe(due);
                }
                let until = hidden.ok().flatten();
                Err(until.map_or(words::NOT_KEPT.into(), |until| words::hidden(until).into()))
            }
            (Changed::Done | Changed::Soon, Some(_)) if new => Ok(Taken::OnCard),
            (Changed::Done | Changed::Soon, Some(_)) => Err(words::SAME_RESULT.into()),
            // Pasted again it's the same result, which only needs its card.
            (Changed::Soon, None) => Err(words::NO_CARD_YET.into()),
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

    /// What came of `trying` a card, if the server says so in `time`; otherwise it's `due` soon.
    async fn within(
        &self,
        time: Duration,
        due: Due,
        trying: impl Future<Output = Result<bool, Trouble>>,
    ) -> Changed {
        match tokio::time::timeout(time, trying).await {
            Ok(Ok(true)) => Changed::Done,
            Ok(Ok(false)) => Changed::Gone(due),
            Ok(Err(Trouble::Gone | Trouble::Never)) => Changed::Never,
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
        let books = self.books_of(channel).await.map_err(not_read)?;
        for (key, book) in &books.last {
            self.look_at_card(channel, key, book);
        }
        let games = books.last.iter();
        let games = games.map(|(_, book)| Game::of(book, &books.there, now));
        let games: Vec<Game> = games.filter(|g| !g.is_empty()).collect();
        if games.is_empty() {
            return Err(words::NO_DAILY);
        }
        if !self.shares.list(who, channel, List::Daily) {
            return Err(words::SCORES_ABOVE);
        }
        self.shares.count_post();
        Ok(list(&games, books.more))
    }

    /// How the last puzzle of each game went in `channel`, for the panel.
    pub async fn latest(&self, channel: ChannelId) -> Result<Vec<Latest>, Trouble> {
        let Books { last, there, .. } = self.books_of(channel).await?;
        for (key, book) in &last {
            if book.last_card().is_some_and(|card| self.may_look(card)) {
                self.look_at_card(channel, key, book);
            }
        }
        let latest = last.iter().filter_map(|(_, book)| {
            let number = book.latest(&there)?;
            Some(Latest {
                title: format!("{} {number}", book.name()),
                results: book.results(number, &there),
            })
        });
        Ok(latest.collect())
    }

    /// Whether the panel may have `card` looked at: that's a change of a message for the
    /// server, and the page is drawn often.
    fn may_look(&self, card: MessageId) -> bool {
        let mut looked = (self.looked.lock()).unwrap_or_else(PoisonError::into_inner);
        looked.retain(|_, at| at.elapsed() < LOOK_EVERY);
        let may = !looked.contains_key(&card);
        looked.entry(card).or_insert_with(Instant::now);
        may
    }

    /// The games of `channel` that were played last.
    async fn books_of(&self, channel: ChannelId) -> Result<Books, Trouble> {
        let now = self.server.now();
        let shelf: Shelf = read(&self.server, SHELF).await?.unwrap_or_default();
        let mut entries = shelf.here(channel);
        entries.retain(|e| !e.is_hidden());
        let mut last = Vec::new();
        for entry in entries.iter().take(LISTED) {
            let book: Option<Book> = read(&self.server, &entry.key()).await?;
            if let Some(mut book) = book.filter(|b| b.is_of(channel, &entry.name)) {
                book.turn(now);
                last.push((entry.key(), book));
            }
        }
        let mut people: Vec<UserId> = last.iter().flat_map(|(_, b)| b.people()).collect();
        people.sort_unstable();
        people.dedup();
        Ok(Books {
            there: readers(&self.server, channel, &people).await?,
            more: entries.len().saturating_sub(LISTED),
            last,
        })
    }

    /// Change a card, if there's room for it now, and say whether it's there. Games that are
    /// being played go first.
    async fn change(
        &self,
        channel: ChannelId,
        card: MessageId,
        new: Message,
    ) -> Result<bool, Trouble> {
        (self.shares.change(channel, false)).map_err(Trouble::Later)?;
        match self
            .server
            .edit(channel, card, new)
            .await
            .map_err(Trouble::from)
        {
            Err(Trouble::Gone) => self.lost_only_the_card(channel).await,
            changed => changed.map(|()| true),
        }
    }

    /// Whether `card` is there, without changing it. `awaited`: someone waits for it.
    async fn is_there(
        &self,
        channel: ChannelId,
        card: MessageId,
        awaited: bool,
    ) -> Result<bool, Trouble> {
        (self.shares.change(channel, awaited)).map_err(Trouble::Later)?;
        match self.server.is_there(channel, card).await? {
            true => Ok(true),
            false => self.lost_only_the_card(channel).await,
        }
    }

    /// The same, waiting for its turn: the bot may have changed something in `channel` less
    /// than a second ago, and a new card can't be taken back.
    async fn is_there_soon(&self, channel: ChannelId, card: MessageId) -> Result<bool, Trouble> {
        loop {
            match self.is_there(channel, card, true).await {
                Err(Trouble::Later(wait)) if wait < LOOK_FOR => tokio::time::sleep(wait).await,
                looked => return looked,
            }
        }
    }

    /// A card wasn't found: it isn't there, unless the bot can't see `channel` at all. That
    /// says nothing about the card.
    async fn lost_only_the_card(&self, channel: ChannelId) -> Result<bool, Trouble> {
        self.server.readers(channel, &[]).await?;
        Ok(false)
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

    /// Do what's `due`. A card that isn't there any more hides its game.
    async fn catch_up(&self, due: &Due) -> Result<(), Trouble> {
        let _hold = self.books.lock().await;
        let there = match due.what {
            What::Look(card) => self.is_there(due.channel, card, false).await?,
            What::Show(number) => {
                let Some(mut book) = read::<_, Book>(&self.server, &due.key).await? else {
                    return Ok(());
                };
                book.turn(self.server.now());
                let Some(card) = book.any_card(number) else {
                    return Ok(());
                };
                let there = readers(&self.server, due.channel, &book.people()).await?;
                let new = book.message(number, &there);
                self.change(due.channel, card, new).await?
            }
        };
        if !there {
            self.hide(due.channel, &due.key, None).await?;
        }
        Ok(())
    }

    /// See soon whether the last card of `book`, kept under `key`, is still there.
    fn look_at_card(&self, channel: ChannelId, key: &str, book: &Book) {
        if let Some(card) = book.last_card() {
            self.owe(Due {
                channel,
                key: key.to_owned(),
                what: What::Look(card),
            });
        }
    }

    /// Hide the game of `channel` under `key`, whose card was deleted, and say until when.
    /// Its results stay: as in `before`, if one just pasted doesn't count. The books are held.
    async fn hide(
        &self,
        channel: ChannelId,
        key: &str,
        before: Option<&Book>,
    ) -> Result<Option<Date>, Trouble> {
        let today = self.server.now().date();
        let mut shelf: Shelf = read(&self.server, SHELF).await?.unwrap_or_default();
        let Some(game) = shelf.at(key).filter(|g| g.channel == channel).cloned() else {
            return Ok(None);
        };
        // Once, also when what follows failed the last time.
        if !game.is_hidden() {
            shelf.hide(&game, today);
            self.server.store(SHELF, &shelf).await?;
            self.news.of(channel);
        }
        let book = match before {
            Some(book) => Some(book.clone()),
            None => read(&self.server, key).await?,
        };
        if let Some(mut book) = book {
            book.forget_cards();
            self.server.store(key, &book).await?;
        }
        Ok(shelf.at(key).and_then(|g| g.hidden_until(today)))
    }

    // ---- what goes by itself ---------------------------------------------------------

    /// Tidy up at the start and once a day, whether or not anyone plays.
    async fn keep_tidy(&self) {
        loop {
            let next = Instant::now() + A_DAY;
            // What can't be done all day is tried again the next.
            let _ = tokio::time::timeout_at(next, self.tidy()).await;
            tokio::time::sleep_until(next).await;
        }
    }

    /// Forget what's too old, and games with nothing left of them. Those that fail are tried
    /// again until they don't.
    async fn tidy(&self) {
        let shelf: Shelf = loop {
            match read(&self.server, SHELF).await {
                Ok(shelf) => break shelf.unwrap_or_default(),
                Err(_) => tokio::time::sleep(TRY_AGAIN).await,
            }
        };
        let mut games: VecDeque<String> = shelf.all().iter().map(Entry::key).collect();
        while let Some(key) = games.pop_front() {
            if let Err(Trouble::Later(wait)) = self.tidy_game(&key).await {
                games.push_back(key);
                tokio::time::sleep(wait.min(TRY_AGAIN)).await;
            }
            tokio::time::sleep(BETWEEN).await;
        }
    }

    async fn tidy_game(&self, key: &str) -> Result<(), Trouble> {
        let _hold = self.books.lock().await;
        let now = self.server.now();
        let mut shelf: Shelf = read(&self.server, SHELF).await?.unwrap_or_default();
        let Some(game) = shelf.at(key).cloned() else {
            return Ok(());
        };
        let kept: Option<Book> = read(&self.server, key).await?;
        let kept = kept.filter(|b| b.is_of(game.channel, &game.name));
        let mut book = (kept.clone()).unwrap_or_else(|| Book::new(game.channel, &game.name));
        book.turn(now);
        if book.is_empty() && game.hidden_until(now.date()).is_none() {
            // The results first: a game without any is found again.
            self.server.forget(key).await?;
            shelf.remove(&game);
            return Ok(self.server.store(SHELF, &shelf).await?);
        }
        if kept.as_ref() != Some(&book) {
            self.server.store(key, &book).await?;
        }
        if (game.starter()).is_some_and(|who| !book.people().contains(&who)) {
            shelf.forget_starter(&game);
            self.server.store(SHELF, &shelf).await?;
        }
        self.look_at_card(game.channel, key, &book);
        Ok(())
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
    fn of(book: &Book, there: &[UserId], now: OffsetDateTime) -> Game {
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

/// What's kept after `people` played one made-up game for the month up to `now`.
pub fn a_month(
    channel: ChannelId,
    people: &[UserId],
    now: OffsetDateTime,
    dice: &mut fastrand::Rng,
) -> Vec<(String, serde_json::Value)> {
    let name = "Somegame";
    let mut shelf = Shelf::default();
    let mut book = Book::new(channel, name);
    let mut key = None;
    for (number, day) in (100_u32..).zip((0..30).rev()) {
        let at = now - time::Duration::days(day);
        for who in people {
            if day > 0 && dice.u8(0..4) == 0 {
                continue;
            }
            let score = Score {
                tries: Some(dice.u8(2..=6)),
                of: 6,
            };
            let pasted = Pasted {
                name: name.to_owned(),
                number,
                score,
            };
            // Someone's first says which day it is, and doesn't always count.
            let _ = book.paste(*who, &pasted, at);
            key = (shelf.take(channel, name, *who, at.date()).ok()).map(|entry| entry.key());
        }
    }
    let Some(key) = key else { return Vec::new() };
    vec![(key, value(&book)), (SHELF.to_owned(), value(&shelf))]
}
