//! How it is with the agent that the field asks, as the light round the field shows it and the line
//! under it says it. All of it is what the server told; nothing here goes by a clock of its own.
//!
//! That an agent is done is told by nobody in so many words: what it does is over when it stopped,
//! and when its program died too. So it only counts as done if its job's page says so, or if it
//! wrote something right before. What you stopped yourself isn't done.

use std::time::{Duration, Instant};

use gpui::{App, Context};
use yapp_client_core::cache::MessageView;
use yapp_domain::{ChannelId, MessageId, UserId};

use crate::ball::State;
use crate::shell::Shell;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mood {
    Rest,
    /// It thinks, reads or looks for something.
    Thinks,
    /// It makes something, or says no more than that it's at work.
    Builds {
        helpers: u32,
    },
    /// It waits for your yes.
    Needs,
    /// It just got done, and you haven't written since.
    Done,
}

impl Mood {
    /// Of an agent that does `state`, with so many `helpers`.
    fn of(state: State, helpers: u32) -> Mood {
        match state {
            State::YourYes => Mood::Needs,
            State::Reasoning
            | State::Reading
            | State::Searching
            | State::Lighthouse
            | State::Compacting => Mood::Thinks,
            _ => Mood::Builds { helpers },
        }
    }
}

/// An answer this long before the end was the end of it. The server waits longer than that before
/// it takes an agent for gone ([`HOLDS_FOR_S`](yapp_protocol::agent_doing::HOLDS_FOR_S)).
const ANSWERED: Duration = Duration::from_secs(20);
/// The page or the answer may come so much later than the word that it's over.
const COMES: Duration = Duration::from_secs(10);

/// The light is awake for longer than this after a key, and sees the next one by itself.
const WAKES_AFTER: Duration = Duration::from_secs(20);

/// How the work ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum End {
    /// Its page says that it's done.
    Done,
    /// It answered, and has no page.
    Answered,
}

/// What the agent that's asked was seen doing in this channel.
#[derive(Default)]
pub(super) struct Followed {
    whom: Option<(ChannelId, UserId)>,
    work: Option<Work>,
    end: Option<End>,
}

struct Work {
    order: Option<MessageId>,
    /// The agent's newest message, and when that changed while it worked.
    newest: Option<Said>,
    said_at: Option<Instant>,
    /// You told it to stop.
    stopped: bool,
    over: Option<Instant>,
}

#[cfg(feature = "drawing-bench")]
impl super::AiField {
    /// The agent that's asked answers right now.
    pub(crate) fn just_done(&mut self) {
        if let Some(work) = &mut self.followed.work {
            work.said_at = Some(Instant::now() + Duration::from_secs(3600));
        }
    }
}

/// A message, as far as it's needed to see that it changed.
type Said = (MessageId, usize, bool);

impl Followed {
    /// You wrote something: what ended before that is no news any more.
    pub(super) fn goes_on(&mut self) {
        self.end = None;
    }
}

impl Shell {
    /// Before each draw: what the agent that's asked does, and whether it just got done.
    pub(super) fn follow_asked(&mut self, cx: &App) {
        let now = cx.background_executor().now();
        let whom = self.channel.zip(self.asks_agent().map(|agent| agent.id));
        if self.ai_field.followed.whom != whom {
            self.ai_field.followed = Followed {
                whom,
                ..Followed::default()
            };
        }
        let Some((channel, agent)) = whom else {
            return;
        };
        let works = self.agent_does(agent).is_some();
        let before = self.ai_field.followed.work.take();
        if !works && before.is_none() {
            return;
        }
        let newest = self.newest_of(agent);
        let mut work = match before {
            // It went on, or this is the next.
            Some(work) if !works || work.over.is_none() => work,
            _ => Work {
                order: None,
                newest,
                said_at: None,
                stopped: false,
                over: None,
            },
        };
        if work.newest != newest {
            (work.newest, work.said_at) = (newest, Some(now));
        }
        work.stopped |= self.ai_field.stops.was_told(channel, agent);
        if works {
            let doing = self.client.agent_doing(channel, agent);
            work.order = doing.first().map(|doing| doing.order).or(work.order);
            self.ai_field.followed.end = None;
            self.ai_field.followed.work = Some(work);
            return;
        }
        let over = *work.over.get_or_insert(now);
        if work.stopped || now > over + COMES {
            return;
        }
        let page = work.order.map(|order| self.job_ended(order, agent));
        let end = match page.unwrap_or_default() {
            // Its page tells it, and isn't here yet.
            JobEnd::NotKnown => None,
            JobEnd::Done => Some(End::Done),
            JobEnd::Otherwise => return,
            JobEnd::NoPage => {
                let said = work.said_at.is_some_and(|said| said + ANSWERED >= over);
                said.then_some(End::Answered)
            }
        };
        match end {
            Some(end) => self.ai_field.followed.end = Some(end),
            None => self.ai_field.followed.work = Some(work),
        }
    }

    fn newest_of(&self, agent: UserId) -> Option<Said> {
        let rows = self.list.as_ref()?.loaded_rows();
        let last = rows.filter(|row: &&MessageView| row.author.id == agent && !row.deleted);
        let last = last.last()?;
        Some((last.id?, last.body.len(), last.edited))
    }

    pub(super) fn how_it_ended(&self) -> Option<End> {
        self.ai_field.followed.end
    }

    /// How it is with the agent that's asked.
    pub(crate) fn asked_mood(&self) -> Mood {
        let Some(agent) = self.asks_agent().map(|agent| agent.id) else {
            return Mood::Rest;
        };
        match self.agent_does(agent) {
            Some((state, _)) => Mood::of(state, self.helpers_of(agent)),
            None if self.how_it_ended().is_some() => Mood::Done,
            None => Mood::Rest,
        }
    }

    /// How many help `agent` here, if it said so.
    fn helpers_of(&self, agent: UserId) -> u32 {
        let doing = (self.channel).map(|channel| self.client.agent_doing(channel, agent));
        let doing = doing.and_then(|doing| doing.first().copied());
        doing.and_then(|doing| doing.helpers).unwrap_or(0)
    }

    /// Something was written in the field.
    pub(crate) fn ai_field_typed(&mut self, cx: &App) {
        if self.asks_agent().is_some() {
            self.ai_field.typed = Some(cx.background_executor().now());
            self.ai_field.followed.goes_on();
            self.ai_field.told = None;
        }
    }

    /// You pressed a key, wherever: the light wakes up if it had gone to rest.
    pub(crate) fn you_are_here(&mut self, cx: &mut Context<Self>) {
        if self.asks_agent().is_some() {
            let now = cx.background_executor().now();
            let slept = (self.ai_field.you).is_none_or(|you| now > you + WAKES_AFTER);
            self.ai_field.you = Some(now);
            if slept {
                cx.notify();
            }
        }
    }
}

/// What the page of a job says of how that ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum JobEnd {
    /// The job has no page.
    #[default]
    NoPage,
    /// It has one, which doesn't say it yet or isn't here.
    NotKnown,
    Done,
    /// It was stopped, or isn't as it should be.
    Otherwise,
}
