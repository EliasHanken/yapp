//! What's held of every source, kept up as events come. A change is looked at only where
//! it happened (one conversation, the items written since), then the rows are merged
//! again from memory.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use yapp_domain::{ChannelId, MessageId, UserId};
use yapp_protocol::inbox::InboxItemDto;
use yapp_protocol::reminders::ReminderDto;

use super::merge::{Conversation, DocRow, READING_FINISHES, Sources, merge, next_going};
use super::rows::{InboxPlace, InboxPlaceKind};
use crate::cache::{ChannelPlace, DirectView};
use crate::channel_events::ends_at;
use crate::client::ClientEvent;
use crate::engine::Shared;
use crate::error::Result;

/// What to look at again.
#[derive(Debug, Default)]
pub(crate) struct Look {
    /// Channels, conversations and how far each is read.
    directory: bool,
    items: bool,
    threads: bool,
    reminders: bool,
    events: bool,
    requests: bool,
    reports: bool,
    blocks: bool,
    doc_mentions: bool,
    /// What's unread in each conversation.
    conversations: bool,
    /// Messages or read marks changed in these.
    channels: HashSet<ChannelId>,
    /// These have a new name or picture.
    people: HashSet<UserId>,
    /// Time alone changed something: a mute ended, or an event.
    time: bool,
}

impl Look {
    pub(super) fn everything() -> Look {
        Look {
            directory: true,
            items: true,
            threads: true,
            reminders: true,
            events: true,
            requests: true,
            reports: true,
            blocks: true,
            doc_mentions: true,
            ..Look::default()
        }
    }

    pub(super) fn items() -> Look {
        Look {
            items: true,
            ..Look::default()
        }
    }

    pub(super) fn reports() -> Look {
        Look {
            reports: true,
            ..Look::default()
        }
    }

    pub(super) fn reminders() -> Look {
        Look {
            reminders: true,
            ..Look::default()
        }
    }

    pub(super) fn doc_mentions() -> Look {
        Look {
            doc_mentions: true,
            ..Look::default()
        }
    }

    pub(super) fn events() -> Look {
        Look {
            events: true,
            ..Look::default()
        }
    }

    /// `channel`'s messages or read mark; its threads' too if `threads`.
    pub(super) fn channel(channel: ChannelId, threads: bool) -> Look {
        Look {
            channels: HashSet::from([channel]),
            threads,
            ..Look::default()
        }
    }

    /// `event` happened. Everything that changes a source says so with one.
    pub(super) fn note(&mut self, event: &ClientEvent) {
        match event {
            // A muted conversation isn't listed.
            ClientEvent::ChannelsChanged | ClientEvent::MutesChanged => self.directory = true,
            ClientEvent::MessagesChanged { channel_id }
            | ClientEvent::ReadChanged { channel_id, .. } => {
                self.channels.insert(*channel_id);
            }
            ClientEvent::ThreadChanged { channel_id, .. } => {
                self.channels.insert(*channel_id);
                self.threads = true;
            }
            ClientEvent::ThreadFollowsChanged => {
                self.threads = true;
                // A reply that's in the conversation too may have been read in its thread.
                self.conversations = true;
            }
            ClientEvent::UserChanged { user_id } => {
                self.directory = true;
                self.people.insert(*user_id);
            }
            ClientEvent::RemindersChanged { .. } => self.reminders = true,
            ClientEvent::EventsChanged { .. } => self.events = true,
            ClientEvent::DmRequestsChanged | ClientEvent::FriendsChanged => self.requests = true,
            ClientEvent::ReportsChanged { .. } => self.reports = true,
            ClientEvent::BlocksChanged => self.blocks = true,
            _ => {}
        }
    }

    fn is_nothing(&self) -> bool {
        let Look {
            directory,
            items,
            threads,
            reminders,
            events,
            requests,
            reports,
            blocks,
            doc_mentions,
            conversations,
            channels,
            people,
            time,
        } = self;
        ![
            directory,
            items,
            threads,
            reminders,
            events,
            requests,
            reports,
            blocks,
            doc_mentions,
            conversations,
            time,
        ]
        .into_iter()
        .any(|&look| look)
            && channels.is_empty()
            && people.is_empty()
    }
}

/// An item held here, finished ones kept to put back included.
struct Item {
    dto: Arc<InboxItemDto>,
    stamp: i64,
}

