//! What agents do right now (`agents.doing.v1`, threat T217), as the hub holds it: in memory, for each
//! of their jobs, and nowhere else. Whether one may say it is asked elsewhere
//! ([`crate::apps::agents::doing`]).
//!
//! **Who's told** is whoever is subscribed to the job's channel as it's sent, under the lock that also
//! takes channels away: as with its messages. A job that began with a reply only in a thread is told to
//! those alone that are sent such replies. Who loses a channel is told that what they saw there is over.
//!
//! **Changes are told one at a time for each job.** One that comes too soon after the last waits, and
//! then the newest is told, so what stands is never an older word. That it's over doesn't wait.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use time::OffsetDateTime;
use yapp_domain::{ChannelId, InstallationId, MessageId, UserId};
use yapp_protocol::agent_doing::{AgentDoing, AgentDoingDto, AgentDoingKind, MOST_JOBS};
use yapp_protocol::gateway::ServerFrame;

use crate::apps::bot::BotPrincipal;

use super::{Conn, ConnId, EncodedFrame, Hub, Inner, PublishStats, deliver, encode};

/// A job of an agent's: in that channel, begun by that message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AgentJob {
    pub installation: InstallationId,
    pub channel: ChannelId,
    pub order: MessageId,
}

/// What it does for one: the kind, and how many helpers.
pub type AgentWord = (AgentDoingKind, Option<u32>);

/// What was asked of the database before an agent's word is taken.
pub struct AgentMaySay {
    /// Taken before any of it was asked.
    pub as_of: Instant,
    pub bot: BotPrincipal,
    /// The order is a reply only in a thread, which older apps never see (ADR-0015).
    pub only_in_thread: bool,
}

/// Why a word isn't taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentWordRefused {
    TooManyJobs,
    /// It or its owner lost a channel while the database was asked: ask again.
    AskAgain,
}

#[derive(Default)]
pub(super) struct AgentDoings {
    jobs: HashMap<AgentJob, Held>,
    /// The connections that named `agents.doing.v1` and were sent what goes on: from then on they're
    /// told what changes.
    told: HashSet<ConnId>,
}

struct Held {
    bot: BotPrincipal,
    only_in_thread: bool,
    /// Nothing once it's over. It's kept a moment longer then, so that one that begins and ends all
    /// the time is told no faster than one that goes on.
    now: Option<AgentDoingDto>,
    /// What those who see it heard last, and when.
    told: Option<AgentDoingDto>,
    told_at: Option<Instant>,
    /// When the agent said it last, with everything asked that lets it.
    heard: Instant,
    /// Somebody tells of it in a moment ([`Hub::tell_agent_doing`]).
    waits: bool,
}

impl Held {
    fn is_told_to(&self, conn: &Conn) -> bool {
        !self.only_in_thread || conn.threads
    }

    /// It's `user`'s, or is them.
    fn is_of(&self, user: UserId) -> bool {
        is_of(&self.bot, user)
    }

    fn frame(&self, job: &AgentJob, doing: Option<AgentDoingDto>) -> Option<EncodedFrame> {
        encode(&ServerFrame::AgentDoing(self.dto(job, doing)))
    }

    fn dto(&self, job: &AgentJob, doing: Option<AgentDoingDto>) -> AgentDoing {
        AgentDoing {
            channel_id: job.channel,
            agent_id: self.bot.user.id,
            order: job.order,
            doing,
        }
    }
}

/// `bot` is `user`, or their agent.
pub(crate) fn is_of(bot: &BotPrincipal, user: UserId) -> bool {
    bot.user.id == user || bot.owner.as_ref().is_some_and(|owner| owner.id == user)
}

impl Inner {
    /// Tell those who see `job` how it is now, unless they heard. Those that can't be reached go on
    /// `dead`.
    fn tell_job(&mut self, job: &AgentJob, dead: &mut Vec<ConnId>) {
        let AgentDoings { jobs, told } = &mut self.agent_doings;
        let Some(held) = jobs.get_mut(job).filter(|held| held.told != held.now) else {
            return;
        };
        held.told = held.now;
        held.told_at = Some(Instant::now());
        let Some(text) = held.frame(job, held.now) else {
            return;
        };
        let conns = self.by_channel.get(&job.channel).into_iter().flatten();
        let conns = conns.filter(|(id, conn)| told.contains(*id) && held.is_told_to(conn));
        dead.extend(deliver(conns, &text).1);
    }

