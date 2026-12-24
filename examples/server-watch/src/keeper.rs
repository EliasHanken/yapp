//! Keeps the messages true: looks at each thing, remembers what it knows in the bot's
//! storage, and changes the thing's one message when there's something to show.
//!
//! Looking and showing are apart: while YAPP can't be reached it goes on looking, and
//! afterwards shows how things are then, not everything that happened.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokio::sync::Notify;
use tokio::time::{interval, sleep, timeout};
use yapp_bot::types::{ChannelId, ClientMessageId, ErrorCode, MessageId, UserId};
use yapp_bot::{Client, Error, Interaction, Result};

use crate::config::{Config, Thing};
use crate::page::{self, HEARTBEAT};
use crate::source::{Row, Source};
use crate::watch::{News, Watch};

/// New numbers alone change the message this often. Each change is a write, a bot has 30 a
/// minute and 5,000 a day, and they're for news.
const NUMBERS: Duration = Duration::from_secs(60);
/// How long to wait before trying YAPP again.
const RETRY: Duration = Duration::from_secs(5);

/// What the bot keeps in its storage about one thing.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Kept {
    watch: Watch,
    place: Option<Place>,
}

/// Where a thing's message is.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
enum Place {
    /// About to be posted, under an id kept first: tried again after a restart, it's the
    /// same message, never a second one.
    Posting(ChannelId, ClientMessageId),
    At(ChannelId, MessageId),
}

/// What the message last said.
struct Shown {
    news: News,
    rows: Vec<Row>,
    at: OffsetDateTime,
}

#[derive(Default)]
struct Now {
    kept: Kept,
    /// Nothing after a start: then it's written anew, which costs one edit.
    shown: Option<Shown>,
}

/// One thing, its source and all that's known.
struct Watched {
    thing: Thing,
    source: Source,
    now: Mutex<Now>,
    changed: Notify,
    /// One write at a time.
    writing: tokio::sync::Mutex<()>,
}

pub struct Keeper {
    client: Client,
    things: Vec<Watched>,
    every: Duration,
    numbers: Duration,
    admins: Vec<String>,
}

impl Keeper {
    /// Read what was kept, waiting for YAPP if it can't be reached yet, and start looking.
    pub async fn start(client: Client, config: Config) -> anyhow::Result<Arc<Keeper>> {
        let mut things = Vec::new();
        for thing in config.watch {
            let source = Source::new(&thing)?;
            let kept = load(&client, &thing).await?;
            things.push(Watched {
                thing,
                source,
                now: Mutex::new(Now { kept, shown: None }),
                changed: Notify::new(),
                writing: tokio::sync::Mutex::new(()),
            });
        }
        // Three things' numbers fit in every minute; more take turns.
        let turns = u32::try_from(things.len().div_ceil(3))?;
        let keeper = Arc::new(Keeper {
            client,
            things,
            every: Duration::from_secs(config.every.into()),
            numbers: NUMBERS * turns,
            admins: config.admins,
        });
        for at in 0..keeper.things.len() {
            let (looking, showing) = (keeper.clone(), keeper.clone());
            tokio::spawn(async move { looking.look(&looking.things[at]).await });
            tokio::spawn(async move { showing.show(&showing.things[at]).await });
        }
        Ok(keeper)
    }

