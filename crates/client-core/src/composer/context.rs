//! Where the composer is writing, as sources see it: the channel or thread, whether the
//! draft replies to or edits a message, and the person it mainly goes to as you already
//! see them (for hints).

use time::Time;
use yapp_domain::{ChannelId, InstallationId, MessageId, Status};

use super::answer::Answer;
use crate::cache::Timeline;

/// What the draft is, beyond a new message: shown as a chip above its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chip {
    /// It answers a message, here or in a thread.
    Reply(Answer),
    /// It replaces this message's text.
    Edit(ChipMessage),
}

/// The message a chip is about, as the chip shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChipMessage {
    pub id: MessageId,
    /// Who wrote it.
    pub author: String,
    /// A short line of what it says.
    pub snippet: String,
}

impl Chip {
    pub fn message(&self) -> &ChipMessage {
        match self {
            Chip::Reply(answer) => &answer.message,
            Chip::Edit(message) => message,
        }
    }
}

/// A person as you can already see them: their name and the status shown beside it.
/// Never more than that (no new tracking, no read receipts, no habits): this is all a
/// [hint](super::Hint) may use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenPresence {
    pub name: String,
    pub status: Status,
    /// When their status says they're back, if they set one.
    pub back_at: Option<Time>,
}

/// Where actions are being offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionContext {
    /// The channel, or the thread, the composer writes in.
    pub timeline: Timeline,
    pub chip: Option<Chip>,
    /// The person the draft mainly goes to, if there's one: a direct conversation's
    /// other person, or the author of the message replied to.
    pub audience: Option<SeenPresence>,
    /// The wall-clock time, for actions about when (sending later); `None` where no
    /// clock is wanted.
    pub now: Option<time::PrimitiveDateTime>,
    /// Only this app's commands are offered: the composer's + menu opened `/` for it.
    pub only_app: Option<InstallationId>,
    /// A command is being written, its name a chip, which takes ⇧Tab.
    pub writing_command: bool,
}

impl ActionContext {
    /// A new message in `timeline`, to no one in particular.
    pub fn new(timeline: Timeline) -> Self {
        ActionContext {
            timeline,
            chip: None,
            audience: None,
            now: None,
            only_app: None,
            writing_command: false,
        }
    }

    pub fn channel(&self) -> ChannelId {
        self.timeline.channel()
    }

    /// Whether it writes in a thread rather than the channel itself.
    pub fn in_thread(&self) -> bool {
        matches!(self.timeline, Timeline::Thread { .. })
    }
}
