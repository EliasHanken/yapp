//! WebSocket gateway frames: `{"t": "<type>", "d": {...}}` text frames.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{
    ChannelId, DocId, InstallationId, InteractionId, MessageId, Presence, ReactionEmoji, Seq,
    Status, UserId, WorkspaceId,
};

use crate::channel_events::EventChange;
use crate::docs_live::{DocCursors, DocEdited, DocPeopleChanged, DocsOpen};
use crate::http::{MessageDto, ReactionDto, ThreadDto, ThreadStateDto, UserDto, VoiceStateDto};
use crate::interactions::EphemeralMessage;
use crate::link_cards::LinkCardsChange;
use crate::live_lines::LinesPart;
use crate::panels::PanelWent;
use crate::polls::PollChange;
use crate::profile::StatusTextDto;

/// Maximum size of one gateway frame in bytes.
pub const MAX_FRAME_BYTES: usize = 65536;

/// WebSocket close codes used by the gateway.
pub mod close {
    pub const AUTH_FAILED: u16 = 4000;
    pub const UNSUPPORTED_PROTOCOL: u16 = 4001;
    pub const BAD_FRAME: u16 = 4002;
    pub const RESYNC_REQUIRED: u16 = 4003;
    pub const SESSION_REVOKED: u16 = 4004;
    pub const HELLO_TIMEOUT: u16 = 4005;
    /// The account has as many connections open as it may: try again later.
    pub const TOO_MANY_CONNECTIONS: u16 = 4006;
    /// Standard "service restart".
    pub const SERVER_RESTART: u16 = 1012;
}

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("malformed frame: {0}")]
    Malformed(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", content = "d")]
pub enum ClientFrame {
    #[serde(rename = "hello")]
    Hello(Hello),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub token: String,
    pub features: Vec<String>,
    /// Last contiguous sequence number held per cached channel (ADR-0004).
    #[serde(default)]
    pub resume: BTreeMap<ChannelId, Seq>,
    /// The revision each cached channel's edits and deletes are caught up to, from the
    /// last `channel.revised` (ADR-0004 amendment). Missing means 0.
    #[serde(default)]
    pub revisions: BTreeMap<ChannelId, u64>,
}

impl ClientFrame {
    /// Decode a client frame. Unknown frame types are errors (the server closes with
    /// `BAD_FRAME`).
    pub fn decode(text: &str) -> Result<ClientFrame, DecodeError> {
        Ok(serde_json::from_str(text)?)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", content = "d")]
pub enum ServerFrame {
    #[serde(rename = "ready")]
    Ready(Ready),
    #[serde(rename = "message.created")]
    MessageCreated { message: MessageDto },
    /// A message's new state after an edit or delete.
    #[serde(rename = "message.updated")]
    MessageUpdated { message: MessageDto },
    /// Every edit and delete in the channel up to `rev` has been sent: the client may
    /// store `rev` as its revision cursor for the channel.
    #[serde(rename = "channel.revised")]
    ChannelRevised { channel_id: ChannelId, rev: u64 },
    /// You (on any device) have read the channel up to `seq`. Sent only to your own
    /// connections. `exact` (`read.unread.v1`): the mark moved back (Mark unread), so it
    /// is `seq` even if this device had read further; otherwise a mark only moves
    /// forward. Older apps ignore it and keep what they read.
    #[serde(rename = "read.updated")]
    ReadUpdated {
        channel_id: ChannelId,
        seq: Seq,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        exact: bool,
    },
    /// Someone you share a workspace or conversation with (or you) changed their name
    /// or picture.
    #[serde(rename = "user.updated")]
    UserUpdated { user: UserDto },
    /// Sent once after resume: everyone you share something with who is shown as
    /// connected right now. Anyone missing is offline.
    #[serde(rename = "presence.snapshot")]
    PresenceSnapshot { statuses: Vec<PresenceEntry> },
    /// Someone you share something with is now shown with another status.
    #[serde(rename = "presence.updated")]
    PresenceUpdated(PresenceEntry),
    /// You (on any device) chose another status or status sentence. Sent only to your
    /// own connections; `status_text` only to those that named `profile_extras.v1`,
    /// where missing means you have none.
    #[serde(rename = "presence.set")]
    PresenceSet {
        presence: Presence,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status_text: Option<StatusTextDto>,
    },
    /// Sent once after `ready` (and the presence snapshot) to `voice.v1` connections:
    /// who is in the voice channels you can read.
    #[serde(rename = "voice.snapshot")]
    VoiceSnapshot { states: Vec<VoiceStateDto> },
    /// Someone joined a voice channel you can read, or changed their mute or deafen
    /// there. It replaces what you held for them.
    #[serde(rename = "voice.joined")]
    VoiceJoined(VoiceStateDto),
    /// Someone left a voice channel you can read (or moved to another).
    #[serde(rename = "voice.left")]
    VoiceLeft {
        user_id: UserId,
        channel_id: ChannelId,
    },
    /// Sent only to your own `voice.v1` connections: the voice channel whose seat this
    /// device holds, or none. After the voice snapshot, and whenever your seat is taken,
    /// moves (to another channel or another of your devices) or ends. A device connects
    /// audio only while it holds the seat.
    /// Someone started or kept typing in a channel you can read (`typing.v1`). Show it
    /// for a few seconds, or until their next message there arrives. Never about you.
    /// What you can read grew (a new channel or conversation, or you were added to one)
    /// or your role changed (`directory.v1`), or something else about your workspaces
    /// did, such as their apps or who is in them: fetch your workspaces and channels
    /// again, and who is in them. This connection already receives the new channels' messages.
    #[serde(rename = "directory.changed")]
    DirectoryChanged,
    #[serde(rename = "typing.started")]
    TypingStarted {
        channel_id: ChannelId,
        user_id: UserId,
    },
    #[serde(rename = "voice.seat")]
    VoiceSeat {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<ChannelId>,
    },
    /// Someone moved you to another voice room (`voice.host.v1`, see
    /// [`crate::voice_host`]): you were in `from` and are in `to`. To the device in the
    /// call only, just before the `voice.seat` that says so. You could join both rooms.
    #[serde(rename = "voice.moved")]
    VoiceMoved {
        by: UserId,
        from: ChannelId,
        to: ChannelId,
    },
    /// Someone disconnected you from the voice room `channel_id` (`voice.host.v1`). To
    /// the device in the call only, just before its `voice.seat` goes. You may join
    /// again.
    #[serde(rename = "voice.disconnected")]
    VoiceDisconnected { by: UserId, channel_id: ChannelId },
    /// What you may send in the voice room you're in changed, or is less than usual as
    /// you come in or connect again (`voice.host.v1`): then before `voice.snapshot`. To the
    /// device in the call only.
    /// `sources` is all you may send now; `reason` says why it isn't everything, and
    /// `until` when that ends, if known. The server has already muted you, or ended your
    /// share or camera, where you may not go on; nothing opens again by itself when you
    /// may.
    #[serde(rename = "voice.rights")]
    VoiceRights {
        channel_id: ChannelId,
        sources: Vec<crate::share::MediaSource>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<crate::voice_host::HeldBackBy>,
        #[serde(
            default,
            with = "time::serde::rfc3339::option",
            skip_serializing_if = "Option::is_none"
        )]
        until: Option<OffsetDateTime>,
    },
    /// Who watches the terminal you share as `id` now (`terminal.v1`, see
    /// [`crate::terminal`]): send what's on it to them and to nobody else. To the device
    /// that shares it only, when it starts and at each change. `fresh` are those of them
    /// who need the whole screen now: they just came, or lost track.
    #[serde(rename = "terminal.watchers")]
    TerminalWatchers {
        id: yapp_domain::TerminalId,
        watchers: Vec<UserId>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        fresh: Vec<UserId>,
    },
    /// You no longer watch the terminal `user_id` shares as `id`, though it's still
    /// shared (`terminal.v1`): clear its screen. To the device that watched. It doesn't
    /// say why.
    #[serde(rename = "terminal.unwatched")]
    TerminalUnwatched {
        user_id: UserId,
        id: yapp_domain::TerminalId,
    },
    /// The latest round trips people in your call reported (`voice.ping.v1`, see
    /// [`crate::ping`]), sent only to the device holding your seat there, a moment after
    /// one came in. It replaces what you held for that call: someone missing has none.
    /// Untrusted numbers, each at most [`crate::ping::MAX_RTT_MS`].
    #[serde(rename = "voice.pings")]
    VoicePings {
        channel_id: ChannelId,
        pings: Vec<crate::ping::VoicePingDto>,
    },
    /// Who watches a shared screen in your call, who shares only sound there and who
    /// listens (`voice.company.v1`, see [`crate::company`]).
    #[serde(rename = "voice.company")]
    VoiceCompany(crate::company::VoiceCompanyDto),
    /// Someone in your call, maybe you, played one of its workspace's sounds
    /// (`soundboard.v1`, see [`crate::soundboard`]): play your copy now, as your person
    /// wants to hear it. Only to the device in the call, never again later, and never
    /// between two people with a block.
    #[serde(rename = "voice.sound")]
    VoiceSound {
        channel_id: ChannelId,
        by: UserId,
        sound_id: yapp_domain::SoundId,
    },
    /// Someone in your call, maybe you, threw a reaction at a spot on someone's tile there
    /// (`voice.react.v1`, see [`crate::thrown`]): show it there for a moment. Only to the
    /// device in the call, never again later, and never between two people with a block.
    #[serde(rename = "voice.reaction")]
    VoiceReaction(crate::thrown::ReactionThrownDto),
    /// Sent after the voice snapshot (`games.together.v1`, see [`crate::game_seats`]), and
    /// again when you gain a channel: everyone who sits at a game in a channel you read. It
    /// replaces everything you held.
    #[serde(rename = "game.snapshot")]
    GameSnapshot {
        seats: Vec<crate::game_seats::GameSeatDto>,
    },
    /// Someone, maybe you, sat down at a game in a channel you read, or took another one
    /// there: it replaces their seat.
    #[serde(rename = "game.joined")]
    GameJoined(crate::game_seats::GameSeatDto),
    /// They don't play in that channel any more. It says why only when their game was paused
    /// there ([`crate::game_seats`]).
    #[serde(rename = "game.left")]
    GameLeft {
        user_id: UserId,
        channel_id: ChannelId,
        /// Whoever runs the community paused the game, so everyone at it there got up. An older
        /// server never says so.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        paused: bool,
    },
    /// Someone added or removed a reaction (M1.5). `reactions` is the message's full
    /// set at `rev`, without `me`; `user_id`, `emoji` and `added` say what changed, so
    /// your devices can update your own. Apply it only if `rev` is newer than the
    /// message's: the newest revision wins.
    #[serde(rename = "reaction.changed")]
    ReactionChanged(ReactionChange),
    /// Someone voted in a poll, took a vote back, or its author closed it (#161). Apply
    /// it only if `rev` is newer than the poll you hold; see [`PollChange`].
    #[serde(rename = "poll.changed")]
    PollChanged(PollChange),
    /// Someone said they're going to an event, or not any more (`events.v1`); see
    /// [`EventChange`]. Only to apps that show events.
    #[serde(rename = "event.changed")]
    EventChanged(Box<EventChange>),
    /// The game on a message leads to another table, or began (`games.card.v1`). An app from
    /// before them ignores it, as any unknown frame.
    #[serde(rename = "play_card.changed")]
    PlayCardChanged(Box<crate::play_cards::PlayCardChange>),
    /// What events are to you changed (`events.v1`): you answered on another device, a
    /// reminder came or was put away. Read the list again (`GET /v1/events`). Sent only to
    /// your own devices that show events.
    #[serde(rename = "events.changed")]
    EventsChanged,
    /// The cards under a message's links changed (`link_cards.v1`). An app from before
    /// them ignores it, as any unknown frame.
    #[serde(rename = "link_card.changed")]
    LinkCardChanged(LinkCardsChange),
    /// Your scheduled messages changed (#165): one was added, changed, removed, sent or
    /// couldn't be sent. The whole list, soonest first. Sent only to your own devices.
    #[serde(rename = "scheduled.changed")]
    ScheduledChanged(crate::scheduled::ScheduledListResponse),
    /// The workspace's open reports changed (beta slice 5a): `open` groups wait. Sent to
    /// its people who work reports, on `moderation.v1` connections; fetch the queue for
    /// what they are.
    #[serde(rename = "reports.changed")]
    ReportsChanged {
        workspace_id: WorkspaceId,
        open: u32,
    },
    /// Your reminders changed (`reminders.v1`, beta slice 9): one was set, moved,
    /// cleared, came due or was dropped. Read the list again (`GET /v1/reminders`).
    /// Sent only to your own devices that speak reminders.
    #[serde(rename = "reminders.changed")]
    RemindersChanged,
    /// Your message requests changed (`dm_requests.v1`, DM safety): one came, got a new
    /// message, or was accepted or ignored, here or on another device. Read the list
    /// again (`GET /v1/dms/requests`). Sent only to your own devices that speak it.
    #[serde(rename = "dm_requests.changed")]
    DmRequestsChanged,
    /// Your friends or friend requests changed (`friends.v1`): a request came, was
    /// accepted, declined or cancelled, or a friendship began or ended, here or on
    /// another device. Read the list again (`GET /v1/friends`). Sent only to your own
    /// devices that speak it, and never to tell you a request of yours was declined.
    #[serde(rename = "friends.changed")]
    FriendsChanged,
    /// Your friend `from` waves at you (`waves.v1`). To your own devices, and not while
    /// you set Do Not Disturb. It's for now only: a device that isn't connected never
    /// hears of it.
    #[serde(rename = "friend.waved")]
    FriendWaved { from: UserId },
    /// What a friend of yours is doing changed (`doing.v1`, [`crate::doing`]). Sent to
    /// nobody but that person's friends.
    #[serde(rename = "friend.doing")]
    FriendDoing(crate::doing::FriendDoing),
    /// What an agent does for one of its jobs changed, or is over (`agents.doing.v1`,
    /// [`crate::agent_doing`]). Sent to those who may read the message that began the job.
    #[serde(rename = "agent.doing")]
    AgentDoing(crate::agent_doing::AgentDoing),
    /// What needs you changed (`inbox.v1`): a message came to need you, or one was
    /// finished, put back, or left, here or on another device. Read the list again
    /// (`GET /v1/inbox`), at most once a second. Sent only to your own devices that speak
    /// it.
    #[serde(rename = "inbox.changed")]
    InboxChanged,
    /// One of your passkeys was added, renamed or removed (`passkeys.v1`), here or on
    /// another device. Read the list again (`GET /v1/account/passkeys`) and tell the
    /// person what's new or gone in it. Sent only to your own devices that speak it.
    #[serde(rename = "passkeys.changed")]
    PasskeysChanged,
    /// Whoever runs the server made a recovery code for your account, at `at` (#847): ask
    /// the person once whether they wanted it, as somebody else may have asked. Changing
    /// the password ends it. Sent when it's made, and for a week as you connect, used or
    /// not; to your own devices that speak `account.v1`.
    #[serde(rename = "recovery.code_made")]
    RecoveryCodeMade {
        #[serde(with = "time::serde::rfc3339")]
        at: OffsetDateTime,
    },
    /// A lockdown of a workspace you're in started (`lockdown`) or was lifted (none)
    /// (beta slice 5b). To everyone in it, on `moderation.v1` connections.
    #[serde(rename = "workspace.lockdown")]
    WorkspaceLockdown {
        workspace_id: WorkspaceId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lockdown: Option<crate::peace::LockdownDto>,
    },
    /// You were timed out in a workspace until `timed_out_until`, or your time-out was
    /// lifted (none) (beta slice 5b). To your own `moderation.v1` connections.
    #[serde(rename = "moderation.you")]
    ModerationYou {
        workspace_id: WorkspaceId,
        #[serde(
            default,
            with = "time::serde::rfc3339::option",
            skip_serializing_if = "Option::is_none"
        )]
        timed_out_until: Option<time::OffsetDateTime>,
    },
    /// More people joined a workspace in the last 10 minutes than it usually sees (beta
    /// slice 5b): a lockdown may be wise. Only a suggestion, to those who may start one,
    /// on `moderation.v1` connections; at most once an hour.
    #[serde(rename = "moderation.suggest_lockdown")]
    SuggestLockdown {
        workspace_id: WorkspaceId,
        joins: u32,
    },
    /// Messages held for review in a workspace changed (beta slice 5b): one was held,
    /// released or deleted. To those who work on reports there, on `moderation.v1`
    /// connections; fetch `GET /v1/workspaces/{id}/held` again.
    #[serde(rename = "held.changed")]
    HeldChanged { workspace_id: WorkspaceId },

    /// Your export (`account.v1`, beta slice 7) is ready, or failed. Sent only to your
    /// own devices that speak `account.v1`.
    #[serde(rename = "account.export")]
    AccountExport(crate::account::ExportDto),
    /// A workspace you're in gained or lost a custom emoji (M1.5): fetch its list again.
    #[serde(rename = "emoji.changed")]
    EmojiChanged { workspace_id: WorkspaceId },
    /// Stickers were added or removed (M1.5): a workspace's (sent to its members), or
    /// without a workspace your own (sent to your devices). Fetch that list again.
    #[serde(rename = "stickers.changed")]
    StickersChanged {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_id: Option<WorkspaceId>,
    },
    /// A workspace you're in gained or lost a sound, or one was renamed (`soundboard.v1`):
    /// fetch its list again.
    #[serde(rename = "sounds.changed")]
    SoundsChanged { workspace_id: WorkspaceId },
    /// Sent once after the voice seat to `calls.v1` connections: the calls ringing you
    /// now. It replaces what you held.
    #[serde(rename = "call.rings")]
    CallRings { rings: Vec<RingDto> },
    /// Someone started a call in a conversation you're in and it rings you, on every
    /// device of yours (`calls.v1`). Answer by joining its voice room
    /// (`PUT /v1/channels/{id}/voice`); decline with `POST /v1/channels/{id}/call/decline`.
    #[serde(rename = "call.ringing")]
    CallRinging(RingDto),
    /// A call stopped ringing you, and why (`calls.v1`).
    #[serde(rename = "call.ring_ended")]
    CallRingEnded {
        channel_id: ChannelId,
        reason: RingEnd,
    },
    /// Someone the call in a conversation rang declined it (`calls.v1`). Sent to the
    /// people in that call, on every device of theirs, as it happens; not repeated on
    /// reconnecting.
    #[serde(rename = "call.declined")]
    CallDeclined {
        channel_id: ChannelId,
        user_id: UserId,
    },
    /// Someone in the call rang this one person again ([`crate::calls`]): show them as rung
    /// from now. Sent to the people in that call, on every `calls.v1` device of theirs, as it
    /// happens; not repeated on reconnecting. Says nothing about whether it reached them.
    #[serde(rename = "call.rung")]
    CallRung {
        channel_id: ChannelId,
        user_id: UserId,
        /// How long they're left in peace once this ring is over, in seconds, if nobody
        /// answers it.
        rest_s: u64,
    },
    /// The one-to-one call you're in may go direct (`calls.direct.v1`, see
    /// [`crate::direct_calls`]): the other person just took their seat, and the server's
    /// rule holds between you. Sent only to the device holding your seat there; whoever
    /// joins second is told in their join's answer instead. Sent again when the other
    /// seat is taken again (they rejoined, or moved to another device): the direct
    /// connection you had with them is over, and a new one may start. Also sent as you
    /// connect again, if you had an offer: how it stands.
    #[serde(rename = "call.direct")]
    CallDirect {
        channel_id: ChannelId,
        direct: crate::direct_calls::DirectOffer,
    },
    /// The other person in your one-to-one call sent your device a signal
    /// (`calls.direct.v1`): relayed as they sent it, to the device holding your seat
    /// only. Untrusted text of at most [`crate::direct_calls::MAX_SIGNAL_BYTES`] bytes.
    #[serde(rename = "call.signal")]
    CallSignal {
        channel_id: ChannelId,
        from: UserId,
        signal: crate::direct_calls::SignalText,
    },
    /// A reply in a thread only (ADR-0015, `threads.v1`): new, or sent again. It has no
    /// channel seq and never comes as `message.created`.
    #[serde(rename = "thread.reply")]
    ThreadReply { message: MessageDto },
    /// A thread-only reply's new state after an edit or delete (`threads.v1`).
    #[serde(rename = "thread.reply_updated")]
    ThreadReplyUpdated { message: MessageDto },
    /// A thread's summary changed (`threads.v1`): keep it if its `rev` is newer.
    #[serde(rename = "thread.updated")]
    ThreadUpdated { thread: ThreadDto },
    /// Your following or read mark in a thread changed (`threads.v1`). Sent only to your
    /// own connections.
    #[serde(rename = "thread.state")]
    ThreadState(ThreadStateDto),
    /// A bot answered your interaction (M3 slice 5): stop waiting for it. Sent only to
    /// your own connections.
    #[serde(rename = "interaction.answered")]
    InteractionAnswered {
        interaction_id: InteractionId,
        /// The bot's message to open, for someone still on the panel they pressed on
        /// (`panels.v1`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        take_there: Option<MessageId>,
    },
    /// The bot is at work on your interaction (`answer.later.v1`): its answer comes within
    /// `seconds`, or not at all. Sent only to your own connections.
    #[serde(rename = "interaction.waiting")]
    InteractionWaiting {
        interaction_id: InteractionId,
        seconds: u32,
    },
    /// A bot's answer to your interaction that only you see (M3 slice 5). Sent only to
    /// your own connections, never stored: keep it in memory for as long as you show it.
    #[serde(rename = "message.ephemeral")]
    EphemeralMessage(EphemeralMessage),
    /// What an app's widgets show in a channel changed (M3 slice 6): fetch
    /// `GET /v1/channels/{id}/widgets` again if you show them.
    #[serde(rename = "widgets.changed")]
    WidgetsChanged { channel_id: ChannelId },
    /// Which panels a channel has changed (`panels.v1`): fetch its list again. `went` says
    /// why one isn't there any more, for someone looking at it.
    #[serde(rename = "panels.changed")]
    PanelsChanged {
        channel_id: ChannelId,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        went: Vec<PanelWent>,
    },
    /// A panel has a new page (`panels.v1`): fetch it. Sent only to devices that fetched it
    /// lately.
    #[serde(rename = "panel.changed")]
    PanelChanged {
        channel_id: ChannelId,
        installation_id: InstallationId,
        panel_id: String,
        rev: u64,
    },
    /// New lines on a panel's live sheet (`lines.live.v1`, [`crate::live_lines`]). Sent only to
    /// devices that look at it, and left out rather than queued for one that falls behind: it
    /// sees that by the numbers, and asks for what it missed.
    #[serde(rename = "panel.lines")]
    PanelLines {
        channel_id: ChannelId,
        installation_id: InstallationId,
        panel_id: String,
        sheet: String,
        run: u64,
        #[serde(flatten)]
        part: LinesPart,
        /// Of the list of who looks, as in [`Self::PanelWatching`]. Higher than that of the list
        /// the app has: it missed one, if that doesn't come right after, and asks again.
        watching_rev: u64,
    },
    /// Who looks at a panel's live sheet changed (`lines.live.v1`). Sent to those who do; without
    /// you in it, you don't look any more: ask again to hear why. Left out like lines for a device
    /// that falls behind, but for the one that says you're out.
    #[serde(rename = "panel.watching")]
    PanelWatching {
        channel_id: ChannelId,
        installation_id: InstallationId,
        panel_id: String,
        sheet: String,
        watching: Vec<UserId>,
        /// The number of this list. They may come out of order, also with the answer to a question:
        /// an app keeps the one with the highest number, and drops the others.
        watching_rev: u64,
    },
    /// New edits in a doc this device has open (`docs.live.v1`, [`crate::docs_live`]).
    #[serde(rename = "doc.edited")]
    DocEdited(DocEdited),
    /// Where others are in a doc this device has open.
    #[serde(rename = "doc.cursors")]
    DocCursors(DocCursors),
    /// Who has a doc open that this device has open.
    #[serde(rename = "doc.people")]
    DocPeople(DocPeopleChanged),
    /// This device doesn't have the doc open any more: what you may do changed, or the doc is
    /// gone. Open it again; the answer says whether you still may.
    #[serde(rename = "doc.over")]
    DocOver { doc_id: DocId },
    /// Which docs somebody has open, for a device that shows a workspace's list.
    #[serde(rename = "docs.open")]
    DocsOpen(DocsOpen),
    /// What a doc says changed, for a device that shows the list: once a pause in writing. One
    /// that has the doc open hears of a new title.
    #[serde(rename = "doc.changed")]
    DocChanged {
        workspace_id: WorkspaceId,
        doc_id: DocId,
        /// If it has another one now.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    /// Which docs there are changed, or what you may do with them, for a device that shows the
    /// list: it isn't told more until it says again that it does. Ask for the list again.
    #[serde(rename = "doc.comments")]
    DocComments { doc_id: DocId },
    /// Where this person was mentioned in docs isn't what it was
    /// ([`crate::docs_comments::DocMentionsResponse`]).
    #[serde(rename = "doc.mentions")]
    DocMentions,
    #[serde(rename = "docs.changed")]
    DocsChanged { workspace_id: WorkspaceId },
    #[serde(rename = "channel.reset")]
    ChannelReset {
        channel_id: ChannelId,
        latest_seq: Seq,
    },
    #[serde(rename = "channel.unavailable")]
    ChannelUnavailable { channel_id: ChannelId },
    #[serde(rename = "resync_required")]
    ResyncRequired {},
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    pub protocol: u32,
    pub features: Vec<String>,
    pub user: UserDto,
    #[serde(with = "time::serde::rfc3339")]
    pub session_expires_at: OffsetDateTime,
    /// The status you chose (missing means online).
    #[serde(default, skip_serializing_if = "is_online")]
    pub presence: Presence,
    /// The largest file one upload may be, so a client can refuse a bigger one before
    /// sending it. Missing from older servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_attachment_bytes: Option<u64>,
    /// The address people outside reach this server at, such as
    /// `https://chat.example.org`, for invite links: a client connected another way (on
    /// `127.0.0.1` behind a proxy) would otherwise give out its own address. Missing
    /// when the server wasn't told, and from older servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_origin: Option<String>,
    /// The server's release, such as `0.0.1` or `0.0.1 (abc1234)`, for Settings › About and
    /// updates and for bug reports: said only to signed-in connections, never on a public
    /// endpoint. Missing from older servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_version: Option<String>,
    /// Names this run of the server (`voice.reclaim.v1`): another name than on the
    /// connection before means the server restarted in between, and lost who sits where
    /// in voice. It says nothing else. Missing from servers without the feature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

fn is_online(p: &Presence) -> bool {
    *p == Presence::Online
}

/// What `reaction.changed` carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionChange {
    pub channel_id: ChannelId,
    pub message_id: MessageId,
    pub rev: u64,
    pub reactions: Vec<ReactionDto>,
    pub user_id: UserId,
    pub emoji: ReactionEmoji,
    pub added: bool,
}