    /// Ask the source, again and again.
    async fn look(&self, watched: &Watched) {
        let mut turns = interval(self.every);
        turns.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            turns.tick().await;
            let answer = watched.source.ask().await;
            if let Err(e) = &answer {
                tracing::info!(thing = %watched.thing.id, "no answer: {e:#}");
            }
            let now = OffsetDateTime::now_utc();
            let mut state = watched.state();
            (state.kept.watch).looked(answer.ok(), now, self.every.try_into().unwrap_or_default());
            drop(state);
            watched.changed.notify_one();
        }
    }

    /// Write the message whenever it's due.
    async fn show(&self, watched: &Watched) {
        loop {
            let wait = watched
                .state()
                .due_in(self.numbers, OffsetDateTime::now_utc());
            match wait {
                None => watched.changed.notified().await,
                Some(Duration::ZERO) => match self.write(watched).await {
                    Ok(()) => {}
                    // Installed no more. The gateway hears it too, and ends the program.
                    Err(Error::TokenRefused(_)) => return,
                    Err(e) => {
                        tracing::warn!(thing = %watched.thing.id, "couldn't show it: {e}");
                        sleep(retry_in(&e)).await;
                    }
                },
                // Whether it's due sooner, or time's up: look at the state again.
                Some(wait) => drop(timeout(wait, watched.changed.notified()).await),
            }
        }
    }

    /// Make the message say how it is now, and keep what's known.
    async fn write(&self, watched: &Watched) -> Result<()> {
        let _one_at_a_time = watched.writing.lock().await;
        let kept = watched.state().kept.clone();
        let Some(place) = kept.place else {
            return Ok(());
        };
        let key = key(&watched.thing);
        // First, so that what's shown is never news to the bot after a restart.
        self.client.store(&key, &kept).await?;
        let written = match self.put(watched, &kept.watch, place, true).await {
            // The server wouldn't take it, and most likely for a word that isn't ours.
            Err(Error::Api {
                status: 400,
                message,
                ..
            }) => {
                tracing::warn!(thing = %watched.thing.id, "refused, so without its words: {message}");
                self.put(watched, &kept.watch, place, false).await
            }
            written => written,
        };
        let place = match written {
            Ok(place) => Some(place),
            // Someone deleted it, or took the channel away: that's a no.
            Err(e) if e.is(ErrorCode::NotFound) => {
                tracing::info!(thing = %watched.thing.id, "its message is gone; /watch puts up a new one");
                None
            }
            Err(e) => return Err(e),
        };
        let now = {
            let mut state = watched.state();
            state.kept.place = place;
            // A message put up may have been there from before a restart, saying what was true
            // then, so it's written once more.
            let changed = matches!(kept.place, Some(Place::At(..)));
            state.shown = changed.then(|| Shown {
                news: kept.watch.news(),
                rows: kept.watch.rows.clone(),
                at: OffsetDateTime::now_utc(),
            });
            state.kept.clone()
        };
        if !matches!((kept.place, place), (Some(Place::At(..)), Some(_))) {
            self.client.store(&key, &now).await?;
        }
        Ok(())
    }

    async fn put(&self, on: &Watched, watch: &Watch, place: Place, whole: bool) -> Result<Place> {
        let message = page::message(&on.thing, watch, whole);
        match place {
            Place::Posting(channel, id) => {
                let posted = self.client.post_once(channel, id, message).await?;
                Ok(Place::At(channel, posted.id))
            }
            Place::At(channel, id) => {
                self.client.edit(channel, id, message).await?;
                Ok(place)
            }
        }
    }

    /// `/watch what`: put its message up here.
    pub async fn watch(&self, asked: Interaction) -> Result<()> {
        // A bot isn't told who is an admin, so the config names them. Anyone else could
        // show a channel what's meant for another.
        if !self.admins.contains(&asked.user().username) {
            let no = "Only those named in my settings can put this up.";
            return asked.reply_private(no).await;
        }
        let ids: Vec<&str> = self.things.iter().map(|w| w.thing.id.as_str()).collect();
        let what = asked.text_option("what").map(str::trim);
        let watched = match what {
            None if self.things.len() == 1 => self.things.first(),
            what => (self.things.iter()).find(|w| what == Some(w.thing.id.as_str())),
        };
        let Some(watched) = watched else {
            let which = format!("Say which one: {}.", ids.join(", "));
            return asked.reply_private(which).await;
        };
        // One message each, or they'd come to disagree. Writing it anew shows whether it's
        // still there; when that can't be told, better not a second one.
        if let Some(Place::At(channel, _)) = watched.place() {
            if let Err(e) = self.write(watched).await {
                tracing::warn!(thing = %watched.thing.id, "couldn't see if it's up: {e}");
            }
            if watched.place().is_some() {
                let already = match channel == asked.channel_id() {
                    true => "It's in this channel already.",
                    false => "It's in another channel already. Delete it there first.",
                };
                return asked.reply_private(already).await;
            }
        }
        let place = Place::Posting(asked.channel_id(), ClientMessageId::new());
        {
            let mut state = watched.state();
            state.kept.place = Some(place);
            state.shown = None;
        }
        watched.changed.notify_one();
        asked
            .reply_private("It's coming, and I'll keep it up to date.")
            .await
    }

    /// The button: whoever presses it is on it, or no longer.
    pub async fn on_it(&self, pressed: Interaction) -> Result<()> {
        let id = pressed.custom_data();
        let Some(watched) = self.things.iter().find(|w| w.thing.id == id) else {
            return pressed.reply_private("I no longer watch that.").await;
        };
        let who: UserId = pressed.user().id;
        let taken = watched.state().kept.watch.take_on(who);
        watched.changed.notify_one();
        match taken {
            true => pressed.ack().await,
            false => pressed.reply_private("It's well again.").await,
        }
    }
}

