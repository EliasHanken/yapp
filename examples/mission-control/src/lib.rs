//! **Mission control**: a pretend rocket on a panel, flown by whoever is in the channel.
//!
//! - [`flight`]: the rules. No input or output, so its tests need no clock and no server.
//! - [`page`]: what the panel shows for a flight.
//! - here: the buttons, the clock while something flies, and what's kept.
//!
//! README.md says how to run it and how to make it yours.

pub mod flight;
pub mod page;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_bot::types::ChannelId;
use yapp_bot::{Bot, Client, Interaction, Panel, Result};

use flight::{Flight, Landing, No, Phase};

/// As the manifest calls it.
const PANEL: &str = "mission";
/// So many flights stay on the page.
const SHOWN: usize = 5;

/// The flights of one channel that are over, the oldest first.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Log {
    pub flown: u32,
    pub flights: Vec<Flown>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Flown {
    pub number: u32,
    pub height: u64,
    pub cut_short: bool,
}

impl Log {
    /// The number of the flight after these.
    pub fn next(&self) -> u32 {
        self.flown + 1
    }

    pub fn add(&mut self, landing: Landing) {
        self.flown += 1;
        self.flights.push(Flown {
            number: self.flown,
            height: landing.height,
            cut_short: landing.cut_short,
        });
        let old = self.flights.len().saturating_sub(SHOWN);
        self.flights.drain(..old);
    }
}

/// Every channel's flight. They're gone when the bot stops, and only the [`Log`] is kept:
/// nobody wants to find a rocket halfway up the next morning.
#[derive(Clone)]
struct Control {
    client: Client,
    panel: Panel,
    flights: Flights,
}

type Flights = Arc<Mutex<HashMap<ChannelId, Flight>>>;

/// What a button does to the flight.
type Act = fn(&mut Flight, &Interaction, OffsetDateTime) -> std::result::Result<(), No>;

/// The bot on `client`.
pub fn bot(client: Client) -> Bot {
    let flights = Flights::default();
    let shown = Arc::clone(&flights);
    let panel = Panel::new(PANEL, move |client: Client, channel| {
        let flight = lock(&shown).entry(channel).or_default().clone();
        async move {
            let log: Log = client.stored(&log_of(channel)).await?.unwrap_or_default();
            Ok(page::page(&flight, &log, OffsetDateTime::now_utc()))
        }
    });
    let control = Control {
        client: client.clone(),
        panel: panel.clone(),
        flights,
    };
    let does = |act: Act| {
        let control = control.clone();
        move |pressed| control.clone().press(pressed, act)
    };
    Bot::new(client)
        .panel(&panel)
        .button(page::GO, does(|flight, i, _| say(flight, i, true)))
        .button(page::NO_GO, does(|flight, i, _| say(flight, i, false)))
        .button(page::START, does(|flight, _, now| flight.start(now)))
        .button(page::HOLD, does(|flight, _, _| flight.hold()))
        .button(
            page::THROTTLE,
            does(|flight, _, now| flight.throttle_down(now)),
        )
        .button(page::CLEAR, does(|flight, _, _| flight.clear()))
        .button(page::NEXT, does(|flight, _, _| flight.next_flight()))
}

fn say(flight: &mut Flight, pressed: &Interaction, go: bool) -> std::result::Result<(), No> {
    flight.say(pressed.row().unwrap_or_default(), pressed.user().id, go)
}

impl Control {
    async fn press(self, pressed: Interaction, act: Act) -> Result<()> {
        let channel = pressed.channel_id();
        let (done, lifts_off) = {
            let mut flights = lock(&self.flights);
            let flight = flights.entry(channel).or_default();
            let before = flight.liftoff();
            let done = act(flight, &pressed, OffsetDateTime::now_utc());
            (done, flight.liftoff().filter(|_| before.is_none()))
        };
        self.panel.changed(channel);
        if let Some(liftoff) = lifts_off {
            tokio::spawn(self.fly(channel, liftoff));
        }
        match done {
            Ok(()) => pressed.ack().await,
            Err(no) => pressed.reply_private(why(no)).await,
        }
    }

    /// A new page every few seconds until the flight that lifts off at `liftoff` is over.
    async fn fly(self, channel: ChannelId, liftoff: OffsetDateTime) {
        loop {
            let (phase, wait) = {
                let mut flights = lock(&self.flights);
                let flight = flights.entry(channel).or_default();
                if flight.liftoff() != Some(liftoff) {
                    return;
                }
                let now = OffsetDateTime::now_utc();
                flight.go_on(now);
                (flight.phase(), flight.next_page(now))
            };
            if let Phase::Landed(landing) = phase
                && let Err(e) = self.landed(channel, landing).await
            {
                tracing::warn!(error = %e, "a landing nobody heard of");
            }
            self.panel.changed(channel);
            match wait {
                Some(wait) => tokio::time::sleep(wait).await,
                None => return,
            }
        }
    }

    /// Write it down, and say it in the chat for those who weren't watching.
    async fn landed(&self, channel: ChannelId, landing: Landing) -> Result<()> {
        let add = |log: &mut Log| {
            log.add(landing);
            log.flown
        };
        let number = self.client.update(&log_of(channel), add).await?;
        let news = format!("**Flight {number}.** {}", page::outcome(landing));
        self.client.post(channel, news).await.map(drop)
    }
}

fn why(no: No) -> &'static str {
    match no {
        No::Taken(_) => "Somebody else has that station. Take a free one.",
        No::NotAllGo => "Not everyone says Go yet.",
        No::NotNow => "That was a moment too late or too early.",
    }
}

/// Where a channel's [`Log`] is kept.
fn log_of(channel: ChannelId) -> String {
    format!("flights:{channel}")
}

fn lock(flights: &Flights) -> MutexGuard<'_, HashMap<ChannelId, Flight>> {
    flights.lock().unwrap_or_else(PoisonError::into_inner)
}
