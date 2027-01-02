//! Local SQLite cache and outbox (ADR-0004, ADR-0005).
//!
//! One writer thread applies every mutation; reads use a small pool of read-only
//! connections so a UI can fetch a viewport window inside a frame budget.

mod channel_events;
mod codec;
pub(crate) mod doc_pages;
pub(crate) mod docs;
mod drafts;
mod follows;
mod forums;
mod friends;
mod images;
mod inbox;
mod link_cards;
mod order;
mod orders;
mod people;
mod play_cards;
mod played;
mod polls;
mod prefs;
mod read;
mod read_state;
mod remembered;
mod reminders;
mod sections;
mod threads;
mod unsent;
mod view;
mod writer;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::config::DbConfig;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use time::OffsetDateTime;
use yapp_domain::{
    AttachmentId, ChannelId, ChannelKind, ChannelMedium, ClientMessageId, MessageBody, MessageId,
    ProfileImageId, ReactionEmoji, Seq, Standing, UserId, WorkspaceId,
};
use yapp_protocol::gateway::ReactionChange;
use yapp_protocol::http::{
    AttachmentDto, DirectDto, MessageDto, ReactionDto, ThreadDto, UserDto, WorkspaceDto,
};
use yapp_protocol::interactions::ComponentDto;

use crate::agents::AgentChoice;
use crate::app_settings::AppSettings;
use crate::at_once::OverTheCache;
use crate::error::{ClientError, Result};
pub(crate) use channel_events::with_mine as event_with_mine;
use codec::{blob, opt_uuid_at, unix_ms, uuid_at};
pub use follows::{FollowedThread, ThreadFollow};
pub use forums::PostView;
pub(crate) use inbox::{ChannelPlace, ThreadNews, UnreadNews};
pub use polls::PollChanged;
pub use remembered::RememberedPeople;
pub use sections::SectionView;
pub use unsent::{Unsent, UnsentMessage};
pub use view::{DeliveryState, MessageView, Quote, Quoted, ThreadSummary, Timeline, TimelineView};

/// v1 (unreleased, commit c823be9) made client_message_id globally unique; v2 makes it
/// unique per author. Pre-release versions are rebuilt from the server, not migrated.
const SCHEMA_VERSION: i64 = 44;

/// How long a read or a write waits for another program that has the cache.
const PATIENCE: Duration = Duration::from_secs(5);

/// The same for opening it, which can meet the last one to close it: that one keeps
/// everyone out until the disk has it all, and a disk can stand still for many seconds.
const OPENING_PATIENCE: Duration = Duration::from_secs(30);

/// Every table that holds this account's data on this device, children first:
/// [`Cache::empty`] empties them all, so a logout whose file removal fails leaves
/// nothing behind. `messages_fts` follows `messages` through its trigger. A test checks
/// this list against the schema, so a new table can't be missed.
const DEVICE_TABLES: &[&str] = &[
    "outbox",
    "thread_drafts",
    "thread_follows",
    "reminder_notices",
    "forum_posts",
    "threads",
    "direct_members",
    "section_channels",
    "channel_sections",
    "channel_opened",
    "messages",
    "channels",
    "doc_pages",
    "workspaces",
    "users",
    "remembered",
    "friends",
    "inbox_changes",
    "inbox_items",
    "prefs",
    "voice_played",
    "doc_unsent",
    "doc_copies",
];

/// Whether the queued message `o` (its row `m`) is first in line: in its channel's queue
/// if it shows in the channel (not a reply only in a thread), and in its thread's queue
/// if it's a reply in one. So a reply also sent to the channel waits for both, and both
/// timelines keep the order things were written in.
macro_rules! outbox_head {
    () => {
        "((o.thread_root IS NOT NULL AND NOT m.also_in_channel)
           OR o.local_id = (SELECT MIN(c.local_id) FROM outbox c
               JOIN messages cm ON cm.local_id = c.local_id
               WHERE c.channel_id = o.channel_id
                 AND (c.thread_root IS NULL OR cm.also_in_channel)))
         AND (o.thread_root IS NULL
           OR o.local_id = (SELECT MIN(t.local_id) FROM outbox t
               WHERE t.thread_root = o.thread_root))"
    };
}

pub(crate) struct Inner {
    writer: writer::Writer,
    reads: read::ReadPool,
    /// What wasn't sent in channels that went.
    left: unsent::Left,
    people_changed: people::ChangedAt,
    order: order::Order,
    /// What you changed that the server hasn't answered, laid over what's read here.
    over: OverTheCache,
}

/// What's in the way of something that goes to `channel`: what waits for the same list, as in
/// [`Cache::next_outbox`]. A reply that's only in a thread is in nobody's way in the channel.
#[derive(Clone, Copy)]
pub(crate) struct Before {
    pub channel: ChannelId,
    pub thread_root: Option<MessageId>,
    /// It's shown in the channel, perhaps in the thread too.
    pub in_channel: bool,
}

impl Before {
    pub(crate) fn of(channel: ChannelId, thread_root: Option<MessageId>, also: bool) -> Before {
        Before {
            channel,
            thread_root,
            in_channel: thread_root.is_none() || also,
        }
    }
}

/// Handle to one account's cache. Cheap to clone.
#[derive(Clone)]
pub struct Cache {
    inner: Arc<Inner>,
    /// Where the settings of the whole app are ([`Cache::with_app_settings`]).
    app_settings: Option<AppSettings>,
}

/// What an apply changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppliedDelta {
    /// Channels whose rows changed (a root's thread summary included).
    pub channels: Vec<ChannelId>,
    /// Threads whose replies changed: (channel, root).
    pub threads: Vec<(ChannelId, MessageId)>,
    /// Newly inserted rows (reconciled pending rows are not counted).
    pub inserted: usize,
}

/// A channel as the sidebar sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelSummary {
    pub id: ChannelId,
    pub workspace_id: WorkspaceId,
    pub name: String,
    pub kind: ChannelKind,
    pub medium: ChannelMedium,
    pub latest_seq: Seq,
    pub contiguous_seq: Seq,
    /// Others' messages you haven't read (see [`read_state::UNREAD_COUNT_CAP`]).
    pub unread: u32,
    /// Those of them that mention you (`@username`), as far as this cache holds them.
    pub mentions: u32,
    /// One line under the name ('' for none).
    pub topic: String,
    /// You muted it, and the mute is still on.
    pub muted: bool,
    /// When that mute ends by itself; `None` for a mute until you unmute (and no mute).
    pub muted_until: Option<OffsetDateTime>,
}

/// A direct-message conversation, named by its other members.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectView {
    pub id: ChannelId,
    pub others: Vec<UserDto>,
    pub latest_seq: Seq,
    pub unread: u32,
    /// Of those, the ones that were to reach you: not sent silently, nor by someone you
    /// blocked.
    pub waiting: u32,
    /// You muted it, and the mute is still on.
    pub muted: bool,
    /// When that mute ends by itself, as for a channel.
    pub muted_until: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceView {
    pub id: WorkspaceId,
    pub name: String,
    /// What you may do there and how high you stand, as the server last said.
    pub standing: Standing,
    pub channels: Vec<ChannelSummary>,
}

/// The next message to send for one timeline (a channel, or a thread in one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxItem {
    pub local_id: i64,
    pub channel_id: ChannelId,
    /// The thread it's a reply in.
    pub thread_root: Option<MessageId>,
    /// A reply in a thread that goes to the channel too.
    pub also_in_channel: bool,
    pub client_message_id: ClientMessageId,
    pub body: String,
    pub attachments: Vec<AttachmentId>,
    pub reply_to: Option<MessageId>,
    pub attempts: i64,
    /// Sent without notifying (#165).
    pub silent: bool,
    /// A new forum post's title: it goes as a post, not a message.
    pub title: Option<String>,
    /// With `thread_root`: the last reply held there when it was queued, so how far you
    /// had read. `None` if it was queued before this was kept.
    pub thread_read_seq: Option<Seq>,
    /// What you chose for the agent that it's an order to.
    pub choice: Option<AgentChoice>,
}

/// A message that mentions you, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    pub channel_id: ChannelId,
    pub message: MessageView,
}

/// Where to look for mentions of you.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MentionScope {
    /// In every channel and thread held here.
    Anywhere,
    /// Among a channel's own messages (replies also sent there included).
    Channel(ChannelId),
    /// Among the replies only in the thread under this message.
    Thread(MessageId),
}

/// A message taken back during its hold (Undo Send): where it was, and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakenBack {
    pub channel: ChannelId,
    pub thread_root: Option<MessageId>,
    pub also_in_channel: bool,
    pub body: String,
    /// What you had chosen for an agent with it. Without it, the same text could do more.
    pub choice: Option<AgentChoice>,
}

/// What an outgoing message carries.
pub(crate) struct Draft {
    pub(crate) body: String,
    pub(crate) attachments: Vec<AttachmentDto>,
    /// The message it answers.
    pub(crate) reply_to: Option<MessageId>,
    /// The thread it's a reply in.
    pub(crate) thread_root: Option<MessageId>,
    /// In the channel too, when it's a reply in a thread.
    pub(crate) also_in_channel: bool,
    /// Sent without notifying (#165).
    pub(crate) silent: bool,
    /// Not sent before this time (Undo Send): until then it can be taken back.
    pub(crate) held_until_ms: Option<i64>,
    /// An order to an agent, with what you chose for it.
    pub(crate) choice: Option<AgentChoice>,
    /// A new forum post's title (forum slice 1b).
    pub(crate) post_title: Option<String>,
}

impl Draft {
    /// Text alone, as a reply in the thread under `root`, in the channel too if `also`.
    fn in_thread(root: MessageId, body: &MessageBody, also: bool) -> Self {
        Draft {
            body: body.as_str().to_owned(),
            attachments: Vec::new(),
            reply_to: None,
            thread_root: Some(root),
            also_in_channel: also,
            silent: false,
            held_until_ms: None,
            choice: None,
            post_title: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub channel_id: ChannelId,
    pub local_id: i64,
    /// `None` for one that isn't sent yet.
    pub id: Option<MessageId>,
    pub author: UserDto,
    pub created_at_ms: i64,
    /// Matching excerpt with the match wrapped in `[` and `]` (for a word search), or
    /// the message's start.
    pub snippet: String,
    /// For a reply only in a thread: the thread's root, to open it there at this row
    /// (ADR-0015). Your reply not sent yet has no id, so the row is how it's found.
    pub in_thread: Option<MessageId>,
    /// Its event, as held.
    pub event: Option<yapp_protocol::channel_events::EventDto>,
}

/// What [`Cache::search_filtered`] looks for.
#[derive(Debug, Clone, Copy, Default)]
pub struct MessageQuery<'a> {
    pub text: &'a str,
    /// By the person with this username (lowercase).
    pub from: Option<&'a str>,
    /// In channels of this name (lowercase).
    pub channel: Option<&'a str>,
    /// Sent at this Unix time in milliseconds or later.
    pub since_ms: Option<i64>,
}

/// How much of a message a search hit shows when there's no word match to centre on.
const PLAIN_SNIPPET_CHARS: usize = 80;

/// The start of `body`, for a hit with no word match to show.
fn plain_snippet(body: &str) -> String {
    let mut chars = body.chars();
    let start: String = chars.by_ref().take(PLAIN_SNIPPET_CHARS).collect();
    if chars.next().is_some() {
        format!("{start}…")
    } else {
        start
    }
}

/// A message's GIF as stored in its `gif` column.
fn gif_json(gif: Option<&yapp_protocol::http::GifDto>) -> Option<String> {
    gif.and_then(|g| serde_json::to_string(g).ok())
}

/// A forwarded copy's mark as stored in its `forwarded` column.
fn forwarded_json(forwarded: Option<&yapp_protocol::forward::ForwardedDto>) -> Option<String> {
    forwarded.and_then(|f| serde_json::to_string(f).ok())
}

/// A forwarded copy's mark from its `forwarded` column; one this app can't read shows
/// as forwarded from nowhere named.
pub(crate) fn forwarded_from(json: Option<String>) -> Option<yapp_protocol::forward::ForwardedDto> {
    json.map(|j| {
        serde_json::from_str(&j).unwrap_or(yapp_protocol::forward::ForwardedDto { from: None })
    })
}

/// A message's GIF from its `gif` column; one this app can't read shows as none.
pub(crate) fn gif_from(json: Option<String>) -> Option<yapp_protocol::http::GifDto> {
    json.and_then(|j| serde_json::from_str(&j).ok())
}

/// Drop what the server can send again of `channel`: its sent messages, thread summaries
/// and cursors. What you wrote and haven't sent stays.
fn forget_history(conn: &Connection, channel: &[u8]) -> Result<()> {
    deleting_messages_of(conn, &[channel], || {
        Ok(conn.execute(
            "DELETE FROM messages WHERE channel_id = ?1 AND state = 'sent'",
            [channel],
        )?)
    })?;
    conn.execute("DELETE FROM threads WHERE channel_id = ?1", [channel])?;
    conn.execute("DELETE FROM forum_posts WHERE channel_id = ?1", [channel])?;
    conn.execute(
        "UPDATE channels SET base_seq = 0, contiguous_seq = 0, latest_seq = 0 WHERE id = ?1",
        [channel],
    )?;
    Ok(())
}

/// A message's components as stored in its `components` column: none when empty.
fn components_json(components: &[ComponentDto]) -> Option<String> {
    if components.is_empty() {
        return None;
    }
    serde_json::to_string(components).ok()
}

/// A message's components from its `components` column; any this app can't read show as
/// none.
pub(crate) fn components_from(json: Option<String>) -> Vec<ComponentDto> {
    json.and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default()
}

/// A call's record as stored in a message's `call` column.
fn call_json(call: Option<&yapp_protocol::http::CallRecordDto>) -> Option<String> {
    call.and_then(|c| serde_json::to_string(c).ok())
}

/// A call's record from a message's `call` column; one this app can't read shows as none.
pub(crate) fn call_from(json: Option<String>) -> Option<yapp_protocol::http::CallRecordDto> {
    json.and_then(|j| serde_json::from_str(&j).ok())
}

/// A message's files as stored in its `attachments` column.
fn attachments_json(files: &[AttachmentDto]) -> String {
    serde_json::to_string(files).unwrap_or_else(|_| "[]".to_owned())
}

/// A held message's reactions and the revision they're from.
fn held_reactions(conn: &Connection, id: &[u8]) -> Result<Option<(u64, Vec<ReactionDto>)>> {
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT reactions_rev, reactions FROM messages WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(row.map(|(rev, json)| (rev.max(0) as u64, reactions_from(&json))))
}

fn store_reactions(
    conn: &Connection,
    id: &[u8],
    rev: u64,
    reactions: &[ReactionDto],
) -> Result<()> {
    let json = serde_json::to_string(reactions).unwrap_or_else(|_| "[]".to_owned());
    conn.execute(
        "UPDATE messages SET reactions = ?2, reactions_rev = ?3 WHERE id = ?1",
        params![id, json, rev as i64],
    )?;
    Ok(())
}

/// Reactions to store: `None` (the server didn't say) keeps what's held.
fn reactions_json(reactions: Option<&Vec<ReactionDto>>) -> Option<String> {
    reactions.map(|r| serde_json::to_string(r).unwrap_or_else(|_| "[]".to_owned()))
}

/// The stored reactions of a message; unreadable JSON reads as none.
pub(crate) fn reactions_from(json: &str) -> Vec<ReactionDto> {
    serde_json::from_str(json).unwrap_or_default()
}

/// The stored files of a message. Unreadable JSON (a corrupted row) reads as none,
/// rather than hiding the message.
pub(crate) fn attachments_from(json: &str) -> Vec<AttachmentDto> {
    serde_json::from_str(json).unwrap_or_default()
}

fn seq(v: i64) -> Result<Seq> {
    Seq::try_from(v).map_err(|e| ClientError::Corrupt(e.to_string()))
}

fn create_private_file(path: &Path) -> Result<()> {
    if let Some(dir) = path.parent() {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            b.mode(0o700);
        }
        b.create(dir)?;
    }
    if !path.exists() {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            o.mode(0o600);
        }
        o.open(path)?;
    }
    Ok(())
}

