//! The plans this agent wrote, so that a Build that answers one builds that and nothing else
//! (ADR-0022, 18). What lies here counts, and not what the channel says: a plan could have been changed
//! or deleted there meanwhile, or be another agent's.
//!
//! Only ids, texts and whom it was for. It never leaves this computer but as the message it was.

use std::collections::VecDeque;
use std::path::PathBuf;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use yapp_bot::types::{AgentWay, BotMessageDto};
use yapp_domain::{ChannelId, MessageId, Seq, UserId};

use crate::job::shown::{CUT, SHALL_I};
use crate::orders::Order;
use crate::own::{Kind, Own};
use crate::words::Me;

/// So many are kept. Older ones are asked for anew.
const PLANS: usize = 20;
/// So many messages are known to be no plans.
const OTHERS: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub message: MessageId,
    /// Its place in the channel, by which it's read once more. Nothing until we saw it there.
    seq: Option<Seq>,
    channel: ChannelId,
    /// Whose order it was.
    owner: UserId,
    /// Word for word as it was sent.
    text: String,
}

impl Plan {
    pub fn seq(&self) -> Option<Seq> {
        self.seq
    }

    pub fn text(&self) -> &str {
        let without = self.text.strip_suffix(SHALL_I);
        without.unwrap_or(&self.text).trim_end()
    }

    /// Whether it still stands there as it was written, for whoever gives the order `by` now.
    pub fn is_still(&self, now: Option<&BotMessageDto>, me: &Me, by: UserId) -> bool {
        self.owner == by
            && self.channel == me.channel
            && now.is_some_and(|now| {
                now.id == self.message
                    && now.author.id == me.agent
                    && now.channel_id == self.channel
                    && !now.deleted
                    && !now.forwarded
                    && now.edited_at.is_none()
                    && now.body == self.text
            })
    }
}

/// What a Build answers.
#[derive(Debug, PartialEq, Eq)]
pub enum Answers {
    /// No plan, so it's an order as any other.
    Nothing,
    Plan(Plan),
    /// It could be a plan, and it's none that we know.
    Another,
}

pub struct Plans {
    own: Own,
    /// Oldest first.
    all: Vec<Plan>,
    /// Those on their way to YAPP, by the number of their post.
    sent: Vec<(u64, Plan)>,
    /// Messages seen in the channel that are no plan: a person's, or our own.
    others: VecDeque<MessageId>,
    /// Our own that could be a plan and aren't in `all`, or not yet.
    unknown: VecDeque<(MessageId, Option<Seq>)>,
}

impl Plans {
    pub fn of(own: &Own) -> Plans {
        let kept = std::fs::read_to_string(file(own)).ok();
        let all = kept.and_then(|kept| serde_json::from_str(&kept).ok());
        Plans {
            own: own.clone(),
            // Without them each plan is asked for anew.
            all: all.unwrap_or_default(),
            sent: Vec::new(),
            others: VecDeque::new(),
            unknown: VecDeque::new(),
        }
    }

    /// Something stands in the channel.
    pub fn sees(&mut self, message: &BotMessageDto, me: &Me) -> Result<()> {
        let is_ours = message.author.id == me.agent;
        if let Some(plan) = self.all.iter_mut().find(|plan| plan.message == message.id) {
            if plan.seq.is_none() {
                plan.seq = message.seq;
                return self.keep();
            }
        } else if is_ours && could_be_a_plan(message) {
            push(&mut self.unknown, (message.id, message.seq));
        } else if is_ours || !message.author.bot {
            push(&mut self.others, message.id);
        }
        Ok(())
    }

    /// `text` goes to YAPP as the plan for `order`, with the post `number`.
    pub fn is_sent(&mut self, number: u64, order: &Order, channel: ChannelId, text: &str) {
        let plan = Plan {
            message: order.id(),
            seq: None,
            channel,
            owner: order.by(),
            text: text.to_owned(),
        };
        self.sent.push((number, plan));
    }

