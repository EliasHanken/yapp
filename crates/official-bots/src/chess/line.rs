//! Chess at YAPP's tables: what happens there goes to [`play`], and what it says goes back
//! ([`yapp_bot::games`]). Its storage is the bot's own on the server.
//!
//! **What it learns of people** is a seat, and a random number once they said yes to that. So
//! everybody is "Guest 3" here, by their seat, as the page is told too. Whoever has no number
//! is somebody new at the next table, and what they chose for their board isn't kept.
//!
//! **It isn't told which channel a table is in.** So a game goes on wherever in the community
//! its two sit down together again.

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use time::OffsetDateTime;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use yapp_bot::games::{self, AtTable, Happens, ProgramTableId, Says, To};
use yapp_bot::{Bot, Client, Result};
use yapp_domain::{ChannelId, GameTableId};

use super::desk::{Event, PlayerId, Someone, Word};
use super::run::{Keeps, play};
use crate::OfficialBot;

pub const CHESS: OfficialBot = OfficialBot {
    manifest: include_str!("chess.toml"),
    id: "yapp.chess",
    build: bot,
};

/// Everywhere in the community, as the desk calls it.
const EVERYWHERE: ChannelId = ChannelId::from_uuid(uuid::Uuid::nil());
/// Before it goes to its tables again, once something ended that.
const AGAIN: Duration = Duration::from_secs(15);
/// What may wait between two parts of it.
const ROOM: usize = 256;

/// It stops with the bot.
struct Runs(JoinHandle<()>);

impl Drop for Runs {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn bot(client: Client) -> Bot {
    let runs = Arc::new(Runs(tokio::spawn(at_its_tables(client.clone()))));
    Bot::new(client).on_event(move |_, _| {
        // Nothing it's told concerns it.
        let _runs = Arc::clone(&runs);
        async { Ok(()) }
    })
}

async fn at_its_tables(client: Client) {
    loop {
        sits(&client, &games::Options::default(), &client).await;
        tokio::time::sleep(AGAIN).await;
    }
}

/// Until the line can't come again, or the games are a later program's.
async fn sits(client: &Client, options: &games::Options, keeps: &impl Keeps) {
    let (to_us, mut happens) = mpsc::channel(ROOM);
    let (says, to_them) = mpsc::channel(ROOM);
    let (events, for_desk) = mpsc::channel(ROOM);
    let (from_desk, mut words) = mpsc::channel(ROOM);
    let (lets_go, mut forgotten) = mpsc::unbounded_channel::<PlayerId>();
    let hears = async {
        while let Some(what) = happens.recv().await {
            for event in events_of(what) {
                if events.send(event).await.is_err() {
                    return;
                }
            }
        }
    };
    let tells = async {
        loop {
            let word = tokio::select! {
                Some(word) = words.recv() => Some(says_of(word)),
                Some(player) = forgotten.recv() => player.number().map(Says::Forgot),
                else => return,
            };
            if let Some(word) = word
                && says.send(word).await.is_err()
            {
                return;
            }
        }
    };
    tokio::select! {
        ended = games::run(client, options, to_us, to_them) => {
            if let Err(e) = ended {
                tracing::warn!(error = %e, "chess has no line to its tables");
            }
        }
        () = play(keeps, for_desk, from_desk, lets_go) => {}
        () = hears => {}
        () = tells => {}
    }
}

/// What the desk is told of it.
pub(super) fn events_of(what: Happens) -> Vec<Event> {
    match what {
        Happens::There(tables) => {
            let tables = tables.into_iter().map(here);
            std::iter::once(Event::There).chain(tables).collect()
        }
        Happens::Away => vec![Event::Away],
        Happens::Here(table) => vec![here(table)],
        Happens::Gone(table) => vec![Event::Here {
            table: desks(table),
            channel: EVERYWHERE,
            people: Vec::new(),
        }],
        Happens::Said { table, seat, m } => {
            let table = desks(table);
            vec![Event::Said { table, seat, m }]
        }
        // By their own choice, so it counts as leaving a game that goes on.
        Happens::Forget(player) => {
            let player = PlayerId::numbered(player);
            let left = Event::Left {
                channel: EVERYWHERE,
                player: player.clone(),
                own_choice: true,
            };
            vec![left, Event::Forgotten { player }]
        }
    }
}

fn here(table: AtTable) -> Event {
    let id = desks(table.table);
    let someone = |person: games::Person| Someone {
        seat: person.seat,
        player: match person.player {
            Some(player) => PlayerId::numbered(player),
            None => PlayerId::guest(id, person.seat),
        },
        name: format!("Guest {}", person.seat),
    };
    Event::Here {
        table: id,
        channel: EVERYWHERE,
        people: table.people.into_iter().map(someone).collect(),
    }
}

pub(super) fn says_of(word: Word) -> Says {
    Says::Say {
        table: ProgramTableId::from_uuid(word.table.as_uuid()),
        to: To::Seat(word.seat),
        m: word.m,
    }
}

/// The table as the desk names it. Only the name of its type is another.
fn desks(table: ProgramTableId) -> GameTableId {
    GameTableId::from_uuid(table.as_uuid())
}

impl Keeps for Client {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }

    async fn stored<T: DeserializeOwned + Send>(&self, key: &str) -> Result<Option<T>> {
        Client::stored(self, key).await
    }

    async fn store<T: Serialize + Sync>(&self, key: &str, value: &T) -> Result<()> {
        Client::store(self, key, value).await
    }
}