impl Watched {
    fn state(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn place(&self) -> Option<Place> {
        self.state().kept.place
    }
}

impl Now {
    /// How long until the message should be written; `None` while it's nowhere.
    fn due_in(&self, numbers: Duration, now: OffsetDateTime) -> Option<Duration> {
        self.kept.place?;
        let watch = &self.kept.watch;
        let Some(shown) = &self.shown else {
            return Some(Duration::ZERO);
        };
        let after = if shown.news != watch.news() {
            Duration::ZERO
        } else if shown.rows != watch.rows {
            numbers
        } else {
            HEARTBEAT
        };
        // Less than nothing left is nothing left.
        Some((shown.at + after - now).try_into().unwrap_or_default())
    }
}

/// Where the bot keeps what it knows about `thing`.
fn key(thing: &Thing) -> String {
    format!("watch:{}", thing.id)
}

async fn load(client: &Client, thing: &Thing) -> Result<Kept> {
    loop {
        match client.stored(&key(thing)).await {
            Ok(kept) => return Ok(kept.unwrap_or_default()),
            Err(
                e @ (Error::Network(_)
                | Error::Api {
                    status: 429 | 500..,
                    ..
                }),
            ) => {
                tracing::warn!("YAPP doesn't answer yet: {e}");
                sleep(retry_in(&e)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

fn retry_in(e: &Error) -> Duration {
    match e {
        Error::Api {
            retry_after: Some(wait),
            ..
        } => *wait,
        // Refused for what it says or who it is: soon again won't help.
        Error::Api {
            status: 400..500, ..
        } => NUMBERS,
        _ => RETRY,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::source::{Answer, State};
    use time::macros::datetime;

    const NOON: OffsetDateTime = datetime!(2026-12-24 12:00 UTC);
    const EVERY: time::Duration = time::Duration::seconds(30);

    fn players(n: &str) -> Option<Answer> {
        Some(Answer {
            rows: vec![Row {
                title: "Players".to_owned(),
                value: n.to_owned(),
            }],
            ..Answer::plain(State::Up)
        })
    }

    /// Up with three players and shown so at noon.
    fn shown() -> Now {
        let mut now = Now::default();
        now.kept.watch.looked(players("3"), NOON, EVERY);
        now.kept.place = Some(Place::At(ChannelId::new(), MessageId::new()));
        now.shown = Some(Shown {
            news: now.kept.watch.news(),
            rows: now.kept.watch.rows.clone(),
            at: NOON,
        });
        now
    }

    #[test]
    fn news_is_shown_at_once_numbers_wait_and_nothing_is_quiet() {
        let later = NOON + EVERY;
        let mut now = shown();
        now.kept.watch.looked(players("3"), later, EVERY);
        let quiet = now.due_in(NUMBERS, later).unwrap();
        assert_eq!(quiet, HEARTBEAT - Duration::from_secs(30));

        now.kept.watch.looked(players("4"), later, EVERY);
        let numbers = now.due_in(NUMBERS, later).unwrap();
        assert_eq!(numbers, Duration::from_secs(30));

        now.kept
            .watch
            .looked(Some(Answer::plain(State::Down)), later, EVERY);
        assert_eq!(now.due_in(NUMBERS, later), Some(Duration::ZERO));
    }

    #[test]
    fn it_is_written_once_after_a_start_and_never_without_a_place() {
        let mut now = shown();
        now.shown = None;
        assert_eq!(now.due_in(NUMBERS, NOON), Some(Duration::ZERO));
        now.kept.place = None;
        assert_eq!(now.due_in(NUMBERS, NOON), None);
    }
}