    /// The agent does `word` for `job`, which is held. It's told now, or after the time that's
    /// returned, by whoever asked.
    fn take_word(
        &mut self,
        job: &AgentJob,
        (kind, helpers): AgentWord,
        every: Duration,
        dead: &mut Vec<ConnId>,
    ) -> Option<Duration> {
        let held = self.agent_doings.jobs.get_mut(job)?;
        // Another kind that nobody heard of in between didn't end the one before.
        let before = [held.now, held.told].into_iter().flatten();
        let since = before.filter(|d| d.kind == kind).map(|d| d.since).next();
        held.now = Some(AgentDoingDto {
            kind,
            helpers,
            since: since.unwrap_or_else(OffsetDateTime::now_utc),
        });
        let wait = held.told_at.map(|at| every.saturating_sub(at.elapsed()));
        match wait.filter(|wait| !wait.is_zero() && held.now != held.told) {
            None => {
                self.tell_job(job, dead);
                None
            }
            Some(_) if held.waits => None,
            Some(wait) => {
                held.waits = true;
                Some(wait)
            }
        }
    }

    /// The jobs that `over` picks are over.
    fn end_jobs(&mut self, over: impl Fn(&AgentJob, &Held) -> bool, dead: &mut Vec<ConnId>) {
        let mut gone = Vec::new();
        for (job, held) in &mut self.agent_doings.jobs {
            if held.now.is_some() && over(job, held) {
                held.now = None;
                gone.push(*job);
            }
        }
        for job in gone {
            self.tell_job(&job, dead);
        }
    }

    /// `users` are about to lose `channels`: what their agents do there is over, and for them what
    /// anybody's does.
    pub(super) fn agent_doings_lost(
        &mut self,
        users: &[UserId],
        channels: &[ChannelId],
        dead: &mut Vec<ConnId>,
    ) {
        let theirs = |held: &Held| users.iter().any(|user| held.is_of(*user));
        self.end_jobs(
            |job, held| channels.contains(&job.channel) && theirs(held),
            dead,
        );
        let AgentDoings { jobs, told } = &self.agent_doings;
        let seen = (jobs.iter())
            .filter(|(job, held)| held.told.is_some() && channels.contains(&job.channel));
        for (job, held) in seen {
            let Some(there) = self.by_channel.get(&job.channel) else {
                continue;
            };
            let conns = users.iter().filter_map(|user| self.by_user.get(user));
            let conns = conns.flatten().filter(|(id, conn)| {
                told.contains(*id) && there.contains_key(*id) && held.is_told_to(conn)
            });
            if let Some(text) = held.frame(job, None) {
                dead.extend(deliver(conns, &text).1);
            }
        }
    }

    /// `channel` is about to go.
    pub(super) fn agent_doings_gone_with(&mut self, channel: ChannelId, dead: &mut Vec<ConnId>) {
        self.end_jobs(|job, _| job.channel == channel, dead);
    }

    /// `conn` came to read `gained`: tell it what goes on there.
    pub(super) fn show_gained_agent_doings(
        &self,
        (id, conn): (&ConnId, &Conn),
        gained: &[ChannelId],
        dead: &mut Vec<ConnId>,
    ) {
        if !self.agent_doings.told.contains(id) {
            return;
        }
        for now in self.agent_doings_seen_by(*id, conn) {
            if gained.contains(&now.channel_id)
                && let Some(text) = encode(&ServerFrame::AgentDoing(now))
            {
                dead.extend(deliver(std::iter::once((id, conn)), &text).1);
            }
        }
    }

    /// What `conn` is to know now: as the others heard it last, so a change that waits comes to all of
    /// them.
    fn agent_doings_seen_by(&self, id: ConnId, conn: &Conn) -> Vec<AgentDoing> {
        let reads = |channel: &ChannelId| {
            let there = self.by_channel.get(channel);
            there.is_some_and(|there| there.contains_key(&id))
        };
        let mut seen: Vec<AgentDoing> = (self.agent_doings.jobs.iter())
            .filter(|(job, held)| {
                held.told.is_some() && held.is_told_to(conn) && reads(&job.channel)
            })
            .map(|(job, held)| held.dto(job, held.told))
            .collect();
        seen.sort_by_key(|now| now.order);
        seen
    }

    pub(super) fn agent_doings_disconnected(&mut self, conn: ConnId) {
        self.agent_doings.told.remove(&conn);
    }
}

impl Hub {
    /// An agent says that it does `word` for `job`. `may` was asked before. If it's to be told later,
    /// after how long: the caller sees to it with [`Hub::tell_agent_doing`]. At most one [`AgentWord`]
    /// of a job is told in `every`.
    pub fn say_agent_doing(
        &self,
        job: AgentJob,
        word: AgentWord,
        may: AgentMaySay,
        every: Duration,
    ) -> Result<Option<Duration>, AgentWordRefused> {
        let mut dead = Vec::new();
        let wait = {
            let mut inner = self.write();
            let owner = may.bot.owner.as_ref().map(|owner| owner.id);
            let lost = |user| (inner.access_lost.get(&user)).is_some_and(|at| *at >= may.as_of);
            if lost(may.bot.user.id) || owner.is_some_and(lost) {
                return Err(AgentWordRefused::AskAgain);
            }
            let others = (inner.agent_doings.jobs.keys())
                .filter(|other| other.installation == job.installation && **other != job);
            if others.count() >= MOST_JOBS {
                return Err(AgentWordRefused::TooManyJobs);
            }
            let heard = Instant::now();
            let held = inner.agent_doings.jobs.entry(job).or_insert(Held {
                bot: may.bot.clone(),
                only_in_thread: may.only_in_thread,
                now: None,
                told: None,
                told_at: None,
                heard,
                waits: false,
            });
            // Its token may be another by now.
            held.bot = may.bot;
            held.heard = heard;
            inner.take_word(&job, word, every, &mut dead)
        };
        self.finish(PublishStats::default(), dead);
        Ok(wait)
    }

