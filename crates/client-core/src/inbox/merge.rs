//! The one list, from every source: a pure function of what's held of each.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, MessageId, Seq, UserId, WorkspaceId};
use yapp_protocol::channel_events::EventDto;
use yapp_protocol::dm_requests::DmRequestDto;
use yapp_protocol::docs_comments::DocMentionDto;
use yapp_protocol::friends::IncomingFriendRequestDto;
use yapp_protocol::http::MessageDto;
use yapp_protocol::inbox::{InboxItemDto, InboxKind};
use yapp_protocol::reminders::ReminderDto;

use super::rows::{Inbox, InboxAbout, InboxPlace, InboxRow};
use crate::cache::{DirectView, MessageView, ThreadNews, UnreadNews};
use crate::channel_events::{blocked, is_over};
use crate::dm_requests::asks;

/// Requests shown one by one; more are one row.
const MAX_REQUEST_ROWS: usize = 3;

/// Whether reading a mention or reply where it was written finishes it: it leaves the
/// list, instead of waiting under "Seen, not done". The founder's question 1 in
/// docs/plans/2026-12-22-activity-inbox.md, not answered yet: this is the plan's pick,
/// and all there is to turn.
pub(super) const READING_FINISHES: bool = false;

/// What's held of every source.
#[derive(Default)]
pub(super) struct Sources {
    pub(super) me: Option<UserId>,
    /// The mentions and replies that need you.
    pub(super) items: HashMap<MessageId, Arc<InboxItemDto>>,
    /// How far you've read the channels, and the threads, those items are in.
    pub(super) channels_read: HashMap<ChannelId, Seq>,
    pub(super) threads_read: HashMap<MessageId, Seq>,
    /// Where things are. What's in a channel that isn't here (you lost it) isn't shown.
    pub(super) places: HashMap<ChannelId, Arc<InboxPlace>>,
    /// Your one-to-one conversations, muted ones too, and what's unread in them.
    pub(super) conversations: HashMap<ChannelId, Conversation>,
    pub(super) threads: Vec<ThreadNews>,
    /// The messages `threads` are under, as far as they're held.
    pub(super) roots: HashMap<MessageId, Arc<MessageView>>,
    pub(super) reminders: Vec<Arc<ReminderDto>>,
    /// The events you were reminded of.
    pub(super) events: Vec<Arc<EventDto>>,
    /// Those you said you're coming to, and weren't reminded of yet.
    pub(super) coming: Vec<Arc<EventDto>>,
    pub(super) message_requests: Vec<DmRequestDto>,
    pub(super) friend_requests: Vec<IncomingFriendRequestDto>,
    /// Workspaces with reports waiting for you that you didn't hide.
    pub(super) reports: Vec<(WorkspaceId, String, u32)>,
    /// Where you were mentioned in docs of workspaces you're in, but for those you're done
    /// with.
    pub(super) doc_mentions: Vec<DocRow>,
    pub(super) blocked: HashSet<UserId>,
}

/// A mention in a doc.
pub(super) struct DocRow {
    pub(super) mention: Arc<DocMentionDto>,
    /// What the doc's workspace is called.
    pub(super) workspace: String,
    /// You looked at it, on this device.
    pub(super) seen: bool,
}

/// A one-to-one conversation.
pub(super) struct Conversation {
    pub(super) direct: DirectView,
    pub(super) news: UnreadNews,
    pub(super) latest: Option<Arc<MessageView>>,
}

impl Conversation {
    /// Whether it's muted at `now`: a mute may end by itself.
    pub(super) fn muted(&self, now: OffsetDateTime) -> bool {
        self.direct.muted && self.direct.muted_until.is_none_or(|end| end > now)
    }
}

