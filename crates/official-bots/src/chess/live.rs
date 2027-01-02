//! What's kept of the games that go on, so that a stop costs nobody a game (section 4 of
//! the plan). All of them are one value, [`LIVE`], written every two seconds: its time says
//! how long the bot was gone, and that time goes to nobody's clock. A long game's older
//! moves have a value of their own, by the game's place.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use yapp_domain::ChannelId;
use yapp_protocol::bot_storage::MAX_STORAGE_VALUE_BYTES;

use super::desk::{Desk, Ended, Going, MOST_GAMES, MOST_READY, Player, Word};
use super::game::Game;
use super::saved::{Unread, Written};

pub const LIVE: &str = "chess:live";
/// Where a [`LIVE`] goes that can't be read.
pub const BROKEN: &str = "chess:live:broken";
/// And the next: the first one says how it began, this is the latest.
pub const BROKEN_AGAIN: &str = "chess:live:broken:2";
/// What this program writes.
const VERSION: u64 = 1;
/// Half moves that go to a value of their own together.
const PART: usize = 40;

/// Where the older moves of the game at `place` are.
pub fn older_key(place: usize) -> String {
    format!("chess:older:{place}")
}

/// All games as they're kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Live {
    v: u64,
    #[serde(with = "time::serde::timestamp::milliseconds")]
    at: OffsetDateTime,
    /// Each read on its own: one that's broken harms no other.
    games: Vec<Value>,
    /// Nobody knows whose games are missing.
    #[serde(default)]
    lost: bool,
    /// Who pressed *Play*, and has no game yet.
    #[serde(default)]
    ready: Vec<Value>,
    /// Who had a game or an end that isn't in it.
    #[serde(default)]
    unsure: Vec<Value>,
}

/// One game. Short names: twenty have to fit.
#[derive(Serialize, Deserialize)]
struct Kept {
    n: usize,
    channel: ChannelId,
    players: [Player; 2],
    /// So many half moves are under [`older_key`].
    #[serde(default)]
    older: usize,
    #[serde(default)]
    may_call_off: bool,
    game: Written,
}

/// A later program wrote it. This one touches nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Newer;

/// Which ends were in a [`Live`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ends(Vec<(usize, u64)>);

/// Moves to keep on their own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Older {
    pub place: usize,
    pub moves: String,
    serial: u64,
    count: usize,
}

impl Live {
    /// `None` for what makes no sense: it's lost, but nobody has to wait for it.
    /// Without a time that can be read it's of `now`: the clocks stood still until then.
    pub fn read(value: &Value, now: OffsetDateTime) -> Result<Option<Live>, Newer> {
        let version = value.get("v").and_then(Value::as_u64);
        if version.is_some_and(|v| v > VERSION) {
            return Err(Newer);
        }
        if let Ok(live) = Live::deserialize(value) {
            return Ok(Some(live));
        }
        let mut value = value.clone();
        let millis = now.unix_timestamp_nanos() / 1_000_000;
        if let Some(all) = value.as_object_mut() {
            let at = json!(i64::try_from(millis).unwrap_or_default());
            all.insert("at".to_owned(), at);
        }
        Ok(Live::deserialize(&value).ok())
    }

    /// The places whose older moves are needed to read it.
    pub fn needs(&self) -> Vec<usize> {
        let kept = self.games.iter().filter_map(|g| Kept::deserialize(g).ok());
        kept.filter(|k| k.older > 0).map(|k| k.n).collect()
    }
}