    /// An agent says so more often than it may, and nothing was asked. A job that's under way takes the
    /// word all the same, as the newest counts, but holds no longer for it. `None` for any other;
    /// otherwise as [`Hub::say_agent_doing`].
    pub fn say_agent_doing_too_often(
        &self,
        job: AgentJob,
        word: AgentWord,
        every: Duration,
    ) -> Option<Option<Duration>> {
        let mut dead = Vec::new();
        let wait = {
            let mut inner = self.write();
            let held = inner.agent_doings.jobs.get(&job);
            held.filter(|held| held.now.is_some())?;
            inner.take_word(&job, word, every, &mut dead)
        };
        self.finish(PublishStats::default(), dead);
        Some(wait)
    }

    /// Tell of `job` what had to wait, as it is by now.
    pub fn tell_agent_doing(&self, job: AgentJob) {
        let mut dead = Vec::new();
        {
            let mut inner = self.write();
            if let Some(held) = inner.agent_doings.jobs.get_mut(&job) {
                held.waits = false;
            }
            inner.tell_job(&job, &mut dead);
        }
        self.finish(PublishStats::default(), dead);
    }

    /// The jobs that `over` picks are over, whoever's they are.
    pub fn end_agent_doings(&self, over: impl Fn(&AgentJob) -> bool) {
        self.end_agent_jobs(|job, _| over(job));
    }

    fn end_agent_jobs(&self, over: impl Fn(&AgentJob, &Held) -> bool) {
        // Mostly there's none, as with each message that's deleted.
        let any = |inner: &Inner| {
            let mut jobs = inner.agent_doings.jobs.iter();
            jobs.any(|(job, held)| held.now.is_some() && over(job, held))
        };
        if !any(&self.read()) {
            return;
        }
        let mut dead = Vec::new();
        self.write().end_jobs(over, &mut dead);
        self.finish(PublishStats::default(), dead);
    }

    /// End what nobody said again for `holds`, and forget what's been over for `every`.
    pub fn expire_agent_doings(&self, holds: Duration, every: Duration) {
        if self.read().agent_doings.jobs.is_empty() {
            return;
        }
        self.end_agent_jobs(|_, held| held.heard.elapsed() >= holds);
        let lately = |held: &Held| held.told_at.is_some_and(|at| at.elapsed() < every);
        (self.write().agent_doings.jobs)
            .retain(|_, held| held.now.is_some() || held.waits || lately(held));
    }

    /// Whether `job` is under way.
    pub fn has_agent_doing(&self, job: &AgentJob) -> bool {
        let inner = self.read();
        let held = inner.agent_doings.jobs.get(job);
        held.is_some_and(|held| held.now.is_some())
    }

    /// The jobs under way of the agents that `whose` picks.
    pub(crate) fn agent_jobs(
        &self,
        whose: impl Fn(&BotPrincipal) -> bool,
    ) -> Vec<(AgentJob, BotPrincipal)> {
        let inner = self.read();
        (inner.agent_doings.jobs.iter())
            .filter(|(_, held)| held.now.is_some() && whose(&held.bot))
            .map(|(job, held)| (*job, held.bot.clone()))
            .collect()
    }

    /// The agents that do something in `channel`.
    pub fn agents_doing_in(&self, channel: ChannelId) -> Vec<UserId> {
        let inner = self.read();
        (inner.agent_doings.jobs.iter())
            .filter(|(job, held)| held.now.is_some() && job.channel == channel)
            .map(|(_, held)| held.bot.user.id)
            .collect()
    }

    /// What agents do where `conn` may see it, as it connects. From here on, what changes is queued
    /// behind it, and nothing was before.
    pub fn agent_doings_for(&self, conn: ConnId) -> Vec<AgentDoing> {
        let mut inner = self.write();
        let entry = inner.conns.get(&conn).filter(|e| !e.kill.is_killed());
        let Some(user) = entry.map(|entry| entry.user) else {
            return Vec::new();
        };
        inner.agent_doings.told.insert(conn);
        let conns = inner.by_user.get(&user);
        let handle = conns.and_then(|conns| conns.get(&conn));
        handle.map_or_else(Vec::new, |handle| inner.agent_doings_seen_by(conn, handle))
    }

    /// How many jobs the hub holds something of (tests and diagnostics).
    pub fn agent_doing_count(&self) -> usize {
        self.read().agent_doings.jobs.len()
    }
}