/// The groups of `s` as of `now`, on a day that ends at `day_ends` on your clock. Each message has one row at most: a due reminder on a
/// mention is one row, a mention isn't counted again by its thread's row, and one with a
/// reminder still waiting is away until that comes due, or among what's later today.
pub(super) fn merge(
    s: &Sources,
    reading_finishes: bool,
    now: OffsetDateTime,
    day_ends: OffsetDateTime,
) -> Inbox {
    let mut inbox = Inbox::default();
    let mut reminded: HashSet<MessageId> = s.reminders.iter().map(|r| r.message.id).collect();
    for row in s.event_rows(now) {
        if let InboxAbout::Event { event, .. } = &row.about {
            reminded.insert(event.message_id);
        }
        inbox.new.push(row);
    }
    for item in s.items.values() {
        if !reminded.contains(&item.message.id) {
            s.item_row(item, reading_finishes, &mut inbox);
        }
    }
    s.doc_mention_rows(reading_finishes, &mut inbox);
    inbox.new.extend(s.reminder_rows());
    inbox.new.extend(s.conversation_rows(now));
    inbox.new.extend(s.request_rows());
    inbox.new.extend(s.report_rows());
    for (row, yours) in s.thread_rows() {
        match yours {
            true => inbox.new.push(row),
            false => inbox.also_new.push(row),
        }
    }
    for group in [&mut inbox.new, &mut inbox.seen, &mut inbox.also_new] {
        // What has no time comes last; what came at once has a fixed order.
        group.sort_unstable_by_key(|r| (std::cmp::Reverse(r.at), r.key()));
    }
    inbox.later.extend(s.waiting_reminders(day_ends));
    inbox.later.extend(s.coming_events(now, day_ends));
    inbox.later.sort_unstable_by_key(|r| (r.at, r.key()));
    inbox
}

/// When `event` next starts on a date you said you're going on, if it's still to be.
pub(super) fn next_going(event: &EventDto, now: OffsetDateTime) -> Option<OffsetDateTime> {
    let mine = event.mine.as_ref().filter(|_| !event.cancelled)?;
    let going = |day| mine.going.iter().any(|d| d.0 == day);
    (event.dates.iter())
        .filter(|date| date.starts_at > now && going(date.day))
        .map(|date| date.starts_at)
        .min()
}

impl Sources {
    fn shown_item(&self, item: &InboxItemDto) -> bool {
        match item.kind {
            InboxKind::Unknown => false,
            // What became of an event you answered is told whoever made it, and once it's
            // gone.
            _ if item.event_at.is_some() => self.places.contains_key(&item.message.channel_id),
            _ => self.shown_message(&item.message),
        }
    }

    /// Whether a row may be about `m`: it's there, where you can read it, and not by
    /// someone you blocked.
    fn shown_message(&self, m: &MessageDto) -> bool {
        !m.deleted
            && !self.blocked.contains(&m.author.id)
            && self.places.contains_key(&m.channel_id)
    }

    /// The events about to start, or on. Whoever made one, you said you're coming.
    fn event_rows(&self, now: OffsetDateTime) -> impl Iterator<Item = InboxRow> {
        let on = move |e: &&Arc<EventDto>| !is_over(e, now);
        (self.events.iter()).filter(on).filter_map(|event| {
            let reminder = event.mine.as_ref()?.reminder?;
            let place = self.places.get(&event.channel_id)?;
            let item = self.items.get(&event.message_id);
            Some(InboxRow {
                about: InboxAbout::Event {
                    event: event.clone(),
                    item: item
                        .filter(|i| self.shown_item(i))
                        .map(|i| self.told_item(i)),
                },
                place: Some(place.clone()),
                at: Some(reminder.since),
                count: 1,
            })
        })
    }

    /// `item` to show in a row: news of an event without the words of whoever made it, if
    /// you blocked them and it isn't your plan ([`blocked::hidden`]).
    fn told_item(&self, item: &Arc<InboxItemDto>) -> Arc<InboxItemDto> {
        let plan = (item.message.event.as_deref()).is_some_and(|e| !blocked::hidden(e, true));
        if item.event_at.is_none() || plan || !self.blocked.contains(&item.message.author.id) {
            return item.clone();
        }
        let mut told = InboxItemDto::clone(item);
        told.message.body.clear();
        told.message.event = None;
        Arc::new(told)
    }

    /// `m` to show in a row, without the words of anyone you blocked: none of it if
    /// they wrote it, and not what it quotes of them.
    fn shown_words(&self, m: &Arc<MessageView>) -> Option<Arc<MessageView>> {
        if self.blocked.contains(&m.author.id) {
            return None;
        }
        let quoted = m.reply_to.as_ref().and_then(|q| q.held.as_ref());
        if !quoted.is_some_and(|q| self.blocked.contains(&q.author.id)) {
            return Some(m.clone());
        }
        let mut shown = MessageView::clone(m);
        if let Some(quote) = &mut shown.reply_to {
            quote.held = None;
        }
        Some(Arc::new(shown))
    }