#[derive(Default)]
pub(super) struct Board {
    sources: Sources,
    items: HashMap<MessageId, Item>,
    /// Items read from the cache, for tests to count.
    #[cfg(test)]
    pub(super) items_read: usize,
}

impl Board {
    fn look(&mut self, sh: &Shared, mut look: Look) -> Result<()> {
        self.sources.me = Some(sh.user.id);
        if look.directory {
            self.look_at_directory(sh)?;
            // Losing a channel takes its messages, and what you follow there, along.
            look.threads = true;
        }
        if look.conversations {
            let all = self.sources.conversations.values_mut();
            // A thread doesn't change how much is unread, only whether it counts.
            for conversation in all.filter(|c| c.news.unread > 0) {
                conversation.look(sh)?;
            }
        }
        for channel in &look.channels {
            if let Some(conversation) = self.sources.conversations.get_mut(channel) {
                conversation.look(sh)?;
            }
            self.sources.channels_read.remove(channel);
            // An edit, or an answer of yours, changes an item there.
            let mut items = self.items.values();
            look.items |= items.any(|i| i.dto.message.channel_id == *channel);
        }
        if look.items && self.look_at_items(sh)? {
            look.threads = true;
        }
        for user in &look.people {
            self.rename(sh, *user)?;
        }
        if look.threads {
            self.look_at_threads(sh)?;
        } else {
            self.look_at_roots(sh, &look.channels)?;
        }
        self.look_at_marks(sh)?;
        if look.reminders {
            self.sources.reminders = sh.reminders.list().into_iter().map(Arc::new).collect();
        }
        if look.events || look.directory {
            self.sources.events = sh.channel_events.reminded();
            self.sources.coming = sh.channel_events.going();
        }
        if look.requests {
            self.sources.message_requests = sh.dm_requests.list();
            self.sources.friend_requests = sh.friends.incoming();
        }
        if look.reports || look.directory {
            self.look_at_reports(sh)?;
        }
        if look.doc_mentions || look.directory || !look.people.is_empty() {
            self.look_at_doc_mentions(sh)?;
        }
        if look.blocks {
            self.sources.blocked = sh.blocks.all();
        }
        Ok(())
    }

    fn look_at_directory(&mut self, sh: &Shared) -> Result<()> {
        let s = &mut self.sources;
        let mut others: HashMap<ChannelId, Vec<_>> = HashMap::new();
        let mut conversations = HashMap::new();
        for direct in sh.cache.directs(sh.user.id, |_| false)? {
            others.insert(direct.id, direct.others.clone());
            if let [_] = direct.others[..] {
                conversations.insert(direct.id, Conversation::new(sh, direct)?);
            }
        }
        s.conversations = conversations;
        s.places = (sh.cache.channel_places()?.into_iter())
            .map(|(id, place)| {
                let others = others.remove(&id).unwrap_or_default();
                (id, Arc::new(shown_place(id, place, others)))
            })
            .collect();
        s.channels_read.clear();
        Ok(())
    }

    /// Hold the items as the cache has them, reading only those written since. Returns
    /// whether some came or went, which a thread's row leaves out or tells of.
    fn look_at_items(&mut self, sh: &Shared) -> Result<bool> {
        let states = sh.cache.inbox_states()?;
        let held = self.items.len();
        self.items.retain(|id, _| states.contains_key(id));
        self.sources.items.retain(|id, _| states.contains_key(id));
        let mut changed = self.items.len() != held;
        for (id, state) in states {
            let held = self.items.get(&id).filter(|i| i.stamp == state.stamp);
            let dto = match held {
                Some(item) => item.dto.clone(),
                None => {
                    let Some(dto) = sh.cache.inbox_item(id)?.map(Arc::new) else {
                        continue;
                    };
                    #[cfg(test)]
                    {
                        self.items_read += 1;
                    }
                    let item = Item {
                        dto: dto.clone(),
                        stamp: state.stamp,
                    };
                    changed |= self.items.insert(id, item).is_none();
                    dto
                }
            };
            match state.open {
                true => self.sources.items.insert(id, dto),
                false => self.sources.items.remove(&id),
            };
        }
        Ok(changed)
    }

