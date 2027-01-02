//! One table of chess without a server, for `scripts/chess-trial.mjs`: what a page posted
//! comes in, what it hears goes out, a line of JSON for each. The words between are read as
//! strictly as the game's window reads them. The games are kept in a file, so that it can be
//! stopped at any moment and started again.
//!
//! ```sh
//! cargo run -q -p yapp-official-bots --example chess_table -- kept.json [a chess engine]
//! ```

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use anyhow::{Context as _, Result, anyhow};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::sync::mpsc;
use yapp_domain::{ChannelId, GameTableId};
use yapp_official_bots::chess::{Engines, Event, Keeps, PlayerId, Someone, Word, play};
use yapp_web_game::link::talk::{Heard, Message, Posted, Said, Somebody, To, Who};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Line {
    /// Who sits there now, whoever came first in front.
    People(Vec<Sits>),
    /// A page's own word, as `yapp.js` posts it.
    Posted {
        seat: u8,
        line: String,
    },
    /// The bot's line to its tables is lost, and there again.
    Away,
    There,
}

#[derive(Deserialize)]
struct Sits {
    seat: u8,
    name: String,
}

#[derive(Serialize)]
struct Hears {
    seat: u8,
    line: String,
}

struct InAFile {
    path: PathBuf,
    kept: Mutex<HashMap<String, Value>>,
}

impl Keeps for InAFile {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }

    async fn stored<T: DeserializeOwned + Send>(&self, key: &str) -> yapp_bot::Result<Option<T>> {
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let value = kept.get(key).cloned().map(serde_json::from_value);
        value
            .transpose()
            .map_err(|e| yapp_bot::Error::Decode(e.to_string()))
    }

    async fn store<T: Serialize + Sync>(&self, key: &str, value: &T) -> yapp_bot::Result<()> {
        let failed = |e: &dyn std::fmt::Display| yapp_bot::Error::Network(e.to_string());
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let value = serde_json::to_value(value).map_err(|e| failed(&e))?;
        kept.insert(key.to_owned(), value);
        let text = serde_json::to_vec(&*kept).map_err(|e| failed(&e))?;
        // Whole or not at all, also if it's stopped here.
        let new = self.path.with_extension("new");
        std::fs::write(&new, text)
            .and_then(|()| std::fs::rename(&new, &self.path))
            .map_err(|e| failed(&e))
    }
}

fn say(seat: u8, heard: &Heard) -> Result<()> {
    let line = heard.to_line();
    println!("{}", serde_json::to_string(&Hears { seat, line })?);
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let path = std::env::args().nth(1).context("a file to keep games in")?;
    let engines = Engines::new(std::env::args_os().nth(2).map(PathBuf::from));
    let kept = match std::fs::read(&path) {
        Ok(text) => serde_json::from_slice(&text)?,
        Err(_) => HashMap::new(),
    };
    let keeps = InAFile {
        path: path.into(),
        kept: Mutex::new(kept),
    };
    let (events, happens) = mpsc::channel(64);
    let (says, mut words) = mpsc::channel::<Word>(64);
    // As after a restart of the server: another table each time, in the same channel.
    let (table, channel) = (
        GameTableId::new(),
        "0198c0de-0000-7000-8000-000000000001".parse::<ChannelId>()?,
    );
    let (lets_go, _forgotten) = mpsc::unbounded_channel();
    let reads = async {
        events.send(Event::There).await.context("it's over")?;
        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        while let Some(line) = lines.next_line().await? {
            let event = match serde_json::from_str(&line)? {
                Line::Away => Event::Away,
                Line::There => Event::There,
                Line::Posted { seat, line } => match Posted::read(&line) {
                    Ok(Posted::Said(Said::Say { to: To::Program, m })) => {
                        let m = m.text().to_owned();
                        Event::Said { table, seat, m }
                    }
                    Ok(_) => continue,
                    Err(why) => {
                        eprintln!("a page's word was refused: {why:?}");
                        continue;
                    }
                },
                Line::People(sits) => {
                    let people = sits.iter().map(|one| Somebody {
                        seat: one.seat,
                        name: one.name.clone(),
                    });
                    let people: Vec<Somebody> = people.collect();
                    for one in &sits {
                        let here = Heard::Here {
                            me: Some(one.seat),
                            lead: sits.first().map(|first| first.seat),
                            people: people.clone(),
                            program: true,
                        };
                        say(one.seat, &here)?;
                    }
                    let someone = |one: Sits| -> Result<Someone> {
                        let player = PlayerId::try_from(format!("trial-{}", one.name));
                        Ok(Someone {
                            seat: one.seat,
                            player: player.map_err(|e| anyhow!("{}: {e}", one.name))?,
                            name: one.name,
                        })
                    };
                    let people = sits.into_iter().map(someone).collect::<Result<_>>()?;
                    Event::Here {
                        table,
                        channel,
                        people,
                    }
                }
            };
            events.send(event).await.context("it's over")?;
        }
        anyhow::Ok(())
    };
    let writes = async {
        while let Some(word) = words.recv().await {
            let m = Message::new(&word.m).context("the bot said something that isn't JSON")?;
            let from = Who::Program;
            say(word.seat, &Heard::Say { from, m })?;
        }
        anyhow::Ok(())
    };
    tokio::select! {
        done = reads => done,
        done = writes => done,
        () = play(&keeps, happens, says, lets_go, engines) => Ok(()),
    }
}