    /// Whether you've read up to `item`, here or on another device. In a channel this
    /// device's mark decides, as it may have moved back; the server's word is for a
    /// thread it knows no mark of.
    /// News of an event came after its message, so having read that says nothing.
    pub(super) fn seen(&self, item: &InboxItemDto) -> bool {
        if item.event_at.is_some() {
            return false;
        }
        let m = &item.message;
        let in_channel = (m.seq).is_some_and(|seq| {
            (self.channels_read.get(&m.channel_id)).is_some_and(|read| seq <= *read)
        });
        let in_thread = m.thread_root.zip(m.thread_seq).is_some_and(|(root, seq)| {
            (self.threads_read.get(&root)).is_some_and(|read| seq <= *read)
        });
        in_channel || in_thread || (m.seq.is_none() && item.seen)
    }

    fn item_row(&self, item: &Arc<InboxItemDto>, reading_finishes: bool, inbox: &mut Inbox) {
        if !self.shown_item(item) {
            return;
        }
        let row = |count| InboxRow {
            about: InboxAbout::Message(self.told_item(item)),
            place: self.places.get(&item.message.channel_id).cloned(),
            at: Some(item.since),
            count,
        };
        if !self.seen(item) {
            inbox.new.push(row(u32::from(!item.message.silent)));
        } else if !reading_finishes {
            inbox.seen.push(row(0));
        }
    }

    fn doc_mention_rows(&self, reading_finishes: bool, inbox: &mut Inbox) {
        for DocRow {
            mention,
            workspace,
            seen,
        } in &self.doc_mentions
        {
            let by = mention.by.as_ref();
            if by.is_some_and(|by| self.blocked.contains(&by.id)) || *seen && reading_finishes {
                continue;
            }
            let row = InboxRow {
                about: InboxAbout::DocMention {
                    mention: mention.clone(),
                    workspace: workspace.clone(),
                },
                place: None,
                at: Some(mention.at),
                count: u32::from(!seen),
            };
            match seen {
                true => inbox.seen.push(row),
                false => inbox.new.push(row),
            }
        }
    }

    fn reminder_rows(&self) -> impl Iterator<Item = InboxRow> {
        let shown = |r: &&Arc<ReminderDto>| self.shown_message(&r.message);
        (self.reminders.iter()).filter(shown).filter_map(|r| {
            let at = Some(r.due_since?);
            let item = self.items.get(&r.message.id);
            Some(InboxRow {
                about: InboxAbout::Reminder {
                    reminder: r.clone(),
                    item: item.filter(|i| self.shown_item(i)).cloned(),
                },
                place: self.places.get(&r.message.channel_id).cloned(),
                at,
                count: 1,
            })
        })
    }

    /// The reminders whose time is today and hasn't come. One whose time went by without the
    /// server's word, as without a connection, waits still.
    fn waiting_reminders(&self, day_ends: OffsetDateTime) -> impl Iterator<Item = InboxRow> {
        let waits = move |r: &&Arc<ReminderDto>| {
            r.due_since.is_none() && r.remind_at < day_ends && self.shown_message(&r.message)
        };
        self.reminders.iter().filter(waits).map(|r| InboxRow {
            about: InboxAbout::Reminder {
                reminder: r.clone(),
                item: None,
            },
            place: self.places.get(&r.message.channel_id).cloned(),
            at: Some(r.remind_at),
            count: 0,
        })
    }

    /// The events you're coming to that start later today.
    fn coming_events(
        &self,
        now: OffsetDateTime,
        day_ends: OffsetDateTime,
    ) -> impl Iterator<Item = InboxRow> {
        self.coming.iter().filter_map(move |event| {
            let at = next_going(event, now).filter(|at| *at < day_ends)?;
            Some(InboxRow {
                about: InboxAbout::Event {
                    event: event.clone(),
                    item: None,
                },
                place: Some(self.places.get(&event.channel_id)?.clone()),
                at: Some(at),
                count: 0,
            })
        })
    }

    fn conversation_rows(&self, now: OffsetDateTime) -> impl Iterator<Item = InboxRow> {
        (self.conversations.iter()).filter_map(move |(channel, c)| {
            let with = c.direct.others.first()?;
            if c.news.unread == 0 || c.muted(now) || self.blocked.contains(&with.id) {
                return None;
            }
            Some(InboxRow {
                about: InboxAbout::Conversation {
                    channel: *channel,
                    with: with.clone(),
                    unread: c.news.unread,
                    latest: c.latest.as_ref().and_then(|m| self.shown_words(m)),
                },
                place: self.places.get(channel).cloned(),
                at: c.latest.as_ref().and_then(|m| at_ms(m.created_at_ms)),
                count: u32::from(c.news.loud),
            })
        })
    }