    /// How far you've read where the items are, for what isn't known yet.
    fn look_at_marks(&mut self, sh: &Shared) -> Result<()> {
        let s = &mut self.sources;
        let items = || s.items.values().map(|i| &i.message);
        let channels: HashSet<ChannelId> = items().map(|m| m.channel_id).collect();
        let roots: HashSet<MessageId> = items().filter_map(|m| m.thread_root).collect();
        s.channels_read.retain(|c, _| channels.contains(c));
        for channel in channels {
            if let std::collections::hash_map::Entry::Vacant(mark) = s.channels_read.entry(channel)
            {
                mark.insert(sh.cache.read_up_to(channel, sh.user.id)?);
            }
        }
        s.threads_read.retain(|r, _| roots.contains(r));
        for root in roots {
            if !s.threads_read.contains_key(&root)
                && let Some(follow) = sh.cache.thread_follow(root)?
            {
                s.threads_read.insert(root, follow.read_seq);
            }
        }
        Ok(())
    }

    fn look_at_threads(&mut self, sh: &Shared) -> Result<()> {
        let s = &mut self.sources;
        s.threads = sh.cache.thread_news(sh.user.id)?;
        s.roots.clear();
        s.threads_read.clear();
        let channels = s.threads.iter().map(|t| t.channel).collect();
        self.look_at_roots(sh, &channels)
    }

    /// Read again the messages the threads in `channels` are under: one may have been
    /// edited or deleted.
    fn look_at_roots(&mut self, sh: &Shared, channels: &HashSet<ChannelId>) -> Result<()> {
        let s = &mut self.sources;
        let threads = s.threads.iter().filter(|t| channels.contains(&t.channel));
        for root in threads.map(|t| t.root).collect::<HashSet<_>>() {
            match sh.cache.message(root)? {
                Some(message) => s.roots.insert(root, Arc::new(message)),
                None => s.roots.remove(&root),
            };
        }
        Ok(())
    }

    fn look_at_reports(&mut self, sh: &Shared) -> Result<()> {
        let open = sh.open_reports.all();
        self.sources.reports = Vec::new();
        if open.is_empty() {
            return Ok(());
        }
        let hidden = sh.inbox.hidden();
        let names = sh.cache.workspace_names()?;
        self.sources.reports = (open.into_iter())
            .filter(|(workspace, open)| *open > 0 && !hidden.hides(*workspace))
            .filter_map(|(workspace, open)| Some((workspace, names.get(&workspace)?.clone(), open)))
            .collect();
        Ok(())
    }

    fn look_at_doc_mentions(&mut self, sh: &Shared) -> Result<()> {
        let names = sh.cache.workspace_names()?;
        let docs = sh.inbox.docs();
        self.sources.doc_mentions = (docs.open())
            .filter_map(|(mention, seen)| {
                Some(DocRow {
                    mention: mention.clone(),
                    workspace: names.get(&mention.workspace_id)?.clone(),
                    seen,
                })
            })
            .collect();
        Ok(())
    }

    /// `user` has a new name or picture: the items they wrote show it.
    fn rename(&mut self, sh: &Shared, user: UserId) -> Result<()> {
        let Some(now) = sh.cache.user(user)? else {
            return Ok(());
        };
        sh.inbox.docs().rename(&now);
        for item in self.items.values_mut() {
            if item.dto.message.author.id == user && item.dto.message.author != now {
                let mut dto = InboxItemDto::clone(&item.dto);
                dto.message.author = now.clone();
                item.dto = Arc::new(dto);
                let id = item.dto.message.id;
                if let Some(shown) = self.sources.items.get_mut(&id) {
                    *shown = item.dto.clone();
                }
            }
        }
        Ok(())
    }

    /// When time alone next changes what's shown: the mute of a conversation with something
    /// unread ends, an event you were reminded of ends or one you're coming to starts, or
    /// the day is over.
    fn next_change(&self, now: OffsetDateTime) -> Option<OffsetDateTime> {
        let mutes = (self.sources.conversations.values())
            .filter(|c| c.news.unread > 0 && c.muted(now))
            .filter_map(|c| c.direct.muted_until);
        let events = self.sources.events.iter().filter_map(|e| ends_at(e));
        let starts = (self.sources.coming.iter()).filter_map(|e| next_going(e, now));
        let day_ends = std::iter::once(day_ends(now)).filter(|_| self.has_something_later());
        mutes
            .chain(events.filter(|end| *end > now))
            .chain(starts)
            .chain(day_ends)
            .min()
    }

    /// Whether another day may bring something under what's later today.
    fn has_something_later(&self) -> bool {
        let waits = |r: &Arc<ReminderDto>| r.due_since.is_none();
        !self.sources.coming.is_empty() || self.sources.reminders.iter().any(waits)
    }
}