    /// The post `number` is there as `message`, or didn't get there.
    pub fn was_posted(&mut self, number: u64, message: Option<MessageId>) -> Result<()> {
        let Some(at) = self.sent.iter().position(|(sent, _)| *sent == number) else {
            return Ok(());
        };
        let (_, plan) = self.sent.swap_remove(at);
        let Some(message) = message else {
            return Ok(());
        };
        // The channel may have shown it first.
        let seen = self.unknown.iter().find(|(id, _)| *id == message);
        self.all.push(Plan {
            message,
            seq: seen.and_then(|(_, seq)| *seq),
            ..plan
        });
        let over = self.all.len().saturating_sub(PLANS);
        self.all.drain(..over);
        self.keep()
    }

    pub fn answered_by(&self, order: &Order) -> Answers {
        let builds = order.said().way == Some(AgentWay::Build);
        let Some(answers) = order.answers().filter(|_| builds) else {
            return Answers::Nothing;
        };
        let plan = self.all.iter().find(|plan| plan.message == answers);
        match plan.filter(|plan| plan.seq.is_some()) {
            Some(plan) => Answers::Plan(plan.clone()),
            None if self.others.contains(&answers) => Answers::Nothing,
            None => Answers::Another,
        }
    }

    fn keep(&self) -> Result<()> {
        let kept = serde_json::to_string(&self.all)?;
        self.own.put(&file(&self.own), &kept, Kind::Kept)
    }
}

/// Whether nobody could say of our own `message` that it was no plan. The AI can still know one that was
/// cut, or is gone, and its person didn't read that.
fn could_be_a_plan(message: &BotMessageDto) -> bool {
    message.deleted
        || [SHALL_I, CUT]
            .iter()
            .any(|under| message.body.ends_with(under))
}

fn push<T>(all: &mut VecDeque<T>, one: T) {
    if all.len() >= OTHERS {
        all.pop_front();
    }
    all.push_back(one);
}

fn file(own: &Own) -> PathBuf {
    own.path().join("plans.json")
}