    /// Message and friend requests; many are one row that counts them all, so one more
    /// never makes the number smaller.
    fn request_rows(&self) -> Vec<InboxRow> {
        let row = |about, at| InboxRow {
            about,
            place: None,
            at: Some(at),
            count: 1,
        };
        let mut rows: Vec<InboxRow> = Vec::new();
        for r in &self.message_requests {
            let Some(from) = asks(r, self.me).filter(|u| !self.blocked.contains(&u.id)) else {
                continue;
            };
            let about = InboxAbout::MessageRequest {
                channel: r.id,
                from: from.clone(),
            };
            rows.push(row(about, r.latest.sent_at));
        }
        let wanted = |r: &&IncomingFriendRequestDto| !self.blocked.contains(&r.user.id);
        for r in self.friend_requests.iter().filter(wanted) {
            let about = InboxAbout::FriendRequest {
                from: r.user.clone(),
            };
            rows.push(row(about, r.sent_at));
        }
        if rows.len() <= MAX_REQUEST_ROWS {
            return rows;
        }
        let count = u32::try_from(rows.len()).unwrap_or(u32::MAX);
        vec![InboxRow {
            about: InboxAbout::Requests { count },
            place: None,
            at: rows.iter().filter_map(|r| r.at).max(),
            count,
        }]
    }

    fn report_rows(&self) -> impl Iterator<Item = InboxRow> {
        (self.reports.iter()).map(|(workspace, name, open)| InboxRow {
            about: InboxAbout::Reports {
                workspace: *workspace,
                name: name.clone(),
                open: *open,
            },
            place: None,
            at: None,
            count: 1,
        })
    }

    /// A row for each followed thread with new replies, and whether you started it. In a
    /// one-to-one conversation, a reply also sent there is in the conversation's row.
    fn thread_rows(&self) -> Vec<(InboxRow, bool)> {
        #[derive(Default)]
        struct Sum {
            replies: u32,
            loud: u32,
            /// Of `loud`, those that are only in the thread.
            loud_only_there: u32,
            last_at_ms: i64,
        }
        let mut threads: BTreeMap<(MessageId, ChannelId), Sum> = BTreeMap::new();
        for t in &self.threads {
            let told_there = t.in_channel && self.conversations.contains_key(&t.channel);
            let lost = !self.places.contains_key(&t.channel);
            if told_there || lost || self.blocked.contains(&t.author) {
                continue;
            }
            let sum = threads.entry((t.root, t.channel)).or_default();
            sum.replies += t.replies;
            sum.loud += t.loud;
            sum.loud_only_there += if t.in_channel { 0 } else { t.loud };
            sum.last_at_ms = sum.last_at_ms.max(t.last_at_ms);
        }
        (threads.into_iter())
            .map(|((root, channel), sum)| {
                let about = self.roots.get(&root);
                let yours = about.is_some_and(|m| Some(m.author.id) == self.me);
                let row = InboxRow {
                    about: InboxAbout::Thread {
                        root,
                        about: about.and_then(|m| self.shown_words(m)),
                        replies: sum.replies,
                        yours,
                        in_channel: sum.loud > 0 && sum.loud_only_there == 0,
                    },
                    place: self.places.get(&channel).cloned(),
                    at: at_ms(sum.last_at_ms),
                    count: u32::from(yours && sum.loud > 0),
                };
                (row, yours)
            })
            .collect()
    }
}