impl Conversation {
    fn new(sh: &Shared, direct: DirectView) -> Result<Self> {
        let mut conversation = Conversation {
            direct,
            news: Default::default(),
            latest: None,
        };
        if conversation.direct.unread > 0 {
            conversation.look(sh)?;
        }
        Ok(conversation)
    }

    /// Read again what's unread in it.
    fn look(&mut self, sh: &Shared) -> Result<()> {
        let mut news = sh.cache.unread_news(self.direct.id, sh.user.id)?;
        let latest = news.latest.take();
        if self.latest.as_deref() != latest.as_ref() {
            self.latest = latest.map(Arc::new);
        }
        self.news = news;
        Ok(())
    }
}

/// When the day `now` is in ends, on this device's clock.
pub(super) fn day_ends(now: OffsetDateTime) -> OffsetDateTime {
    let next = Timestamp::from_second(now.unix_timestamp())
        .map(|now| now.to_zoned(TimeZone::system()))
        .and_then(|now| now.tomorrow())
        .and_then(|tomorrow| tomorrow.start_of_day());
    next.ok()
        .and_then(|next| OffsetDateTime::from_unix_timestamp(next.timestamp().as_second()).ok())
        .unwrap_or(now + time::Duration::days(1))
}

fn shown_place(
    channel: ChannelId,
    place: ChannelPlace,
    others: Vec<yapp_protocol::http::UserDto>,
) -> InboxPlace {
    let kind = match place.workspace {
        Some((workspace, workspace_name)) => InboxPlaceKind::Channel {
            name: place.name,
            workspace,
            workspace_name,
        },
        None => InboxPlaceKind::Conversation(others),
    };
    InboxPlace { channel, kind }
}

impl Shared {
    /// Look at `look` again, and say if what's shown changed.
    pub(crate) fn look_at_inbox(&self, look: Look) {
        if !self.inbox.is_on() {
            return;
        }
        let mut board = self.inbox.board();
        if let Err(e) = board.look(self, look) {
            tracing::warn!(error = %e, "reading what needs you from the cache failed");
        }
        let now = OffsetDateTime::now_utc();
        // Shown before the board is let go, so an older merge never replaces a newer.
        let changed = self
            .inbox
            .show(merge(&board.sources, READING_FINISHES, now, day_ends(now)));
        drop(board);
        if changed {
            let _ = self.events.send(ClientEvent::InboxChanged);
        }
    }
}

/// Whether after `event` the server may list other mentions in docs: it tells of a new one, and
/// when you lose a page with one or see it again. A page with one may also be called something else.
fn asks_for_doc_mentions(sh: &Shared, event: &ClientEvent) -> bool {
    match event {
        ClientEvent::DocMentionsChanged | ClientEvent::BlocksChanged => true,
        ClientEvent::DocsChanged(workspace) => sh.inbox.docs().are_in(*workspace),
        _ => false,
    }
}

/// Keep the list up with `events` (subscribed to before anything could change).
pub(crate) async fn watch(sh: Arc<Shared>, mut events: Receiver<ClientEvent>) {
    sh.look_at_inbox(Look::everything());
    loop {
        let now = OffsetDateTime::now_utc();
        let next_change = sh.inbox.board().next_change(now);
        let time_came = async {
            match next_change {
                Some(end) => {
                    let left = (end - now).try_into().unwrap_or_default();
                    tokio::time::sleep(left).await
                }
                None => std::future::pending().await,
            }
        };
        let mut look = Look::default();
        let mut docs_too = false;
        tokio::select! {
            event = events.recv() => match event {
                Ok(event) => {
                    look.note(&event);
                    docs_too |= asks_for_doc_mentions(&sh, &event);
                }
                Err(RecvError::Lagged(_)) => (look, docs_too) = (Look::everything(), true),
                Err(RecvError::Closed) => return,
            },
            () = time_came => look.time = true,
            () = sh.cancel.cancelled() => return,
        }
        // What came meanwhile is looked at together.
        loop {
            match events.try_recv() {
                Ok(event) => {
                    look.note(&event);
                    docs_too |= asks_for_doc_mentions(&sh, &event);
                }
                Err(TryRecvError::Lagged(_)) => (look, docs_too) = (Look::everything(), true),
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        if docs_too {
            sh.inbox.want_doc_mentions();
        }
        if !look.is_nothing() {
            sh.look_at_inbox(look);
        }
    }
}
