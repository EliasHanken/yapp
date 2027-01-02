//! What you asked an agent in the field, until it takes it up. Its entry in the chat is there soon
//! after you sent it, says that it was sent, and goes on from there as the agent begins. And the
//! agent's ball sets out for it once: not for what was asked elsewhere, nor as the entry is drawn
//! again.

use std::time::{Duration, Instant};

use gpui::Context;
use yapp_client_core::cache::MessageView;
use yapp_domain::{MessageId, UserId};

use crate::composer::ComposeTarget;
use crate::shell::Shell;

/// The entry begins this long after the row is there, when your words are nearly in it.
const BEGINS_AFTER: Duration = Duration::from_millis(200);
/// An agent takes nothing up that's older than this.
const TAKEN_WITHIN: Duration = Duration::from_secs(600);
/// The most that are remembered.
const MOST: usize = 8;

/// What was asked in the open channel, as far as it's remembered.
#[derive(Default)]
pub(super) struct Sent(Vec<Asked>);

struct Asked {
    agent: UserId,
    body: String,
    /// The newest row before it.
    after: i64,
    row: Option<Row>,
    /// It was at work as you asked: what you wrote may be an answer, such as a yes, and no job. So
    /// it has no entry before the agent takes it up.
    busy: bool,
    /// The agent is at work on it, or was.
    taken: bool,
    /// Its ball set out, or needn't any more.
    went: bool,
}

/// The row it became.
struct Row {
    row: i64,
    since: Instant,
    order: Option<MessageId>,
}

impl Sent {
    fn asked(&mut self, agent: UserId, busy: bool, body: &str, after: i64) {
        if self.0.len() == MOST {
            self.0.remove(0);
        }
        self.0.push(Asked {
            agent,
            busy,
            body: body.trim().to_owned(),
            after,
            row: None,
            taken: false,
            went: false,
        });
    }

    pub(super) fn forget(&mut self) {
        self.0.clear();
    }

    /// What `row` became of, and whether that's known only now.
    fn of(&mut self, row: &MessageView, now: Instant) -> Option<(&mut Asked, bool)> {
        let is_it = |asked: &Asked| match &asked.row {
            Some(known) => known.row == row.local_id,
            None => row.local_id > asked.after && asked.body == row.body.trim(),
        };
        let asked = self.0.iter_mut().find(|asked| is_it(asked))?;
        let new = asked.row.is_none();
        let known = asked.row.get_or_insert(Row {
            row: row.local_id,
            since: now,
            order: None,
        });
        known.order = row.id;
        Some((asked, new))
    }

    fn by(&mut self, order: MessageId, agent: UserId) -> Option<&mut Asked> {
        let is_it = |asked: &&mut Asked| {
            let known = asked.row.as_ref().and_then(|row| row.order);
            asked.agent == agent && known == Some(order)
        };
        self.0.iter_mut().find(is_it)
    }

    /// Whether the ball of `agent` sets out for `order`: only the first who asks is told so.
    pub(super) fn sets_out(&mut self, order: MessageId, agent: UserId) -> bool {
        let asked = self.by(order, agent);
        asked.is_some_and(|asked| !std::mem::replace(&mut asked.went, true))
    }
}

impl Shell {
    /// What `target`'s field sends as `body` is an order, if it asks an agent.
    pub(crate) fn note_asked(&mut self, target: ComposeTarget, body: &str) {
        if target != ComposeTarget::Channel {
            return;
        }
        if let Some(agent) = self.asks_agent().map(|agent| agent.id) {
            self.note_order(agent, body);
        }
    }

    /// `body` is on its way to `agent`, in the open channel.
    pub(super) fn note_order(&mut self, agent: UserId, body: &str) {
        let rows = self.list.as_ref().map(|list| list.loaded_rows());
        let newest = rows.and_then(|rows| rows.map(|row| row.local_id).max());
        let after = newest.unwrap_or(i64::MIN);
        let busy = self.agent_does(agent).is_some();
        self.ai_field.sent.asked(agent, busy, body, after);
    }

    /// Who is at work on `row`, of those that `work` on it, and who was asked and hasn't taken it up
    /// yet. What was just sent has no entry for a moment.
    pub(crate) fn with_asked(
        &mut self,
        row: &MessageView,
        mut work: Vec<UserId>,
        cx: &mut Context<Self>,
    ) -> Vec<UserId> {
        let now = cx.background_executor().now();
        // Somebody else may write the same.
        let asked = match row.author.id == self.client.user_id() {
            true => self.ai_field.sent.of(row, now),
            false => None,
        };
        let Some((asked, new)) = asked else {
            return work;
        };
        let agent = asked.agent;
        // You took it back: nobody will take it up.
        asked.taken |= work.contains(&agent) || row.deleted;
        let since = asked.row.as_ref().map_or(now, |row| row.since);
        let passed = now.saturating_duration_since(since);
        if new {
            // Nothing else may draw it then.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(BEGINS_AFTER).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        if passed < BEGINS_AFTER {
            work.retain(|one| *one != agent);
        } else if !asked.taken && !asked.busy && passed < TAKEN_WITHIN {
            work.push(agent);
        }
        work
    }

    /// Whether `agent` was asked for `order` in the field, and hasn't taken it up yet.
    pub(crate) fn is_only_sent(&mut self, order: MessageId, agent: UserId) -> bool {
        let asked = self.ai_field.sent.by(order, agent);
        asked.is_some_and(|asked| !asked.taken)
    }

    /// `order`, which is there already, was just asked of `agent` in the field.
    #[cfg(feature = "drawing-bench")]
    pub(crate) fn pretend_asked(
        &mut self,
        order: MessageId,
        agent: UserId,
        cx: &mut Context<Self>,
    ) {
        let rows = self.list.as_ref().map(|list| list.loaded_rows());
        let row = rows.and_then(|mut rows| rows.find(|row| row.id == Some(order)));
        let (row, body) = row
            .map(|row| (row.local_id, row.body.clone()))
            .expect("drawn");
        self.ai_field.sent.forget();
        self.ai_field.sent.asked(agent, false, &body, row - 1);
        cx.notify();
    }
}
