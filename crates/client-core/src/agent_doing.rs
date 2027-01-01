//! What kind of work agents do right now, such as "Reading" (`agents.doing.v1`): one word for each of
//! their jobs, as the server last said. Held in memory only, and gone with the connection: the server
//! says it again. It also says when it's over, so nothing here goes by a clock.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use time::OffsetDateTime;
use yapp_domain::{ChannelId, MessageId, UserId};
use yapp_protocol::agent_doing::{self, AgentDoingKind};

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// What an agent does for one of its jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentDoing {
    /// The message that began the job.
    pub order: MessageId,
    /// One that this app doesn't know is [`AgentDoingKind::Working`].
    pub kind: AgentDoingKind,
    /// How many helpers, with [`AgentDoingKind::Helpers`], if it said:
    /// [`MOST_HELPERS`](agent_doing::MOST_HELPERS) is that many or more.
    pub helpers: Option<u32>,
    /// Since when it does this kind of work, by the server's clock: it may be a little ahead of this
    /// computer's.
    pub since: OffsetDateTime,
}

#[derive(Default)]
pub(crate) struct AgentDoings {
    /// The server has it, as it said on connecting last.
    server: AtomicBool,
    now: Mutex<BTreeMap<(ChannelId, UserId, MessageId), AgentDoing>>,
}

impl AgentDoings {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<(ChannelId, UserId, MessageId), AgentDoing>> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Connected (`ready`), to a server that has it or not.
pub(crate) fn connected(sh: &Shared, server: bool) {
    sh.agent_doings.server.store(server, Ordering::Relaxed);
}

/// Disconnected: what agents do isn't known any more.
pub(crate) fn disconnected(sh: &Shared) {
    let had = std::mem::take(&mut *sh.agent_doings.lock());
    let mut channels: Vec<ChannelId> = had.into_keys().map(|(channel, ..)| channel).collect();
    channels.dedup();
    for channel in channels {
        changed(sh, channel);
    }
}

/// `agent.doing`.
pub(crate) fn received(sh: &Shared, now: agent_doing::AgentDoing) {
    let job = (now.channel_id, now.agent_id, now.order);
    let doing = now.doing.map(|doing| AgentDoing {
        order: now.order,
        kind: doing.kind,
        helpers: agent_doing::helpers_of(doing.kind, doing.helpers),
        since: doing.since,
    });
    let before = {
        let mut held = sh.agent_doings.lock();
        match doing {
            Some(doing) => held.insert(job, doing),
            None => held.remove(&job),
        }
    };
    if before != doing {
        changed(sh, now.channel_id);
    }
}

fn changed(sh: &Shared, channel_id: ChannelId) {
    let _ = sh
        .events
        .send(ClientEvent::AgentDoingChanged { channel_id });
}

impl ClientHandle {
    /// Whether the server says what agents do.
    pub fn server_has_agent_doing(&self) -> bool {
        self.shared.agent_doings.server.load(Ordering::Relaxed)
    }

    /// The server says what an agent does.
    #[cfg(feature = "testing")]
    pub fn pretend_agent_doing(&self, now: agent_doing::AgentDoing) {
        received(&self.shared, now);
    }

    /// What `agent` does in `channel` now: one for each of its jobs there, the one that was asked for
    /// first first. Nothing for an agent you've blocked, while disconnected, and from an older server.
    /// [`ClientEvent::AgentDoingChanged`] says when to ask again.
    pub fn agent_doing(&self, channel: ChannelId, agent: UserId) -> Vec<AgentDoing> {
        if self.shared.blocks.contains(agent) {
            return Vec::new();
        }
        let held = self.shared.agent_doings.lock();
        let jobs = held.iter();
        jobs.filter(|((there, who, _), _)| (*there, *who) == (channel, agent))
            .map(|(_, doing)| *doing)
            .collect()
    }

    /// The agents that are at work now on what the message `order` in `channel` asks for, but for
    /// those you've blocked.
    pub fn agents_doing_for(&self, channel: ChannelId, order: MessageId) -> Vec<UserId> {
        let held = self.shared.agent_doings.lock();
        let of_it = held
            .keys()
            .filter(|(there, _, of)| (*there, *of) == (channel, order));
        let agents = of_it.map(|(_, agent, _)| *agent);
        agents
            .filter(|agent| !self.shared.blocks.contains(*agent))
            .collect()
    }
}
