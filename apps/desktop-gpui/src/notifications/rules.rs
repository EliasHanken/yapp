//! When a system notification is due. Pure: the shell hands in what arrived and what it
//! sees now, and gets back what to show or take away ([`Post`]); nothing here touches
//! the system.
//!
//! The rules follow the `message` and `ring_incoming` sounds (docs/design/sounds.md):
//! a direct or group conversation you haven't muted, a mention of you anywhere, a call
//! ringing you. Never your own messages, those of people you blocked, anything under
//! Do Not Disturb, or what was already there when the app connected. A reminder you set
//! (beta slice 9) shows when it comes due, unless Do Not Disturb is on or notifications
//! are off, even with YAPP in front: you asked for it at that time.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use yapp_client_core::NotificationPrefs;
use yapp_domain::{ChannelId, MessageId, Tone, UserId};

use super::room_bells::RoomBells;
use super::text::{self, Content, Where};

/// One notification per conversation this often, at most: a burst of messages shows
/// its first, and the next after a pause replaces it.
pub const BURST: Duration = Duration::from_secs(5);

/// What a notification is about. As its tag, it makes a newer one replace it and says
/// what a click opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tag {
    Message(ChannelId),
    Call(RingId),
    /// A reminder of yours that came due: its message, and where.
    Reminder {
        channel: ChannelId,
        message: MessageId,
    },
    /// A reminder of an event you answered: the message it's on, and where.
    Event {
        channel: ChannelId,
        message: MessageId,
    },
    /// Someone moved you to this voice room.
    Moved(ChannelId),
    /// Someone disconnected you from this voice room.
    Disconnected(ChannelId),
    /// Someone came into this voice room, which you have a bell on.
    Room(ChannelId),
    /// Your call doesn't hear you since you asked a bot aloud (`ask/key.rs`).
    NotHeard,
    /// The window is closed and YAPP isn't (`staying.rs`).
    StillHere,
}

/// One call ringing you: its conversation, and when it started ringing (the server's
/// time, Unix milliseconds), which tells it from a later call there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RingId {
    pub channel: ChannelId,
    pub since_ms: i64,
}

const STILL_HERE: &str = "still-here";
const NOT_HEARD: &str = "not-heard";

impl Tag {
    pub fn encode(self) -> String {
        match self {
            Tag::Message(ch) => format!("message:{ch}"),
            Tag::Call(c) => format!("call:{}:{}", c.channel, c.since_ms),
            Tag::Reminder { channel, message } => format!("reminder:{channel}:{message}"),
            Tag::Event { channel, message } => format!("event:{channel}:{message}"),
            Tag::Moved(ch) => format!("moved:{ch}"),
            Tag::Disconnected(ch) => format!("disconnected:{ch}"),
            Tag::Room(ch) => format!("room:{ch}"),
            Tag::StillHere => STILL_HERE.to_owned(),
            Tag::NotHeard => NOT_HEARD.to_owned(),
        }
    }

    pub fn parse(tag: &str) -> Option<Tag> {
        match tag {
            STILL_HERE => return Some(Tag::StillHere),
            NOT_HEARD => return Some(Tag::NotHeard),
            _ => {}
        }
        let (kind, rest) = tag.split_once(':')?;
        match kind {
            "message" => Some(Tag::Message(rest.parse().ok()?)),
            "moved" => Some(Tag::Moved(rest.parse().ok()?)),
            "disconnected" => Some(Tag::Disconnected(rest.parse().ok()?)),
            "room" => Some(Tag::Room(rest.parse().ok()?)),
            "call" => {
                let (channel, since) = rest.split_once(':')?;
                Some(Tag::Call(RingId {
                    channel: channel.parse().ok()?,
                    since_ms: since.parse().ok()?,
                }))
            }
            "reminder" | "event" => {
                let (channel, message) = rest.split_once(':')?;
                let (channel, message) = (channel.parse().ok()?, message.parse().ok()?);
                Some(match kind {
                    "event" => Tag::Event { channel, message },
                    _ => Tag::Reminder { channel, message },
                })
            }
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
    /// The word that joins the voice channel it's about, if it offers that.
    pub joins: Option<&'static str>,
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
    /// Where it is in the channel; `None` for a message outside the channel's sequence
    /// (a thread reply), which never notifies here.
    pub seq: Option<i64>,
    pub author: UserId,
    /// The author's name as shown.
    pub sender: String,
    /// You blocked the author.
    pub blocked: bool,
    pub mentions_you: bool,
    /// The record a call leaves; the ring was the call's notification.
    pub call_record: bool,
    /// Sent without notifying (#165).
    pub silent: bool,
    /// You see it somewhere else than in its channel: in the open thread.
    pub in_sight: bool,
    pub content: Content,
}

/// A call ringing you.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ring {
    pub id: RingId,
    pub caller: String,
    /// You blocked the caller.
    pub blocked: bool,
    /// The group conversation's name; `None` for a one-to-one call.
    pub group: Option<String>,
}

/// A reminder of yours that just came due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueReminder {
    pub channel: ChannelId,
    pub message: MessageId,
    /// Who wrote the message, as shown.
    pub sender: String,
    pub at: Where,
    pub content: Content,
}

/// An event you answered that starts soon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueEvent {
    pub channel: ChannelId,
    pub message: MessageId,
    pub name: String,
    pub at: Where,
    /// When it is, on your clock.
    pub when: String,
    /// It's on already: you answered late, or this device was off.
    pub started: bool,
    /// What joins its voice channel, if there's a way in now.
    pub joins: Option<&'static str>,
}