/// A call ringing you: in which conversation, started by whom, since when.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RingDto {
    pub channel_id: ChannelId,
    pub from: UserId,
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
}

/// Why a call stopped ringing you.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RingEnd {
    /// You joined the call from this device.
    AnsweredHere,
    /// You joined it from another of your devices.
    AnsweredElsewhere,
    /// You declined it (on any device).
    Declined,
    /// Nobody answered in time (30 s).
    TimedOut,
    /// Whoever rang you left the call.
    CallerLeft,
    /// The call ended, or you can't be in it any more.
    Ended,
    /// A reason this build doesn't know.
    #[serde(other)]
    Unknown,
}

/// One person's status, as others see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceEntry {
    pub user_id: UserId,
    pub status: Status,
    /// Their status sentence, sent only to connections that named
    /// `profile_extras.v1`: missing when they have none (or show as offline).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_text: Option<StatusTextDto>,
}

const KNOWN_SERVER_FRAMES: &[&str] = &[
    "ready",
    "message.created",
    "message.updated",
    "channel.revised",
    "read.updated",
    "user.updated",
    "presence.snapshot",
    "presence.updated",
    "presence.set",
    "voice.snapshot",
    "voice.joined",
    "voice.left",
    "voice.seat",
    "voice.pings",
    "voice.company",
    "voice.moved",
    "voice.disconnected",
    "voice.rights",
    "voice.sound",
    "voice.reaction",
    "game.snapshot",
    "game.joined",
    "game.left",
    "terminal.watchers",
    "terminal.unwatched",
    "typing.started",
    "directory.changed",
    "reaction.changed",
    "poll.changed",
    "event.changed",
    "play_card.changed",
    "events.changed",
    "link_card.changed",
    "scheduled.changed",
    "reminders.changed",
    "dm_requests.changed",
    "friends.changed",
    "friend.waved",
    "friend.doing",
    "agent.doing",
    "inbox.changed",
    "passkeys.changed",
    "recovery.code_made",
    "account.export",
    "emoji.changed",
    "stickers.changed",
    "sounds.changed",
    "reports.changed",
    "workspace.lockdown",
    "moderation.you",
    "moderation.suggest_lockdown",
    "held.changed",
    "call.rings",
    "call.ringing",
    "call.ring_ended",
    "call.declined",
    "call.rung",
    "call.direct",
    "call.signal",
    "thread.reply",
    "thread.reply_updated",
    "thread.updated",
    "thread.state",
    "interaction.answered",
    "interaction.waiting",
    "message.ephemeral",
    "widgets.changed",
    "panels.changed",
    "panel.changed",
    "panel.lines",
    "panel.watching",
    "doc.edited",
    "doc.cursors",
    "doc.people",
    "doc.over",
    "docs.open",
    "doc.changed",
    "docs.changed",
    "doc.comments",
    "doc.mentions",
    "channel.reset",
    "channel.unavailable",
    "resync_required",
];

/// A frame's type (`t`), whatever it is: for saying which one was skipped.
pub fn frame_type(text: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Envelope {
        t: String,
    }
    serde_json::from_str::<Envelope>(text).ok().map(|e| e.t)
}

impl ServerFrame {
    /// Decode a server frame. Returns `Ok(None)` for a frame type this build does not
    /// know (forward compatibility); a known type with an invalid payload is an error.
    pub fn decode(text: &str) -> Result<Option<ServerFrame>, DecodeError> {
        Self::decode_knowing(text, KNOWN_SERVER_FRAMES)
    }

    /// [`ServerFrame::decode`] by a build that knows only the frame types `known`: how an
    /// older app reads what this one sends (tests).
    #[doc(hidden)]
    pub fn decode_knowing(text: &str, known: &[&str]) -> Result<Option<ServerFrame>, DecodeError> {
        #[derive(Deserialize)]
        struct Envelope<'a> {
            #[serde(borrow)]
            t: std::borrow::Cow<'a, str>,
        }
        let env: Envelope<'_> = serde_json::from_str(text)?;
        if !known.contains(&env.t.as_ref()) {
            return Ok(None);
        }
        Ok(Some(serde_json::from_str(text)?))
    }
}