/// An error if a newer YAPP wrote this cache, which is left as it is to the byte. So this comes
/// before any setting that is kept in the file, and closing doesn't move the log into it either.
fn refuse_newer(conn: &Connection) -> Result<()> {
    let leave_the_log = DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE;
    conn.set_db_config(leave_the_log, true)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(ClientError::IncompatibleCache { version });
    }
    conn.set_db_config(leave_the_log, false)?;
    Ok(())
}

/// Bring the cache to [`SCHEMA_VERSION`], one version at a time, keeping unsent messages.
fn migrate(conn: &Connection) -> Result<()> {
    loop {
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version == SCHEMA_VERSION {
            return Ok(());
        }
        migrate_from(conn, version)?;
    }
}

fn migrate_from(conn: &Connection, version: i64) -> Result<()> {
    match version {
        0 => {
            conn.execute_batch(include_str!("schema.sql"))?;
            conn.execute_batch(remembered::TABLE)?;
            conn.execute_batch(doc_pages::TABLE)?;
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            Ok(())
        }
        36 => {
            // v37: events in channels (`events.v1`). Messages held from before show an
            // event as text until they're fetched again.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN event TEXT;
                 ALTER TABLE messages ADD COLUMN event_rev INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 37;
                 COMMIT;",
            )?;
            Ok(())
        }
        37 => {
            // v38: channels in sections, and when each was last opened here.
            let tx = conn.unchecked_transaction()?;
            sections::add_tables(&tx)?;
            tx.pragma_update(None, "user_version", 38)?;
            tx.commit()?;
            Ok(())
        }
        38 => {
            // v39: what was last seen of profiles, people and roles.
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(remembered::TABLE)?;
            tx.pragma_update(None, "user_version", 39)?;
            tx.commit()?;
            Ok(())
        }
        39 => {
            // v40: what isn't sent of docs, and copies of it (`docs.live.v1`).
            let tx = conn.unchecked_transaction()?;
            docs::add_tables(&tx)?;
            tx.pragma_update(None, "user_version", 40)?;
            tx.commit()?;
            Ok(())
        }
        40 => {
            // v41: games people are asked to (`games.card.v1`). Messages held from before show
            // one as text until they're fetched again.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN play TEXT;
                 ALTER TABLE messages ADD COLUMN play_rev INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 41;
                 COMMIT;",
            )?;
            Ok(())
        }
        41 => {
            // v42: what you chose for an agent with an order that isn't sent (`agents.ways.v1`).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN agent_choice TEXT;
                 PRAGMA user_version = 42;
                 COMMIT;",
            )?;
            Ok(())
        }
        42 => {
            // v43: whether a plan was answered is asked for as it's drawn. Few messages are in
            // the index.
            conn.execute_batch(
                "BEGIN;
                 CREATE INDEX messages_choice ON messages (reply_to) WHERE agent_choice IS NOT NULL;
                 PRAGMA user_version = 43;
                 COMMIT;",
            )?;
            Ok(())
        }
        43 => {
            // v44: the pages opened last, to read without a connection (#1249).
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(doc_pages::TABLE)?;
            tx.pragma_update(None, "user_version", 44)?;
            tx.commit()?;
            Ok(())
        }
        35 => {
            // v36: where you stand in each workspace, custom roles included (roles, slice
            // 8). Until the next list, your built-in role says. No row is read here, so
            // none can keep the cache from opening.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE workspaces ADD COLUMN standing TEXT;
                 PRAGMA user_version = 36;
                 COMMIT;",
            )?;
            Ok(())
        }
        34 => {
            // v35: the voice messages you've played here. And until now this app didn't
            // know voice messages, so it kept them as plain files: channels that hold one
            // are fetched again, as if new here. A row that can't be read is left alone:
            // failing here would keep the app from starting.
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch("CREATE TABLE voice_played (attachment_id BLOB PRIMARY KEY) STRICT;")?;
            let plain: Vec<Vec<u8>> = tx
                .prepare(
                    "SELECT DISTINCT channel_id FROM messages, json_each(
                         CASE WHEN json_valid(attachments) THEN attachments ELSE '[]' END
                     ) AS file
                     WHERE state = 'sent' AND CASE file.type WHEN 'object' THEN
                         file.value ->> 'name' = ?1 AND file.value -> 'voice' IS NULL
                     END",
                )?
                .query_map([yapp_protocol::voice_messages::FILE_NAME], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for channel in &plain {
                forget_history(&tx, channel)?;
            }
            tx.pragma_update(None, "user_version", 35)?;
            tx.commit()?;
            Ok(())
        }
        33 => {
            // v34: the cards of links to GitHub (link cards, slice 2).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN link_cards TEXT;
                 ALTER TABLE messages ADD COLUMN link_cards_rev INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 34;
                 COMMIT;",
            )?;
            Ok(())
        }
        32 => {
            // v33: until now a component this app didn't know was kept as just "unknown",
            // so what the bot sent is lost. Channels that hold one are fetched again, as
            // if new here; from now on the cache keeps what came.
            let tx = conn.unchecked_transaction()?;
            let lost: Vec<Vec<u8>> = tx
                .prepare(
                    "SELECT DISTINCT channel_id FROM messages
                     WHERE instr(components, '\"type\":\"unknown\"') > 0",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for channel in &lost {
                forget_history(&tx, channel)?;
            }
            tx.pragma_update(None, "user_version", 33)?;
            tx.commit()?;
            Ok(())
        }
        31 => {
            // v32: Activity (its slice 3): what needs you as the server last listed it,
            // your changes to it that wait, and how far you had read a thread when you
            // wrote in it.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN thread_read_seq INTEGER;
                 CREATE TABLE inbox_items (
                     message_id  BLOB PRIMARY KEY,
                     thread_root BLOB,
                     thread_seq  INTEGER,
                     open        INTEGER NOT NULL,
                     stamp       INTEGER NOT NULL,
                     item        TEXT NOT NULL
                 ) STRICT;
                 CREATE TABLE inbox_changes (
                     turn       INTEGER PRIMARY KEY AUTOINCREMENT,
                     message_id BLOB NOT NULL UNIQUE,
                     done       INTEGER NOT NULL,
                     after_message INTEGER NOT NULL
                 ) STRICT;
                 PRAGMA user_version = 32;
                 COMMIT;",
            )?;
            Ok(())
        }
        30 => {
            // v31: your friends and friend requests, as the server last said (Friends,
            // slice 2).
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE friends (
                     id    INTEGER PRIMARY KEY CHECK (id = 1),
                     lists TEXT NOT NULL
                 ) STRICT;
                 PRAGMA user_version = 31;
                 COMMIT;",
            )?;
            Ok(())
        }
        29 => {
            // v30: forum posts' titles and activity, and a queued post's title (forum
            // slice 1b).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN post_title TEXT;
                 CREATE TABLE forum_posts (
                     root_id             BLOB PRIMARY KEY,
                     channel_id          BLOB NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
                     title               TEXT,
                     last_activity_at_ms INTEGER NOT NULL,
                     rev                 INTEGER NOT NULL DEFAULT 0
                 );
                 CREATE INDEX forum_posts_channel ON forum_posts (channel_id);
                 PRAGMA user_version = 30;
                 COMMIT;",
            )?;
            Ok(())
        }
        28 => {
            // v29: muting for a while (right-click menus, slice 1). v27 and v28 are
            // #266's and #271's.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE channels ADD COLUMN muted_until INTEGER;
                 PRAGMA user_version = 29;
                 COMMIT;",
            )?;
            Ok(())
        }
        27 => {
            // v28: Remind me (beta slice 9): which due reminders this device has told of.
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE reminder_notices (
                     message_id   BLOB NOT NULL,
                     remind_at_ms INTEGER NOT NULL,
                     PRIMARY KEY (message_id, remind_at_ms)
                 ) STRICT;
                 PRAGMA user_version = 28;
                 COMMIT;",
            )?;
            Ok(())
        }
        26 => {
            // v27: forwarding (beta slice 9): a forwarded copy's mark.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN forwarded TEXT;
                 PRAGMA user_version = 27;
                 COMMIT;",
            )?;
            Ok(())
        }
        25 => {
            // v26: Undo Send (beta slice 9): until when a queued message is held, so it
            // can still be taken back.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE outbox ADD COLUMN held_until_ms INTEGER;
                 PRAGMA user_version = 26;
                 COMMIT;",
            )?;
            Ok(())
        }
        24 => {
            // v25: which threads you follow and how far you've read each (threads
            // slice 6).
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE thread_follows (
                     root_id   BLOB PRIMARY KEY,
                     channel_id BLOB NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
                     following INTEGER,
                     read_seq  INTEGER NOT NULL DEFAULT 0
                 );
                 PRAGMA user_version = 25;
                 COMMIT;",
            )?;
            Ok(())
        }
        23 => {
            // v24: a reply in a thread also sent to the channel (ADR-0015), shown in
            // both while it's pending.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN also_in_channel INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 24;
                 COMMIT;",
            )?;
            Ok(())
        }
        22 => {
            // v23: which users are bots, for their badge (M3 slice 8).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE users ADD COLUMN bot INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 23;
                 COMMIT;",
            )?;
            Ok(())
        }
        21 => {
            // v22: sent without notifying (#165).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN silent INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 22;
                 COMMIT;",
            )?;
            Ok(())
        }
        20 => {
            // v21: polls (#161).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN poll TEXT;
                 ALTER TABLE messages ADD COLUMN poll_rev INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 21;
                 COMMIT;",
            )?;
            Ok(())
        }
        19 => {
            // v20: bots' buttons and selects (M3 slice 5).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN components TEXT;
                 PRAGMA user_version = 20;
                 COMMIT;",
            )?;
            Ok(())
        }
        18 => {
            // v19: each thread's resume cursor, counted from the replies held, and drafts
            // per thread (threads plan, slice 3).
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(
                "ALTER TABLE threads ADD COLUMN contiguous_seq INTEGER NOT NULL DEFAULT 0;
                 CREATE INDEX threads_behind ON threads (last_reply_at_ms)
                     WHERE contiguous_seq < last_seq;
                 CREATE INDEX messages_thread_author ON messages (thread_root, author_id)
                     WHERE thread_root IS NOT NULL;
                 CREATE TABLE thread_drafts (
                     root_id    BLOB PRIMARY KEY,
                     channel_id BLOB NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
                     text       TEXT NOT NULL
                 );",
            )?;
            let roots: Vec<Vec<u8>> = tx
                .prepare("SELECT root_id FROM threads")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for root in roots {
                advance_thread(&tx, &root)?;
            }
            tx.pragma_update(None, "user_version", 19)?;
            tx.commit()?;
            Ok(())
        }
        16 => {
            // v17: an index of the rows channel views list, so refreshing a long
            // channel's view reads no message rows.
            conn.execute_batch(
                "BEGIN;
                 CREATE INDEX messages_live ON messages (channel_id, seq)
                     WHERE seq IS NOT NULL AND NOT deleted;
                 PRAGMA user_version = 17;
                 COMMIT;",
            )?;
            Ok(())
        }
        17 => {
            // v18: threads (ADR-0015). "Local" now means state <> 'sent': a reply only in
            // a thread is sent without a seq.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN thread_root BLOB;
                 ALTER TABLE messages ADD COLUMN thread_seq INTEGER;
                 DROP INDEX messages_local;
                 CREATE INDEX messages_local ON messages (channel_id, local_id)
                     WHERE state <> 'sent';
                 CREATE UNIQUE INDEX messages_thread ON messages (thread_root, thread_seq)
                     WHERE thread_root IS NOT NULL;
                 ALTER TABLE outbox ADD COLUMN thread_root BLOB;
                 CREATE TABLE threads (
                     root_id          BLOB PRIMARY KEY,
                     channel_id       BLOB NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
                     last_seq         INTEGER NOT NULL,
                     reply_count      INTEGER NOT NULL,
                     last_reply_at_ms INTEGER NOT NULL,
                     repliers         TEXT NOT NULL,
                     rev              INTEGER NOT NULL
                 );
                 PRAGMA user_version = 18;
                 COMMIT;",
            )?;
            Ok(())
        }
        15 => {
            // v16: the records of calls in conversations (M2a slice 8).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN call TEXT;
                 PRAGMA user_version = 16;
                 COMMIT;",
            )?;
            Ok(())
        }
        14 => {
            // v15: GIFs sent as messages (M1.5 slice 6).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN gif TEXT;
                 PRAGMA user_version = 15;
                 COMMIT;",
            )?;
            Ok(())
        }
        13 => {
            // v14: composer drafts.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE channels ADD COLUMN draft TEXT NOT NULL DEFAULT '';
                 PRAGMA user_version = 14;
                 COMMIT;",
            )?;
            Ok(())
        }
        12 => {
            // v13: muted channels and conversations.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE channels ADD COLUMN muted INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 13;
                 COMMIT;",
            )?;
            Ok(())
        }
        11 => {
            // v12: channel topics.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE channels ADD COLUMN topic TEXT NOT NULL DEFAULT '';
                 PRAGMA user_version = 12;
                 COMMIT;",
            )?;
            Ok(())
        }
        10 => {
            // v11: replies.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN reply_to BLOB;
                 ALTER TABLE messages ADD COLUMN reply_to_seq INTEGER;
                 PRAGMA user_version = 11;
                 COMMIT;",
            )?;
            Ok(())
        }
        9 => {
            // v10: this device's preferences (M1.5).
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE prefs (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;
                 PRAGMA user_version = 10;
                 COMMIT;",
            )?;
            Ok(())
        }
        8 => {
            // v9: reactions (M1.5).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN reactions TEXT NOT NULL DEFAULT '[]';
                 ALTER TABLE messages ADD COLUMN reactions_rev INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 9;
                 COMMIT;",
            )?;
            Ok(())
        }
        7 => {
            // v8: voice channels (M2a).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE channels ADD COLUMN medium TEXT NOT NULL DEFAULT 'text';
                 PRAGMA user_version = 8;
                 COMMIT;",
            )?;
            Ok(())
        }
        6 => {
            // v7: profile pictures (M1 slice 7b).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE users ADD COLUMN avatar_id BLOB;
                 PRAGMA user_version = 7;
                 COMMIT;",
            )?;
            Ok(())
        }
        5 => {
            // v6: attachments (M1 slice 7).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN attachments TEXT NOT NULL DEFAULT '[]';
                 PRAGMA user_version = 6;
                 COMMIT;",
            )?;
            Ok(())
        }
        4 => {
            // v5: read state (M1 slice 6).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE channels ADD COLUMN last_read_seq INTEGER NOT NULL DEFAULT 0;
                 CREATE INDEX messages_author ON messages (channel_id, author_id, seq);
                 PRAGMA user_version = 5;
                 COMMIT;",
            )?;
            Ok(())
        }
        3 => {
            // v4: message edits and deletes (ADR-0004 amendment).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE channels ADD COLUMN rev_cursor INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE messages ADD COLUMN edited_at_ms INTEGER;
                 ALTER TABLE messages ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE messages ADD COLUMN rev INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 4;
                 COMMIT;",
            )?;
            Ok(())
        }
        2 => {
            // v3: channels may have no workspace (direct messages). SQLite can't drop a
            // NOT NULL, so rebuild the table, keeping every row (and so unsent messages).
            conn.pragma_update(None, "foreign_keys", "OFF")?;
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE channels_v3 (
                     id             BLOB PRIMARY KEY,
                     workspace_id   BLOB REFERENCES workspaces (id) ON DELETE CASCADE,
                     name           TEXT NOT NULL,
                     kind           TEXT NOT NULL,
                     position       INTEGER NOT NULL,
                     latest_seq     INTEGER NOT NULL DEFAULT 0,
                     base_seq       INTEGER NOT NULL DEFAULT 0,
                     contiguous_seq INTEGER NOT NULL DEFAULT 0
                 );
                 INSERT INTO channels_v3 SELECT id, workspace_id, name, kind, position,
                     latest_seq, base_seq, contiguous_seq FROM channels;
                 DROP TABLE channels;
                 ALTER TABLE channels_v3 RENAME TO channels;
                 CREATE TABLE direct_members (
                     channel_id BLOB NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
                     user_id    BLOB NOT NULL,
                     position   INTEGER NOT NULL,
                     PRIMARY KEY (channel_id, user_id)
                 );
                 PRAGMA user_version = 3;
                 COMMIT;",
            )?;
            conn.pragma_update(None, "foreign_keys", "ON")?;
            Ok(())
        }
        1 => {
            // No released build wrote v1, and no v1 build had a sync engine, so there
            // are no unsent messages worth keeping: start over.
            drop_all(conn)?;
            conn.execute_batch(include_str!("schema.sql"))?;
            conn.execute_batch(remembered::TABLE)?;
            conn.execute_batch(doc_pages::TABLE)?;
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            Ok(())
        }
        // What's newer was refused before anything was written (`refuse_newer`), unless another
        // YAPP brought it further just now.
        newer if newer > SCHEMA_VERSION => Err(ClientError::IncompatibleCache { version: newer }),
        no_version => Err(ClientError::Corrupt(format!(
            "the cache says it has version {no_version}"
        ))),
    }
}