/// Whether `text` ends with steps, one on each line: with numbers, or as points.
pub fn ends_with_steps(text: &str) -> bool {
    let last = text.trim_end().lines().last().unwrap_or_default().trim();
    let digits = last.trim_start_matches(|c: char| c.is_ascii_digit());
    let numbered = digits.len() < last.len() && [". ", ") "].iter().any(|s| digits.starts_with(s));
    numbered || last.starts_with("- ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::tests::{me, message};

    struct Env {
        _dir: tempfile::TempDir,
        own: Own,
        me: Me,
        plans: Plans,
        /// As it stands in the channel.
        plan: BotMessageDto,
        kept: Plan,
    }

    /// An order of `by`, with `way`, that answers `answers`.
    fn order(me: &Me, way: Option<AgentWay>, answers: MessageId) -> Order {
        let mut said = message(me, me.owner, "@atlas build it");
        (said.way, said.reply_to) = (way, Some(answers));
        Order::made_up(&said)
    }

    fn env() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let (own, me) = (Own::at(dir.path().to_owned()), me());
        let mut plan = message(&me, me.agent, &format!("1. Paint it\n\n{SHALL_I}"));
        plan.author.bot = true;
        plan.seq = Some(Seq::try_from(7).unwrap());
        let mut plans = Plans::of(&own);
        let asked = order(&me, Some(AgentWay::Plan), MessageId::new());
        plans.is_sent(3, &asked, me.channel, &plan.body);
        plans.was_posted(3, Some(plan.id)).unwrap();
        plans.sees(&plan, &me).unwrap();
        let builds = order(&me, Some(AgentWay::Build), plan.id);
        let Answers::Plan(kept) = plans.answered_by(&builds) else {
            panic!("its own plan")
        };
        Env {
            _dir: dir,
            own,
            me,
            plans,
            plan,
            kept,
        }
    }

    #[test]
    fn a_build_answers_the_plan_it_names_also_after_a_restart() {
        let env = env();
        assert_eq!(env.kept.text(), "1. Paint it");
        assert!(env.kept.is_still(Some(&env.plan), &env.me, env.me.owner));
        let builds = order(&env.me, Some(AgentWay::Build), env.plan.id);
        let again = Plans::of(&env.own);
        assert_eq!(again.answered_by(&builds), Answers::Plan(env.kept));
        // Without the word Build it's an order as any other.
        let plain = order(&env.me, None, env.plan.id);
        assert_eq!(again.answered_by(&plain), Answers::Nothing);
    }

    #[test]
    fn what_isnt_the_plan_any_more_is_none() {
        let env = env();
        type Change = fn(&mut BotMessageDto);
        let changes: [(&str, Change); 7] = [
            ("another text", |now| {
                now.body = format!("1. Delete it\n\n{SHALL_I}");
            }),
            ("edited", |now| now.edited_at = Some(now.created_at)),
            ("deleted", |now| now.deleted = true),
            ("forwarded", |now| now.forwarded = true),
            ("another message", |now| now.id = MessageId::new()),
            ("another agent's", |now| now.author.id = UserId::new()),
            ("another channel's", |now| now.channel_id = ChannelId::new()),
        ];
        let is_still = |change: &Change| {
            let mut now = env.plan.clone();
            change(&mut now);
            env.kept.is_still(Some(&now), &env.me, env.me.owner)
        };
        let taken = changes.iter().filter(|(_, change)| is_still(change));
        let mut taken: Vec<_> = taken.map(|(what, _)| *what).collect();
        if env.kept.is_still(None, &env.me, env.me.owner) {
            taken.push("gone");
        }
        if env.kept.is_still(Some(&env.plan), &env.me, UserId::new()) {
            taken.push("for somebody else");
        }
        let elsewhere = Me {
            channel: ChannelId::new(),
            ..env.me.clone()
        };
        if env.kept.is_still(Some(&env.plan), &elsewhere, env.me.owner) {
            taken.push("from the channel it was in before");
        }
        assert!(taken.is_empty(), "{taken:?}");
    }

    #[test]
    fn only_what_was_seen_to_be_no_plan_is_none() {
        let mut env = env();
        let answered = |env: &Env, id| {
            let builds = order(&env.me, Some(AgentWay::Build), id);
            env.plans.answered_by(&builds)
        };
        let mut others = message(&env.me, UserId::new(), &format!("1. Burn it\n\n{SHALL_I}"));
        others.author.bot = true;
        let forgotten = message(&env.me, env.me.agent, &format!("1. Old\n\n{SHALL_I}"));
        let persons = message(&env.me, UserId::new(), "The colours are off");
        let answer = message(&env.me, env.me.agent, "Four things.");
        let asks = message(&env.me, env.me.agent, "I'd paint it blue. Shall I?");
        let cut = message(&env.me, env.me.agent, &format!("1. Some of it\n\n{CUT}"));
        let mut gone = message(&env.me, env.me.agent, "");
        gone.deleted = true;
        for message in [&others, &forgotten, &cut, &gone, &persons, &answer, &asks] {
            env.plans.sees(message, &env.me).unwrap();
        }
        for id in [others.id, forgotten.id, cut.id, gone.id, MessageId::new()] {
            assert_eq!(answered(&env, id), Answers::Another);
        }
        for id in [persons.id, answer.id, asks.id] {
            assert_eq!(answered(&env, id), Answers::Nothing);
        }
    }

    /// The channel can show it before the answer to its post is here.
    #[test]
    fn one_that_was_seen_first_has_its_place_too() {
        let mut env = env();
        let mut plan = env.plan.clone();
        plan.id = MessageId::new();
        let asked = order(&env.me, Some(AgentWay::Plan), MessageId::new());
        env.plans.is_sent(4, &asked, env.me.channel, &plan.body);
        env.plans.sees(&plan, &env.me).unwrap();
        env.plans.was_posted(4, Some(plan.id)).unwrap();
        let builds = order(&env.me, Some(AgentWay::Build), plan.id);
        assert!(matches!(env.plans.answered_by(&builds), Answers::Plan(_)));
        for _ in 0..PLANS {
            env.plans.is_sent(5, &asked, env.me.channel, "1. More");
            env.plans.was_posted(5, Some(MessageId::new())).unwrap();
        }
        assert_eq!(env.plans.answered_by(&builds), Answers::Another);
    }

    #[test]
    fn a_plan_ends_with_its_steps() {
        for text in [
            "I'd do this:\n1. Look\n2. Paint it",
            "- Look\n- Paint\n",
            "3) Look",
        ] {
            assert!(ends_with_steps(text), "{text}");
        }
        for text in ["", "1. Look\n\nThat's all.", "1.5 hours", "2027", "-"] {
            assert!(!ends_with_steps(text), "{text}");
        }
    }
}
