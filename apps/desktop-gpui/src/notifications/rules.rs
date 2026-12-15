//! When a system notification is due. Pure: the shell hands in what arrived and what it
//! sees now, and gets back what to show or take away ([`Post`]); nothing here touches
//! the system.
//!
//! The rules follow the `message` and `ring_incoming` sounds (docs/design/sounds.md):
//! a direct or group conversation you haven't muted, a mention of you anywhere, a call
//! ringing you. Never your own messages, those of people you blocked, anything under
//! Do Not Disturb, or what was already there when the app connected.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use yapp_client_core::NotificationPrefs;
use yapp_domain::{ChannelId, UserId};

use super::text::{self, Content, Where};

/// One notification per conversation this often, at most: a burst of messages shows
/// its first, and the next after a pause replaces it.
pub const BURST: Duration = Duration::from_secs(5);

/// What a notification is about. As its tag, it makes a newer one replace it and says
/// what a click opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tag {
    Message(ChannelId),
    Call(ChannelId),
}

impl Tag {
    pub fn encode(self) -> String {
        match self {
            Tag::Message(ch) => format!("message:{ch}"),
            Tag::Call(ch) => format!("call:{ch}"),
        }
    }

    pub fn parse(tag: &str) -> Option<Tag> {
        let (kind, id) = tag.split_once(':')?;
        let channel = id.parse().ok()?;
        match kind {
            "message" => Some(Tag::Message(channel)),
            "call" => Some(Tag::Call(channel)),
            _ => None,
        }
    }
}

/// A notification to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub tag: Tag,
    pub title: String,
    pub body: String,
}

/// What to do with the system's notifications.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Post {
    Show(Notice),
    Dismiss(Tag),
}

/// What the rules need to know besides the message.
#[derive(Debug, Clone, Copy)]
pub struct Situation {
    pub me: UserId,
    /// YAPP's window is in front.
    pub focused: bool,
    /// The channel or conversation open in it.
    pub open: Option<ChannelId>,
    pub dnd: bool,
    pub prefs: NotificationPrefs,
}

/// The channel or conversation messages arrived in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub channel: ChannelId,
    pub at: Where,
    /// You muted it.
    pub muted: bool,
}

impl Place {
    /// A direct or group conversation.
    fn direct(&self) -> bool {
        matches!(self.at, Where::Direct | Where::Group(_))
    }
}

/// A message that arrived since the channel was last looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrival {
    pub seq: i64,
    pub author: UserId,
    /// The author's name as shown.
    pub sender: String,
    /// You blocked the author.
    pub blocked: bool,
    pub mentions_you: bool,
    /// When the server took it (Unix milliseconds).
    pub created_at_ms: i64,
    /// The record a call leaves; the ring was the call's notification.
    pub call_record: bool,
    pub content: Content,
}

/// A call ringing you.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ring {
    pub channel: ChannelId,
    pub caller: String,
    /// You blocked the caller.
    pub blocked: bool,
    /// The group conversation's name; `None` for a one-to-one call.
    pub group: Option<String>,
}

/// What a click on a notification asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Click {
    /// Open the conversation.
    Open(ChannelId),
    /// Show the call's ring card.
    ShowCall(ChannelId),
    Answer(ChannelId),
    Decline(ChannelId),
}

impl Click {
    /// Whether it brings YAPP to the front (declining doesn't).
    pub fn brings_back(self) -> bool {
        !matches!(self, Click::Decline(_))
    }
}

/// The action ids of a call notification's buttons.
pub const ANSWER: &str = "answer";
pub const DECLINE: &str = "decline";

/// What clicking the notification tagged `tag` (or its button `action`) asks for.
pub fn clicked(tag: &str, action: Option<&str>) -> Option<Click> {
    match (Tag::parse(tag)?, action) {
        (Tag::Message(ch), None) => Some(Click::Open(ch)),
        (Tag::Call(ch), None) => Some(Click::ShowCall(ch)),
        (Tag::Call(ch), Some(ANSWER)) => Some(Click::Answer(ch)),
        (Tag::Call(ch), Some(DECLINE)) => Some(Click::Decline(ch)),
        _ => None,
    }
}

/// Turns arrivals and rings into notifications. Remembers when the app came online,
/// how far each channel was looked at, and what it showed.
#[derive(Debug, Default)]
pub struct Notices {
    /// When this connection came online (Unix milliseconds); `None` while offline.
    /// Messages from before were caught up on connecting: a baseline, not news.
    online_since: Option<i64>,
    /// The newest message looked at, per channel.
    seen: HashMap<ChannelId, i64>,
    /// When each conversation last showed a notification.
    shown_at: HashMap<ChannelId, Instant>,
    /// Conversations whose message notification may still be up.
    showing: HashSet<ChannelId>,
    /// Calls ringing you, as of the last look.
    ringing: BTreeSet<ChannelId>,
    /// Those that showed a notification.
    rings_shown: HashSet<ChannelId>,
}

