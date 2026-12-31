//! A server in memory, in made-up time, with the real one's limits: hours pass in a
//! moment.
#![allow(clippy::unwrap_used)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use time::OffsetDateTime;
use time::macros::datetime;
use tokio::time::Instant;
use yapp_bot::types::{ChannelId, ClientMessageId, ErrorCode, MessageId, UserId};
use yapp_bot::{Error, Message, Result};

use super::server::Server;

/// When it starts.
pub const NOW: OffsetDateTime = datetime!(2026-12-22 18:00 UTC);
pub const MINUTE: Duration = Duration::from_secs(60);
pub const HOUR: Duration = Duration::from_secs(3600);

/// What's stored, posted and shown outlives a desk.
#[derive(Clone)]
pub struct Fake {
    began: Instant,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
pub struct State {
    pub kept: HashMap<String, serde_json::Value>,
    pub posts: Vec<(ClientMessageId, String)>,
    /// Every change of a card, and when.
    pub edits: Vec<(Instant, MessageId, Message)>,
    /// People who can't read the channel any more, and cards that are deleted.
    pub gone: HashSet<UserId>,
    pub deleted: HashSet<MessageId>,
    /// Channels the bot can't see.
    pub locked: HashSet<ChannelId>,
    /// Nothing answers.
    pub down: bool,
    /// Storage doesn't take anything.
    pub full: bool,
    /// Storage fails for keys that begin so.
    pub broken: Option<&'static str>,
    /// How much longer storage takes.
    pub slow: Duration,
    /// How much longer it takes to say whether a card is there.
    pub slow_looks: Duration,
    /// Changes of a card don't get through.
    pub no_edits: bool,
    /// The next post arrives, but the answer to it is lost.
    pub lose_answer: bool,
    /// When the bot stored something, and wrote something: limited as the server does.
    pub stored: VecDeque<Instant>,
    /// How often it was over the limit of storage.
    pub not_stored: usize,
    pub writes: VecDeque<Instant>,
    /// How often it was over a limit of writes.
    pub not_written: usize,
    /// The last write in each channel that wasn't an answer.
    pub last_in: HashMap<ChannelId, Instant>,
}

impl State {
    /// 60 changes of storage a minute.
    fn may_store(&mut self) -> Result<()> {
        if let Err(e) = room(&mut self.stored, 60, MINUTE) {
            self.not_stored += 1;
            return Err(e);
        }
        self.stored.push_back(Instant::now());
        Ok(())
    }

    /// 30 writes a minute and 5,000 a day; and in one `channel`, unless it's an answer to
    /// someone, one a second.
    pub fn may_write(&mut self, channel: Option<ChannelId>) -> Result<()> {
        let may = self.write(channel);
        self.not_written += usize::from(may.is_err());
        may
    }

    fn write(&mut self, channel: Option<ChannelId>) -> Result<()> {
        room(&mut self.writes, 5000, 24 * HOUR)?;
        room(&mut self.writes, 30, MINUTE)?;
        let now = Instant::now();
        if let Some(channel) = channel {
            let last = self.last_in.get(&channel);
            if last.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
                return Err(too_many(Duration::from_secs(1)));
            }
            self.last_in.insert(channel, now);
        }
        self.writes.push_back(now);
        Ok(())
    }
}

/// Whether fewer than `most` of `uses` are in the last `window`.
fn room(uses: &mut VecDeque<Instant>, most: usize, window: Duration) -> Result<()> {
    uses.retain(|at| at.elapsed() < 24 * HOUR);
    match uses.iter().rev().nth(most - 1) {
        Some(at) if at.elapsed() < window => Err(too_many(window - at.elapsed())),
        _ => Ok(()),
    }
}

fn too_many(retry_after: Duration) -> Error {
    Error::Api {
        status: 429,
        code: ErrorCode::RateLimited,
        message: "too many".into(),
        retry_after: Some(Duration::from_secs(retry_after.as_secs() + 1)),
    }
}

