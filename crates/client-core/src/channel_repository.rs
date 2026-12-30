//! A channel's repository on GitHub from the client (`channel.repository.v1`): which channel
//! has one, kept on this device so that numbers are links at once when the app opens;
//! choosing it; and what a number leads to. The server asks GitHub; this app never does.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, Repository};
use yapp_protocol::http::ListWorkspacesResponse;
use yapp_protocol::link_cards::{LinkCardDto, NumberResponse, SetChannelRepositoryRequest};

use crate::cache::Cache;
use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

/// The repositories as last told, as JSON by channel.
const TOLD: &str = "channel_repositories";
/// How long an answer about a number is good here. The server decides when to ask GitHub
/// again; this only spares it a question each time the pointer passes.
const GOOD_FOR: Duration = Duration::from_secs(5 * 60);

type ByChannel = HashMap<ChannelId, String>;

/// What a number leads to, if the server could say, and when it was asked.
type Answer = (Instant, Option<LinkCardDto>);

#[derive(Default)]
pub(crate) struct Repositories {
    /// The server lets a channel have one.
    server: AtomicBool,
    /// Once they've been read: they're asked for with every message drawn.
    known: Mutex<Option<ByChannel>>,
    answers: Mutex<HashMap<(ChannelId, u32), Answer>>,
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What's kept on this device; nothing if it can't be read.
fn kept(cache: &Cache) -> ByChannel {
    let stored = cache.pref(TOLD).ok().flatten();
    stored
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

impl Repositories {
    /// The server said whether channels have one, on connecting.
    pub(crate) fn connected(&self, server: bool) {
        self.server.store(server, Ordering::Relaxed);
    }

    /// Take what the workspace list says, and keep it if it's new.
    pub(crate) fn take_directory(&self, cache: &Cache, dir: &ListWorkspacesResponse) {
        let told: ByChannel = (dir.workspaces.iter())
            .flat_map(|w| &w.channels)
            .filter_map(|c| Some((c.id, c.repository.clone()?)))
            .collect();
        let mut known = lock(&self.known);
        let before = known.get_or_insert_with(|| kept(cache));
        if *before == told {
            return;
        }
        // The same number may mean something else now.
        lock(&self.answers).retain(|(channel, _), _| before.get(channel) == told.get(channel));
        let stored = serde_json::to_string(&told)
            .map_err(|e| ClientError::Corrupt(e.to_string()))
            .and_then(|json| cache.queue_pref(TOLD, &json));
        if let Err(e) = stored {
            tracing::warn!(error = %e, "keeping the channels' repositories failed");
        }
        *known = Some(told);
    }

    fn of(&self, cache: &Cache, channel: ChannelId) -> Option<Repository> {
        let mut known = lock(&self.known);
        let known = known.get_or_insert_with(|| kept(cache));
        // Read again here: what a link is built from is checked where it's built.
        known.get(&channel).and_then(|name| Repository::parse(name))
    }

    /// What was said of `number` in `channel` not long before `now`.
    fn answer(&self, channel: ChannelId, number: u32, now: Instant) -> Option<Option<LinkCardDto>> {
        let mut answers = lock(&self.answers);
        answers.retain(|_, (at, _)| now.duration_since(*at) < GOOD_FOR);
        answers
            .get(&(channel, number))
            .map(|(_, card)| card.clone())
    }

    #[cfg(feature = "testing")]
    pub(crate) fn pretend(&self, channel: ChannelId, repository: Option<&Repository>) {
        let mut known = lock(&self.known);
        let known = known.get_or_insert_default();
        match repository {
            Some(repository) => known.insert(channel, repository.to_string()),
            None => known.remove(&channel),
        };
    }

    #[cfg(feature = "testing")]
    pub(crate) fn pretend_answer(&self, number: (ChannelId, u32), card: Option<LinkCardDto>) {
        lock(&self.answers).insert(number, (Instant::now(), card));
    }
}

impl ClientHandle {
    /// Whether a channel can have a repository on this server: offer to choose one only then.
    pub fn server_has_repositories(&self) -> bool {
        self.shared.repositories.server.load(Ordering::Relaxed)
    }

    /// The repository that `#123` in `channel`'s messages means, as the server last said;
    /// also while offline.
    pub fn channel_repository(&self, channel: ChannelId) -> Option<Repository> {
        self.shared.repositories.of(&self.shared.cache, channel)
    }

    /// Have `#123` in `channel` mean `repository`'s, or nothing (who manages webhooks).
    pub async fn choose_repository(
        &self,
        channel: ChannelId,
        repository: Option<&Repository>,
    ) -> Result<()> {
        let path = format!("/v1/channels/{channel}/repository");
        let body = SetChannelRepositoryRequest {
            repository: repository.map(ToString::to_string),
        };
        self.shared
            .api
            .send_json(reqwest::Method::PUT, &path, &body)
            .await?;
        self.refresh_workspaces().await
    }

    /// What `#number` in `channel` leads to, as far as the server can say: nothing for one
    /// that isn't there or isn't public, or while GitHub can't be asked.
    pub async fn number_leads_to(
        &self,
        channel: ChannelId,
        number: u32,
    ) -> Result<Option<LinkCardDto>> {
        let repositories = &self.shared.repositories;
        let asked = Instant::now();
        if let Some(known) = repositories.answer(channel, number, asked) {
            return Ok(known);
        }
        let about = self.channel_repository(channel);
        let path = format!("/v1/channels/{channel}/repository/{number}");
        let NumberResponse { card } = self.shared.api.get_json(&path).await?;
        // Another was chosen meanwhile: which one this is of, nobody knows.
        if self.channel_repository(channel) != about {
            return Ok(None);
        }
        lock(&repositories.answers).insert((channel, number), (asked, card.clone()));
        Ok(card)
    }
}