/// What a click on a notification asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Click {
    /// Only bring YAPP back.
    Show,
    /// Open the conversation.
    Open(ChannelId),
    /// Show the call's ring card.
    ShowCall(RingId),
    Answer(RingId),
    Decline(RingId),
    /// Go to the message a reminder is about.
    Reminder {
        channel: ChannelId,
        message: MessageId,
    },
    /// Go to the message that shows an event.
    Event {
        channel: ChannelId,
        message: MessageId,
    },
    /// Join the event's voice channel, with a button that said `said`.
    JoinEvent {
        channel: ChannelId,
        message: MessageId,
        said: &'static str,
    },
    /// Join the voice room, with a button that said `said`.
    JoinRoom {
        room: ChannelId,
        said: &'static str,
    },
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
/// And of what joins a voice channel, by what they say (`room_row::join_word`): a press may come much later,
/// when joining would do something else.
const JOINS: [(&str, &str); 3] = [
    ("join", "Join"),
    ("join-here", "Join here"),
    ("switch", "Switch"),
];

/// The button that joins a voice channel and says `word`: its id, and that.
pub fn join_button(word: &str) -> Option<(&'static str, &'static str)> {
    JOINS.into_iter().find(|(_, says)| *says == word)
}

/// What the button `id` said.
fn said_by(id: &str) -> Option<&'static str> {
    let button = JOINS.into_iter().find(|(button, _)| *button == id);
    button.map(|(_, says)| says)
}

/// `click` as it stands with the calls ringing you now: one for a call that has stopped
/// ringing (an old notification left behind) at most opens its conversation, so it can
/// never start a new call or decline a later one.
pub fn still_current(click: Click, ringing: &[RingId]) -> Option<Click> {
    let ringing_now = |id: RingId| ringing.contains(&id);
    match click {
        Click::Show
        | Click::Open(_)
        | Click::Reminder { .. }
        | Click::Event { .. }
        | Click::JoinEvent { .. }
        | Click::JoinRoom { .. } => Some(click),
        Click::ShowCall(id) | Click::Answer(id) if !ringing_now(id) => {
            Some(Click::Open(id.channel))
        }
        Click::Decline(id) if !ringing_now(id) => None,
        _ => Some(click),
    }
}

/// Someone moved you to the voice room `to`, as `line` says: shown unless YAPP is in front,
/// which shows it itself. Do Not Disturb and turning notifications off don't hold it back:
/// your microphone may be about to open there.
pub fn moved(to: ChannelId, line: String, focused: bool) -> Option<Post> {
    let body = "Open YAPP to go back or leave voice.";
    of_your_seat(Tag::Moved(to), line, body, focused)
}

/// Someone disconnected you from the voice room `from`, as `line` says.
pub fn disconnected(from: ChannelId, line: String, focused: bool) -> Option<Post> {
    let body = "Open YAPP to join again.";
    of_your_seat(Tag::Disconnected(from), line, body, focused)
}

/// Your call doesn't hear you, and nobody saw you let go of what you asked a bot with. As for a
/// move, nothing holds it back: you may be talking to people who hear nothing.
pub fn not_heard(focused: bool) -> Option<Post> {
    let line = "The call doesn't hear you".to_owned();
    let body = "Press a key or click in YAPP to go on talking.";
    of_your_seat(Tag::NotHeard, line, body, focused)
}

/// Something changed how you are in voice: the window says so, unless you aren't looking
/// at it.
fn of_your_seat(tag: Tag, line: String, body: &str, focused: bool) -> Option<Post> {
    (!focused).then(|| {
        Post::Show(Notice {
            tag,
            title: line,
            body: body.into(),
            joins: None,
        })
    })
}

/// On a Mac asking for attention bounces the Dock icon: too much for every message, so
/// it's for calls only.
pub const DOCK: bool = cfg!(target_os = "macos");

/// Whether the app's button in the taskbar (or its icon in the `dock`) asks for you along
/// with `posts`: for a call, and for a message to you or a mention, while YAPP isn't in
/// front. What notifies nobody (Do Not Disturb, a muted conversation) isn't among them, and
/// where it's Focus, a notification is enough.
pub fn asks_for_attention(posts: &[Post], focused: bool, tone: Tone, dock: bool) -> bool {
    let asks = |post: &Post| match post {
        Post::Show(notice) => match notice.tag {
            Tag::Call(_) => true,
            Tag::Message(_) => !dock,
            Tag::Reminder { .. }
            | Tag::Event { .. }
            | Tag::Moved(_)
            | Tag::Disconnected(_)
            | Tag::Room(_)
            | Tag::NotHeard
            | Tag::StillHere => false,
        },
        Post::Dismiss(_) => false,
    };
    !focused && tone != Tone::Focus && posts.iter().any(asks)
}

/// What clicking the notification tagged `tag` (or its button `action`) asks for.
pub fn clicked(tag: &str, action: Option<&str>) -> Option<Click> {
    match (Tag::parse(tag)?, action) {
        (Tag::Message(ch) | Tag::Moved(ch) | Tag::Disconnected(ch) | Tag::Room(ch), None) => {
            Some(Click::Open(ch))
        }
        (Tag::Call(c), None) => Some(Click::ShowCall(c)),
        (Tag::StillHere | Tag::NotHeard, None) => Some(Click::Show),
        (Tag::Call(c), Some(ANSWER)) => Some(Click::Answer(c)),
        (Tag::Call(c), Some(DECLINE)) => Some(Click::Decline(c)),
        (Tag::Reminder { channel, message }, None) => Some(Click::Reminder { channel, message }),
        (Tag::Event { channel, message }, None) => Some(Click::Event { channel, message }),
        (Tag::Event { channel, message }, Some(button)) => Some(Click::JoinEvent {
            channel,
            message,
            said: said_by(button)?,
        }),
        (Tag::Room(room), Some(button)) => Some(Click::JoinRoom {
            room,
            said: said_by(button)?,
        }),
        _ => None,
    }
}