fn at_ms(ms: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use yapp_protocol::dm_requests::DmRequestPreviewDto;
    use yapp_protocol::http::UserDto;

    use super::*;
    use crate::inbox::rows::{InboxKey, InboxPlaceKind};
    use crate::inbox::testing::{at, doc_mention, item, message, reply, seq, user};

    struct Fx {
        s: Sources,
        channel: ChannelId,
        bob: UserDto,
        me: UserDto,
    }

    fn fixture() -> Fx {
        let (channel, me) = (ChannelId::new(), user("me"));
        let mut s = Sources {
            me: Some(me.id),
            ..Sources::default()
        };
        let place = InboxPlaceKind::Channel {
            name: "design".into(),
            workspace: WorkspaceId::new(),
            workspace_name: "Acme".into(),
        };
        s.places.insert(
            channel,
            Arc::new(InboxPlace {
                channel,
                kind: place,
            }),
        );
        Fx {
            s,
            channel,
            bob: user("bob"),
            me,
        }
    }

    impl Fx {
        fn add(&mut self, item: InboxItemDto) -> InboxKey {
            let id = item.message.id;
            self.s.items.insert(id, Arc::new(item));
            InboxKey::Message(id)
        }

        fn mention(&mut self, n: i64) -> InboxKey {
            let m = message(self.channel, &self.bob, n);
            self.add(item(m))
        }

        fn told_in_a_doc(&mut self, n: i64) -> InboxKey {
            let mention = Arc::new(doc_mention(WorkspaceId::new(), &self.bob, n));
            let key = InboxKey::DocMention(mention.id);
            self.s.doc_mentions.push(DocRow {
                mention,
                workspace: "Acme".into(),
                seen: false,
            });
            key
        }

        fn remind(&mut self, key: InboxKey, due: Option<i64>) {
            let InboxKey::Message(id) = key else { panic!() };
            let message = match self.s.items.get(&id) {
                Some(item) => item.message.clone(),
                None => message(self.channel, &self.bob, 90),
            };
            self.s.reminders.push(Arc::new(ReminderDto {
                message,
                remind_at: at(50),
                only_if_no_reply: false,
                due_since: due.map(at),
            }));
        }

        fn converse(&mut self, unread: u32, loud: bool) -> ChannelId {
            let id = ChannelId::new();
            let direct = DirectView {
                id,
                others: vec![self.bob.clone()],
                latest_seq: seq(9),
                unread,
                waiting: unread,
                muted: false,
                muted_until: None,
            };
            let news = UnreadNews {
                unread,
                loud,
                latest: None,
            };
            let conversation = Conversation {
                direct,
                news,
                latest: None,
            };
            self.s.conversations.insert(id, conversation);
            id
        }

        fn thread(&mut self, root: MessageId, author: UserId, replies: u32, loud: u32) {
            self.s.threads.push(ThreadNews {
                channel: self.channel,
                root,
                author,
                in_channel: false,
                replies,
                loud,
                last_at_ms: 5_000,
            });
        }

        fn ask(&mut self, n: i64) {
            let from = user("ola");
            self.s.message_requests.push(DmRequestDto {
                id: ChannelId::new(),
                members: vec![self.me.clone(), from.clone()],
                latest_seq: seq(1),
                latest: DmRequestPreviewDto {
                    author_id: from.id,
                    text: "a stranger's words".into(),
                    attachments: 0,
                    sent_at: at(n),
                },
            });
        }

        fn merged(&self) -> Inbox {
            merge(&self.s, false, at(100), at(1000))
        }
    }

    fn view(author: &UserDto) -> Arc<MessageView> {
        Arc::new(MessageView {
            local_id: 1,
            id: None,
            seq: None,
            author: author.clone(),
            body: "Release plan".into(),
            created_at_ms: 0,
            state: crate::cache::DeliveryState::Sent,
            held_until_ms: None,
            edited: false,
            attachments: Vec::new(),
            reactions: Vec::new(),
            reactions_wait: Vec::new(),
            reply_to: None,
            gif: None,
            call: None,
            thread_root: None,
            thread_seq: None,
            thread: None,
            components: Vec::new(),
            poll: None,
            event: None,
            play: None,
            silent: false,
            deleted: false,
            forwarded: None,
            link_cards: Vec::new(),
        })
    }

    fn keys(rows: &[InboxRow]) -> Vec<InboxKey> {
        rows.iter().map(InboxRow::key).collect()
    }

    #[test]
    fn the_newest_is_first_and_silent_ones_are_listed_but_not_counted() {
        let mut f = fixture();
        let (first, second) = (f.mention(1), f.mention(2));
        let mut quiet = item(message(f.channel, &f.bob, 3));
        quiet.message.silent = true;
        quiet.kind = InboxKind::Reply;
        let quiet = f.add(quiet);
        let inbox = f.merged();
        assert_eq!(keys(&inbox.new), [quiet, second, first]);
        assert_eq!(inbox.number(), 2);
    }

    #[test]
    fn read_ones_wait_under_seen_until_the_founder_says_otherwise() {
        let mut f = fixture();
        let (read, new) = (f.mention(1), f.mention(2));
        f.s.channels_read.insert(f.channel, seq(1));
        let inbox = f.merged();
        assert_eq!(
            (keys(&inbox.new), keys(&inbox.seen)),
            (vec![new], vec![read])
        );
        assert_eq!(inbox.number(), 1);
        let inbox = merge(&f.s, true, at(100), at(1000));
        assert_eq!((keys(&inbox.new), keys(&inbox.seen)), (vec![new], vec![]));
    }

    #[test]
    fn a_channel_marked_unread_here_makes_it_new_again_whatever_the_server_said() {
        let mut f = fixture();
        let mut listed = item(message(f.channel, &f.bob, 5));
        listed.seen = true;
        let key = f.add(listed);
        f.s.channels_read.insert(f.channel, seq(4));
        assert_eq!(keys(&f.merged().new), [key]);
        // Only in a thread that has no mark here: the server knows.
        let mut f = fixture();
        let mut listed = item(reply(f.channel, &f.bob, MessageId::new(), 2));
        listed.seen = true;
        let key = f.add(listed);
        assert_eq!(keys(&f.merged().seen), [key]);
    }

    #[test]
    fn a_message_has_one_row_however_many_reasons() {
        let mut f = fixture();
        let (due, later, plain) = (f.mention(1), f.mention(2), f.mention(3));
        f.remind(due, Some(60));
        f.remind(later, None);
        let inbox = f.merged();
        assert_eq!(
            keys(&inbox.new),
            [due, plain],
            "one waiting for its time is away"
        );
        let InboxAbout::Reminder { item: Some(_), .. } = &inbox.new[0].about else {
            panic!("the reminder knows it finishes a mention too");
        };
        assert_eq!(inbox.number(), 2);
        // A due reminder counts even on what you had seen, or on anything else.
        f.s.channels_read.insert(f.channel, seq(3));
        assert_eq!(keys(&f.merged().new), [due]);
        let mut f = fixture();
        f.remind(InboxKey::Message(MessageId::new()), Some(60));
        assert_eq!(f.merged().number(), 1);
    }

    #[test]
    fn what_you_lost_or_blocked_isnt_shown() {
        let mut f = fixture();
        f.mention(1);
        let elsewhere = message(ChannelId::new(), &f.bob, 1);
        f.add(item(elsewhere));
        f.converse(2, true);
        f.thread(MessageId::new(), f.bob.id, 2, 2);
        assert_eq!(f.merged().rows().count(), 3);
        f.s.blocked.insert(f.bob.id);
        assert!(f.merged().is_empty());
    }

    #[test]
    fn a_reminder_or_thread_you_lost_or_blocked_isnt_shown() {
        let mut f = fixture();
        f.remind(InboxKey::Message(MessageId::new()), Some(60));
        f.thread(MessageId::new(), user("carol").id, 1, 1);
        assert_eq!(f.merged().rows().count(), 2);
        // The person who wrote the message to be reminded of is blocked.
        f.s.blocked.insert(f.bob.id);
        assert_eq!(f.merged().new.len(), 0);
        assert_eq!(f.merged().also_new.len(), 1);
        // The channel is lost.
        f.s.blocked.clear();
        f.s.places.clear();
        assert!(f.merged().is_empty());
        let mut f = fixture();
        f.remind(InboxKey::Message(MessageId::new()), Some(60));
        let reminder = Arc::make_mut(&mut f.s.reminders[0]);
        reminder.message.deleted = true;
        assert!(f.merged().is_empty(), "its message is deleted");
    }

    #[test]
    fn no_row_has_the_words_of_someone_you_blocked() {
        let mut f = fixture();
        let (carol, root) = (user("carol"), MessageId::new());
        f.s.roots.insert(root, view(&f.bob));
        f.thread(root, carol.id, 1, 1);
        let words = |inbox: &Inbox| match &inbox.also_new[0].about {
            InboxAbout::Thread { about, .. } => about.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(words(&f.merged()).unwrap().body, "Release plan");
        f.s.blocked.insert(f.bob.id);
        assert_eq!(words(&f.merged()), None, "carol's reply is still told of");

        // Nor what someone else's message quotes of them.
        let mut quoting = MessageView::clone(&view(&carol));
        quoting.reply_to = Some(crate::cache::Quote {
            id: MessageId::new(),
            seq: None,
            held: Some(crate::cache::Quoted {
                local_id: 2,
                author: f.bob.clone(),
                body: "bob's words".into(),
                deleted: false,
                files: Vec::new(),
                gif: false,
                event: None,
            }),
        });
        f.s.roots.insert(root, Arc::new(quoting));
        let shown = words(&f.merged()).unwrap();
        assert_eq!(shown.body, "Release plan");
        assert_eq!(shown.reply_to.as_ref().unwrap().held, None);
    }

    #[test]
    fn your_plans_keep_their_names_though_you_blocked_their_maker() {
        use crate::channel_events::testing::an_event;
        use yapp_protocol::channel_events::{EventReminderDto, MyEventDto};
        let mut f = fixture();
        let mut coming = an_event("Board games", 1);
        (coming.channel_id, coming.made_by) = (f.channel, f.bob.clone());
        coming.mine = Some(MyEventDto {
            interested: true,
            reminder: Some(EventReminderDto {
                starts_at: coming.dates[0].starts_at,
                since: at(60),
            }),
            ..MyEventDto::default()
        });
        let plan = coming.mine.clone();
        f.s.events.push(Arc::new(coming));
        let mut news = |name: &str, seq, mine| {
            let mut news = item(message(f.channel, &f.bob, seq));
            news.message.body = name.into();
            let mut event = an_event(name, 2);
            event.mine = mine;
            news.message.event = Some(Box::new(event));
            (news.kind, news.event_at) = (InboxKind::EventMoved, Some(at(70)));
            f.add(news)
        };
        news("Chess", 1, plan);
        let other = news("Darts", 2, Some(MyEventDto::default()));
        let said = |inbox: &Inbox| {
            let of = |row: &InboxRow| match &row.about {
                InboxAbout::Event { event, .. } => event.name.clone(),
                InboxAbout::Message(item) => item.message.body.clone(),
                other => panic!("{other:?}"),
            };
            let mut said: Vec<String> = inbox.new.iter().map(of).collect();
            said.sort();
            said
        };
        assert_eq!(said(&f.merged()), ["Board games", "Chess", "Darts"]);
        f.s.blocked.insert(f.bob.id);
        assert_eq!(said(&f.merged()), ["", "Board games", "Chess"]);
        assert!(f.merged().new.iter().any(|row| row.key() == other));
    }

    #[test]
    fn a_mention_in_a_doc_stands_among_the_others_by_its_time() {
        let mut f = fixture();
        let (first, last) = (f.mention(1), f.mention(3));
        let told = f.told_in_a_doc(2);
        let inbox = f.merged();
        assert_eq!(keys(&inbox.new), [last, told, first]);
        assert_eq!(inbox.number(), 3);
        let row = inbox.row(told).unwrap();
        assert_eq!((row.at, &row.place), (Some(at(2)), &None));
        let InboxAbout::DocMention { mention, workspace } = &row.about else {
            panic!("{row:?}");
        };
        assert_eq!((&*mention.title, &**workspace), ("Raid plan", "Acme"));
    }

    #[test]
    fn a_seen_mention_in_a_doc_waits_with_the_others_seen() {
        let mut f = fixture();
        let told = f.told_in_a_doc(2);
        f.s.doc_mentions[0].seen = true;
        let inbox = f.merged();
        assert_eq!((keys(&inbox.new), keys(&inbox.seen)), (vec![], vec![told]));
        assert_eq!(inbox.number(), 0);
        assert!(
            merge(&f.s, true, at(100), at(1000)).is_empty(),
            "as reading does"
        );
    }

    #[test]
    fn a_mention_in_a_doc_by_someone_you_blocked_isnt_shown() {
        let mut f = fixture();
        f.told_in_a_doc(1);
        let nobodys = f.told_in_a_doc(2);
        let mention = Arc::make_mut(&mut f.s.doc_mentions[1].mention);
        mention.by = None;
        f.s.blocked.insert(f.bob.id);
        assert_eq!(keys(&f.merged().new), [nobodys]);
        f.s.blocked.clear();
        assert_eq!(f.merged().new.len(), 2);
    }

    #[test]
    fn requests_from_people_you_blocked_arent_shown() {
        let mut f = fixture();
        f.ask(1);
        f.s.friend_requests.push(IncomingFriendRequestDto {
            user: f.bob.clone(),
            sent_at: at(3),
        });
        assert_eq!(f.merged().number(), 2);
        f.s.blocked.insert(f.bob.id);
        f.s.blocked.insert(f.s.message_requests[0].latest.author_id);
        assert!(f.merged().is_empty());
    }

    #[test]
    fn what_comes_later_today_waits_apart_and_counts_for_nothing() {
        use crate::channel_events::testing::an_event;
        use yapp_protocol::channel_events::{EventDay, MyEventDto};
        let mut f = fixture();
        let (evening, tomorrow) = (f.mention(1), f.mention(2));
        f.remind(evening, None);
        f.remind(tomorrow, None);
        let set = |r: &mut Arc<ReminderDto>, to| Arc::make_mut(r).remind_at = to;
        set(&mut f.s.reminders[0], at(900));
        set(&mut f.s.reminders[1], at(1000));
        let going = |f: &Fx, starts, going: bool| {
            let mut event = an_event("Game night", 1);
            (event.channel_id, event.dates[0].starts_at) = (f.channel, starts);
            let days = vec![EventDay(event.dates[0].day)];
            event.mine = Some(MyEventDto {
                interested: true,
                going: if going { days } else { Vec::new() },
                ..MyEventDto::default()
            });
            Arc::new(event)
        };
        let games = going(&f, at(500), true);
        let mut off = EventDto::clone(&going(&f, at(500), true));
        off.cancelled = true;
        f.s.coming = vec![
            games.clone(),
            Arc::new(off),
            going(&f, at(500), false),
            going(&f, at(100), true),
            going(&f, at(1000), true),
        ];
        let inbox = f.merged();
        assert_eq!(
            keys(&inbox.later),
            [InboxKey::Event(games.message_id), evening],
            "the soonest first"
        );
        assert_eq!(inbox.later[1].at, Some(at(900)));
        assert_eq!(inbox.number(), 0);
        assert!(inbox.is_empty(), "none of it needs you yet");
        assert!(inbox.row(evening).is_none(), "nor can it be finished");
        // By someone you blocked, or in a channel you lost.
        f.s.blocked.insert(f.bob.id);
        assert_eq!(f.merged().later.len(), 1);
        f.s.places.clear();
        assert_eq!(f.merged().later, []);
    }

    #[test]
    fn a_conversation_is_one_row_unless_muted() {
        let mut f = fixture();
        let loud = f.converse(3, true);
        let quiet = f.converse(1, false);
        f.converse(0, false);
        let muted = f.converse(4, true);
        let conversation = f.s.conversations.get_mut(&muted).unwrap();
        conversation.direct.muted = true;
        let inbox = f.merged();
        let mut rows = keys(&inbox.new);
        rows.sort();
        let mut expected = [loud, quiet].map(InboxKey::Conversation);
        expected.sort();
        assert_eq!(rows, expected);
        assert_eq!(inbox.number(), 1, "all of the other was sent silently");
        // Its mute ends by itself.
        f.s.conversations
            .get_mut(&muted)
            .unwrap()
            .direct
            .muted_until = Some(at(100));
        assert_eq!(f.merged().number(), 2);
    }

    #[test]
    fn a_thread_you_started_counts_and_one_you_only_follow_doesnt() {
        let mut f = fixture();
        let (mine, theirs, quiet) = (MessageId::new(), MessageId::new(), MessageId::new());
        f.s.roots.insert(mine, view(&f.me));
        f.s.roots.insert(quiet, view(&f.me));
        f.s.roots.insert(theirs, view(&f.bob));
        let carol = user("carol");
        for root in [mine, theirs] {
            f.thread(root, f.bob.id, 2, 1);
            f.thread(root, carol.id, 1, 1);
        }
        f.thread(quiet, carol.id, 1, 0);
        let inbox = f.merged();
        assert_eq!(inbox.new.len(), 2);
        assert_eq!(keys(&inbox.also_new), [InboxKey::Thread(theirs)]);
        assert_eq!(
            inbox.number(),
            1,
            "one row, and silent replies aren't counted"
        );
        let row = inbox.row(InboxKey::Thread(mine)).unwrap();
        assert!(matches!(
            row.about,
            InboxAbout::Thread {
                replies: 3,
                yours: true,
                ..
            }
        ));
        // In a one-to-one conversation, what was also sent there is in its row.
        let direct = f.converse(1, true);
        for t in &mut f.s.threads {
            (t.channel, t.in_channel) = (direct, true);
        }
        assert_eq!(keys(&f.merged().new), [InboxKey::Conversation(direct)]);
    }

    #[test]
    fn more_than_three_requests_are_one_row_that_counts_them() {
        let mut f = fixture();
        f.ask(1);
        f.ask(2);
        f.s.friend_requests.push(IncomingFriendRequestDto {
            user: f.bob.clone(),
            sent_at: at(3),
        });
        let inbox = f.merged();
        assert_eq!(inbox.new.len(), 3);
        assert_eq!(inbox.new[0].key(), InboxKey::FriendRequest(f.bob.id));
        let InboxAbout::MessageRequest { from, .. } = &inbox.new[1].about else {
            panic!("the message request");
        };
        assert_eq!(from.username, "ola");
        f.ask(4);
        let inbox = f.merged();
        assert_eq!(keys(&inbox.new), [InboxKey::Requests]);
        assert_eq!((inbox.number(), inbox.new[0].at), (4, Some(at(4))));
    }

    #[test]
    fn reports_come_after_what_has_a_time() {
        let mut f = fixture();
        let ws = WorkspaceId::new();
        f.s.reports.push((ws, "Board game club".into(), 2));
        let mention = f.mention(1);
        let inbox = f.merged();
        assert_eq!(keys(&inbox.new), [mention, InboxKey::Reports(ws)]);
        assert_eq!(inbox.number(), 2);
    }
}
