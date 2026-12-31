//! What a row of For you says: who, what and where on one line, the message's first
//! words under it, and the whole as one sentence for a screen reader. What client-core
//! left out (words of someone you blocked, a message that isn't held here) is said in
//! neutral words, never as a gap that gives away why.

use gpui::SharedString;
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_client_core::cache::MessageView;
use yapp_client_core::{InboxAbout, InboxPlace, InboxPlaceKind, InboxRow};
use yapp_protocol::channel_events::EventDto;
use yapp_protocol::http::{AttachmentDto, MessageDto, UserDto};
use yapp_protocol::inbox::{InboxItemDto, InboxKind};
use yapp_protocol::reminders::ReminderDto;

use crate::blocking::shown_name;
use crate::channel_events::words as event_words;
use crate::icons::Icon;
use crate::people::conversation_name;
use crate::replies::preview;
use crate::thread_summary::DELETED;

/// Of a row that no longer needs you while you were on the page: done or read somewhere
/// else, or gone. It doesn't say which.
pub(super) const GONE: &str = "No longer needs you";
/// Of a message without words to show.
const WORDLESS: &str = "Open it to see it";
/// Of a conversation whose newest message isn't held here.
const NOT_HELD: &str = "Open it to read what's new";
/// Of an event that moved.
const EVENT_MOVED: &str = "Open it to say whether you’re still coming";
/// Of an event someone took away.
const EVENT_GONE: &str = "There’s nothing you need to do";
/// Of a thread whose first message can't be shown.
const NO_ROOT: &str = "Its first message isn't shown here";

/// What stands at the start of a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Face {
    Person(UserDto),
    Icon(Icon),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Words {
    pub(super) face: Face,
    /// "Mira mentioned you".
    pub(super) title: SharedString,
    /// "in # design, Acme".
    pub(super) place: Option<SharedString>,
    /// The message's first words, or what to do about the row.
    pub(super) text: SharedString,
}

impl Words {
    /// What `row` says at `now`; `later`: it's of what comes later today.
    pub(super) fn of(row: &InboxRow, later: bool, now: OffsetDateTime) -> Words {
        let (face, title, text) = match &row.about {
            InboxAbout::Reminder { reminder, .. } if later => reminds(reminder, "Reminder"),
            InboxAbout::Event { event, .. } if later => comes(event, row.at),
            about_it => about(about_it, now),
        };
        let in_thread = match &row.about {
            InboxAbout::Message(item) => only_in_thread(&item.message),
            InboxAbout::Reminder { reminder, .. } => only_in_thread(&reminder.message),
            _ => false,
        };
        let place = match &row.about {
            InboxAbout::Conversation { .. } => None,
            InboxAbout::Reports { name, .. } => Some(format!("in {name}")),
            InboxAbout::DocMention { mention, workspace } => {
                Some(format!("in {}, {workspace}", mention.title))
            }
            _ => row
                .place
                .as_deref()
                .map(|place| place_words(place, in_thread)),
        };
        Words {
            face,
            title: title.into(),
            place: place.map(Into::into),
            text: text.into(),
        }
    }

    /// Of `from`'s friend request once it's over: `said` is what became of it.
    pub(super) fn of_answered(from: &UserDto, said: String) -> Words {
        Words {
            face: Face::Person(from.clone()),
            title: format!("{} wanted to be friends", shown_name(from)).into(),
            place: None,
            text: said.into(),
        }
    }

    /// The place on a line of its own: "# design, Acme".
    pub(super) fn place_alone(&self) -> Option<SharedString> {
        let place = self.place.as_ref()?;
        Some(place.strip_prefix("in ").unwrap_or(place).to_owned().into())
    }

    /// The row as one sentence, `when` it came as said aloud: "New: Mira mentioned you
    /// in # design, Acme, 5 minutes ago. Can you pick the cover?"
    pub(super) fn spoken(&self, new: bool, when: Option<&str>) -> String {
        let mut said = match new {
            true => format!("New: {}", self.title),
            false => self.title.to_string(),
        };
        if let Some(place) = &self.place {
            said.push(' ');
            said.push_str(place);
        }
        if let Some(when) = when {
            said.push_str(", ");
            said.push_str(when);
        }
        format!("{said}. {}", self.text)
    }
}