/// Turns arrivals and rings into notifications. Remembers what the connection caught up
/// on, how far each channel was looked at, and what it showed.
#[derive(Debug, Default)]
pub struct Notices {
    /// Per channel, the newest message the server had when this connection came online
    /// (`ClientHandle::caught_up_to`); `None` while offline. Up to there was caught up
    /// on connecting: a baseline, not news.
    caught_up: Option<BTreeMap<ChannelId, i64>>,
    /// The newest message looked at, per channel.
    seen: HashMap<ChannelId, i64>,
    /// When each conversation last showed a notification.
    shown_at: HashMap<ChannelId, Instant>,
    /// Conversations whose message notification may still be up.
    showing: HashSet<ChannelId>,
    /// Calls ringing you, as of the last look.
    ringing: BTreeSet<RingId>,
    /// Those that showed a notification.
    rings_shown: HashSet<RingId>,
    /// Reminders whose notification may still be up, and where each is.
    reminders_shown: HashMap<MessageId, ChannelId>,
    /// The same for events.
    events_shown: HashMap<MessageId, ChannelId>,
    /// The voice rooms you have a bell on.
    pub rooms: RoomBells,
}

impl Notices {
    /// The connection came online, the server having had up to `caught_up` in each
    /// channel then.
    pub fn online(&mut self, caught_up: BTreeMap<ChannelId, i64>) {
        self.caught_up = Some(caught_up);
    }