/// A mute as stored: whether it's on, and when it ends by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mute {
    pub(crate) on: bool,
    pub(crate) until: Option<OffsetDateTime>,
}

/// The mute in columns `at` (`muted`) and `at + 1` (`muted_until`) as of `now`: one whose
/// time has passed is none, so it ends here on time without asking the server.
fn mute_at(r: &rusqlite::Row<'_>, at: usize, now: OffsetDateTime) -> rusqlite::Result<Mute> {
    let on: bool = r.get(at)?;
    let until = r
        .get::<_, Option<i64>>(at + 1)?
        .and_then(|s| OffsetDateTime::from_unix_timestamp(s).ok());
    Ok(match until {
        Some(end) if end <= now => Mute {
            on: false,
            until: None,
        },
        _ if !on => Mute {
            on: false,
            until: None,
        },
        until => Mute { on, until },
    })
}

fn drop_all(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "foreign_keys", "OFF")?;
    // Virtual tables first: dropping one also drops its shadow tables.
    for virtual_only in [true, false] {
        let names: Vec<String> = {
            let mut stmt = conn.prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
                 AND (sql LIKE 'CREATE VIRTUAL%') = ?1",
            )?;
            stmt.query_map([virtual_only], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        for name in names {
            conn.execute_batch(&format!(
                "DROP TABLE IF EXISTS \"{}\"",
                name.replace('"', "\"\"")
            ))?;
        }
    }
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(())
}

/// What's deleted is overwritten in the file: SQLite alone only marks its place as free.
/// The words messages are searched by have a setting of their own for it.
fn overwrite_deleted(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "secure_delete", "ON")?;
    overwrite_words(conn, true)
}

/// Whether each message's words are overwritten in the search index as it's deleted.
fn overwrite_words(conn: &Connection, each: bool) -> Result<()> {
    conn.execute(
        "INSERT INTO messages_fts (messages_fts, rank) VALUES ('secure-delete', ?1)",
        [each],
    )?;
    Ok(())
}

/// More messages than this are deleted faster by writing the search index anew.
const MANY: i64 = 100;

/// Do `delete`, which deletes the messages of all `channels`. Overwriting the words of each
/// takes a millisecond or more, while everything else to store waits; for many, however few
/// in each channel, the index is written anew once, without them.
fn deleting_messages_of<T>(
    tx: &Connection,
    channels: &[impl AsRef<[u8]>],
    delete: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let mut many = 0;
    for channel in channels {
        many += tx
            .prepare_cached(
                "SELECT count(*) FROM (SELECT 1 FROM messages WHERE channel_id = ?1 LIMIT ?2)",
            )?
            .query_row(params![channel.as_ref(), MANY + 1 - many], |r| {
                r.get::<_, i64>(0)
            })?;
        if many > MANY {
            break;
        }
    }
    if many <= MANY {
        return delete();
    }
    overwrite_words(tx, false)?;
    let done = delete()?;
    tx.execute(
        "INSERT INTO messages_fts (messages_fts) VALUES ('optimize')",
        [],
    )?;
    overwrite_words(tx, true)?;
    Ok(done)
}