fn about(about: &InboxAbout, now: OffsetDateTime) -> (Face, String, String) {
    let person = |user: &UserDto| Face::Person(user.clone());
    match about {
        InboxAbout::Message(item) if item.event_at.is_some() => event_news(item, now),
        InboxAbout::Message(item) => {
            let m = &item.message;
            let who = shown_name(&m.author);
            let title = match item.kind {
                InboxKind::Reply => format!("{who} replied to you"),
                _ => format!("{who} mentioned you"),
            };
            (person(&m.author), title, words_of(m))
        }
        InboxAbout::Reminder { reminder, .. } => reminds(reminder, "Reminder due"),
        InboxAbout::Event { event, .. } => {
            let tz = TimeZone::system();
            let when = (event.dates.first())
                .map(|date| event_words::when(date, event.minutes, now, &tz))
                .unwrap_or_default();
            let text = match event_words::yours(event.mine.as_ref()) {
                Some(yours) => format!("{when} · {yours}"),
                None => when,
            };
            (
                Face::Icon(Icon::Calendar),
                event_words::coming_up(&event.name, event_words::has_started(event, now)),
                text,
            )
        }
        InboxAbout::Conversation {
            with,
            unread,
            latest,
            ..
        } => {
            let new = counted(*unread, "new message", "new messages");
            let text = latest.as_deref().map_or(NOT_HELD.into(), held_words);
            (person(with), format!("{} · {new}", shown_name(with)), text)
        }
        InboxAbout::MessageRequest { from, .. } => (
            person(from),
            format!("{} wants to message you", shown_name(from)),
            "Read it on the Requests page first".into(),
        ),
        InboxAbout::FriendRequest { from } => (
            person(from),
            format!("{} wants to be friends", shown_name(from)),
            "Answer on the Requests page".into(),
        ),
        InboxAbout::Requests { count } => (
            Face::Icon(Icon::Message),
            format!("{} waiting", counted(*count, "request", "requests")),
            "People who want to message you or be friends".into(),
        ),
        InboxAbout::Reports { open, .. } => (
            Face::Icon(Icon::Report),
            counted(*open, "open report", "open reports"),
            "Waiting for a moderator".into(),
        ),
        InboxAbout::Thread {
            about,
            replies,
            yours,
            ..
        } => {
            let new = counted(*replies, "new reply", "new replies");
            let title = match yours {
                true => format!("{new} to your message"),
                false => format!("{new} in a thread you follow"),
            };
            let text = match about.as_deref() {
                None => NO_ROOT.into(),
                Some(root) if *yours || root.deleted => held_words(root),
                Some(root) => format!("{}: {}", shown_name(&root.author), held_words(root)),
            };
            (Face::Icon(Icon::Thread), title, text)
        }
        InboxAbout::DocMention { mention, .. } => {
            let by = mention.by.as_ref();
            let who = by.map_or("Someone", |by| shown_name(by));
            let title = match mention.thread {
                Some(_) => format!("{who} mentioned you in a comment"),
                None => format!("{who} mentioned you"),
            };
            let face = by.map_or(Face::Icon(Icon::Book), person);
            (face, title, first_words(&mention.line, &[], false))
        }
    }
}

fn reminds(reminder: &ReminderDto, title: &str) -> (Face, String, String) {
    let m = &reminder.message;
    let text = format!("{}: {}", shown_name(&m.author), words_of(m));
    (Face::Icon(Icon::Pending), title.into(), text)
}

/// An event you said you're coming to, which starts `at`.
fn comes(event: &EventDto, at: Option<OffsetDateTime>) -> (Face, String, String) {
    let date = event.dates.iter().find(|date| Some(date.starts_at) == at);
    let text = match date.map_or(0, |date| date.going_count) {
        0 | 1 => "You said you’re going".to_owned(),
        n => format!("You said you’re going · {n} people are"),
    };
    (Face::Icon(Icon::Calendar), event.name.clone(), text)
}

/// News of an event you had answered: which one, and what became of it.
/// Nobody's face: it's the event's news, not its maker's words.
fn event_news(item: &InboxItemDto, now: OffsetDateTime) -> (Face, String, String) {
    let tz = TimeZone::system();
    let at = (item.event_at).map_or_else(String::new, |at| event_words::moment(at, now, &tz));
    let event = item.message.event.as_deref();
    let name = event.map_or("An event", |e| e.name.as_str());
    let (title, text) = match item.kind {
        InboxKind::EventMoved => (format!("{name} moved to {at}"), EVENT_MOVED.to_owned()),
        InboxKind::EventCancelled => (format!("{name} is cancelled"), format!("It was {at}")),
        InboxKind::EventRemoved => (
            format!("An event you were going to on {at} was removed"),
            EVENT_GONE.to_owned(),
        ),
        InboxKind::Mention | InboxKind::Reply | InboxKind::Unknown => {
            (format!("{name} changed"), at)
        }
    };
    (Face::Icon(Icon::Calendar), title, text)
}

/// "in # design, Acme", "in a thread in # design, Acme", "in Tom, Ida".
fn place_words(place: &InboxPlace, in_thread: bool) -> String {
    let place = match &place.kind {
        InboxPlaceKind::Channel {
            name,
            workspace_name,
            ..
        } => format!("in # {name}, {workspace_name}"),
        InboxPlaceKind::Conversation(others) => format!("in {}", conversation_name(others)),
    };
    match in_thread {
        true => format!("in a thread {place}"),
        false => place,
    }
}

/// How long ago that is, in as few words as do at the end of a row: "now", "5 min", "3 h", "Mon"
/// within the week, then "24 Dec".
pub(super) fn since(ms: i64, now_ms: i64, tz: &TimeZone) -> String {
    let minutes = (now_ms - ms).max(0) / 60_000;
    let on = |says: &str| {
        let at = jiff::Timestamp::from_millisecond(ms).unwrap_or_default();
        at.to_zoned(tz.clone()).strftime(says).to_string()
    };
    match minutes {
        0 => "now".to_owned(),
        m if m < 60 => format!("{m} min"),
        m if m < 24 * 60 => format!("{} h", m / 60),
        m if m < 6 * 24 * 60 => on("%a"),
        m if m < 300 * 24 * 60 => on("%-d %b"),
        _ => on("%-d %b %Y"),
    }
}

fn only_in_thread(m: &MessageDto) -> bool {
    m.seq.is_none() && m.thread_root.is_some()
}

fn words_of(m: &MessageDto) -> String {
    first_words(&m.body, &m.attachments, m.gif.is_some())
}

fn held_words(m: &MessageView) -> String {
    match m.deleted {
        true => DELETED.into(),
        false => first_words(&m.body, &m.attachments, m.gif.is_some()),
    }
}

fn first_words(body: &str, files: &[AttachmentDto], gif: bool) -> String {
    match (body.trim().is_empty(), files, gif) {
        (true, [], false) => WORDLESS.into(),
        _ => preview(body, files, gif),
    }
}

fn counted(n: u32, one: &str, many: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}