    /// The connection dropped: what it catches up on when back is no news.
    pub fn offline(&mut self) {
        self.caught_up = None;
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
        if let Some(newest) = new.iter().filter_map(|a| a.seq).max() {
            let seen = self.seen.entry(place.channel).or_insert(newest);
            *seen = (*seen).max(newest);
        }
        let Some(caught_up) = &self.caught_up else {
            return Vec::new();
        };
        // A channel that appeared after connecting had nothing to catch up on.
        let mark = caught_up.get(&place.channel).copied().unwrap_or(0);
        let looking = s.focused && s.open == Some(place.channel);
        if !s.prefs.messages() || s.dnd || looking {
            return Vec::new();
        }
        let due = new
            .iter()
            .filter(|a| a.seq.is_some_and(|seq| seq > mark) && deserves(place, a, s.me))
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
            joins: None,
        })]
    }

    /// The calls ringing you now: a notification for each that started ringing, and
    /// away with those that stopped.
    pub fn rings(&mut self, now: &[Ring], s: &Situation) -> Vec<Post> {
        let ringing: BTreeSet<RingId> = now.iter().map(|r| r.id).collect();
        let mut posts: Vec<Post> = (self.ringing.difference(&ringing))
            .filter(|id| self.rings_shown.remove(*id))
            .map(|id| Post::Dismiss(Tag::Call(*id)))
            .collect();
        let quiet = !s.prefs.rings() || s.dnd || s.focused;
        for ring in now.iter().filter(|r| !self.ringing.contains(&r.id)) {
            if quiet || ring.blocked {
                continue;
            }
            let (title, body) = text::ring(&ring.caller, ring.group.as_deref());
            self.rings_shown.insert(ring.id);
            posts.push(Post::Show(Notice {
                tag: Tag::Call(ring.id),
                title,
                body,
                joins: None,
            }));
        }
        self.ringing = ringing;
        posts
    }

    /// Reminders that came due (`due`, each told once) and those no longer due anywhere
    /// (`cleared`): a notification for each due one unless Do Not Disturb is on or
    /// notifications are off (the sidebar still counts it), and
    /// away with the cleared ones that showed.
    pub fn reminders(
        &mut self,
        due: &[DueReminder],
        cleared: &[MessageId],
        s: &Situation,
    ) -> Vec<Post> {
        let mut posts: Vec<Post> = (cleared.iter())
            .filter_map(|m| Some((*m, self.reminders_shown.remove(m)?)))
            .map(|(message, channel)| Post::Dismiss(Tag::Reminder { channel, message }))
            .collect();
        if s.dnd || !s.prefs.on {
            return posts;
        }
        for r in due {
            let (title, body) = text::reminder(&r.sender, &r.at, &r.content, s.prefs.previews);
            self.reminders_shown.insert(r.message, r.channel);
            posts.push(Post::Show(Notice {
                tag: Tag::Reminder {
                    channel: r.channel,
                    message: r.message,
                },
                title,
                body,
                joins: None,
            }));
        }
        posts
    }

    /// Events you answered that start soon (`due`, each told once) and those whose reminder
    /// is over anywhere (`cleared`), by the rules of [`Self::reminders`].
    pub fn events(&mut self, due: &[DueEvent], cleared: &[MessageId], s: &Situation) -> Vec<Post> {
        let mut posts: Vec<Post> = (cleared.iter())
            .filter_map(|m| Some((*m, self.events_shown.remove(m)?)))
            .map(|(message, channel)| Post::Dismiss(Tag::Event { channel, message }))
            .collect();
        if s.dnd || !s.prefs.on {
            return posts;
        }
        for e in due {
            let (title, body) = text::event(&e.name, e.started, &e.at, &e.when, s.prefs.previews);
            self.events_shown.insert(e.message, e.channel);
            posts.push(Post::Show(Notice {
                tag: Tag::Event {
                    channel: e.channel,
                    message: e.message,
                },
                title,
                body,
                joins: e.joins,
            }));
        }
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

/// A message for you: not yours or from someone you blocked, not sent silently (#165),
/// and in a conversation you haven't muted (muting one silences it all), or mentioning
/// you in a channel (muted or not).
fn deserves(place: &Place, a: &Arrival, me: UserId) -> bool {
    let for_you = match place.direct() {
        true => !place.muted,
        false => a.mentions_you,
    };
    is_news(a, me) && for_you
}

/// Not yours, from someone you blocked, a call's record, sent silently or seen already.
fn is_news(a: &Arrival, me: UserId) -> bool {
    let told = a.blocked || a.call_record || a.silent || a.in_sight;
    a.author != me && !told
}

/// Whether a screen reader says anything of what comes to the channel in front of you now
/// (`news_said.rs`): quiet where nothing notifies, but for looking at it.
pub fn says_news(s: &Situation, in_call: bool) -> bool {
    s.focused && !s.dnd && s.prefs.say_messages.now(in_call)
}

/// Whether it says `a`, which came to `place`: all that's news, and where you muted it only
/// what notifies all the same.
pub fn is_said(place: &Place, a: &Arrival, me: UserId) -> bool {
    match place.muted {
        true => deserves(place, a, me),
        false => is_news(a, me),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_and_messages_to_you_ask_for_attention_but_only_calls_in_the_dock() {
        let show = |tag| {
            vec![Post::Show(Notice {
                tag,
                title: "Bob".into(),
                body: "hi".into(),
                joins: None,
            })]
        };
        let ring = RingId {
            channel: ChannelId::new(),
            since_ms: 1,
        };
        let (call, message) = (show(Tag::Call(ring)), show(Tag::Message(ring.channel)));
        let asks = |posts: &[Post], dock| asks_for_attention(posts, false, Tone::Mixed, dock);
        assert!(asks(&call, false) && asks(&call, true));
        assert!(asks(&message, false));
        assert!(
            !asks(&message, true),
            "a bounce for every message is too much"
        );
        for posts in [&call, &message] {
            assert!(
                !asks_for_attention(posts, true, Tone::Mixed, false),
                "in front"
            );
            assert!(
                !asks_for_attention(posts, false, Tone::Focus, false),
                "in Focus"
            );
        }
        // A call that stopped, a move, and nothing at all.
        assert!(!asks(&[Post::Dismiss(Tag::Call(ring))], false));
        assert!(!asks(&show(Tag::Moved(ring.channel)), false));
        assert!(!asks(&show(Tag::Room(ring.channel)), false));
        assert!(!asks(&[], false));
    }

    #[test]
    fn being_moved_is_notified_unless_yapp_is_in_front() {
        let to = ChannelId::new();
        let line = || "Kim moved you from Lounge to Studio".to_owned();
        assert_eq!(moved(to, line(), true), None);
        let Some(Post::Show(notice)) = moved(to, line(), false) else {
            panic!("shown");
        };
        assert_eq!(notice.title, line());
        assert_eq!(clicked(&notice.tag.encode(), None), Some(Click::Open(to)));
    }

    #[test]
    fn being_disconnected_is_notified_unless_yapp_is_in_front() {
        let from = ChannelId::new();
        let line = || "Kim disconnected you from Lounge".to_owned();
        assert_eq!(disconnected(from, line(), true), None);
        let Some(Post::Show(notice)) = disconnected(from, line(), false) else {
            panic!("shown");
        };
        assert_eq!(notice.title, line());
        assert_eq!(clicked(&notice.tag.encode(), None), Some(Click::Open(from)));
    }

    #[test]
    fn not_being_heard_is_notified_unless_yapp_is_in_front() {
        assert_eq!(not_heard(true), None);
        let Some(Post::Show(notice)) = not_heard(false) else {
            panic!("shown");
        };
        assert_eq!(notice.title, "The call doesn't hear you");
        let click = clicked(&notice.tag.encode(), None).expect("a click");
        assert!(click == Click::Show && click.brings_back());
        assert_eq!(still_current(click, &[]), Some(Click::Show));
    }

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

    /// Bob's message `seq`.
    fn from_bob(seq: i64, text: &str) -> Arrival {
        Arrival {
            seq: Some(seq),
            author: bob(),
            sender: "Bob".into(),
            blocked: false,
            mentions_you: false,
            call_record: false,
            silent: false,
            in_sight: false,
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

    /// Online, every channel caught up to `seq`.
    fn mark(channels: &[u128], seq: i64) -> BTreeMap<ChannelId, i64> {
        channels.iter().map(|&n| (channel(n), seq)).collect()
    }

    /// Online with nothing to catch up on, the clock at `t0`.
    fn online() -> (Notices, Instant) {
        let mut n = Notices::default();
        n.online(BTreeMap::new());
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
    fn whats_read_out_is_quiet_where_a_notification_would_be() {
        let hi = || from_bob(1, "hi");
        let said = |place: &Place, a: Arrival| is_said(place, &a, me());
        for place in [general(), dm(1), group(2)] {
            assert!(said(&place, hi()), "{place:?}");
            let quiet = [
                Arrival {
                    author: me(),
                    ..hi()
                },
                Arrival {
                    blocked: true,
                    ..hi()
                },
                Arrival {
                    call_record: true,
                    ..hi()
                },
                Arrival {
                    silent: true,
                    ..hi()
                },
            ];
            for a in quiet {
                assert!(!said(&place, a.clone()), "{a:?}");
            }
            assert!(!said(&muted(place), hi()));
        }
        assert!(said(&muted(general()), mention(hi())));
        assert!(!said(&muted(group(2)), mention(hi())), "all of it is muted");
    }

    #[test]
    fn nothing_is_read_out_behind_another_window_or_under_do_not_disturb() {
        let here = Situation {
            focused: true,
            ..away()
        };
        assert!(says_news(&here, false));
        assert!(!says_news(&here, true), "in a call");
        assert!(!says_news(&away(), false));
        assert!(!says_news(&Situation { dnd: true, ..here }, false));
        let without_notifications = NotificationPrefs {
            on: false,
            ..here.prefs
        };
        let here = Situation {
            prefs: without_notifications,
            ..here
        };
        assert!(says_news(&here, false), "those are another choice");
    }

    #[test]
    fn a_direct_message_notifies_with_who_and_what() {
        let (mut n, t0) = online();
        let posts = n.messages(&dm(7), &[from_bob(3, "lunch?")], &away(), t0);
        assert_eq!(
            posts,
            vec![Post::Show(Notice {
                tag: Tag::Message(channel(7)),
                title: "Bob".into(),
                body: "lunch?".into(),
                joins: None,
            })]
        );
    }

    #[test]
    fn a_group_conversation_notifies_unless_muted() {
        let (mut n, t0) = online();
        let posts = n.messages(&group(7), &[from_bob(3, "hi all")], &away(), t0);
        assert_eq!(
            shown(&posts),
            [("Bob in Bob, Carol".into(), "hi all".into())]
        );
        let posts = n.messages(&muted(group(8)), &[from_bob(3, "hi")], &away(), t0);
        assert_eq!(posts, vec![], "muted");
        let posts = n.messages(&muted(dm(9)), &[from_bob(3, "hi")], &away(), t0);
        assert_eq!(posts, vec![], "a muted one-to-one");
    }

    #[test]
    fn a_channel_notifies_only_for_a_mention_which_gets_through_a_mute() {
        let (mut n, t0) = online();
        let chatter = n.messages(&general(), &[from_bob(3, "morning")], &away(), t0);
        assert_eq!(chatter, vec![], "chatter in a channel");
        let posts = n.messages(
            &muted(general()),
            &[mention(from_bob(4, "@me look"))],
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
            from_bob(9, "and more chatter"),
            mention(from_bob(8, "@me this one")),
            from_bob(7, "chatter"),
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
            n.messages(&dm(7), &[from_bob(3, "hi")], &looking, t0),
            vec![]
        );
        // In front, but another conversation open: it notifies.
        let elsewhere = Situation {
            open: Some(channel(8)),
            ..looking
        };
        let posts = n.messages(&dm(7), &[from_bob(4, "hi")], &elsewhere, t0);
        assert_eq!(shown(&posts).len(), 1);
        // Open but YAPP not in front: it notifies.
        let behind = Situation {
            focused: false,
            open: Some(channel(9)),
            ..away()
        };
        let posts = n.messages(&dm(9), &[from_bob(4, "hi")], &behind, t0);
        assert_eq!(shown(&posts).len(), 1);
    }

    #[test]
    fn never_for_your_own_messages_or_people_you_blocked() {
        let (mut n, t0) = online();
        let mine = Arrival {
            author: me(),
            ..from_bob(3, "sent from my phone")
        };
        assert_eq!(n.messages(&dm(7), &[mine], &away(), t0), vec![]);
        let blocked = Arrival {
            blocked: true,
            ..mention(from_bob(4, "@me hey"))
        };
        assert_eq!(n.messages(&dm(8), &[blocked], &away(), t0), vec![]);
    }

    #[test]
    fn not_for_a_reply_you_see_come_in_its_thread() {
        let (mut n, t0) = online();
        let reply = Arrival {
            in_sight: true,
            ..mention(from_bob(3, "@me here too"))
        };
        assert_eq!(n.messages(&dm(7), &[reply], &away(), t0), vec![]);
        let posts = n.messages(&dm(7), &[from_bob(4, "and here")], &away(), t0);
        assert_eq!(shown(&posts).len(), 1);
    }

    #[test]
    fn not_for_the_record_a_call_leaves() {
        let (mut n, t0) = online();
        let record = Arrival {
            call_record: true,
            ..from_bob(3, "Missed call")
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
        assert_eq!(n.messages(&dm(7), &[from_bob(3, "hi")], &dnd, t0), vec![]);
        let off = Situation {
            prefs: NotificationPrefs {
                on: false,
                ..NotificationPrefs::default()
            },
            ..away()
        };
        assert_eq!(n.messages(&dm(8), &[from_bob(3, "hi")], &off, t0), vec![]);
    }

    #[test]
    fn what_was_silenced_stays_silent_afterwards() {
        // Looked at under Do Not Disturb: not news once it's over.
        let (mut n, t0) = online();
        let dnd = Situation {
            dnd: true,
            ..away()
        };
        n.messages(&dm(7), &[from_bob(3, "hi")], &dnd, t0);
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
        let posts = n.messages(&dm(7), &[from_bob(3, "my PIN is 4321")], &private, t0);
        assert_eq!(shown(&posts), [("Bob".into(), "New message".into())]);
        let posts = n.messages(
            &general(),
            &[mention(from_bob(4, "@me my PIN is 4321"))],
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
            shown(&n.messages(&dm(7), &[from_bob(1, "a")], &s, t0)).len(),
            1
        );
        let burst = n.messages(&dm(7), &[from_bob(2, "b")], &s, after(t0, 1000));
        assert_eq!(burst, vec![]);
        // Another conversation isn't held back by it.
        let other = n.messages(&dm(8), &[from_bob(1, "c")], &s, after(t0, 1500));
        assert_eq!(shown(&other).len(), 1);
        let later = n.messages(&dm(7), &[from_bob(3, "d")], &s, after(t0, 6000));
        assert_eq!(
            later,
            vec![Post::Show(Notice {
                tag: Tag::Message(channel(7)),
                title: "Bob".into(),
                body: "d".into(),
                joins: None,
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
        assert_eq!(n.messages(&dm(7), &[from_bob(1, "old")], &s, t0), vec![]);
        // The server had up to 3 in each when this connection came online.
        n.online(mark(&[7, 8, 9], 3));
        // Sent while the app was closed, replayed now that it connected.
        let backlog = [from_bob(3, "while away"), from_bob(2, "earlier")];
        assert_eq!(n.messages(&dm(8), &backlog, &s, t0), vec![]);
        // Past the mark: it arrived live.
        let posts = n.messages(&dm(9), &[from_bob(4, "live")], &s, t0);
        assert_eq!(shown(&posts), [("Bob".into(), "live".into())]);
    }

    #[test]
    fn the_backlog_is_told_by_sequence_not_by_any_clock() {
        // The rules see no timestamps: however far this device's clock is off, ahead or
        // behind, a message is backlog exactly when the server had it on connecting.
        let mut n = Notices::default();
        let t0 = Instant::now();
        n.online(mark(&[7], 10));
        let backlog = n.messages(&dm(7), &[from_bob(10, "at the mark")], &away(), t0);
        assert_eq!(backlog, vec![]);
        let live = n.messages(&dm(7), &[from_bob(11, "just past it")], &away(), t0);
        assert_eq!(shown(&live).len(), 1);
    }

    #[test]
    fn a_channel_that_appeared_after_connecting_has_no_backlog() {
        let mut n = Notices::default();
        n.online(mark(&[7], 10));
        let posts = n.messages(
            &dm(8),
            &[from_bob(1, "hi, new here")],
            &away(),
            Instant::now(),
        );
        assert_eq!(shown(&posts).len(), 1);
    }

    #[test]
    fn a_message_without_a_place_in_the_channel_is_passed_over() {
        // Thread replies carry no channel seq: they neither notify here nor move what
        // was looked at.
        let (mut n, t0) = online();
        let unsequenced = Arrival {
            seq: None,
            ..from_bob(0, "in a thread")
        };
        assert_eq!(
            n.messages(&dm(7), std::slice::from_ref(&unsequenced), &away(), t0),
            vec![]
        );
        assert_eq!(n.after(channel(7), 0), 0);
        let posts = n.messages(&dm(7), &[unsequenced, from_bob(2, "hi")], &away(), t0);
        assert_eq!(shown(&posts), [("Bob".into(), "hi".into())]);
    }

    #[test]
    fn reconnecting_takes_a_fresh_mark() {
        let (mut n, t0) = online();
        let s = away();
        n.offline();
        assert_eq!(n.messages(&dm(7), &[from_bob(1, "hi")], &s, t0), vec![]);
        n.online(mark(&[8, 9], 5));
        let missed = n.messages(&dm(8), &[from_bob(5, "missed")], &s, t0);
        assert_eq!(missed, vec![], "sent while offline");
        let posts = n.messages(&dm(9), &[from_bob(6, "live")], &s, t0);
        assert_eq!(shown(&posts).len(), 1);
    }

    #[test]
    fn reading_a_conversation_takes_its_notification_away() {
        let (mut n, t0) = online();
        n.messages(&dm(7), &[from_bob(3, "hi")], &away(), t0);
        assert_eq!(
            n.read(channel(7)),
            vec![Post::Dismiss(Tag::Message(channel(7)))]
        );
        assert_eq!(n.read(channel(7)), vec![], "once");
        assert_eq!(n.read(channel(8)), vec![], "never shown");
    }

    #[test]
    fn a_message_sent_silently_never_notifies() {
        let (mut n, t0) = online();
        let quiet = |a: Arrival| Arrival { silent: true, ..a };
        let dm_posts = n.messages(&dm(7), &[quiet(from_bob(3, "hi"))], &away(), t0);
        assert_eq!(dm_posts, vec![], "a direct message");
        let m = quiet(mention(from_bob(4, "@me no rush")));
        assert_eq!(
            n.messages(&general(), &[m], &away(), t0),
            vec![],
            "a mention"
        );
        // An older one that deserves it still shows past the silent newest.
        let new = [
            quiet(mention(from_bob(6, "@me later"))),
            mention(from_bob(5, "@me now")),
        ];
        let posts = n.messages(&general(), &new, &away(), t0);
        assert_eq!(
            shown(&posts),
            [("Bob in #general (Acme)".into(), "@me now".into())]
        );
    }

    #[test]
    fn a_muted_conversation_is_silent_even_for_a_mention() {
        // Unlike a channel, where a mention gets through a mute.
        let (mut n, t0) = online();
        let m = mention(from_bob(3, "@me hey"));
        assert_eq!(
            n.messages(&muted(dm(7)), std::slice::from_ref(&m), &away(), t0),
            vec![]
        );
        assert_eq!(n.messages(&muted(group(8)), &[m], &away(), t0), vec![]);
    }

    /// The call ringing you in conversation `n`, started at `since` (ms).
    fn call(n: u128, since: i64) -> RingId {
        RingId {
            channel: channel(n),
            since_ms: since,
        }
    }

    fn ring(n: u128) -> Ring {
        Ring {
            id: call(n, 1000),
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
                tag: Tag::Call(call(7, 1000)),
                title: "Bob is calling you".into(),
                body: "Voice call".into(),
                joins: None,
            })]
        );
        assert_eq!(n.rings(&[ring(7)], &s), vec![], "still the same ring");
        assert_eq!(
            n.rings(&[], &s),
            vec![Post::Dismiss(Tag::Call(call(7, 1000)))]
        );
        assert_eq!(n.rings(&[], &s), vec![]);
    }

    #[test]
    fn another_call_in_the_same_conversation_replaces_the_last() {
        let mut n = Notices::default();
        let s = away();
        n.rings(&[ring(7)], &s);
        let again = Ring {
            id: call(7, 5000),
            ..ring(7)
        };
        let posts = n.rings(&[again], &s);
        assert_eq!(posts[0], Post::Dismiss(Tag::Call(call(7, 1000))));
        assert!(matches!(&posts[1], Post::Show(notice) if notice.tag == Tag::Call(call(7, 5000))));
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
        for tag in [Tag::Message(channel(7)), Tag::Call(call(8, 1234))] {
            assert_eq!(Tag::parse(&tag.encode()), Some(tag));
        }
        assert_eq!(Tag::parse("message:not-a-uuid"), None);
        assert_eq!(
            Tag::parse(&format!("call:{}", channel(8))),
            None,
            "no call id"
        );
        assert_eq!(Tag::parse("nonsense"), None);
        let msg = Tag::Message(channel(7)).encode();
        assert_eq!(clicked(&msg, None), Some(Click::Open(channel(7))));
        let c = call(8, 1234);
        let tag = Tag::Call(c).encode();
        assert_eq!(clicked(&tag, None), Some(Click::ShowCall(c)));
        assert_eq!(clicked(&tag, Some(ANSWER)), Some(Click::Answer(c)));
        assert_eq!(clicked(&tag, Some(DECLINE)), Some(Click::Decline(c)));
        assert_eq!(clicked(&tag, Some("other")), None);
        assert_eq!(
            clicked(&msg, Some(ANSWER)),
            None,
            "messages have no buttons"
        );
    }

    #[test]
    fn a_rooms_notification_opens_it_and_its_button_joins() {
        let tag = Tag::Room(channel(7));
        assert_eq!(Tag::parse(&tag.encode()), Some(tag));
        let tag = tag.encode();
        assert_eq!(clicked(&tag, None), Some(Click::Open(channel(7))));
        for (button, said) in JOINS {
            let room = channel(7);
            assert_eq!(
                clicked(&tag, Some(button)),
                Some(Click::JoinRoom { room, said })
            );
        }
        assert_eq!(clicked(&tag, Some(ANSWER)), None);
    }

    #[test]
    fn a_click_on_a_call_still_ringing_does_what_it_says() {
        let c = call(8, 1234);
        let now = [c];
        for click in [Click::ShowCall(c), Click::Answer(c), Click::Decline(c)] {
            assert_eq!(still_current(click, &now), Some(click));
        }
        let open = Click::Open(channel(7));
        assert_eq!(still_current(open, &[]), Some(open));
    }

    #[test]
    fn a_stale_answer_only_opens_the_conversation() {
        // The ring is over (an old notification left behind): answering would start a
        // new call that rings the other person.
        let c = call(8, 1234);
        assert_eq!(
            still_current(Click::Answer(c), &[]),
            Some(Click::Open(channel(8)))
        );
        assert_eq!(
            still_current(Click::ShowCall(c), &[]),
            Some(Click::Open(channel(8)))
        );
    }

    #[test]
    fn a_stale_decline_does_nothing() {
        assert_eq!(still_current(Click::Decline(call(8, 1234)), &[]), None);
    }

    #[test]
    fn a_click_for_an_earlier_call_in_a_conversation_ringing_again_is_stale() {
        let old = call(8, 1234);
        let now = [call(8, 9999)];
        assert_eq!(
            still_current(Click::Answer(old), &now),
            Some(Click::Open(channel(8)))
        );
        assert_eq!(still_current(Click::Decline(old), &now), None);
    }

    #[test]
    fn only_decline_leaves_yapp_behind() {
        let c = call(8, 1234);
        assert!(!Click::Decline(c).brings_back());
        assert!(Click::Answer(c).brings_back());
        assert!(Click::Open(channel(8)).brings_back());
    }

    fn due(n: u128) -> DueReminder {
        DueReminder {
            channel: channel(50),
            message: MessageId::from_uuid(id(n)),
            sender: "Bob".into(),
            at: general().at,
            content: Content {
                text: "the deploy plan".into(),
                ..Content::default()
            },
        }
    }

    #[test]
    fn a_reminder_shows_even_while_you_look_but_not_under_do_not_disturb() {
        let (mut n, _) = online();
        let looking = Situation {
            focused: true,
            open: Some(channel(50)),
            ..away()
        };
        let posts = n.reminders(&[due(1)], &[], &looking);
        assert_eq!(
            shown(&posts),
            [(
                "Reminder: Bob in #general (Acme)".to_owned(),
                "the deploy plan".to_owned()
            )]
        );
        let dnd = Situation {
            dnd: true,
            ..away()
        };
        assert!(n.reminders(&[due(2)], &[], &dnd).is_empty());
    }

    #[test]
    fn with_notifications_off_a_reminder_shows_nothing() {
        let (mut n, _) = online();
        let mut off = away();
        off.prefs.on = false;
        assert!(n.reminders(&[due(1)], &[], &off).is_empty());
    }

    #[test]
    fn a_reminder_cleared_anywhere_takes_its_notification_away() {
        let (mut n, _) = online();
        n.reminders(&[due(1)], &[], &away());
        let gone = MessageId::from_uuid(id(1));
        let posts = n.reminders(&[], &[gone, MessageId::from_uuid(id(2))], &away());
        assert_eq!(
            posts,
            [Post::Dismiss(Tag::Reminder {
                channel: channel(50),
                message: gone
            })],
            "only the one that showed"
        );
        assert!(n.reminders(&[], &[gone], &away()).is_empty(), "once");
    }

    #[test]
    fn a_reminder_without_previews_says_nothing_of_the_message() {
        let (mut n, _) = online();
        let mut quiet = away();
        quiet.prefs.previews = false;
        let posts = n.reminders(&[due(1)], &[], &quiet);
        assert_eq!(shown(&posts)[0].1, "A message you asked to be reminded of");
    }

    #[test]
    fn a_reminders_notification_opens_its_message() {
        let tag = Tag::Reminder {
            channel: channel(50),
            message: MessageId::from_uuid(id(7)),
        };
        assert_eq!(Tag::parse(&tag.encode()), Some(tag));
        let click = clicked(&tag.encode(), None).unwrap();
        assert_eq!(
            click,
            Click::Reminder {
                channel: channel(50),
                message: MessageId::from_uuid(id(7))
            }
        );
        assert_eq!(still_current(click, &[]), Some(click));
    }

    fn starting(n: u128) -> DueEvent {
        DueEvent {
            channel: channel(50),
            message: MessageId::from_uuid(id(n)),
            name: "Board games".into(),
            at: general().at,
            when: "Fri 8 January, 20:00–23:00".into(),
            started: false,
            joins: None,
        }
    }

    #[test]
    fn an_event_you_answered_is_told_like_a_reminder() {
        let (mut n, _) = online();
        let posts = n.events(&[starting(1)], &[], &away());
        assert_eq!(
            shown(&posts),
            [(
                "Coming up: Board games".to_owned(),
                "Fri 8 January, 20:00–23:00, in #general (Acme)".to_owned()
            )]
        );
        let gone = MessageId::from_uuid(id(1));
        let tag = Tag::Event {
            channel: channel(50),
            message: gone,
        };
        assert_eq!(n.events(&[], &[gone], &away()), [Post::Dismiss(tag)]);
        let dnd = Situation {
            dnd: true,
            ..away()
        };
        assert!(n.events(&[starting(2)], &[], &dnd).is_empty());
        let mut off = away();
        off.prefs.on = false;
        assert!(n.events(&[starting(3)], &[], &off).is_empty());
    }

    #[test]
    fn an_event_without_previews_isnt_named() {
        let (mut n, _) = online();
        let mut quiet = away();
        quiet.prefs.previews = false;
        let posts = n.events(&[starting(1)], &[], &quiet);
        let (title, body) = &shown(&posts)[0];
        assert!(
            !title.contains("Board") && !body.contains("general"),
            "{title} {body}"
        );
    }

    #[test]
    fn one_whose_maker_you_blocked_is_told_without_its_name_and_taken_away_again() {
        let (mut n, _) = online();
        let nameless = DueEvent {
            name: String::new(),
            ..starting(1)
        };
        assert_eq!(
            shown(&n.events(&[nameless], &[], &away())),
            [(
                "An event starts soon".to_owned(),
                "Fri 8 January, 20:00–23:00, in #general (Acme)".to_owned()
            )]
        );
        let gone = MessageId::from_uuid(id(1));
        assert_eq!(n.events(&[], &[gone], &away()).len(), 1);
    }

    #[test]
    fn one_told_of_after_its_start_is_on_now() {
        let (mut n, _) = online();
        let mut title = |name: &str| {
            let late = DueEvent {
                name: name.into(),
                started: true,
                ..starting(1)
            };
            shown(&n.events(&[late], &[], &away()))[0].0.clone()
        };
        assert_eq!(title("Board games"), "On now: Board games");
        assert_eq!(title(""), "An event is on now");
    }

    #[test]
    fn an_events_notification_opens_it() {
        let (channel, message) = (channel(50), MessageId::from_uuid(id(7)));
        let tag = Tag::Event { channel, message };
        assert_eq!(Tag::parse(&tag.encode()), Some(tag));
        let click = clicked(&tag.encode(), None).unwrap();
        assert_eq!(click, Click::Event { channel, message });
        assert_eq!(still_current(click, &[]), Some(click));
        for word in ["Join", "Join here", "Switch"] {
            let (id, said) = join_button(word).unwrap();
            let click = clicked(&tag.encode(), Some(id)).unwrap();
            let join = Click::JoinEvent {
                channel,
                message,
                said,
            };
            assert_eq!((click, said), (join, word));
            assert_eq!(still_current(click, &[]), Some(click));
            assert!(click.brings_back());
        }
        assert_eq!(clicked(&tag.encode(), Some("else")), None);
    }
}
