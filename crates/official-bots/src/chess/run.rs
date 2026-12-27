//! Plays: what happens at the tables goes to the [`Desk`], what it says goes back, and the
//! games are kept every two seconds while one goes on.
//!
//! The line to the tables is the caller's: the server has no place for a program there yet
//! (#698), so for now only a trial is at the other end (`examples/chess_table.rs`).
//! **After every [`Event::There`] it has to say who sits at each table**, also where nobody
//! moved: the desk has forgotten, and waits for them.

use std::collections::BTreeMap;
use std::future::Future;
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use time::OffsetDateTime;
use tokio::sync::mpsc;
use tokio::time::Instant;
use yapp_bot::{Error, Result};

use super::clock::BEAT;
use super::desk::{Desk, Event, PlayerId, Word};
use super::live::{BROKEN, Ends, LIVE, Live, Newer, Older, older_key};
use super::settings::{KEYS, People, settings_key};
use crate::kit::rate::{Rate, Used};

/// Where the games are kept: a few values by their keys.
pub trait Keeps: Send + Sync {
    fn now(&self) -> OffsetDateTime;

    fn stored<T: DeserializeOwned + Send>(
        &self,
        key: &str,
    ) -> impl Future<Output = Result<Option<T>>> + Send;

    fn store<T: Serialize + Sync>(
        &self,
        key: &str,
        value: &T,
    ) -> impl Future<Output = Result<()>> + Send;
}

/// How often a value is asked for again that can't be read just now.
const ASK_AGAIN: Duration = Duration::from_secs(5);
/// Between two writes of the games, however much happens.
const AT_MOST: Duration = Duration::from_secs(1);
/// So many of them, about six a minute, may come sooner than every [`BEAT`]: an end that somebody waits
/// for. The server takes 60 writes in all.
const SOONER: Rate = Rate {
    most: 6.0,
    every: Duration::from_secs(10),
};
/// Older moves that couldn't be kept are tried again after this. Nothing waits for them.
const OLDER_AGAIN: Duration = Duration::from_secs(30);
/// Between two writes of settings: two a minute.
const SETTINGS_AT_MOST: Duration = Duration::from_secs(30);

/// Plays until `events` ends, or nobody hears the words any more.
pub async fn play(
    keeps: &impl Keeps,
    mut events: mpsc::Receiver<Event>,
    words: mpsc::Sender<Word>,
) {
    let Some(mut desk) = read(keeps).await else {
        return;
    };
    let mut settings = Vec::new();
    for n in 0..KEYS {
        settings.push(ask(keeps, &settings_key(n)).await);
    }
    desk.people = People::read(settings);
    let mut writes = Writes::new();
    let mut writing = None;
    loop {
        if writing.is_none() {
            // What's written is how it is now, not as of the last thing that happened.
            let now = keeps.now();
            if writes.due(&desk) {
                let said = desk.tick(now);
                if say(&words, said).await.is_err() {
                    return;
                }
            }
            writing = writes
                .next(&mut desk, now)
                .map(|what| Box::pin(write(keeps, what)));
        }
        let now = keeps.now();
        let ticks = desk
            .next(now)
            .map(|at| Duration::try_from(at - now).unwrap_or_default());
        let looks = writing.is_none().then(|| writes.wait(&desk)).flatten();
        let soon = [ticks, looks].into_iter().flatten().min();
        let said = tokio::select! {
            event = events.recv() => match event {
                Some(event) => desk.handle(event, keeps.now()),
                None => return,
            },
            (what, done) = async {
                match writing.as_mut() {
                    Some(writing) => writing.await,
                    None => std::future::pending().await,
                }
            } => {
                writing = None;
                writes.done(&mut desk, what, done, keeps.now())
            }
            () = tokio::time::sleep(soon.unwrap_or_default()), if soon.is_some() => {
                desk.tick(keeps.now())
            }
        };
        if say(&words, said).await.is_err() {
            return;
        }
    }
}

async fn say(words: &mpsc::Sender<Word>, said: Vec<Word>) -> Result<(), ()> {
    for word in said {
        words.send(word).await.map_err(drop)?;
    }
    Ok(())
}

/// The games as they were kept, once they can be read: whoever began without them would
/// write over them. `None`: a later program's, and not ours to touch.
async fn read(keeps: &impl Keeps) -> Option<Desk> {
    let chance = fastrand::Rng::new();
    let Some(value) = ask(keeps, LIVE).await else {
        return Some(Desk::new(keeps.now(), chance));
    };
    let live = match Live::read(&value, keeps.now()) {
        Ok(Some(live)) => live,
        Ok(None) => {
            tracing::error!(BROKEN, "the games of chess that were kept can't be read");
            put_aside(keeps, &value).await;
            let mut desk = Desk::new(keeps.now(), chance);
            desk.lost_some(keeps.now());
            return Some(desk);
        }
        Err(Newer) => return later(),
    };
    let mut older = BTreeMap::new();
    for place in live.needs() {
        // Anything but a text harms that one game, which can't be read without it.
        if let Some(Value::String(moves)) = ask(keeps, &older_key(place)).await {
            older.insert(place, moves);
        }
    }
    Desk::read(live, &older, keeps.now(), chance)
        .ok()
        .or_else(later)
}

