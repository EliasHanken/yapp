//! What Activity shows: its groups, their rows, and what each row is about.

use std::sync::Arc;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, DocMentionId, MessageId, Seq, UserId, WorkspaceId};
use yapp_protocol::channel_events::EventDto;
use yapp_protocol::docs_comments::DocMentionDto;
use yapp_protocol::http::UserDto;
use yapp_protocol::inbox::InboxItemDto;
use yapp_protocol::reminders::ReminderDto;

use crate::cache::MessageView;

/// Everything waiting for you, in every workspace, by group; the newest first in each.
/// Cheap to hold and to compare: rows share what they show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inbox {
    /// New, and meant for you.
    pub new: Vec<InboxRow>,
    /// Seen, not done.
    pub seen: Vec<InboxRow>,
    /// Also new, never counted: threads others started that you follow.
    pub also_new: Vec<InboxRow>,
    /// Later today, the soonest first: reminders that wait for their time, and events you
    /// said you're coming to. Not among [`Self::rows`], as they don't need you yet: never
    /// counted, and not to be finished.
    pub later: Vec<InboxRow>,
}

impl Inbox {
    /// The number on Activity. Show it as "99+" from 100.
    pub fn number(&self) -> u32 {
        self.new.iter().map(|r| r.count).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.rows().next().is_none()
    }

    /// Every row that needs you, in the order shown.
    pub fn rows(&self) -> impl Iterator<Item = &InboxRow> {
        self.new.iter().chain(&self.seen).chain(&self.also_new)
    }

    pub fn row(&self, key: InboxKey) -> Option<&InboxRow> {
        self.rows().find(|r| r.key() == key)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxRow {
    pub about: InboxAbout,
    /// Where it is, for what is in a channel or conversation.
    pub place: Option<Arc<InboxPlace>>,
    /// When it came, as far as that's known here. In [`Inbox::later`], when it comes.
    pub at: Option<OffsetDateTime>,
    /// What it adds to the number: 0 for what's listed but never counted (sent
    /// silently, seen, or in a thread someone else started).
    pub count: u32,
}

impl InboxRow {
    /// Whether Done fails without a connection, changing nothing: clearing a reminder, of a
    /// message or an event, does.
    pub fn done_needs_connection(&self) -> bool {
        matches!(
            self.about,
            InboxAbout::Reminder { .. } | InboxAbout::Event { .. }
        )
    }

    /// Which row it is, the same while it's in the list: keep the selection by it.
    pub fn key(&self) -> InboxKey {
        match &self.about {
            InboxAbout::Message(item) => InboxKey::Message(item.message.id),
            InboxAbout::Reminder { reminder, .. } => InboxKey::Message(reminder.message.id),
            InboxAbout::Event { event, .. } => InboxKey::Event(event.message_id),
            InboxAbout::Conversation { channel, .. } => InboxKey::Conversation(*channel),
            InboxAbout::MessageRequest { channel, .. } => InboxKey::MessageRequest(*channel),
            InboxAbout::FriendRequest { from } => InboxKey::FriendRequest(from.id),
            InboxAbout::Requests { .. } => InboxKey::Requests,
            InboxAbout::Reports { workspace, .. } => InboxKey::Reports(*workspace),
            InboxAbout::Thread { root, .. } => InboxKey::Thread(*root),
            InboxAbout::DocMention { mention, .. } => InboxKey::DocMention(mention.id),
        }
    }
}

/// Which row of the list, at most one each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum InboxKey {
    /// A message: a mention, a reply or a due reminder. One row, however many of these
    /// it is.
    Message(MessageId),
    /// An event about to start, or on: the one this message shows.
    Event(MessageId),
    Conversation(ChannelId),
    MessageRequest(ChannelId),
    FriendRequest(UserId),
    Requests,
    Reports(WorkspaceId),
    Thread(MessageId),
    DocMention(DocMentionId),
}

/// How to take back what finished a row ([`ClientHandle::undo_inbox_done`]).
///
/// [`ClientHandle::undo_inbox_done`]: crate::ClientHandle::undo_inbox_done
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboxUndo {
    /// Put these mentions and replies back, in messages and in docs.
    Items(Vec<InboxKey>),
    /// Mark the conversation unread from there on.
    Conversation { channel: ChannelId, from: Seq },
    /// Show the workspace's hidden reports row.
    Reports(WorkspaceId),
}

/// What a row is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboxAbout {
    /// Someone mentioned you or replied to you, or an event you had answered moved or is
    /// off (`item.kind`).
    Message(Arc<InboxItemDto>),
    /// A reminder came due (or waits, in [`Inbox::later`]); `item` if its message also mentions you or replies to you.
    Reminder {
        reminder: Arc<ReminderDto>,
        item: Option<Arc<InboxItemDto>>,
    },
    /// An event you answered starts soon, or is on (or later, in [`Inbox::later`]); `item` if there's news of it too. Its
    /// name is empty if you blocked whoever made it.
    Event {
        event: Arc<EventDto>,
        item: Option<Arc<InboxItemDto>>,
    },
    /// Unread messages in a one-to-one conversation.
    Conversation {
        channel: ChannelId,
        with: UserDto,
        unread: u32,
        /// The newest of them, as far as it's held here.
        latest: Option<Arc<MessageView>>,
    },
    /// Someone wants to message you. Only who: a stranger's words wait on the requests
    /// page.
    MessageRequest { channel: ChannelId, from: UserDto },
    /// Someone wants to be your friend.
    FriendRequest { from: UserDto },
    /// More requests than are shown one by one.
    Requests { count: u32 },
    /// Reports waiting for you as a moderator.
    Reports {
        workspace: WorkspaceId,
        name: String,
        open: u32,
    },
    /// New replies in a thread you follow, less those with a row of their own.
    Thread {
        root: MessageId,
        /// The message it's under: empty if it's deleted, and `None` if it isn't held
        /// here or someone you blocked wrote it.
        about: Option<Arc<MessageView>>,
        replies: u32,
        /// You wrote that message.
        yours: bool,
        /// Those that count are all in the channel too, or in the group.
        in_channel: bool,
    },
    /// Someone mentioned you in a doc, or in a comment on one (`mention.thread`).
    DocMention {
        mention: Arc<DocMentionDto>,
        /// What the doc's workspace is called.
        workspace: String,
    },
}

/// Where a row's message is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxPlace {
    pub channel: ChannelId,
    pub kind: InboxPlaceKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboxPlaceKind {
    Channel {
        name: String,
        workspace: WorkspaceId,
        workspace_name: String,
    },
    /// A conversation, with these others.
    Conversation(Vec<UserDto>),
}
