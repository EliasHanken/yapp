use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Error parsing an identifier from its string form.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid identifier")]
pub struct IdParseError;

/// A number from `id`, the same everywhere and spread evenly over what has one.
pub fn spread(id: Uuid) -> u64 {
    // FNV-1a over the id's bytes: ids are time-ordered, so their leading bytes are
    // similar for what was made together; hashing spreads them.
    (id.as_bytes().iter()).fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        opaque_id!(
            $(#[$meta])*
            ///
            /// Opaque UUIDv7 identifier (ADR-0003). Serialized as a lowercase hyphenated string.
            $name
        );

        impl $name {
            /// Generate a new time-ordered identifier.
            #[allow(clippy::new_without_default)]
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }
        }
    };
}

/// For a stranger's program: nothing about it says when it was made, or what it's near to.
macro_rules! random_id {
    ($(#[$meta:meta])* $name:ident) => {
        opaque_id!(
            $(#[$meta])*
            ///
            /// Random (UUIDv4), unlike our other ids. Serialized as those are.
            $name
        );

        impl $name {
            /// One that nobody can guess, or tell the time by.
            pub fn random() -> Self {
                Self(Uuid::new_v4())
            }
        }
    };
}

macro_rules! opaque_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            pub const fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }
            pub const fn as_uuid(&self) -> Uuid {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0.hyphenated(), f)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self.0.hyphenated())
            }
        }

        impl FromStr for $name {
            type Err = IdParseError;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(s).map(Self).map_err(|_| IdParseError)
            }
        }
    };
}

random_id!(
    /// Somebody who said yes to a game's program: one for each person, app and community
    /// (docs/plans/2026-12-25-networked-games.md).
    GamePlayerId
);
random_id!(
    /// A game's table, as its program knows it. People's apps know it by a [`GameTableId`].
    ProgramTableId
);
id_type!(
    /// A workspace's role, built-in or custom: it never changes.
    RoleId
);
id_type!(
    /// One press that stopped agents, for each of them or for all in a workspace.
    AgentStopId
);
id_type!(
    /// A user, scoped to one instance.
    UserId
);
id_type!(
    /// A workspace (community, team, project).
    WorkspaceId
);
id_type!(
    /// A channel within a workspace.
    ChannelId
);
id_type!(
    /// A named group of a workspace's channels.
    SectionId
);
id_type!(
    /// One of a workspace's docs, the same in every version of it.
    DocId
);
id_type!(
    /// A picture in one of a workspace's docs.
    DocPictureId
);
id_type!(
    /// One edit of a doc, made up by whoever makes it: sent twice, it's done once.
    DocEditId
);
id_type!(
    /// A comment on a doc, made up by whoever writes it. A thread goes by its first one's.
    DocCommentId
);
id_type!(
    /// That someone was mentioned in a doc, or in a comment on one.
    DocMentionId
);
id_type!(
    /// A server-assigned message identifier.
    MessageId
);
id_type!(
    /// An authenticated session.
    SessionId
);
id_type!(
    /// An invitation to create an account.
    InviteId
);
id_type!(
    /// One set of new recovery codes, confirmed together once they're saved.
    RecoveryBatchId
);
id_type!(
    /// One share of a terminal in a call, from its start to its end.
    TerminalId
);
id_type!(
    /// A file uploaded to be sent with a message.
    AttachmentId
);
id_type!(
    /// A profile picture or banner.
    ProfileImageId
);
id_type!(
    /// A picture for a workspace's icon or banner.
    LookPictureId
);
id_type!(
    /// A workspace custom emoji.
    CustomEmojiId
);
id_type!(
    /// A sticker, a workspace's or someone's own.
    StickerId
);
id_type!(
    /// A sound on a workspace's soundboard.
    SoundId
);
id_type!(
    /// A game the server offers, the same in every version of it.
    GameId
);
id_type!(
    /// One table of people at the same game in a channel, for as long as somebody sits there.
    GameTableId
);
id_type!(
    /// An app registered on an instance (ADR-0016). Not its manifest's id.
    AppId
);
id_type!(
    /// One app installed in one workspace.
    InstallationId
);
id_type!(
    /// One event for one installation (ADR-0016 section 4): the same on every retry, so a
    /// bot deduplicates by it.
    DeliveryId
);
id_type!(
    /// One person's use of an app's command or button (ADR-0016, M3 slice 5): answered
    /// once, only by that installation's bot, within seconds.
    InteractionId
);
id_type!(
    /// A bot's ask for a person's yes (`asks.v1`, ADR-0016). Not its message's id.
    AskId
);
id_type!(
    /// An ask as the bot that makes it knows it: sent twice, it's one ask.
    ClientAskId
);
random_id!(
    /// One try of a bot at doing what it got a yes for: only the first to come gets the yes.
    AskRunId
);
id_type!(
    /// One option of a poll (#161). Options get new ids whenever the author edits them,
    /// which is only allowed before anyone votes, so a vote never lands on an option
    /// whose text changed under it.
    PollOptionId
);
id_type!(
    /// A message of yours waiting to be sent at a time you picked (#165).
    ScheduledMessageId
);
id_type!(
    /// A report of a message or a person to moderators (beta slice 5a).
    ReportId
);
id_type!(
    /// A friend request: what its sender and recipient both name it by, since the sender
    /// may not know the recipient's id (Friends).
    FriendRequestId
);
id_type!(
    /// An event in a channel (docs/plans/2026-12-22-events.md). Not a bot's webhook event.
    ChannelEventId
);
id_type!(
    /// One entry of a workspace's word filter (beta slice 5b).
    WordFilterEntryId
);
id_type!(
    /// A message the word filter held for a moderator (beta slice 5b).
    HeldMessageId
);
id_type!(
    /// Client-generated idempotency key for a message send (ADR-0004).
    ClientMessageId
);
id_type!(
    /// An incoming webhook: a secret URL that posts into one channel
    /// (docs/plans/2026-12-19-webhooks.md).
    WebhookId
);
id_type!(
    /// A personal AI token: lets one person's AI tool read one workspace through MCP
    /// (ADR-0020). Not the token itself, which is never kept.
    AccessTokenId
);
id_type!(
    /// One of a person's passkeys (`passkeys.v1`), as our own lists name it. Not the
    /// credential id its authenticator knows it by.
    PasskeyId
);
