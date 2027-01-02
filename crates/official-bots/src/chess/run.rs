//! Plays: what happens at the tables goes to the [`Desk`], what it says goes back, and the
//! games are kept every two seconds while one goes on.
//!
//! The line to the tables is the caller's: [`super::line`]'s, or a trial's
//! (`examples/chess_table.rs`).
//! **After every [`Event::There`] it has to say who sits at each table**, also where nobody
//! moved: the desk has forgotten, and waits for them.

use std::collections::BTreeMap;
use std::future::Future;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::Instant;
use yapp_bot::{Error, Result};

use super::clock::BEAT;
use super::desk::{Desk, Event, PlayerId, Word};
use super::engine::Engines;
use super::live::{BROKEN, BROKEN_AGAIN, Ends, LIVE, Live, Newer, Older, older_key};
use super::settings::{KEYS, Part, People, settings_key, without};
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

/// Who has to be forgotten still, so that a stop in the middle doesn't end it.
const FORGETS: &str = "chess:forgets";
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
/// For so long it tries to keep the rest as it ends.
const AT_THE_END: Duration = Duration::from_secs(10);
/// Between two forgettings, each a few writes: who comes meanwhile goes with the next. So
/// nobody uses up the writes of all by saying yes and taking it back again and again.
const FORGETS_AT_MOST: Duration = Duration::from_secs(10);
/// Between two writes of settings: two a minute.
const SETTINGS_AT_MOST: Duration = Duration::from_secs(30);

/// A computer's move takes at least that: one that comes at once can't be followed. With what
/// the engine needs it's under half a second.
pub(super) const PAUSE: Duration = Duration::from_millis(350);