impl Notices {
    /// The connection came online at `now_ms` (Unix milliseconds).
    pub fn online(&mut self, now_ms: i64) {
        self.online_since.get_or_insert(now_ms);
    }

    /// The connection dropped: what it catches up on when back is no news.
    pub fn offline(&mut self) {
        self.online_since = None;
    }

    /// Where to look for new messages in `channel`, read up to `read_to`: after what
    /// was read or already looked at.
    pub fn after(&self, channel: ChannelId, read_to: i64) -> i64 {
        self.seen
            .get(&channel)
            .map_or(read_to, |seen| read_to.max(*seen))
    }

    /// Messages arrived in `place`: `new` are others' messages after [`Notices::after`],
    /// in any order. At most one notification, for the newest that deserves one.
    pub fn messages(
        &mut self,
        place: &Place,
        new: &[Arrival],
        s: &Situation,
        at: Instant,
    ) -> Vec<Post> {
        // Looked at now, whatever comes of it: what was silenced stays silent.
        if let Some(newest) = new.iter().map(|a| a.seq).max() {
            let seen = self.seen.entry(place.channel).or_insert(newest);
            *seen = (*seen).max(newest);
        }
        let Some(since) = self.online_since else {
            return Vec::new();
        };
        let looking = s.focused && s.open == Some(place.channel);
        if !s.prefs.messages() || s.dnd || looking {
            return Vec::new();
        }
        let due = new
            .iter()
            .filter(|a| a.created_at_ms >= since && deserves(place, a, s.me))
            .max_by_key(|a| a.seq);
        let Some(a) = due else {
            return Vec::new();
        };
        let burst = (self.shown_at.get(&place.channel))
            .is_some_and(|last| at.saturating_duration_since(*last) < BURST);
        if burst {
            return Vec::new();
        }
        self.shown_at.insert(place.channel, at);
        self.showing.insert(place.channel);
        vec![Post::Show(Notice {
            tag: Tag::Message(place.channel),
            title: text::title(&a.sender, &place.at),
            body: text::body(&a.content, a.mentions_you, s.prefs.previews),
        })]
    }

    /// The calls ringing you now: a notification for each that started ringing, and
    /// away with those that stopped.
    pub fn rings(&mut self, now: &[Ring], s: &Situation) -> Vec<Post> {
        let ringing: BTreeSet<ChannelId> = now.iter().map(|r| r.channel).collect();
        let mut posts: Vec<Post> = (self.ringing.difference(&ringing))
            .filter(|ch| self.rings_shown.remove(*ch))
            .map(|ch| Post::Dismiss(Tag::Call(*ch)))
            .collect();
        let quiet = !s.prefs.rings() || s.dnd || s.focused;
        for ring in now.iter().filter(|r| !self.ringing.contains(&r.channel)) {
            if quiet || ring.blocked {
                continue;
            }
            let (title, body) = text::ring(&ring.caller, ring.group.as_deref());
            self.rings_shown.insert(ring.channel);
            posts.push(Post::Show(Notice {
                tag: Tag::Call(ring.channel),
                title,
                body,
            }));
        }
        self.ringing = ringing;
        posts
    }

    /// You read `channel` (here or elsewhere): its notification has done its job.
    pub fn read(&mut self, channel: ChannelId) -> Vec<Post> {
        match self.showing.remove(&channel) {
            true => vec![Post::Dismiss(Tag::Message(channel))],
            false => Vec::new(),
        }
    }
}