/// A copy, before [`LIVE`] is written anew. The first one stays, it says how it began; the
/// second is the latest. Nobody waits for it for long.
async fn put_aside(keeps: &impl Keeps, value: &Value) {
    let copy = async || {
        let first = keeps.stored::<Value>(BROKEN).await?;
        match first {
            Some(first) if first == *value => Ok(()),
            Some(_) => keeps.store(&format!("{BROKEN}:2"), value).await,
            None => keeps.store(BROKEN, value).await,
        }
    };
    for _ in 0..3 {
        match copy().await {
            Ok(()) => return,
            Err(e) => tracing::warn!(error = %e, "can't copy the games that can't be read"),
        }
        tokio::time::sleep(ASK_AGAIN).await;
    }
}

fn later() -> Option<Desk> {
    tracing::error!("a later version kept the games of chess: not started");
    None
}

/// In whatever shape it is, so that only a storage that doesn't answer is asked again.
async fn ask(keeps: &impl Keeps, key: &str) -> Option<Value> {
    loop {
        match keeps.stored(key).await {
            Ok(value) => return value,
            Err(e) => tracing::warn!(error = %e, key, "can't read what chess kept; trying again"),
        }
        tokio::time::sleep(ASK_AGAIN).await;
    }
}

enum What {
    Live(Live, Ends),
    Older(Older),
    /// One part of them.
    Settings(usize, BTreeMap<PlayerId, String>),
}

async fn write(keeps: &impl Keeps, what: What) -> (What, Result<()>) {
    let done = match &what {
        What::Live(live, _) => keeps.store(LIVE, live).await,
        What::Older(older) => keeps.store(&older_key(older.place), &older.moves).await,
        What::Settings(n, part) => keeps.store(&settings_key(*n), part).await,
    };
    (what, done)
}

/// When what is written.
struct Writes {
    /// Not again before these.
    live: Instant,
    older: Instant,
    settings: Instant,
    /// When the games were last written, or tried to be.
    last: Option<Instant>,
    sooner: Used,
}

impl Writes {
    fn new() -> Writes {
        let now = Instant::now();
        Writes {
            live: now,
            older: now,
            settings: now,
            last: None,
            sooner: Used::default(),
        }
    }

    /// When the games have to be written next.
    fn live_at(&self, desk: &Desk) -> Option<Instant> {
        let after = |long| {
            self.last
                .map_or(self.live, |last| (last + long).max(self.live))
        };
        match desk.changed {
            true if self.sooner.has_room(&SOONER) => Some(after(AT_MOST)),
            true => Some(after(BEAT)),
            // Away, nothing goes on, and another bot may keep its games there by now.
            false => (desk.plays() && desk.away.is_none()).then(|| after(BEAT)),
        }
    }

    fn due(&self, desk: &Desk) -> bool {
        self.live_at(desk).is_some_and(|at| at <= Instant::now())
    }

    /// How long until there's something to write.
    fn wait(&self, desk: &Desk) -> Option<Duration> {
        let older = desk.older().map(|_| self.older);
        let settings = desk.has_settings().then_some(self.settings);
        let next = [self.live_at(desk), older, settings];
        let next = next.into_iter().flatten().min();
        next.map(|at| at.saturating_duration_since(Instant::now()))
    }

    fn next(&mut self, desk: &mut Desk, now: OffsetDateTime) -> Option<What> {
        if self.due(desk) {
            let early = self.last.is_some_and(|last| last.elapsed() < BEAT);
            if early {
                self.sooner.take(&SOONER);
            }
            self.last = Some(Instant::now());
            let (live, ends) = desk.live(now);
            return Some(What::Live(live, ends));
        }
        if let Some(older) = desk.older().filter(|_| self.older <= Instant::now()) {
            return Some(What::Older(older));
        }
        if !desk.has_settings() || self.settings > Instant::now() {
            return None;
        }
        self.settings = Instant::now() + SETTINGS_AT_MOST;
        let (n, part) = desk.people.next()?;
        Some(What::Settings(n, part))
    }

    fn done(
        &mut self,
        desk: &mut Desk,
        what: What,
        done: Result<()>,
        now: OffsetDateTime,
    ) -> Vec<Word> {
        let wait = done.err().map(|e| {
            tracing::warn!(error = %e, "chess can't keep something just now");
            match e {
                Error::Api { retry_after, .. } => retry_after.unwrap_or(BEAT).max(BEAT),
                _ => BEAT,
            }
        });
        match (what, wait) {
            (What::Live(_, ends), None) => return desk.kept(&ends, now),
            (What::Older(older), None) => desk.older_kept(&older),
            (What::Settings(..), None) => {}
            (What::Settings(n, _), Some(wait)) => {
                desk.people.again(n);
                self.settings = Instant::now() + wait.max(SETTINGS_AT_MOST);
            }
            (What::Live(..), Some(wait)) => {
                desk.changed = true;
                self.live = Instant::now() + wait;
            }
            (What::Older(_), Some(wait)) => self.older = Instant::now() + wait.max(OLDER_AGAIN),
        }
        Vec::new()
    }
}
