//! What a row of Activity says: who, what and where on one line, the message's first
//! words under it, and the whole as one sentence for a screen reader. What client-core
//! left out (words of someone you blocked, a message that isn't held here) is said in
//! neutral words, never as a gap that gives away why.

use gpui::SharedString;
use yapp_client_core::cache::MessageView;
use yapp_client_core::{InboxAbout, InboxPlace, InboxPlaceKind, InboxRow};
use yapp_protocol::http::{MessageDto, UserDto};
use yapp_protocol::inbox::InboxKind;

use crate::blocking::shown_name;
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
    pub(super) fn of(row: &InboxRow) -> Words {
        let (face, title, text) = about(&row.about);
        let in_thread = match &row.about {
            InboxAbout::Message(item) => only_in_thread(&item.message),
            InboxAbout::Reminder { reminder, .. } => only_in_thread(&reminder.message),
            _ => false,
        };
        let place = match &row.about {
            InboxAbout::Conversation { .. } => None,
            InboxAbout::Reports { name, .. } => Some(format!("in {name}")),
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

fn about(about: &InboxAbout) -> (Face, String, String) {
    let person = |user: &UserDto| Face::Person(user.clone());
    match about {
        InboxAbout::Message(item) => {
            let m = &item.message;
            let who = shown_name(&m.author);
            let title = match item.kind {
                InboxKind::Reply => format!("{who} replied to you"),
                InboxKind::EventMoved => "An event has a new time".into(),
                InboxKind::EventCancelled => "An event was cancelled".into(),
                InboxKind::EventRemoved => "An event you were going to was removed".into(),
                InboxKind::Mention | InboxKind::Unknown => format!("{who} mentioned you"),
            };
            (person(&m.author), title, words_of(m))
        }
        InboxAbout::Reminder { reminder, .. } => {
            let m = &reminder.message;
            let text = format!("{}: {}", shown_name(&m.author), words_of(m));
            (Face::Icon(Icon::Pending), "Reminder due".into(), text)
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
    }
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

fn only_in_thread(m: &MessageDto) -> bool {
    m.seq.is_none() && m.thread_root.is_some()
}

fn words_of(m: &MessageDto) -> String {
    first_words(&m.body, m.attachments.len(), m.gif.is_some())
}

fn held_words(m: &MessageView) -> String {
    match m.deleted {
        true => DELETED.into(),
        false => first_words(&m.body, m.attachments.len(), m.gif.is_some()),
    }
}

fn first_words(body: &str, files: usize, gif: bool) -> String {
    match (body.trim().is_empty(), files, gif) {
        (true, 0, false) => WORDLESS.into(),
        _ => preview(body, files, gif),
    }
}

fn counted(n: u32, one: &str, many: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}