impl Desk {
    /// The games as they were kept, with the older moves of those that [`Live::needs`]
    /// named. They stand still until the bot is at its tables.
    pub fn read(
        live: Live,
        older: &BTreeMap<usize, String>,
        now: OffsetDateTime,
        chance: fastrand::Rng,
    ) -> Result<Desk, Newer> {
        if live.v > VERSION {
            return Err(Newer);
        }
        // Since then nobody could play.
        let mut desk = Desk::new(live.at.min(now), chance);
        let ready = live.ready.iter().take(MOST_READY);
        desk.ready = ready
            .filter_map(|r| Deserialize::deserialize(r).ok())
            .collect();
        let unsure = live.unsure.iter().take(MOST_READY);
        let unsure = unsure.filter_map(|r| Deserialize::deserialize(r).ok());
        desk.unsure = unsure.collect();
        let mut lost = live.lost;
        for (nth, value) in live.games.into_iter().enumerate() {
            let place = value.get("n").and_then(Value::as_u64);
            let place = place.and_then(|n| usize::try_from(n).ok());
            let Some(place) = place.filter(|n| *n < MOST_GAMES && desk.games[*n].is_none()) else {
                tracing::warn!(nth, "a game of chess that was kept can't be read");
                lost |= !desk.asks_whose(&value);
                continue;
            };
            let Ok(kept) = Kept::deserialize(&value) else {
                tracing::warn!(nth, "a game of chess that was kept can't be read");
                lost |= !desk.asks_whose(&value);
                continue;
            };
            let older = older.get(&place).map(String::as_str).unwrap_or_default();
            match Game::read(&kept.game, older, now) {
                Ok(game) => {
                    let ended = game.ended().map(|_| Ended::new(now, true, &kept.players));
                    desk.games[place] = Some(Going {
                        game,
                        channel: kept.channel,
                        players: kept.players,
                        older: kept.older,
                        serial: desk.next_serial(),
                        may_call_off: kept.may_call_off,
                        ended,
                    });
                }
                Err(Unread::Newer) => {
                    lost |= !desk.asks_whose(&value);
                    desk.newer.insert(place, value);
                }
                Err(Unread::Damaged) => {
                    tracing::warn!(nth, "a game of chess that was kept is damaged");
                    lost |= !desk.asks_whose(&value);
                }
            }
        }
        if lost {
            desk.lost_some(now);
        }
        Ok(desk)
    }

    /// Whose game that was, if it still says so: they're asked before their next.
    fn asks_whose(&mut self, value: &Value) -> bool {
        #[derive(Deserialize)]
        struct Whose {
            channel: ChannelId,
            players: [Player; 2],
        }
        let Ok(Whose { channel, players }) = Whose::deserialize(value) else {
            return false;
        };
        let people = players.into_iter().map(|player| player.id);
        let people = people.filter(|id| id.computer().is_none());
        self.unsure.extend(people.map(|id| (channel, id)));
        true
    }

    /// The games as of the last time told, to be written.
    pub fn live(&mut self, now: OffsetDateTime) -> (Live, Ends) {
        self.changed = false;
        let mut ends = Vec::new();
        let mut games: Vec<Value> = self.newer.values().cloned().collect();
        for (place, going) in self.games.iter().enumerate().take(MOST_GAMES) {
            let Some(going) = going else { continue };
            if going.game.ended().is_some() {
                ends.push((place, going.serial));
            }
            let kept = Kept {
                n: place,
                channel: going.channel,
                players: going.players.clone(),
                older: going.older,
                may_call_off: going.may_call_off,
                game: going.game.write(going.older),
            };
            games.push(serde_json::to_value(kept).unwrap_or_default());
        }
        let (unsure, lost) = self.has_lost();
        let mut live = Live {
            v: VERSION,
            // Away, the time doesn't start anew: it's how long nobody could play.
            at: self.away.unwrap_or(now),
            games,
            lost,
            unsure: unsure.iter().map(|one| json!(one)).collect(),
            ready: self.ready.iter().map(|ready| json!(ready)).collect(),
        };
        // With twenty long games there's no room for them: then everybody is asked.
        let size = serde_json::to_string(&live).map_or(0, |text| text.len());
        if size > MAX_STORAGE_VALUE_BYTES && !live.unsure.is_empty() {
            live.unsure = Vec::new();
            live.lost = true;
        }
        (live, Ends(ends))
    }

    /// That one is written: how those games ended may be told.
    pub fn kept(&mut self, ends: &Ends, now: OffsetDateTime) -> Vec<Word> {
        for (place, serial) in &ends.0 {
            let going = self.games[*place].as_mut();
            if let Some(going) = going.filter(|g| g.serial == *serial)
                && let Some(ended) = &mut going.ended
            {
                ended.kept = true;
            }
        }
        self.tick(now)
    }

    /// Moves that have to be written on their own next, if there are any.
    pub fn older(&self) -> Option<Older> {
        // Another bot may have a game at that place by now.
        if self.away.is_some() {
            return None;
        }
        let games = self.games.iter().enumerate().take(MOST_GAMES);
        games
            .filter_map(|(place, going)| {
                let going = going.as_ref()?;
                let count = going.game.ply() / PART * PART;
                (count > going.older).then(|| Older {
                    place,
                    moves: going.game.older(count),
                    serial: going.serial,
                    count,
                })
            })
            .next()
    }

    /// Those are written, and needn't be in `live` any more.
    pub fn older_kept(&mut self, older: &Older) {
        let going = self.games[older.place].as_mut();
        if let Some(going) = going.filter(|g| g.serial == older.serial) {
            going.older = older.count;
        }
    }
}
