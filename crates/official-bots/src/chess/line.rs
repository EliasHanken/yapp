//! Chess at YAPP's tables: what happens there goes to [`play`], and what it says goes back
//! ([`yapp_bot::games`]). Its storage is the bot's own on the server.
//!
//! **What it learns of people** is a seat, and a random number once they said yes to that. So
//! everybody is "Guest 3" here, by their seat, as the page is told too. Whoever has no number
//! is somebody new at the next table, and what they chose for their board isn't kept.
//!
//! **It isn't told which channel a table is in.** So a game goes on wherever in the community
//! its two sit down together again. Another game that names this program is kept apart from it:
//! nobody's game of chess goes on in another page.

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use time::OffsetDateTime;
use tokio::sync::{mpsc, watch};
use tokio::time::timeout;
use yapp_bot::games::{self, AtTable, Happens, ProgramTableId, Says, To};
use yapp_bot::{Bot, Client, Error, Result};
use yapp_domain::{ChannelId, GameLabel, GameTableId};

use super::desk::{Event, PlayerId, Someone, Word};
use super::engine::Engines;
use super::run::{Keeps, play};
use crate::OfficialBot;

pub const CHESS: OfficialBot = OfficialBot {
    manifest: include_str!("chess.toml"),
    id: "yapp.chess",
    build: bot,
    page: Some(super::page::PAGE),
};

/// Before it goes to its tables again, once something ended that.
const AGAIN: Duration = Duration::from_secs(15);
/// What may wait between two parts of it.
const ROOM: usize = 256;
/// To keep what isn't kept yet, once the line is over: a little more than [`play`] gives itself.
const TO_END: Duration = Duration::from_secs(12);

fn bot(client: Client) -> Bot {
    // It goes with the bot, and that's how the task hears of it.
    let (runs, stops) = watch::channel(());
    tokio::spawn(at_its_tables(client.clone(), stops));
    let runs = Arc::new(runs);
    Bot::new(client).on_event(move |_, _| {
        // Nothing it's told concerns it.
        let _runs = Arc::clone(&runs);
        async { Ok(()) }
    })
}

async fn at_its_tables(client: Client, mut stops: watch::Receiver<()>) {
    let options = games::Options::default();
    loop {
        let line = async |to_us, to_them| {
            tokio::select! {
                ended = games::run(&client, &options, to_us, to_them) => ended,
                _ = stops.changed() => Ok(()),
            }
        };
        sits(&client, Engines::of_this_server().await, line).await;
        tokio::select! {
            _ = stops.changed() => return,
            () = tokio::time::sleep(AGAIN) => {}
        }
    }
}

/// Until `line` can't come again, or the games are a later program's. What isn't kept yet by
/// then is kept before this returns.
pub(super) async fn sits<L>(keeps: &impl Keeps, engines: Engines, line: L)
where
    L: AsyncFnOnce(mpsc::Sender<Happens>, mpsc::Receiver<Says>) -> Result<()>,
{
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
    let mut plays = std::pin::pin!(play(keeps, for_desk, from_desk, lets_go, engines));
    let ended = tokio::select! {
        ended = line(to_us, to_them) => ended,
        () = &mut plays => return,
        () = hears => Ok(()),
        () = tells => Ok(()),
    };
    let ends = async {
        if let Err(e) = ended {
            tracing::warn!(error = %e, "chess has no line to its tables");
            // The games are the other's to keep now.
            if let Error::Replaced = e {
                let _ = events.send(Event::Away).await;
            }
        }
        drop(events);
    };
    // Nobody hears it any more.
    let nowhere = async { while words.recv().await.is_some() {} };
    let all = async { tokio::join!(plays, ends, nowhere) };
    if timeout(TO_END, all).await.is_err() {
        tracing::warn!("chess stopped before all was kept");
    }
}

/// Where a game's tables are, as the desk calls it: everywhere in the community. Two games of
/// one name don't exist, whatever its case.
fn everywhere(game: &GameLabel) -> ChannelId {
    // FNV-1a. It has to be the same after a restart.
    let sign = |sum: u128, byte: u8| {
        (sum ^ u128::from(byte)).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b)
    };
    let name = game.as_str().to_lowercase();
    let sum = name
        .bytes()
        .fold(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d, sign);
    ChannelId::from_uuid(uuid::Uuid::from_u128(sum))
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
        Happens::Gone(table) => vec![Event::Gone {
            table: desks(table),
        }],
        Happens::Said { table, seat, m } => {
            let table = desks(table);
            vec![Event::Said { table, seat, m }]
        }
        Happens::Forget(player) => vec![Event::Forgotten {
            player: PlayerId::numbered(player),
        }],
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
        channel: everywhere(&table.game),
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