/// A message for you: not yours or from someone you blocked, and in a conversation you
/// haven't muted, or mentioning you anywhere.
fn deserves(place: &Place, a: &Arrival, me: UserId) -> bool {
    let for_you = (place.direct() && !place.muted) || a.mentions_you;
    a.author != me && !a.blocked && !a.call_record && for_you
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_800_000_000_000;

    fn id(n: u128) -> uuid::Uuid {
        uuid::Uuid::from_u128(n)
    }

    fn channel(n: u128) -> ChannelId {
        ChannelId::from_uuid(id(n))
    }

    fn me() -> UserId {
        UserId::from_uuid(id(1))
    }

    fn bob() -> UserId {
        UserId::from_uuid(id(2))
    }

    fn away() -> Situation {
        Situation {
            me: me(),
            focused: false,
            open: None,
            dnd: false,
            prefs: NotificationPrefs::default(),
        }
    }

    fn dm(n: u128) -> Place {
        Place {
            channel: channel(n),
            at: Where::Direct,
            muted: false,
        }
    }

    fn group(n: u128) -> Place {
        Place {
            at: Where::Group("Bob, Carol".into()),
            ..dm(n)
        }
    }

    fn general() -> Place {
        Place {
            channel: channel(50),
            at: Where::Channel {
                name: "general".into(),
                workspace: "Acme".into(),
            },
            muted: false,
        }
    }

    fn muted(p: Place) -> Place {
        Place { muted: true, ..p }
    }

    /// Bob's message `seq`, sent `ms` after T0.
    fn from_bob(seq: i64, ms: i64, text: &str) -> Arrival {
        Arrival {
            seq,
            author: bob(),
            sender: "Bob".into(),
            blocked: false,
            mentions_you: false,
            created_at_ms: T0 + ms,
            call_record: false,
            content: Content {
                text: text.into(),
                ..Content::default()
            },
        }
    }

    fn mention(a: Arrival) -> Arrival {
        Arrival {
            mentions_you: true,
            ..a
        }
    }

    /// Online since T0, the clock at `t0`.
    fn online() -> (Notices, Instant) {
        let mut n = Notices::default();
        n.online(T0);
        (n, Instant::now())
    }

    fn shown(posts: &[Post]) -> Vec<(String, String)> {
        posts
            .iter()
            .filter_map(|p| match p {
                Post::Show(n) => Some((n.title.clone(), n.body.clone())),
                Post::Dismiss(_) => None,
            })
            .collect()
    }

    fn after(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    #[test]
    fn a_direct_message_notifies_with_who_and_what() {
        let (mut n, t0) = online();
        let posts = n.messages(&dm(7), &[from_bob(3, 10, "lunch?")], &away(), t0);
        assert_eq!(
            posts,
            vec![Post::Show(Notice {
                tag: Tag::Message(channel(7)),
                title: "Bob".into(),
                body: "lunch?".into(),
            })]
        );
    }

    #[test]
    fn a_group_conversation_notifies_unless_muted() {
        let (mut n, t0) = online();
        let posts = n.messages(&group(7), &[from_bob(3, 10, "hi all")], &away(), t0);
        assert_eq!(
            shown(&posts),
            [("Bob in Bob, Carol".into(), "hi all".into())]
        );
        let posts = n.messages(&muted(group(8)), &[from_bob(3, 10, "hi")], &away(), t0);
        assert_eq!(posts, vec![], "muted");
        let posts = n.messages(&muted(dm(9)), &[from_bob(3, 10, "hi")], &away(), t0);
        assert_eq!(posts, vec![], "a muted one-to-one");
    }

    #[test]
    fn a_channel_notifies_only_for_a_mention_which_gets_through_a_mute() {
        let (mut n, t0) = online();
        let chatter = n.messages(&general(), &[from_bob(3, 10, "morning")], &away(), t0);
        assert_eq!(chatter, vec![], "chatter in a channel");
        let posts = n.messages(
            &muted(general()),
            &[mention(from_bob(4, 10, "@me look"))],
            &away(),
            t0,
        );
        assert_eq!(
            shown(&posts),
            [("Bob in #general (Acme)".into(), "@me look".into())]
        );
    }

    #[test]
    fn of_several_new_messages_the_newest_that_deserves_it_shows() {
        let (mut n, t0) = online();
        let new = [
            from_bob(9, 30, "and more chatter"),
            mention(from_bob(8, 20, "@me this one")),
            from_bob(7, 10, "chatter"),
        ];
        let posts = n.messages(&general(), &new, &away(), t0);
        assert_eq!(
            shown(&posts),
            [("Bob in #general (Acme)".into(), "@me this one".into())]
        );
    }

    #[test]
    fn not_while_you_are_looking_at_that_conversation() {
        let (mut n, t0) = online();
        let looking = Situation {
            focused: true,
            open: Some(channel(7)),
            ..away()
        };
        assert_eq!(
            n.messages(&dm(7), &[from_bob(3, 10, "hi")], &looking, t0),
            vec![]
        );
        // In front, but another conversation open: it notifies.
        let elsewhere = Situation {
            open: Some(channel(8)),
            ..looking
        };
        let posts = n.messages(&dm(7), &[from_bob(4, 10, "hi")], &elsewhere, t0);
        assert_eq!(shown(&posts).len(), 1);
        // Open but YAPP not in front: it notifies.
        let behind = Situation {
            focused: false,
            open: Some(channel(9)),
            ..away()
        };
        let posts = n.messages(&dm(9), &[from_bob(4, 10, "hi")], &behind, t0);
        assert_eq!(shown(&posts).len(), 1);
    }

    #[test]
    fn never_for_your_own_messages_or_people_you_blocked() {
        let (mut n, t0) = online();
        let mine = Arrival {
            author: me(),
            ..from_bob(3, 10, "sent from my phone")
        };
        assert_eq!(n.messages(&dm(7), &[mine], &away(), t0), vec![]);
        let blocked = Arrival {
            blocked: true,
            ..mention(from_bob(4, 10, "@me hey"))
        };
        assert_eq!(n.messages(&dm(8), &[blocked], &away(), t0), vec![]);
    }

    #[test]
    fn not_for_the_record_a_call_leaves() {
        let (mut n, t0) = online();
        let record = Arrival {
            call_record: true,
            ..from_bob(3, 10, "Missed call")
        };
        assert_eq!(n.messages(&dm(7), &[record], &away(), t0), vec![]);
    }

    #[test]
    fn do_not_disturb_and_the_setting_silence_messages() {
        let (mut n, t0) = online();
        let dnd = Situation {
            dnd: true,
            ..away()
        };
        assert_eq!(
            n.messages(&dm(7), &[from_bob(3, 10, "hi")], &dnd, t0),
            vec![]
        );
        let off = Situation {
            prefs: NotificationPrefs {
                on: false,
                ..NotificationPrefs::default()
            },
            ..away()
        };
        assert_eq!(
            n.messages(&dm(8), &[from_bob(3, 10, "hi")], &off, t0),
            vec![]
        );
    }

    #[test]
    fn what_was_silenced_stays_silent_afterwards() {
        // Looked at under Do Not Disturb: not news once it's over.
        let (mut n, t0) = online();
        let dnd = Situation {
            dnd: true,
            ..away()
        };
        n.messages(&dm(7), &[from_bob(3, 10, "hi")], &dnd, t0);
        assert_eq!(n.after(channel(7), 0), 3);
        assert_eq!(n.after(channel(7), 5), 5, "read further than that");
        assert_eq!(n.after(channel(8), 2), 2, "never looked at");
    }

    #[test]
    fn with_previews_off_only_who_and_where_show() {
        let (mut n, t0) = online();
        let private = Situation {
            prefs: NotificationPrefs {
                previews: false,
                ..NotificationPrefs::default()
            },
            ..away()
        };
        let posts = n.messages(&dm(7), &[from_bob(3, 10, "my PIN is 4321")], &private, t0);
        assert_eq!(shown(&posts), [("Bob".into(), "New message".into())]);
        let posts = n.messages(
            &general(),
            &[mention(from_bob(4, 10, "@me my PIN is 4321"))],
            &private,
            t0,
        );
        assert_eq!(
            shown(&posts),
            [("Bob in #general (Acme)".into(), "Mentioned you".into())]
        );
    }

    #[test]
    fn a_burst_in_one_conversation_shows_once_until_it_pauses() {
        let (mut n, t0) = online();
        let s = away();
        assert_eq!(
            shown(&n.messages(&dm(7), &[from_bob(1, 0, "a")], &s, t0)).len(),
            1
        );
        let burst = n.messages(&dm(7), &[from_bob(2, 0, "b")], &s, after(t0, 1000));
        assert_eq!(burst, vec![]);
        // Another conversation isn't held back by it.
        let other = n.messages(&dm(8), &[from_bob(1, 0, "c")], &s, after(t0, 1500));
        assert_eq!(shown(&other).len(), 1);
        let later = n.messages(&dm(7), &[from_bob(3, 0, "d")], &s, after(t0, 6000));
        assert_eq!(
            later,
            vec![Post::Show(Notice {
                tag: Tag::Message(channel(7)),
                title: "Bob".into(),
                body: "d".into(),
            })],
            "same tag: it replaces the first"
        );
    }

    #[test]
    fn what_was_caught_up_on_connecting_is_a_baseline() {
        let mut n = Notices::default();
        let t0 = Instant::now();
        let s = away();
        // Not online yet: nothing is news.
        assert_eq!(
            n.messages(&dm(7), &[from_bob(1, -60_000, "old")], &s, t0),
            vec![]
        );
        n.online(T0);
        // Sent while the app was closed, delivered now that it connected.
        let backlog = [
            from_bob(3, -5_000, "while away"),
            from_bob(2, -9_000, "earlier"),
        ];
        assert_eq!(n.messages(&dm(8), &backlog, &s, t0), vec![]);
        // Sent since connecting: news.
        let posts = n.messages(&dm(9), &[from_bob(4, 2_000, "live")], &s, t0);
        assert_eq!(shown(&posts), [("Bob".into(), "live".into())]);
    }

    #[test]
    fn reconnecting_starts_a_fresh_baseline() {
        let (mut n, t0) = online();
        let s = away();
        n.offline();
        assert_eq!(n.messages(&dm(7), &[from_bob(1, 10, "hi")], &s, t0), vec![]);
        n.online(T0 + 60_000);
        let missed = n.messages(&dm(8), &[from_bob(2, 30_000, "missed")], &s, t0);
        assert_eq!(missed, vec![], "sent while offline");
        // Online again (a repeat of the same state) keeps the first time.
        n.online(T0 + 90_000);
        let posts = n.messages(&dm(9), &[from_bob(3, 70_000, "live")], &s, t0);
        assert_eq!(shown(&posts).len(), 1);
    }

    #[test]
    fn reading_a_conversation_takes_its_notification_away() {
        let (mut n, t0) = online();
        n.messages(&dm(7), &[from_bob(3, 10, "hi")], &away(), t0);
        assert_eq!(
            n.read(channel(7)),
            vec![Post::Dismiss(Tag::Message(channel(7)))]
        );
        assert_eq!(n.read(channel(7)), vec![], "once");
        assert_eq!(n.read(channel(8)), vec![], "never shown");
    }

    fn ring(n: u128) -> Ring {
        Ring {
            channel: channel(n),
            caller: "Bob".into(),
            blocked: false,
            group: None,
        }
    }

    #[test]
    fn a_call_notifies_once_and_goes_away_when_it_stops_ringing() {
        let mut n = Notices::default();
        let s = away();
        let posts = n.rings(&[ring(7)], &s);
        assert_eq!(
            posts,
            vec![Post::Show(Notice {
                tag: Tag::Call(channel(7)),
                title: "Bob is calling you".into(),
                body: "Voice call".into(),
            })]
        );
        assert_eq!(n.rings(&[ring(7)], &s), vec![], "still the same ring");
        assert_eq!(n.rings(&[], &s), vec![Post::Dismiss(Tag::Call(channel(7)))]);
        assert_eq!(n.rings(&[], &s), vec![]);
    }

    #[test]
    fn a_call_ringing_when_the_app_connects_notifies() {
        // You can still answer it: not a baseline, unlike messages.
        let mut n = Notices::default();
        assert_eq!(shown(&n.rings(&[ring(7)], &away())).len(), 1);
    }

    #[test]
    fn a_call_is_quiet_in_front_under_do_not_disturb_blocked_or_set_off() {
        let mut n = Notices::default();
        let focused = Situation {
            focused: true,
            ..away()
        };
        assert_eq!(n.rings(&[ring(1)], &focused), vec![], "its card shows");
        let dnd = Situation {
            dnd: true,
            ..away()
        };
        assert_eq!(n.rings(&[ring(2)], &dnd), vec![]);
        let calls_off = Situation {
            prefs: NotificationPrefs {
                calls: false,
                ..NotificationPrefs::default()
            },
            ..away()
        };
        assert_eq!(n.rings(&[ring(3)], &calls_off), vec![]);
        let blocked = Ring {
            blocked: true,
            ..ring(4)
        };
        assert_eq!(n.rings(&[blocked], &away()), vec![]);
        // None of them showed, so none needs taking away.
        assert_eq!(n.rings(&[], &away()), vec![]);
    }

    #[test]
    fn tags_round_trip_and_clicks_say_what_to_open() {
        for tag in [Tag::Message(channel(7)), Tag::Call(channel(8))] {
            assert_eq!(Tag::parse(&tag.encode()), Some(tag));
        }
        assert_eq!(Tag::parse("message:not-a-uuid"), None);
        assert_eq!(Tag::parse("nonsense"), None);
        let msg = Tag::Message(channel(7)).encode();
        assert_eq!(clicked(&msg, None), Some(Click::Open(channel(7))));
        let call = Tag::Call(channel(8)).encode();
        assert_eq!(clicked(&call, None), Some(Click::ShowCall(channel(8))));
        assert_eq!(
            clicked(&call, Some(ANSWER)),
            Some(Click::Answer(channel(8)))
        );
        assert_eq!(
            clicked(&call, Some(DECLINE)),
            Some(Click::Decline(channel(8)))
        );
        assert_eq!(clicked(&call, Some("other")), None);
        assert_eq!(
            clicked(&msg, Some(ANSWER)),
            None,
            "messages have no buttons"
        );
        assert!(!Click::Decline(channel(8)).brings_back());
        assert!(Click::Answer(channel(8)).brings_back());
    }
}