impl Cache {
    /// Open (creating if needed, with user-only permissions) the cache at `path`. A newer
    /// YAPP's is refused ([`ClientError::IncompatibleCache`]) and left as it is.
    pub fn open(path: &Path) -> Result<Cache> {
        create_private_file(path)?;
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(OPENING_PATIENCE)?;
        refuse_newer(&conn)?;
        // Ask to write from the start: a transaction that reads first and then writes is
        // refused at once, without waiting, if another program is writing by then.
        conn.set_transaction_behavior(TransactionBehavior::Immediate);
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "secure_delete", "ON")?;
        migrate(&conn)?;
        overwrite_deleted(&conn)?;
        doc_pages::forget_old(&conn, crate::engine::now_ms())?;
        conn.busy_timeout(PATIENCE)?;
        Ok(Cache {
            inner: Arc::new(Inner {
                writer: writer::Writer::spawn(conn)?,
                reads: read::ReadPool::new(path.to_path_buf()),
                left: unsent::Left::default(),
                people_changed: people::ChangedAt::default(),
                order: order::Order::default(),
                over: OverTheCache::default(),
            }),
            app_settings: None,
        })
    }

    /// Your changes on their way to the server, over what's held here.
    pub(crate) fn over(&self) -> &OverTheCache {
        &self.inner.over
    }

    // ---- writes -------------------------------------------------------------------

    /// Replace the set of visible workspaces and channels. Channels no longer visible
    /// are deleted together with their cached messages (permission revocation).
    /// Store the server's list of workspaces and direct-message conversations, removing
    /// anything it no longer lists.
    /// Store the server's workspaces, channels and conversations, dropping any no
    /// longer listed. Returns the channels read further here than the server knows
    /// (read while offline), to send it. What wasn't sent in those dropped is kept for
    /// [`Cache::take_unsent`].
    pub async fn upsert_directory(
        &self,
        workspaces: Vec<WorkspaceDto>,
        directs: Vec<DirectDto>,
    ) -> Result<Vec<(ChannelId, Seq)>> {
        let order = self.inner.order.clone();
        let left = self.inner.left.clone();
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                let seen = remembered::count(&tx)?;
                let ahead = upsert_workspaces_in_tx(&tx, &workspaces, &directs, &left)?;
                if remembered::count(&tx)? < seen {
                    order.went();
                }
                tx.commit()?;
                Ok(ahead)
            })
            .await
    }

    /// Store server messages idempotently and reconcile pending sends.
    pub async fn apply_messages(&self, messages: Vec<MessageDto>) -> Result<AppliedDelta> {
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                let delta = apply_in_tx(&tx, &messages)?;
                tx.commit()?;
                Ok(delta)
            })
            .await
    }

    /// The server took your mute of `channel`, or that it's off.
    pub(crate) async fn set_mute(&self, channel: ChannelId, mute: Mute) -> Result<()> {
        self.inner
            .writer
            .run(move |conn| {
                let until = mute.until.map(OffsetDateTime::unix_timestamp);
                conn.execute(
                    "UPDATE channels SET muted = ?2, muted_until = ?3 WHERE id = ?1",
                    params![blob(channel.as_uuid()), mute.on, until],
                )?;
                Ok(())
            })
            .await
    }

    /// Apply someone's reaction change (`reaction.changed`) if it's newer than what's
    /// held; your own marks follow it when you made the change (on any device), and stay
    /// as they were otherwise. Returns whether anything changed.
    pub async fn apply_reaction_change(&self, change: ReactionChange, me: UserId) -> Result<bool> {
        self.inner
            .writer
            .run(move |conn| {
                let id = blob(change.message_id.as_uuid());
                let Some((rev, held)) = held_reactions(conn, &id)? else {
                    return Ok(false);
                };
                if change.rev <= rev {
                    return Ok(false);
                }
                let mine = |emoji: &ReactionEmoji| {
                    if change.user_id == me && *emoji == change.emoji {
                        change.added
                    } else {
                        held.iter().any(|r| r.emoji == *emoji && r.me)
                    }
                };
                let now: Vec<ReactionDto> = change
                    .reactions
                    .iter()
                    .map(|r| ReactionDto {
                        me: mine(&r.emoji),
                        ..r.clone()
                    })
                    .collect();
                store_reactions(conn, &id, change.rev, &now)?;
                Ok(true)
            })
            .await
    }

    /// Apply the answer to your own reaction change: the message's reactions as you see
    /// them at `rev`. Returns whether anything changed.
    pub async fn apply_own_reactions(
        &self,
        message: MessageId,
        rev: u64,
        reactions: Vec<ReactionDto>,
    ) -> Result<bool> {
        self.inner
            .writer
            .run(move |conn| {
                let id = blob(message.as_uuid());
                match held_reactions(conn, &id)? {
                    // As new as what's held, or newer: it's the whole truth for you.
                    Some((held_rev, _)) if rev >= held_rev => {
                        store_reactions(conn, &id, rev, &reactions)?;
                        Ok(true)
                    }
                    _ => Ok(false),
                }
            })
            .await
    }

    /// Store the newest page of a channel fetched after a reset or on first sync, or of
    /// a thread too far behind to page through (with its root, which carries the
    /// summary). History below the page becomes "older history" rather than a hole to
    /// fill.
    pub async fn adopt_latest_page(
        &self,
        timeline: Timeline,
        page: Vec<MessageDto>,
    ) -> Result<AppliedDelta> {
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                let delta = match timeline {
                    Timeline::Channel(channel) => {
                        if let Some(first) = page.iter().filter_map(|m| m.seq).map(Seq::get).min() {
                            let new_base = first - 1;
                            tx.execute(
                                "UPDATE channels SET base_seq = ?2, contiguous_seq = ?2
                                 WHERE id = ?1 AND contiguous_seq < ?2",
                                params![blob(channel.as_uuid()), new_base],
                            )?;
                        }
                        apply_in_tx(&tx, &page)?
                    }
                    Timeline::Thread { root, .. } => {
                        // The summary comes with the page: store it first, then move the
                        // cursor up to the page.
                        let delta = apply_in_tx(&tx, &page)?;
                        let first = page
                            .iter()
                            .filter(|m| m.thread_root == Some(root))
                            .filter_map(|m| m.thread_seq)
                            .map(Seq::get)
                            .min();
                        if let Some(first) = first {
                            let root = blob(root.as_uuid());
                            tx.execute(
                                "UPDATE threads SET contiguous_seq = ?2
                                 WHERE root_id = ?1 AND contiguous_seq < ?2",
                                params![root, first - 1],
                            )?;
                            advance_thread(&tx, &root)?;
                        }
                        delta
                    }
                };
                tx.commit()?;
                Ok(delta)
            })
            .await
    }

    /// Bulk-load a complete snapshot (e.g. a benchmark fixture) in one transaction. All
    /// messages are stored as sent, thread replies and roots' summaries included, and
    /// every channel's cursor is set from its rows.
    pub async fn import_snapshot(
        &self,
        workspaces: Vec<WorkspaceDto>,
        users: Vec<UserDto>,
        messages: Vec<MessageDto>,
    ) -> Result<()> {
        let left = self.inner.left.clone();
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                upsert_workspaces_in_tx(&tx, &workspaces, &[], &left)?;
                for u in &users {
                    upsert_user(&tx, u)?;
                }
                let mut max: BTreeMap<ChannelId, i64> = BTreeMap::new();
                {
                    let mut stmt = tx.prepare(
                        "INSERT OR IGNORE INTO messages
                         (id, channel_id, seq, author_id, client_message_id, body, created_at_ms,
                          state, thread_root, thread_seq)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'sent', ?8, ?9)",
                    )?;
                    for m in &messages {
                        // A reply only in its thread has no place in the channel; a message
                        // with neither has nowhere to show.
                        if m.seq.is_none() && m.thread_root.is_none() {
                            continue;
                        }
                        stmt.execute(params![
                            blob(m.id.as_uuid()),
                            blob(m.channel_id.as_uuid()),
                            m.seq.map(Seq::get),
                            blob(m.author.id.as_uuid()),
                            blob(m.client_message_id.as_uuid()),
                            m.body,
                            unix_ms(m.created_at),
                            m.thread_root.map(|r| blob(r.as_uuid())),
                            m.thread_seq.map(Seq::get)
                        ])?;
                        if let Some(thread) = &m.thread {
                            apply_thread_in(&tx, thread)?;
                        }
                        if let Some(seq) = m.seq {
                            let e = max.entry(m.channel_id).or_insert(0);
                            *e = (*e).max(seq.get());
                        }
                    }
                }
                for (channel, top) in max {
                    advance_contiguous(&tx, channel, top)?;
                }
                let roots: Vec<Vec<u8>> = tx
                    .prepare("SELECT root_id FROM threads")?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                for root in roots {
                    advance_thread(&tx, &root)?;
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    /// The cached person with this username (any case), if any.
    pub fn user_id_by_username(&self, username: &str) -> Result<Option<UserId>> {
        self.inner.reads.with(|conn| {
            let id = conn
                .query_row(
                    "SELECT id FROM users WHERE lower(username) = lower(?1)",
                    [username],
                    |r| uuid_at(r, 0),
                )
                .optional()?;
            Ok(id.map(UserId::from_uuid))
        })
    }

    /// Drop a channel's sent messages, its threads' included (keeping unsent ones), its
    /// thread summaries and its cursors, for when the server's history no longer matches
    /// the cache (e.g. a server restore).
    pub async fn purge_channel_history(&self, channel: ChannelId) -> Result<()> {
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                forget_history(&tx, &blob(channel.as_uuid()))?;
                tx.commit()?;
                Ok(())
            })
            .await
    }

    /// Record an outgoing message as `pending` and queue it, atomically.
    pub async fn enqueue_send(
        &self,
        channel: ChannelId,
        client_message_id: ClientMessageId,
        body: MessageBody,
        author: UserDto,
        now_ms: i64,
    ) -> Result<i64> {
        let draft = Draft {
            body: body.as_str().to_owned(),
            attachments: Vec::new(),
            reply_to: None,
            thread_root: None,
            also_in_channel: false,
            silent: false,
            held_until_ms: None,
            choice: None,
            post_title: None,
        };
        self.enqueue_text(channel, client_message_id, draft, author, now_ms)
            .await
    }

    /// [`Cache::enqueue_send`], held until `held_until_ms` (Undo Send): it can be taken
    /// back ([`Cache::take_back`]) until then.
    pub async fn enqueue_held(
        &self,
        channel: ChannelId,
        client_message_id: ClientMessageId,
        body: MessageBody,
        author: UserDto,
        now_ms: i64,
        held_until_ms: i64,
    ) -> Result<i64> {
        let draft = Draft {
            body: body.as_str().to_owned(),
            attachments: Vec::new(),
            reply_to: None,
            thread_root: None,
            also_in_channel: false,
            silent: false,
            held_until_ms: Some(held_until_ms),
            choice: None,
            post_title: None,
        };
        self.enqueue_text(channel, client_message_id, draft, author, now_ms)
            .await
    }

    /// Take back the message sent as `client_message_id` while it is held: it is
    /// removed, and what it was is given back. `None` once the outbox has picked it
    /// ([`Cache::claim_send`]; it may be on its way), or if it never was held. Decided
    /// by that mark, not the clock, and inside the write: a clock stepping back can't
    /// let a message on its way be taken back too.
    pub async fn take_back(&self, client_message_id: ClientMessageId) -> Result<Option<TakenBack>> {
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                let held = tx
                    .query_row(
                        "SELECT m.local_id, m.channel_id, m.thread_root, m.also_in_channel, m.body,
                         m.agent_choice
                         FROM outbox o JOIN messages m ON m.local_id = o.local_id
                         WHERE m.client_message_id = ?1 AND o.held_until_ms IS NOT NULL",
                        [blob(client_message_id.as_uuid())],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                TakenBack {
                                    channel: ChannelId::from_uuid(uuid_at(r, 1)?),
                                    thread_root: opt_uuid_at(r, 2)?.map(MessageId::from_uuid),
                                    also_in_channel: r.get(3)?,
                                    body: r.get(4)?,
                                    choice: (r.get::<_, Option<String>>(5)?)
                                        .map(|kept| AgentChoice::read(&kept)),
                                },
                            ))
                        },
                    )
                    .optional()?;
                let Some((local_id, taken)) = held else {
                    return Ok(None);
                };
                // The outbox row goes with it (ON DELETE CASCADE).
                tx.execute("DELETE FROM messages WHERE local_id = ?1", [local_id])?;
                writer::wipe();
                tx.commit()?;
                Ok(Some(taken))
            })
            .await
    }

    /// The outbox is about to send the queued message `local_id`: from now on it can't
    /// be taken back. False if it's no longer queued (taken back since it was read), so
    /// it must not be sent.
    pub async fn claim_send(&self, local_id: i64) -> Result<bool> {
        self.inner
            .writer
            .run(move |conn| {
                let claimed = conn.execute(
                    "UPDATE outbox SET held_until_ms = NULL WHERE local_id = ?1",
                    [local_id],
                )?;
                Ok(claimed == 1)
            })
            .await
    }

    /// Let every hold go (when the app starts): its Undo is gone with the window that
    /// showed it, so what was held goes out now.
    pub async fn release_holds(&self, now_ms: i64) -> Result<()> {
        self.inner
            .writer
            .run(move |conn| {
                conn.execute(
                    "UPDATE outbox SET held_until_ms = NULL,
                     next_attempt_ms = min(next_attempt_ms, ?1)
                     WHERE held_until_ms IS NOT NULL",
                    [now_ms],
                )?;
                Ok(())
            })
            .await
    }

    /// Let the holds `before` go now, as for something sent there at once that must not
    /// overtake them. Returns the messages let go.
    pub(crate) async fn release_holds_in(&self, before: Before, now_ms: i64) -> Result<Vec<i64>> {
        let Before {
            channel,
            thread_root,
            in_channel,
        } = before;
        self.inner
            .writer
            .run(move |conn| {
                let mut stmt = conn.prepare(
                    "UPDATE outbox SET held_until_ms = NULL,
                     next_attempt_ms = min(next_attempt_ms, ?2)
                     WHERE channel_id = ?1 AND held_until_ms IS NOT NULL
                       AND (thread_root = ?3
                         OR ?4 AND (thread_root IS NULL OR EXISTS (SELECT 1 FROM messages m
                           WHERE m.local_id = outbox.local_id AND m.also_in_channel)))
                     RETURNING local_id",
                )?;
                let root = thread_root.map(|root| blob(root.as_uuid()));
                let channel = blob(channel.as_uuid());
                let released = stmt
                    .query_map(params![channel, now_ms, root, in_channel], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(released)
            })
            .await
    }

    /// Whether the message sent as `client_message_id` is held, so that it can be taken back.
    pub fn is_held(&self, client_message_id: ClientMessageId) -> Result<bool> {
        self.inner.reads.with(|conn| {
            Ok(conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM outbox o JOIN messages m ON m.local_id = o.local_id
                 WHERE m.client_message_id = ?1 AND o.held_until_ms IS NOT NULL)",
                [blob(client_message_id.as_uuid())],
                |r| r.get(0),
            )?)
        })
    }

    /// Whether any of the messages `local_ids` is still queued (not sent nor failed).
    pub fn any_queued(&self, local_ids: &[i64]) -> Result<bool> {
        let ids =
            serde_json::to_string(local_ids).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        self.inner.reads.with(|conn| {
            Ok(conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM outbox WHERE local_id IN
                 (SELECT value FROM json_each(?1)))",
                [ids],
                |r| r.get(0),
            )?)
        })
    }

    /// [`Cache::enqueue_send`] for a reply in the thread under `root`.
    pub async fn enqueue_send_in_thread(
        &self,
        channel: ChannelId,
        root: MessageId,
        client_message_id: ClientMessageId,
        body: MessageBody,
        author: UserDto,
        now_ms: i64,
    ) -> Result<i64> {
        let draft = Draft::in_thread(root, &body, false);
        self.enqueue_text(channel, client_message_id, draft, author, now_ms)
            .await
    }

    /// [`Cache::enqueue_send_in_thread`], also sent to the channel: shown in both.
    pub async fn enqueue_reply_also_in_channel(
        &self,
        channel: ChannelId,
        root: MessageId,
        client_message_id: ClientMessageId,
        body: MessageBody,
        author: UserDto,
        now_ms: i64,
    ) -> Result<i64> {
        let draft = Draft::in_thread(root, &body, true);
        self.enqueue_text(channel, client_message_id, draft, author, now_ms)
            .await
    }

    /// `enqueue_send` without body validation (the public API always validates).
    pub(crate) async fn enqueue_text(
        &self,
        channel: ChannelId,
        client_message_id: ClientMessageId,
        draft: Draft,
        author: UserDto,
        now_ms: i64,
    ) -> Result<i64> {
        let Draft {
            body,
            attachments,
            reply_to,
            thread_root,
            also_in_channel,
            silent,
            held_until_ms,
            choice,
            post_title,
        } = draft;
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                if !channel_exists(&tx, channel)? {
                    return Err(ClientError::UnknownChannel);
                }
                // The copy signed in with may be older than what the server has told us
                // since (a new picture): it only stands in until the cache knows you.
                insert_user_if_new(&tx, &author)?;
                let thread_root = thread_root.map(|m| blob(m.as_uuid()));
                tx.execute(
                    "INSERT INTO messages (channel_id, author_id, client_message_id, body, created_at_ms,
                     state, attachments, reply_to, reply_to_seq, thread_root, silent,
                     also_in_channel, post_title, agent_choice)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6, ?7,
                      (SELECT seq FROM messages WHERE id = ?7), ?8, ?9, ?10, ?11, ?12)",
                    params![
                        blob(channel.as_uuid()),
                        blob(author.id.as_uuid()),
                        blob(client_message_id.as_uuid()),
                        body,
                        now_ms,
                        attachments_json(&attachments),
                        reply_to.map(|m| blob(m.as_uuid())),
                        thread_root,
                        silent,
                        also_in_channel,
                        post_title,
                        choice.map(|choice| choice.kept())
                    ],
                )?;
                let local_id = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO outbox (local_id, channel_id, thread_root, next_attempt_ms,
                     held_until_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        local_id,
                        blob(channel.as_uuid()),
                        thread_root,
                        held_until_ms.map_or(now_ms, |until| until.max(now_ms)),
                        held_until_ms
                    ],
                )?;
                inbox::queued(&tx, local_id, thread_root.as_deref())?;
                tx.commit()?;
                Ok(local_id)
            })
            .await
    }

    /// Delay the next attempt for a queued message after a transient failure.
    pub async fn schedule_retry(
        &self,
        local_id: i64,
        next_attempt_ms: i64,
        error: String,
    ) -> Result<()> {
        self.inner
            .writer
            .run(move |conn| {
                conn.execute(
                    "UPDATE outbox SET attempts = attempts + 1, next_attempt_ms = ?2, last_error = ?3
                     WHERE local_id = ?1",
                    params![local_id, next_attempt_ms, error],
                )?;
                Ok(())
            })
            .await
    }

    /// Mark a queued message as permanently failed and dequeue it.
    pub async fn mark_failed(&self, local_id: i64, reason: String) -> Result<()> {
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                tx.execute(
                    "UPDATE messages SET state = 'failed', fail_reason = ?2 WHERE local_id = ?1 AND state <> 'sent'",
                    params![local_id, reason],
                )?;
                tx.execute("DELETE FROM outbox WHERE local_id = ?1", [local_id])?;
                tx.commit()?;
                Ok(())
            })
            .await
    }

    /// Held for a moderator by the word filter (beta slice 5b): no longer queued. Kept
    /// as `failed` with [`view::HELD_REASON`], which the view reads as
    /// [`DeliveryState::Held`]: the cache's states are fixed by a CHECK that only a
    /// table rebuild could widen, and an older build reads it as "Not sent: Held for a
    /// moderator to review". Sending it again is harmless: the server answers that it's
    /// held still.
    pub async fn mark_held(&self, local_id: i64) -> Result<()> {
        self.mark_failed(local_id, view::HELD_REASON.to_owned())
            .await
    }

    /// Queue a failed message again.
    pub async fn requeue(&self, local_id: i64, now_ms: i64) -> Result<()> {
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                let changed = tx.execute(
                    "UPDATE messages SET state = 'pending', fail_reason = NULL WHERE local_id = ?1 AND state = 'failed'",
                    [local_id],
                )?;
                if changed == 1 {
                    tx.execute(
                        "INSERT OR IGNORE INTO outbox (local_id, channel_id, thread_root, next_attempt_ms)
                         SELECT local_id, channel_id, thread_root, ?2 FROM messages WHERE local_id = ?1",
                        params![local_id, now_ms],
                    )?;
                    inbox::queued_again(&tx, local_id)?;
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    /// Forget a channel the user can no longer read, with its cached messages; what
    /// wasn't sent there is kept for [`Cache::take_unsent`].
    pub async fn remove_channel(&self, channel: ChannelId) -> Result<()> {
        let order = self.inner.order.clone();
        let left = self.inner.left.clone();
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                let seen = remembered::count(&tx)?;
                left.delete(&tx, &[channel])?;
                if remembered::count(&tx)? < seen {
                    order.went();
                }
                tx.commit()?;
                Ok(())
            })
            .await
    }

    /// Make every queued send due now (on reconnect), except rate-limited and held ones.
    pub async fn make_outbox_due(&self, now_ms: i64) -> Result<()> {
        self.inner
            .writer
            .run(move |conn| {
                conn.execute(
                    "UPDATE outbox SET next_attempt_ms = ?1
                     WHERE next_attempt_ms > ?1 AND coalesce(last_error, '') != 'rate_limited'
                       AND coalesce(held_until_ms, 0) <= ?1",
                    [now_ms],
                )?;
                Ok(())
            })
            .await
    }

    /// Close every connection. Later calls fail with `ClientError::Closed`.
    pub async fn close(&self) {
        self.inner.reads.close();
        self.inner.writer.close().await;
        // What couldn't be saved before gets another try.
        if let Some(app_settings) = &self.app_settings {
            app_settings.save();
        }
    }

    /// Delete every row of every table in [`DEVICE_TABLES`] of the closed cache at `path`,
    /// in one transaction: for when its file can't be deleted. One from an older YAPP may not have
    /// them all.
    pub fn empty(path: &Path) -> Result<()> {
        let mut conn = Connection::open(path)?;
        conn.pragma_update(None, "secure_delete", "ON")?;
        let tx = conn.transaction()?;
        let has_words = tx.table_exists(None, "messages_fts")?;
        if has_words {
            overwrite_words(&tx, false)?;
        }
        for table in DEVICE_TABLES {
            if tx.table_exists(None, *table)? {
                tx.execute(&format!("DELETE FROM {table}"), [])?;
            }
        }
        if has_words {
            tx.execute(
                "INSERT INTO messages_fts (messages_fts) VALUES ('optimize')",
                [],
            )?;
        }
        Ok(tx.commit()?)
    }

    // ---- reads --------------------------------------------------------------------

    /// Your workspaces and their channels; `username` is yours, for counting mentions, but
    /// none by someone `blocked`.
    pub fn workspaces(
        &self,
        me: UserId,
        username: &str,
        blocked: impl Fn(UserId) -> bool,
    ) -> Result<Vec<WorkspaceView>> {
        let me = blob(me.as_uuid());
        let over = self.inner.over.now();
        self.inner.reads.with(|conn| {
            let mut ws_stmt = conn.prepare_cached(
                "SELECT id, name, role, standing FROM workspaces ORDER BY position",
            )?;
            let mut out: Vec<WorkspaceView> = ws_stmt
                .query_map([], |r| {
                    Ok(WorkspaceView {
                        id: WorkspaceId::from_uuid(uuid_at(r, 0)?),
                        name: r.get(1)?,
                        standing: codec::standing(&r.get::<_, String>(2)?, r.get(3)?),
                        channels: Vec::new(),
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut ch_stmt = conn.prepare_cached(
                "SELECT id, workspace_id, name, kind, latest_seq, contiguous_seq, last_read_seq,
                 base_seq, medium, topic, muted, muted_until FROM channels
                 WHERE workspace_id IS NOT NULL ORDER BY position",
            )?;
            let now = OffsetDateTime::now_utc();
            let rows = ch_stmt.query_map([], |r| {
                Ok((
                    uuid_at(r, 0)?,
                    uuid_at(r, 1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                    mute_at(r, 10, now)?,
                ))
            })?;
            for row in rows {
                let (id, ws, name, kind, latest, contiguous, mark, base, medium, topic, mute) =
                    row?;
                let unread = read_state::unread_count(conn, &blob(id), &me, mark, base)?;
                let mentions = match unread {
                    0 => 0,
                    _ => {
                        read_state::unread_mentions(conn, &blob(id), &me, username, mark, &blocked)?
                    }
                };
                let id = ChannelId::from_uuid(id);
                let mute = over.mute_of(id, mute);
                let summary = ChannelSummary {
                    id,
                    workspace_id: WorkspaceId::from_uuid(ws),
                    name,
                    kind: ChannelKind::parse(&kind).unwrap_or(ChannelKind::Private),
                    medium: ChannelMedium::parse(&medium).unwrap_or_default(),
                    latest_seq: seq(latest)?,
                    contiguous_seq: seq(contiguous)?,
                    unread,
                    mentions,
                    topic,
                    muted: mute.on,
                    muted_until: mute.until,
                };
                if let Some(w) = out.iter_mut().find(|w| w.id == summary.workspace_id) {
                    w.channels.push(summary);
                }
            }
            Ok(out)
        })
    }

    /// The direct-message conversations by their newest message, the last one first; then
    /// those no message is held of.
    pub fn directs_lately(&self) -> Result<Vec<ChannelId>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT id FROM channels c WHERE kind = 'direct' ORDER BY
                 (SELECT created_at_ms FROM messages m WHERE m.channel_id = c.id
                  AND m.seq IS NOT NULL AND NOT m.deleted ORDER BY m.seq DESC LIMIT 1) DESC,
                 position",
            )?;
            let ids = stmt.query_map([], |r| uuid_at(r, 0))?;
            Ok(ids
                .map(|id| id.map(ChannelId::from_uuid))
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Direct-message conversations, newest first, each with its other members. What someone
    /// `blocked` wrote doesn't wait for you.
    pub fn directs(&self, me: UserId, blocked: impl Fn(UserId) -> bool) -> Result<Vec<DirectView>> {
        let over = self.inner.over.now();
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT id, latest_seq, last_read_seq, base_seq, muted, muted_until FROM channels
                 WHERE kind = 'direct' ORDER BY position",
            )?;
            let me_blob = blob(me.as_uuid());
            let now = OffsetDateTime::now_utc();
            let mut out: Vec<DirectView> = stmt
                .query_map([], |r| {
                    Ok((
                        uuid_at(r, 0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        mute_at(r, 4, now)?,
                    ))
                })?
                .map(|row| {
                    let (id, latest, mark, base, mute) = row?;
                    let channel = ChannelId::from_uuid(id);
                    let mute = over.mute_of(channel, mute);
                    let unread = read_state::unread_count(conn, &blob(id), &me_blob, mark, base)?;
                    let waiting = match unread {
                        0 => 0,
                        _ => read_state::waiting_count(
                            conn,
                            &blob(id),
                            &me_blob,
                            mark,
                            base,
                            &blocked,
                        )?,
                    };
                    Ok(DirectView {
                        id: channel,
                        others: Vec::new(),
                        latest_seq: seq(latest)?,
                        unread,
                        waiting,
                        muted: mute.on,
                        muted_until: mute.until,
                    })
                })
                .collect::<Result<_>>()?;
            let mut members = conn.prepare_cached(
                "SELECT d.channel_id, u.id, u.username, u.display_name, u.avatar_id, u.bot
                 FROM direct_members d
                 JOIN users u ON u.id = d.user_id ORDER BY d.position",
            )?;
            let rows = members.query_map([], |r| {
                Ok((
                    uuid_at(r, 0)?,
                    UserDto {
                        id: UserId::from_uuid(uuid_at(r, 1)?),
                        username: r.get(2)?,
                        display_name: r.get(3)?,
                        avatar: opt_uuid_at(r, 4)?.map(ProfileImageId::from_uuid),
                        bot: r.get(5)?,
                    },
                ))
            })?;
            for row in rows {
                let (channel, user) = row?;
                if user.id == me {
                    continue;
                }
                if let Some(d) = out.iter_mut().find(|d| d.id.as_uuid() == channel) {
                    d.others.push(user);
                }
            }
            Ok(out)
        })
    }

    /// The gateway resume map: the contiguous cursor of every known channel (0 when
    /// nothing is cached, so the server replays a short channel or resets a long one).
    pub fn resume_map(&self) -> Result<BTreeMap<ChannelId, Seq>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached("SELECT id, contiguous_seq FROM channels")?;
            let rows = stmt.query_map([], |r| Ok((uuid_at(r, 0)?, r.get::<_, i64>(1)?)))?;
            let mut out = BTreeMap::new();
            for row in rows {
                let (id, c) = row?;
                out.insert(ChannelId::from_uuid(id), seq(c)?);
            }
            Ok(out)
        })
    }

    /// The newest message known in each channel, held or announced by the directory.
    pub fn latest_seqs(&self) -> Result<BTreeMap<ChannelId, Seq>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached("SELECT id, latest_seq FROM channels")?;
            let rows = stmt.query_map([], |r| Ok((uuid_at(r, 0)?, r.get::<_, i64>(1)?)))?;
            let mut out = BTreeMap::new();
            for row in rows {
                let (id, latest) = row?;
                out.insert(ChannelId::from_uuid(id), seq(latest)?);
            }
            Ok(out)
        })
    }

    /// The revision each channel's edits and deletes are caught up to, for the gateway
    /// hello.
    pub fn revisions(&self) -> Result<BTreeMap<ChannelId, u64>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached("SELECT id, rev_cursor FROM channels")?;
            let rows = stmt.query_map([], |r| Ok((uuid_at(r, 0)?, r.get::<_, i64>(1)?)))?;
            let mut out = BTreeMap::new();
            for row in rows {
                let (id, rev) = row?;
                out.insert(ChannelId::from_uuid(id), rev.max(0) as u64);
            }
            Ok(out)
        })
    }

    /// Record that `channel`'s edits and deletes are caught up to `rev` (from
    /// `channel.revised` only; never from live updates, see ADR-0004).
    pub async fn set_revision(&self, channel: ChannelId, rev: u64) -> Result<()> {
        self.inner
            .writer
            .run(move |conn| {
                conn.execute(
                    "UPDATE channels SET rev_cursor = max(rev_cursor, ?2) WHERE id = ?1",
                    params![blob(channel.as_uuid()), rev as i64],
                )?;
                Ok(())
            })
            .await
    }

    /// Missing seq ranges above the channel's contiguous cursor (to backfill).
    pub fn holes(&self, channel: ChannelId) -> Result<Vec<RangeInclusive<Seq>>> {
        self.inner.reads.with(|conn| {
            let contiguous: Option<i64> = conn
                .query_row(
                    "SELECT contiguous_seq FROM channels WHERE id = ?1",
                    [blob(channel.as_uuid())],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(mut prev) = contiguous else {
                return Ok(Vec::new());
            };
            let mut stmt = conn.prepare_cached(
                "SELECT seq FROM messages WHERE channel_id = ?1 AND seq > ?2 ORDER BY seq",
            )?;
            let seqs = stmt.query_map(params![blob(channel.as_uuid()), prev], |r| {
                r.get::<_, i64>(0)
            })?;
            let mut holes = Vec::new();
            for s in seqs {
                let s = s?;
                if s > prev + 1 {
                    holes.push(seq(prev + 1)?..=seq(s - 1)?);
                }
                prev = s;
            }
            Ok(holes)
        })
    }

    /// The `before_seq` to request when the user scrolls to the top of the newest
    /// contiguous run of history, or `None` when history is complete back to seq 1.
    pub fn older_cursor(&self, channel: ChannelId) -> Result<Option<Seq>> {
        self.inner.reads.with(|conn| {
            let id = blob(channel.as_uuid());
            let start: Option<i64> = conn.query_row(
                "SELECT MAX(m.seq) FROM messages m WHERE m.channel_id = ?1 AND m.seq IS NOT NULL
                 AND NOT EXISTS (SELECT 1 FROM messages p WHERE p.channel_id = m.channel_id AND p.seq = m.seq - 1)",
                [&id],
                |r| r.get(0),
            )?;
            match start {
                Some(1) => Ok(None),
                Some(s) => Ok(Some(seq(s)?)),
                None => {
                    let latest: Option<i64> = conn
                        .query_row("SELECT latest_seq FROM channels WHERE id = ?1", [&id], |r| r.get(0))
                        .optional()?;
                    match latest {
                        Some(l) if l > 0 => Ok(Some(seq(l + 1)?)),
                        _ => Ok(None),
                    }
                }
            }
        })
    }

    /// The first queued message per timeline that is due at `now_ms` (FIFO per channel,
    /// and per thread: a stuck reply in a thread holds up only that thread; one also
    /// sent to the channel waits its turn in both).
    pub fn next_outbox(&self, now_ms: i64) -> Result<Vec<OutboxItem>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(concat!(
                "SELECT o.local_id, o.channel_id, m.client_message_id, m.body, o.attempts,
                 m.attachments, m.reply_to, o.thread_root, m.silent, m.also_in_channel,
                 m.post_title, m.thread_read_seq, m.agent_choice
                 FROM outbox o JOIN messages m ON m.local_id = o.local_id
                 WHERE ",
                outbox_head!(),
                " AND o.next_attempt_ms <= ?1 ORDER BY o.local_id"
            ))?;
            let rows = stmt.query_map([now_ms], |r| {
                Ok(OutboxItem {
                    local_id: r.get(0)?,
                    channel_id: ChannelId::from_uuid(uuid_at(r, 1)?),
                    client_message_id: ClientMessageId::from_uuid(uuid_at(r, 2)?),
                    body: r.get(3)?,
                    attachments: attachments_from(&r.get::<_, String>(5)?)
                        .into_iter()
                        .map(|a| a.id)
                        .collect(),
                    reply_to: opt_uuid_at(r, 6)?.map(MessageId::from_uuid),
                    thread_root: opt_uuid_at(r, 7)?.map(MessageId::from_uuid),
                    also_in_channel: r.get(9)?,
                    attempts: r.get(4)?,
                    silent: r.get(8)?,
                    title: r.get(10)?,
                    thread_read_seq: (r.get::<_, Option<i64>>(11)?)
                        .and_then(|seq| Seq::try_from(seq).ok()),
                    choice: (r.get::<_, Option<String>>(12)?).map(|kept| AgentChoice::read(&kept)),
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// When the earliest queued head (of a channel or thread) becomes due, if anything
    /// is queued.
    pub fn next_outbox_due(&self) -> Result<Option<i64>> {
        self.inner.reads.with(|conn| {
            Ok(conn.query_row(
                concat!(
                    "SELECT MIN(o.next_attempt_ms) FROM outbox o
                     JOIN messages m ON m.local_id = o.local_id WHERE ",
                    outbox_head!()
                ),
                [],
                |r| r.get(0),
            )?)
        })
    }

    /// The local id of the cached message with server id `message`.
    pub fn local_id_of(&self, message: MessageId) -> Result<Option<i64>> {
        self.inner.reads.with(|conn| {
            Ok(conn
                .query_row(
                    "SELECT local_id FROM messages WHERE id = ?1",
                    [blob(message.as_uuid())],
                    |r| r.get(0),
                )
                .optional()?)
        })
    }

    /// The cached message with server id `message`.
    pub fn message(&self, message: MessageId) -> Result<Option<MessageView>> {
        let over = self.inner.over.now();
        self.inner.reads.with(|conn| {
            let mut stmt =
                conn.prepare_cached(&format!("{} WHERE m.id = ?1", view::SELECT_ROWS))?;
            Ok(stmt
                .query_row([blob(message.as_uuid())], |r| view::map_row(r, &over))
                .optional()?)
        })
    }

    /// Which of `messages` were deleted, in one read.
    pub fn deleted_among(&self, messages: &[MessageId]) -> Result<HashSet<MessageId>> {
        if messages.is_empty() {
            return Ok(HashSet::new());
        }
        let places = vec!["?"; messages.len()].join(",");
        let sql = format!("SELECT id FROM messages WHERE deleted AND id IN ({places})");
        self.inner.reads.with(|conn| {
            let ids = messages.iter().map(|id| blob(id.as_uuid()));
            let mut stmt = conn.prepare_cached(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(ids), |r| uuid_at(r, 0))?;
            Ok(rows
                .map(|id| id.map(MessageId::from_uuid))
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The cached message at row `local_id`, sent or not.
    pub fn message_at(&self, local_id: i64) -> Result<Option<MessageView>> {
        let over = self.inner.over.now();
        self.inner.reads.with(|conn| {
            let mut stmt =
                conn.prepare_cached(&format!("{} WHERE m.local_id = ?1", view::SELECT_ROWS))?;
            Ok(stmt
                .query_row([local_id], |r| view::map_row(r, &over))
                .optional()?)
        })
    }

    /// A message by its author and idempotency key, e.g. to follow a send's delivery.
    pub fn message_by_client_id(
        &self,
        author: UserId,
        key: ClientMessageId,
    ) -> Result<Option<MessageView>> {
        let over = self.inner.over.now();
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(&format!(
                "{} WHERE m.author_id = ?1 AND m.client_message_id = ?2",
                view::SELECT_ROWS
            ))?;
            Ok(stmt
                .query_row(params![blob(author.as_uuid()), blob(key.as_uuid())], |r| {
                    view::map_row(r, &over)
                })
                .optional()?)
        })
    }

    /// Whether this device holds `channel`: it was listed when the lists were last read.
    pub fn has_channel(&self, channel: ChannelId) -> Result<bool> {
        self.inner.reads.with(|conn| channel_exists(conn, channel))
    }

    /// Whether any server-sequenced message of the channel is cached.
    pub fn has_sent_messages(&self, channel: ChannelId) -> Result<bool> {
        self.inner.reads.with(|conn| {
            Ok(conn
                .query_row(
                    "SELECT 1 FROM messages WHERE channel_id = ?1 AND seq IS NOT NULL LIMIT 1",
                    [blob(channel.as_uuid())],
                    |_| Ok(()),
                )
                .optional()?
                .is_some())
        })
    }

    /// Substring search over cached message bodies. Queries under 3 characters return
    /// nothing (trigram index). The query is matched literally, never as FTS syntax.
    pub fn search(&self, text: &str, limit: usize) -> Result<Vec<SearchHit>> {
        self.search_filtered(
            &MessageQuery {
                text,
                ..Default::default()
            },
            limit,
        )
    }

    /// Cached messages matching `query`: its text as a substring (by the text index from
    /// three characters, best matches first), narrowed by its filters. Shorter text
    /// matches only with a filter, newest first; no text and no filter finds nothing.
    pub fn search_filtered(
        &self,
        query: &MessageQuery<'_>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        // Calls' records are the server's summaries, not anyone's words. Replies only in
        // threads are found with their thread (ADR-0015); those also sent to the channel
        // are found once, there.
        const FILTERS: &str = "m.call IS NULL AND (?3 IS NULL OR m.author_id IN
                 (SELECT id FROM users WHERE lower(username) = ?3))
             AND (?4 IS NULL OR m.channel_id IN (SELECT id FROM channels WHERE name = ?4))
             AND (?5 IS NULL OR m.created_at_ms >= ?5)";
        const ROW: &str = "m.thread_root, m.seq, m.created_at_ms, u.id, u.username, \
             u.display_name, u.avatar_id, u.bot, m.event, m.id";
        let filtered = query.from.is_some() || query.channel.is_some() || query.since_ms.is_some();
        let indexed = query.text.chars().count() >= 3;
        if !indexed && !filtered {
            return Ok(Vec::new());
        }
        let (matching, sql) = if indexed {
            let phrase = format!("\"{}\"", query.text.replace('"', "\"\""));
            let sql = format!(
                "SELECT m.channel_id, m.local_id, snippet(messages_fts, 0, '[', ']', '…', 12),
                     {ROW}
                 FROM messages_fts JOIN messages m ON m.local_id = messages_fts.rowid
                 JOIN users u ON u.id = m.author_id
                 WHERE messages_fts MATCH ?1 AND {FILTERS} ORDER BY rank LIMIT ?2"
            );
            (phrase, sql)
        } else {
            let sql = format!(
                "SELECT m.channel_id, m.local_id, m.body, {ROW}
                 FROM messages m JOIN users u ON u.id = m.author_id
                 WHERE m.deleted = 0 AND instr(lower(m.body), lower(?1)) > 0 AND {FILTERS}
                 ORDER BY m.created_at_ms DESC, m.id DESC, m.local_id DESC LIMIT ?2"
            );
            (query.text.to_owned(), sql)
        };
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(&sql)?;
            let args = params![
                matching,
                limit as i64,
                query.from,
                query.channel,
                query.since_ms
            ];
            let rows = stmt.query_map(args, |r| {
                let text: String = r.get(2)?;
                let in_channel = r.get::<_, Option<i64>>(4)?.is_some();
                let in_thread = opt_uuid_at(r, 3)?
                    .filter(|_| !in_channel)
                    .map(MessageId::from_uuid);
                Ok(SearchHit {
                    channel_id: ChannelId::from_uuid(uuid_at(r, 0)?),
                    local_id: r.get(1)?,
                    author: UserDto {
                        id: UserId::from_uuid(uuid_at(r, 6)?),
                        username: r.get(7)?,
                        display_name: r.get(8)?,
                        avatar: opt_uuid_at(r, 9)?.map(ProfileImageId::from_uuid),
                        bot: r.get(10)?,
                    },
                    created_at_ms: r.get(5)?,
                    snippet: if indexed { text } else { plain_snippet(&text) },
                    in_thread,
                    event: channel_events::event_from(r.get(11)?),
                    id: opt_uuid_at(r, 12)?.map(MessageId::from_uuid),
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The channels and conversations `me` wrote in last, newest first, at most `limit`:
    /// each by their newest message there. One without a seq (still waiting to go, or in
    /// a thread) is looked for apart: two lookups in `messages_author` a channel.
    pub fn last_written_in(&self, me: UserId, limit: usize) -> Result<Vec<ChannelId>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT id, max(
                     coalesce((SELECT created_at_ms FROM messages
                         WHERE channel_id = c.id AND author_id = ?1 AND seq IS NOT NULL
                         AND NOT deleted ORDER BY seq DESC LIMIT 1), 0),
                     coalesce((SELECT max(created_at_ms) FROM messages
                         WHERE channel_id = c.id AND author_id = ?1 AND seq IS NULL
                         AND NOT deleted), 0)) AS wrote
                 FROM channels c WHERE wrote > 0 ORDER BY wrote DESC, id LIMIT ?2",
            )?;
            let limit = i64::try_from(limit).unwrap_or(i64::MAX);
            let found = stmt.query_map((blob(me.as_uuid()), limit), |r| uuid_at(r, 0))?;
            found
                .map(|id| Ok(ChannelId::from_uuid(id?)))
                .collect::<Result<_>>()
        })
    }

    /// Messages from others that mention `username`, in channels and in threads (a
    /// thread reply's row says which: ADR-0015), newest first (in the same
    /// millisecond, by the server's id, which follows the order it took them in), at most
    /// `limit`,
    /// leaving out authors `skip` names: the text index finds `@username` anywhere, then
    /// [`MessageView::mentions`] keeps only whole names (and no forwarded copies).
    pub fn mentions(
        &self,
        me: UserId,
        username: &str,
        limit: usize,
        skip: impl Fn(UserId) -> bool,
    ) -> Result<Vec<Mention>> {
        self.mentions_in(me, username, limit, MentionScope::Anywhere, skip)
    }

    /// [`Self::mentions`], only those in `scope`.
    pub fn mentions_in(
        &self,
        me: UserId,
        username: &str,
        limit: usize,
        scope: MentionScope,
        skip: impl Fn(UserId) -> bool,
    ) -> Result<Vec<Mention>> {
        let (place, place_id) = match scope {
            MentionScope::Anywhere => ("?5 IS NULL", None),
            MentionScope::Channel(channel) => (
                "m.channel_id = ?5 AND m.seq IS NOT NULL",
                Some(blob(channel.as_uuid())),
            ),
            MentionScope::Thread(root) => (
                "m.thread_root = ?5 AND m.seq IS NULL",
                Some(blob(root.as_uuid())),
            ),
        };
        let needle = format!("@{}", username.to_lowercase());
        // The trigram index needs three characters; shorter names scan instead.
        let filter = if needle.chars().count() >= 3 {
            "m.local_id IN (SELECT rowid FROM messages_fts WHERE messages_fts MATCH ?1)"
        } else {
            "instr(lower(m.body), ?1) > 0"
        };
        let pattern = if needle.chars().count() >= 3 {
            format!("\"{}\"", needle.replace('"', "\"\""))
        } else {
            needle
        };
        // Some hits are other names that start the same ("@bobby") or from people
        // skipped: read in pages until there are enough.
        let page = limit.saturating_mul(4).saturating_add(20);
        let over = self.inner.over.now();
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(&format!(
                "{} WHERE {filter} AND {place} AND m.author_id <> ?2 AND NOT m.deleted \
                 ORDER BY m.created_at_ms DESC, m.id DESC, m.local_id DESC LIMIT ?3 OFFSET ?4",
                view::SELECT_ROWS
            ))?;
            let mut found = Vec::new();
            let mut offset = 0usize;
            while found.len() < limit {
                let rows = stmt.query_map(
                    params![
                        pattern,
                        blob(me.as_uuid()),
                        page as i64,
                        offset as i64,
                        place_id
                    ],
                    |r| {
                        Ok(Mention {
                            channel_id: ChannelId::from_uuid(uuid_at(r, 24)?),
                            message: view::map_row(r, &over)?,
                        })
                    },
                )?;
                let mut read = 0usize;
                for row in rows {
                    read += 1;
                    let mention = row?;
                    if !skip(mention.message.author.id) && mention.message.mentions(username) {
                        found.push(mention);
                        if found.len() == limit {
                            break;
                        }
                    }
                }
                if read < page {
                    break; // no more candidates
                }
                offset += page;
            }
            Ok(found)
        })
    }

    /// Open an index over one channel's rows for virtualized rendering.
    pub fn open_channel(&self, channel: ChannelId) -> Result<TimelineView> {
        self.open_timeline(Timeline::Channel(channel))
    }

    /// Open an index over a channel's or a thread's rows for virtualized rendering.
    pub fn open_timeline(&self, timeline: Timeline) -> Result<TimelineView> {
        TimelineView::open(self.inner.clone(), timeline)
    }

    /// The root of the thread with the most replies in `channel`, if it has threads (the
    /// thread benchmarks open it).
    pub fn busiest_thread(&self, channel: ChannelId) -> Result<Option<MessageId>> {
        self.inner.reads.with(|conn| {
            let root = conn
                .query_row(
                    "SELECT root_id FROM threads WHERE channel_id = ?1
                     ORDER BY reply_count DESC, root_id LIMIT 1",
                    [blob(channel.as_uuid())],
                    |r| uuid_at(r, 0),
                )
                .optional()?;
            Ok(root.map(MessageId::from_uuid))
        })
    }

    /// Store a thread's summary if it's newer than the one held; dropped for a channel
    /// this cache doesn't hold. Returns whether anything changed.
    pub async fn apply_thread(&self, thread: ThreadDto) -> Result<bool> {
        self.inner
            .writer
            .run(move |conn| apply_thread_in(conn, &thread))
            .await
    }
}

impl Inner {
    pub(crate) fn reads(&self) -> &read::ReadPool {
        &self.reads
    }
}

fn delete_missing(tx: &Transaction<'_>, table: &str, keep: &BTreeSet<Vec<u8>>) -> Result<()> {
    let ids: Vec<Vec<u8>> = {
        let mut stmt = tx.prepare(&format!("SELECT id FROM {table}"))?;
        stmt.query_map([], |r| r.get::<_, Vec<u8>>(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    for id in ids.into_iter().filter(|id| !keep.contains(id)) {
        writer::wipe();
        tx.execute(&format!("DELETE FROM {table} WHERE id = ?1"), [id])?;
    }
    Ok(())
}

fn upsert_workspaces_in_tx(
    tx: &Transaction<'_>,
    workspaces: &[WorkspaceDto],
    directs: &[DirectDto],
    left: &unsent::Left,
) -> Result<Vec<(ChannelId, Seq)>> {
    let mut ahead = Vec::new();
    let mut keep_ws = BTreeSet::new();
    let mut keep_ch = BTreeSet::new();
    for (wpos, ws) in workspaces.iter().enumerate() {
        keep_ws.insert(blob(ws.id.as_uuid()));
        tx.execute(
            "INSERT INTO workspaces (id, name, role, position, standing)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, role = excluded.role,
             position = excluded.position, standing = excluded.standing",
            params![
                blob(ws.id.as_uuid()),
                ws.name,
                ws.role.as_str(),
                wpos as i64,
                codec::standing_text(ws.standing.as_ref())?
            ],
        )?;
        for (cpos, ch) in ws.channels.iter().enumerate() {
            keep_ch.insert(blob(ch.id.as_uuid()));
            tx.execute(
                "INSERT INTO channels (id, workspace_id, name, kind, position, latest_seq,
                 last_read_seq, medium, topic, muted, muted_until)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT (id) DO UPDATE SET workspace_id = excluded.workspace_id,
                 name = excluded.name, kind = excluded.kind, position = excluded.position,
                 medium = excluded.medium, topic = excluded.topic, muted = excluded.muted,
                 muted_until = excluded.muted_until,
                 latest_seq = max(latest_seq, excluded.latest_seq),
                 last_read_seq = max(last_read_seq, excluded.last_read_seq)",
                params![
                    blob(ch.id.as_uuid()),
                    blob(ws.id.as_uuid()),
                    ch.name,
                    ch.kind.as_str(),
                    cpos as i64,
                    ch.latest_seq.get(),
                    ch.last_read_seq.get(),
                    ch.medium.as_str(),
                    ch.topic,
                    ch.muted,
                    ch.muted_until.map(OffsetDateTime::unix_timestamp)
                ],
            )?;
            note_read_ahead(tx, ch.id, ch.last_read_seq, &mut ahead)?;
        }
        sections::take(tx, ws, crate::engine::now_ms())?;
    }
    for (dpos, d) in directs.iter().enumerate() {
        keep_ch.insert(blob(d.id.as_uuid()));
        tx.execute(
            "INSERT INTO channels (id, workspace_id, name, kind, position, latest_seq,
             last_read_seq, muted, muted_until)
             VALUES (?1, NULL, '', 'direct', ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (id) DO UPDATE SET position = excluded.position, muted = excluded.muted,
             muted_until = excluded.muted_until,
             latest_seq = max(latest_seq, excluded.latest_seq),
             last_read_seq = max(last_read_seq, excluded.last_read_seq)",
            params![
                blob(d.id.as_uuid()),
                dpos as i64,
                d.latest_seq.get(),
                d.last_read_seq.get(),
                d.muted,
                d.muted_until.map(OffsetDateTime::unix_timestamp)
            ],
        )?;
        note_read_ahead(tx, d.id, d.last_read_seq, &mut ahead)?;
        tx.execute(
            "DELETE FROM direct_members WHERE channel_id = ?1",
            [blob(d.id.as_uuid())],
        )?;
        for (mpos, m) in d.members.iter().enumerate() {
            upsert_user(tx, m)?;
            tx.execute(
                "INSERT INTO direct_members (channel_id, user_id, position) VALUES (?1, ?2, ?3)",
                params![blob(d.id.as_uuid()), blob(m.id.as_uuid()), mpos as i64],
            )?;
        }
    }
    left.delete(tx, &unsent::missing(tx, &keep_ch)?)?;
    delete_missing(tx, "workspaces", &keep_ws)?;
    Ok(ahead)
}

/// Add `channel` to `ahead` if it is read further here than the server's `server_mark`.
fn note_read_ahead(
    tx: &Transaction<'_>,
    channel: ChannelId,
    server_mark: Seq,
    ahead: &mut Vec<(ChannelId, Seq)>,
) -> Result<()> {
    let here: i64 = tx.query_row(
        "SELECT last_read_seq FROM channels WHERE id = ?1",
        [blob(channel.as_uuid())],
        |r| r.get(0),
    )?;
    if here > server_mark.get() {
        ahead.push((channel, seq(here)?));
    }
    Ok(())
}

fn channel_exists(tx: &Connection, channel: ChannelId) -> Result<bool> {
    Ok(tx
        .query_row(
            "SELECT 1 FROM channels WHERE id = ?1",
            [blob(channel.as_uuid())],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Store `u` unless the cache already knows them.
fn insert_user_if_new(conn: &Connection, u: &UserDto) -> Result<()> {
    conn.execute(
        "INSERT INTO users (id, username, display_name, avatar_id, bot)
         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (id) DO NOTHING",
        params![
            blob(u.id.as_uuid()),
            u.username,
            u.display_name,
            u.avatar.map(|a| blob(a.as_uuid())),
            u.bot
        ],
    )?;
    Ok(())
}

fn upsert_user(conn: &Connection, u: &UserDto) -> Result<()> {
    // A new username means their account was deleted: what was remembered of them goes too.
    let deleted = conn
        .prepare_cached("SELECT 1 FROM users WHERE id = ?1 AND username <> ?2")?
        .exists(params![blob(u.id.as_uuid()), u.username])?;
    conn.execute(
        "INSERT INTO users (id, username, display_name, avatar_id, bot)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (id) DO UPDATE SET username = excluded.username,
             display_name = excluded.display_name, avatar_id = excluded.avatar_id,
             bot = excluded.bot",
        params![
            blob(u.id.as_uuid()),
            u.username,
            u.display_name,
            u.avatar.map(|a| blob(a.as_uuid())),
            u.bot
        ],
    )?;
    if deleted {
        writer::wipe();
    }
    Ok(())
}

/// Store `thread` unless the held summary is as new; `false` if nothing changed.
fn apply_thread_in(conn: &Connection, thread: &ThreadDto) -> Result<bool> {
    if !channel_exists(conn, thread.channel_id)? {
        return Ok(false);
    }
    let repliers =
        serde_json::to_string(&thread.repliers).map_err(|e| ClientError::Corrupt(e.to_string()))?;
    let changed = conn.execute(
        "INSERT INTO threads (root_id, channel_id, last_seq, reply_count, last_reply_at_ms, repliers, rev)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (root_id) DO UPDATE SET last_seq = excluded.last_seq,
           reply_count = excluded.reply_count, last_reply_at_ms = excluded.last_reply_at_ms,
           repliers = excluded.repliers, rev = excluded.rev
         WHERE excluded.rev > threads.rev",
        params![
            blob(thread.root_id.as_uuid()),
            blob(thread.channel_id.as_uuid()),
            thread.last_seq.get(),
            thread.reply_count,
            unix_ms(thread.last_reply_at),
            repliers,
            thread.rev as i64
        ],
    )?;
    if changed == 1 {
        // Replies may have arrived before their summary.
        advance_thread(conn, &blob(thread.root_id.as_uuid()))?;
    }
    Ok(changed == 1)
}

fn apply_in_tx(tx: &Transaction<'_>, messages: &[MessageDto]) -> Result<AppliedDelta> {
    let mut delta = AppliedDelta::default();
    let mut touched: BTreeMap<ChannelId, i64> = BTreeMap::new();
    let mut revised: BTreeSet<ChannelId> = BTreeSet::new();
    let mut threads: BTreeSet<(ChannelId, MessageId)> = BTreeSet::new();
    for m in messages {
        if !channel_exists(tx, m.channel_id)? {
            continue;
        }
        upsert_user(tx, &m.author)?;
        inbox::message_changed(tx, m)?;
        if let Some(thread) = &m.thread
            && apply_thread_in(tx, thread)?
        {
            revised.insert(m.channel_id);
        }
        if forums::store_post(tx, m)? {
            revised.insert(m.channel_id);
        }
        // Where a change shows: its thread, and its channel if it's in the channel.
        let mut changed_in = |revised: &mut BTreeSet<ChannelId>| {
            if let Some(root) = m.thread_root {
                threads.insert((m.channel_id, root));
            }
            if m.seq.is_some() {
                revised.insert(m.channel_id);
            }
        };
        // A deleted message has none, whether or not its copy says so.
        let cards = match m.deleted {
            true => Some(&[][..]),
            false => m.link_cards.as_deref(),
        };
        let id = blob(m.id.as_uuid());
        let already: bool = tx
            .query_row("SELECT 1 FROM messages WHERE id = ?1", [&id], |_| Ok(()))
            .optional()?
            .is_some();
        if already {
            // Held already: take its state only if newer (updates may arrive out of order).
            let changed = tx.execute(
                "UPDATE messages SET body = ?2, edited_at_ms = ?3, deleted = ?4, rev = ?5,
                 attachments = ?6, gif = ?7, components = ?8 WHERE id = ?1 AND rev < ?5",
                params![
                    id,
                    m.body,
                    m.edited_at.map(unix_ms),
                    m.deleted,
                    m.rev as i64,
                    attachments_json(&m.attachments),
                    gif_json(m.gif.as_ref()),
                    components_json(&m.components)
                ],
            )?;
            if changed == 1 && m.deleted {
                writer::wipe();
            }
            // Reactions have their own version: a copy that says what they are is the
            // truth as of its revision, whatever the text's version.
            let reacted = match reactions_json(m.reactions.as_ref()) {
                Some(json) => tx.execute(
                    "UPDATE messages SET reactions = ?2, reactions_rev = ?3
                     WHERE id = ?1 AND reactions_rev < ?3",
                    params![id, json, m.rev as i64],
                )?,
                None => 0,
            };
            let polled = polls::take(tx, &id, m.poll.as_ref(), m.rev)?;
            let eventful = channel_events::take(tx, &id, m.event.as_deref(), m.rev)?;
            let played = play_cards::take(tx, &id, m.play.as_deref(), m.rev)?;
            let carded = link_cards::take(tx, &id, cards, m.rev)?;
            if changed == 1 || reacted == 1 || polled || eventful || played || carded {
                changed_in(&mut revised);
            }
            continue;
        }
        let pending: Option<i64> = tx
            .query_row(
                "SELECT local_id FROM messages WHERE client_message_id = ?1 AND author_id = ?2
                 AND channel_id = ?3 AND state <> 'sent'",
                params![
                    blob(m.client_message_id.as_uuid()),
                    blob(m.author.id.as_uuid()),
                    blob(m.channel_id.as_uuid())
                ],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(local_id) = pending {
            // One that was held or failed isn't in the outbox: the server sent it later,
            // and says itself what that finished.
            if tx.execute("DELETE FROM outbox WHERE local_id = ?1", [local_id])? == 1 {
                inbox::answered(tx, local_id)?;
            }
            tx.execute(
                "UPDATE messages SET id = ?2, seq = ?3, created_at_ms = ?4, state = 'sent', fail_reason = NULL,
                 body = ?5, edited_at_ms = ?6, deleted = ?7, rev = ?8, attachments = ?9,
                 reactions = coalesce(?10, reactions), reactions_rev = ?8,
                 reply_to = ?11, reply_to_seq = ?12, gif = ?13, call = ?14,
                 thread_root = ?15, thread_seq = ?16, components = ?17, silent = ?18,
                 forwarded = ?19, post_title = NULL
                 WHERE local_id = ?1",
                params![
                    local_id,
                    id,
                    m.seq.map(Seq::get),
                    unix_ms(m.created_at),
                    m.body,
                    m.edited_at.map(unix_ms),
                    m.deleted,
                    m.rev as i64,
                    attachments_json(&m.attachments),
                    reactions_json(m.reactions.as_ref()),
                    m.reply_to.map(|r| blob(r.id.as_uuid())),
                    m.reply_to.and_then(|r| r.seq).map(Seq::get),
                    gif_json(m.gif.as_ref()),
                    call_json(m.call.as_ref()),
                    m.thread_root.map(|r| blob(r.as_uuid())),
                    m.thread_seq.map(Seq::get),
                    components_json(&m.components),
                    m.silent,
                    forwarded_json(m.forwarded.as_ref())
                ],
            )?;
            polls::take(tx, &id, m.poll.as_ref(), m.rev)?;
            channel_events::take(tx, &id, m.event.as_deref(), m.rev)?;
            play_cards::take(tx, &id, m.play.as_deref(), m.rev)?;
            link_cards::take(tx, &id, cards, m.rev)?;
        } else {
            let n = tx.execute(
                "INSERT OR IGNORE INTO messages
                 (id, channel_id, seq, author_id, client_message_id, body, created_at_ms, state,
                  edited_at_ms, deleted, rev, attachments, reactions, reactions_rev,
                  reply_to, reply_to_seq, gif, call, thread_root, thread_seq, components, silent,
                  forwarded)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'sent', ?8, ?9, ?10, ?11,
                  coalesce(?12, '[]'), ?10, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
                params![
                    id,
                    blob(m.channel_id.as_uuid()),
                    m.seq.map(Seq::get),
                    blob(m.author.id.as_uuid()),
                    blob(m.client_message_id.as_uuid()),
                    m.body,
                    unix_ms(m.created_at),
                    m.edited_at.map(unix_ms),
                    m.deleted,
                    m.rev as i64,
                    attachments_json(&m.attachments),
                    reactions_json(m.reactions.as_ref()),
                    m.reply_to.map(|r| blob(r.id.as_uuid())),
                    m.reply_to.and_then(|r| r.seq).map(Seq::get),
                    gif_json(m.gif.as_ref()),
                    call_json(m.call.as_ref()),
                    m.thread_root.map(|r| blob(r.as_uuid())),
                    m.thread_seq.map(Seq::get),
                    components_json(&m.components),
                    m.silent,
                    forwarded_json(m.forwarded.as_ref())
                ],
            )?;
            if n == 0 {
                // Only a server that reuses a seq, a thread seq or a per-author key can
                // cause this.
                tracing::warn!(channel = %m.channel_id, seq = ?m.seq, thread_seq = ?m.thread_seq,
                    "conflicting message ignored");
                continue;
            }
            polls::take(tx, &id, m.poll.as_ref(), m.rev)?;
            channel_events::take(tx, &id, m.event.as_deref(), m.rev)?;
            play_cards::take(tx, &id, m.play.as_deref(), m.rev)?;
            link_cards::take(tx, &id, cards, m.rev)?;
            delta.inserted += 1;
        }
        changed_in(&mut revised);
        if let Some(seq) = m.seq {
            let e = touched.entry(m.channel_id).or_insert(0);
            *e = (*e).max(seq.get());
        }
    }
    for (channel, max_seq) in &touched {
        advance_contiguous(tx, *channel, *max_seq)?;
    }
    for (_, root) in &threads {
        advance_thread(tx, &blob(root.as_uuid()))?;
    }
    revised.extend(touched.into_keys());
    delta.channels = revised.into_iter().collect();
    delta.threads = threads.into_iter().collect();
    Ok(delta)
}

/// Walk a thread's cursor forward over the replies held. A thread whose summary isn't
/// held has no cursor; its replies are counted when the summary comes.
fn advance_thread(conn: &Connection, root: &[u8]) -> Result<()> {
    let held: Option<i64> = conn
        .query_row(
            "SELECT contiguous_seq FROM threads WHERE root_id = ?1",
            [root],
            |r| r.get(0),
        )
        .optional()?;
    let Some(held) = held else {
        return Ok(());
    };
    let c = walk_held(
        conn,
        "SELECT thread_seq FROM messages WHERE thread_root = ?1 AND thread_seq > ?2
         ORDER BY thread_seq LIMIT 1000",
        root,
        held,
    )?;
    if c > held {
        conn.execute(
            "UPDATE threads SET contiguous_seq = ?2 WHERE root_id = ?1",
            params![root, c],
        )?;
    }
    Ok(())
}

/// The highest `n` from `from` with every key in `(from, n]` held, where `keys_after`
/// lists the keys of `?1` (a channel or a thread root) above `?2`, ascending, at most
/// 1000 at a time.
fn walk_held(conn: &Connection, keys_after: &str, scope: &[u8], from: i64) -> Result<i64> {
    let mut stmt = conn.prepare_cached(keys_after)?;
    let mut c = from;
    loop {
        let batch: Vec<i64> = stmt
            .query_map(params![scope, c], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for s in &batch {
            if *s == c + 1 {
                c = *s;
            } else {
                return Ok(c);
            }
        }
        if batch.len() < 1000 {
            return Ok(c);
        }
    }
}

/// Walk the contiguous cursor forward over newly present seqs; raise latest_seq.
fn advance_contiguous(tx: &Transaction<'_>, channel: ChannelId, max_seq: i64) -> Result<()> {
    let id = blob(channel.as_uuid());
    let (base, mut c): (i64, i64) = tx.query_row(
        "SELECT base_seq, contiguous_seq FROM channels WHERE id = ?1",
        [&id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    c = walk_held(
        tx,
        "SELECT seq FROM messages WHERE channel_id = ?1 AND seq > ?2 ORDER BY seq LIMIT 1000",
        &id,
        c.max(base),
    )?;
    tx.execute(
        "UPDATE channels SET contiguous_seq = ?2, latest_seq = max(latest_seq, ?3) WHERE id = ?1",
        params![&id, c, max_seq],
    )?;
    Ok(())
}

#[cfg(test)]
mod forget_tests {
    use super::{Cache, DEVICE_TABLES};

    fn tables(path: &std::path::Path) -> Vec<String> {
        let conn = rusqlite::Connection::open(path).unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' \
                 AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'messages_fts%' ORDER BY name",
            )
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[tokio::test]
    async fn every_table_in_the_schema_is_one_logout_empties() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.sqlite3");
        let cache = Cache::open(&path).unwrap();
        let mut listed: Vec<String> = DEVICE_TABLES.iter().map(|t| t.to_string()).collect();
        listed.sort();
        assert_eq!(
            tables(&path),
            listed,
            "a cache table is missing from DEVICE_TABLES"
        );
        cache.close().await;
    }

    #[tokio::test]
    async fn deleting_everything_leaves_no_device_rows_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.sqlite3");
        let cache = Cache::open(&path).unwrap();
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                "INSERT INTO prefs (key, value) VALUES ('recent_emoji', '[\"wave\"]');
                 INSERT INTO reminder_notices (message_id, remind_at_ms) VALUES (x'01', 5);",
            )
            .unwrap();
        }
        cache.close().await;
        Cache::empty(&path).unwrap();
        let conn = rusqlite::Connection::open(&path).unwrap();
        for table in DEVICE_TABLES {
            let n: i64 = conn
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 0, "{table} kept rows");
        }
    }

    /// One from an older YAPP doesn't have them all: what's there goes all the same.
    #[tokio::test]
    async fn a_cache_without_some_of_the_tables_is_emptied_too() {
        let dir = tempfile::tempdir().unwrap();
        let newer = dir.path().join("newer.sqlite3");
        Cache::open(&newer).unwrap().close().await;
        let older = dir.path().join("older.sqlite3");
        for (path, is_so) in [
            (newer, "DROP TABLE doc_pages;"),
            (older, "CREATE TABLE prefs (key TEXT, value TEXT);"),
        ] {
            let conn = rusqlite::Connection::open(&path).unwrap();
            let has = "INSERT INTO prefs (key, value) VALUES ('recent_emoji', '[]');";
            conn.execute_batch(&format!("{is_so} {has}")).unwrap();
            Cache::empty(&path).unwrap();
            let left = "SELECT count(*) FROM prefs";
            let left: i64 = conn.query_row(left, [], |r| r.get(0)).unwrap();
            assert_eq!(left, 0, "{is_so}");
        }
    }
}

#[cfg(test)]
mod opening_tests {
    use super::*;

    /// Closing, the last to have a cache open keeps everyone out until the disk has it all.
    #[tokio::test]
    async fn a_cache_whose_last_user_takes_long_to_close_still_opens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.sqlite3");
        Cache::open(&path).unwrap().close().await;
        let (held, holds) = std::sync::mpsc::channel();
        let last = std::thread::spawn({
            let path = path.clone();
            move || {
                let conn = Connection::open(&path).unwrap();
                // The lock closing takes, for longer than a write waits.
                conn.execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")
                    .unwrap();
                held.send(()).unwrap();
                std::thread::sleep(PATIENCE + Duration::from_secs(1));
            }
        });
        holds.recv().unwrap();
        let opened = Cache::open(&path);
        last.join().unwrap();
        opened.expect("it waited").close().await;
    }
}