/// Plays until `events` ends, or nobody hears the words any more. `lets_go` hears who was
/// forgotten ([`Event::Forgotten`]), once nothing that's kept names them.
pub async fn play(
    keeps: &impl Keeps,
    mut events: mpsc::Receiver<Event>,
    words: mpsc::Sender<Word>,
    lets_go: mpsc::UnboundedSender<PlayerId>,
    engines: Engines,
) {
    let Some(mut desk) = read(keeps).await else {
        return;
    };
    desk.has_engines(engines);
    let mut settings = Vec::new();
    for n in 0..KEYS {
        settings.push(ask(keeps, &settings_key(n)).await);
    }
    desk.people = People::read(settings);
    // Begun before a stop: all of it once more.
    let forgets = ask(keeps, FORGETS).await.unwrap_or_default();
    for player in Vec::deserialize(forgets).unwrap_or_default() {
        desk.handle(Event::Forgotten { player }, keeps.now());
    }
    let mut writes = Writes::new(lets_go);
    let mut writing = None;
    // Ends with this, and the engines with it.
    let mut thinking = JoinSet::new();
    loop {
        for mut thought in desk.thoughts() {
            thinking.spawn(async move {
                let move_ = thought.opponent.answer(&thought.played);
                let (move_, ()) = tokio::join!(move_, tokio::time::sleep(PAUSE));
                (thought, move_)
            });
        }
        if writing.is_none() {
            // What's written is how it is now, not as of the last thing that happened.
            let now = keeps.now();
            if writes.due(&desk) {
                let said = desk.tick(now);
                if say(&words, said).await.is_err() {
                    break;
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
                None => break,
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
            Some(Ok((thought, move_))) = thinking.join_next() => {
                desk.has_thought(thought, move_, keeps.now())
            }
            () = tokio::time::sleep(soon.unwrap_or_default()), if soon.is_some() => {
                desk.tick(keeps.now())
            }
        };
        if say(&words, said).await.is_err() {
            break;
        }
    }
    // What isn't written yet, before it goes.
    let last = async {
        if let Some(writing) = writing {
            let (what, done) = writing.await;
            writes.done(&mut desk, what, done, keeps.now());
        }
        while let Some(what) = writes.last(&mut desk, keeps.now()) {
            let (what, done) = write(keeps, what).await;
            let failed = done.is_err();
            writes.done(&mut desk, what, done, keeps.now());
            if failed {
                tokio::time::sleep(AT_MOST).await;
            }
        }
    };
    if tokio::time::timeout(AT_THE_END, last).await.is_err() {
        tracing::warn!("chess ended before all was kept");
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
        let first = first.filter(|first| !first.is_null());
        match first {
            Some(first) if first == *value => Ok(()),
            Some(_) => keeps.store(BROKEN_AGAIN, value).await,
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
    Settings(usize, Part),
    /// They're taken out of all that's kept, and the games are written without them.
    Forget(Vec<PlayerId>, Option<(Live, Ends)>),
}

async fn write(keeps: &impl Keeps, what: What) -> (What, Result<()>) {
    let done = match &what {
        What::Live(live, _) => keeps.store(LIVE, live).await,
        What::Older(older) => keeps.store(&older_key(older.place), &older.moves).await,
        What::Settings(n, part) => keeps.store(&settings_key(*n), part).await,
        What::Forget(players, live) => {
            let live = live.as_ref().map(|(live, _)| live);
            forget(keeps, players, live).await
        }
    };
    (what, done)
}

/// As it's kept now, not as this bot knows it: so it's right also for what can't be read, and
/// while another bot is at the tables. Whom it forgets is noted only if there's more to write
/// than the games: one write can't stop in the middle.
async fn forget(keeps: &impl Keeps, players: &[PlayerId], live: Option<&Live>) -> Result<()> {
    let nobody = Value::Array(Vec::new());
    let noted = keeps.stored::<Value>(FORGETS).await?;
    let noted = noted.filter(|noted| *noted != nobody);
    let rests = rests(keeps, players).await;
    let only_games = rests.as_ref().is_ok_and(Vec::is_empty);
    let whom = serde_json::json!(players);
    let note = !only_games && noted.as_ref() != Some(&whom);
    if note {
        keeps.store(FORGETS, &whom).await?;
    }
    for (key, rest) in rests? {
        keeps.store(&key, &rest).await?;
    }
    if let Some(live) = live {
        keeps.store(LIVE, live).await?;
    }
    if note || noted.is_some() {
        keeps.store(FORGETS, &nobody).await?;
    }
    Ok(())
}

/// What names them, but for the games, and how it is without them.
async fn rests(keeps: &impl Keeps, players: &[PlayerId]) -> Result<Vec<(String, Value)>> {
    let mut rests = Vec::new();
    let broken = [BROKEN, BROKEN_AGAIN].map(str::to_owned);
    for key in (0..KEYS).map(settings_key).chain(broken) {
        let Some(value) = keeps.stored::<Value>(&key).await? else {
            continue;
        };
        let mut rest = None;
        for player in players {
            rest = without(rest.as_ref().unwrap_or(&value), player).or(rest);
        }
        rests.extend(rest.map(|rest| (key, rest)));
    }
    Ok(rests)
}

/// When what is written.
struct Writes {
    /// Not again before these.
    live: Instant,
    older: Instant,
    settings: Instant,
    forgets: Instant,
    /// When the games were last written, or tried to be.
    last: Option<Instant>,
    sooner: Used,
    /// The games were written for the last time.
    ended: bool,
    lets_go: mpsc::UnboundedSender<PlayerId>,
}

impl Writes {
    fn new(lets_go: mpsc::UnboundedSender<PlayerId>) -> Writes {
        let now = Instant::now();
        Writes {
            live: now,
            older: now,
            settings: now,
            forgets: now,
            last: None,
            sooner: Used::default(),
            ended: false,
            lets_go,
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
        let forgets = (!desk.forgets.is_empty()).then_some(self.forgets);
        let next = [self.live_at(desk), older, settings, forgets];
        let next = next.into_iter().flatten().min();
        next.map(|at| at.saturating_duration_since(Instant::now()))
    }

    fn next(&mut self, desk: &mut Desk, now: OffsetDateTime) -> Option<What> {
        if !desk.forgets.is_empty() && self.forgets <= Instant::now() {
            self.last = Some(Instant::now());
            self.forgets = Instant::now() + FORGETS_AT_MOST;
            return Some(Writes::forget(desk, now));
        }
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

    /// Away, another bot may keep its games by now.
    fn forget(desk: &mut Desk, now: OffsetDateTime) -> What {
        let live = desk.away.is_none().then(|| desk.live(now));
        What::Forget(desk.forgets.clone(), live)
    }

    /// What's still open as the bot ends, whenever it would be due.
    fn last(&mut self, desk: &mut Desk, now: OffsetDateTime) -> Option<What> {
        if !desk.forgets.is_empty() {
            return Some(Writes::forget(desk, now));
        }
        // Away, another bot may keep the rest by now.
        if desk.away.is_some() {
            return None;
        }
        if let Some((n, part)) = desk.people.next() {
            return Some(What::Settings(n, part));
        }
        // Once more while a game goes on: a move may be missing in it.
        if desk.changed || (desk.plays() && !self.ended) {
            self.ended = true;
            let (live, ends) = desk.live(now);
            return Some(What::Live(live, ends));
        }
        None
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
            (What::Forget(done, live), None) => {
                desk.forgets.retain(|one| !done.contains(one));
                let Some((_, ends)) = live else {
                    return Vec::new();
                };
                // One who plays on is asked for again.
                for player in done.into_iter().filter(|one| !desk.has(one)) {
                    let _ = self.lets_go.send(player);
                }
                return desk.kept(&ends, now);
            }
            (What::Forget(..), Some(wait)) => {
                desk.changed = true;
                self.forgets = Instant::now() + wait;
            }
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