impl Fake {
    pub fn new() -> Fake {
        Fake {
            began: Instant::now(),
            state: Arc::default(),
        }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// A request on its way: others get their turn.
    async fn travel(&self) -> Result<()> {
        tokio::time::sleep(Duration::from_millis(5)).await;
        match self.state().down {
            true => Err(Error::Network("nobody there".into())),
            false => Ok(()),
        }
    }

    /// The same, to storage.
    async fn reach(&self, key: &str) -> Result<()> {
        let slow = self.state().slow;
        tokio::time::sleep(slow).await;
        self.travel().await?;
        match self.state().broken {
            Some(broken) if key.starts_with(broken) => Err(Error::Network("cut off".into())),
            _ => Ok(()),
        }
    }

    pub fn posts(&self) -> Vec<String> {
        self.state().posts.iter().map(|(_, p)| p.clone()).collect()
    }

    /// What `card` says now, if it ever changed.
    pub fn card(&self, card: MessageId) -> Option<Message> {
        let state = self.state();
        let of = state.edits.iter().rev().find(|(_, m, _)| *m == card);
        of.map(|(_, _, new)| new.clone())
    }
}

fn refused(status: u16, code: ErrorCode) -> Error {
    Error::Api {
        status,
        code,
        message: "no".into(),
        retry_after: None,
    }
}

impl Server for Fake {
    fn now(&self) -> OffsetDateTime {
        NOW + self.began.elapsed()
    }

    async fn stored<T: DeserializeOwned + Send>(&self, key: &str) -> Result<Option<T>> {
        self.reach(key).await?;
        let kept = self.state().kept.get(key).cloned();
        Ok(kept.map(|v| serde_json::from_value(v).unwrap()))
    }

    async fn store<T: Serialize + Sync>(&self, key: &str, value: &T) -> Result<()> {
        self.reach(key).await?;
        if self.state().full {
            return Err(refused(429, ErrorCode::RateLimited));
        }
        self.state().may_store()?;
        let value = serde_json::to_value(value).unwrap();
        assert!(value.to_string().len() <= 16 * 1024, "too large to keep");
        self.state().kept.insert(key.to_owned(), value);
        Ok(())
    }

    async fn forget(&self, key: &str) -> Result<()> {
        self.reach(key).await?;
        self.state().may_store()?;
        self.state().kept.remove(key);
        Ok(())
    }

    async fn readers(&self, channel: ChannelId, people: &[UserId]) -> Result<Vec<UserId>> {
        self.travel().await?;
        assert!(people.len() <= 100);
        let state = self.state();
        if state.locked.contains(&channel) {
            return Err(refused(404, ErrorCode::NotFound));
        }
        let there = people.iter().filter(|p| !state.gone.contains(p));
        Ok(there.copied().collect())
    }

    async fn edit(&self, channel: ChannelId, message: MessageId, new: Message) -> Result<()> {
        self.travel().await?;
        let mut state = self.state();
        if state.no_edits {
            return Err(Error::Network("cut off".into()));
        }
        if state.deleted.contains(&message) || state.locked.contains(&channel) {
            return Err(refused(404, ErrorCode::NotFound));
        }
        state.may_write(Some(channel))?;
        state.edits.push((Instant::now(), message, new));
        Ok(())
    }

    async fn is_there(&self, channel: ChannelId, message: MessageId) -> Result<bool> {
        let slow = self.state().slow_looks;
        tokio::time::sleep(slow).await;
        self.travel().await?;
        let mut state = self.state();
        if state.no_edits {
            return Err(Error::Network("cut off".into()));
        }
        state.may_write(Some(channel))?;
        Ok(!state.deleted.contains(&message) && !state.locked.contains(&channel))
    }

    async fn post_once(
        &self,
        channel: ChannelId,
        id: ClientMessageId,
        message: Message,
    ) -> Result<()> {
        self.travel().await?;
        let mut state = self.state();
        state.may_write(Some(channel))?;
        if state.posts.iter().all(|(known, _)| *known != id) {
            state.posts.push((id, message.body));
        }
        match std::mem::take(&mut state.lose_answer) {
            true => Err(Error::Network("cut off".into())),
            false => Ok(()),
        }
    }
}

impl crate::chess::Keeps for Fake {
    fn now(&self) -> OffsetDateTime {
        Server::now(self)
    }

    async fn stored<T: DeserializeOwned + Send>(&self, key: &str) -> Result<Option<T>> {
        Server::stored(self, key).await
    }

    async fn store<T: Serialize + Sync>(&self, key: &str, value: &T) -> Result<()> {
        Server::store(self, key, value).await
    }
}
