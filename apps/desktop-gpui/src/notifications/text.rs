//! What a notification says: who wrote where (the title) and a short preview of the
//! message (the body). Pure, so the wording is tested; nothing here posts anything.

use unicode_segmentation::UnicodeSegmentation as _;

use crate::channel_events::words::coming_up;
use crate::room_row::all_of;

/// What a message carries, as far as its preview goes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Content {
    /// The text as sent (mentions are `@username` in it already).
    pub text: String,
    pub gif: bool,
    /// The files sent with it, stickers included, in words (`files_said`).
    pub files: Option<String>,
}

/// Where a message was written, as a notification names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Where {
    /// A one-to-one conversation: the sender's name is enough.
    Direct,
    /// A group conversation, by its people's names.
    Group(String),
    /// A workspace channel.
    Channel { name: String, workspace: String },
}

/// The longest preview, in characters as people count them (graphemes).
pub const PREVIEW_MAX: usize = 120;

/// The title: who wrote, and where.
pub fn title(sender: &str, place: &Where) -> String {
    match place {
        Where::Direct => sender.to_owned(),
        Where::Group(people) => format!("{sender} in {people}"),
        Where::Channel { name, workspace } => format!("{sender} in #{name} ({workspace})"),
    }
}

/// The body: a short preview of the message, or, with previews off, only what kind of
/// message it is (never anything it says).
pub fn body(content: &Content, mentions_you: bool, previews: bool) -> String {
    if !previews {
        let kind = if mentions_you {
            "Mentioned you"
        } else {
            "New message"
        };
        return kind.to_owned();
    }
    let line = content
        .text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if !line.is_empty() {
        return cut(&line, PREVIEW_MAX);
    }
    match content {
        Content { gif: true, .. } => "GIF".to_owned(),
        Content {
            files: Some(files), ..
        } => files.clone(),
        Content { files: None, .. } => "New message".to_owned(),
    }
}

/// `line` cut to `max` graphemes, with `…` when something was cut.
fn cut(line: &str, max: usize) -> String {
    match line.grapheme_indices(true).nth(max) {
        Some((at, _)) => format!("{}…", line[..at].trim_end()),
        None => line.to_owned(),
    }
}

/// Those called `names` came into the voice room `room`: the title.
pub fn in_room(names: &[String], room: &str) -> String {
    let are = if names.len() == 1 { "is" } else { "are" };
    format!("{} {are} in {room}", all_of(names))
}

/// A reminder of yours that came due: the title and the body. With previews off, the
/// body says only that it's a reminder, never what the message says.
pub fn reminder(
    sender: &str,
    place: &Where,
    content: &Content,
    previews: bool,
) -> (String, String) {
    let title = format!("Reminder: {}", title(sender, place));
    let body = match previews {
        true => body(content, false, true),
        false => "A message you asked to be reminded of".to_owned(),
    };
    (title, body)
}

/// An event you answered that starts soon, or has `started`: the title and the body. With
/// previews off, neither what it's called nor where it is. `name` is empty if you blocked
/// its maker.
pub fn event(
    name: &str,
    started: bool,
    place: &Where,
    when: &str,
    previews: bool,
) -> (String, String) {
    if !previews {
        return (coming_up("", started), when.to_owned());
    }
    let body = match place {
        Where::Direct => when.to_owned(),
        Where::Group(people) => format!("{when}, in {people}"),
        Where::Channel { name, workspace } => format!("{when}, in #{name} ({workspace})"),
    };
    (coming_up(name, started), body)
}

/// A call ringing you: the title and the body.
pub fn ring(caller: &str, group: Option<&str>) -> (String, String) {
    let body = match group {
        Some(people) => format!("In {people}"),
        None => "Voice call".to_owned(),
    };
    (format!("{caller} is calling you"), body)
}

/// A body as sent to a freedesktop notification server, which may read `<b>`, `<a>` and
/// `<img>` in it: message text must stay text.
pub fn escape_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn says(text: &str) -> Content {
        Content {
            text: text.into(),
            ..Content::default()
        }
    }

    #[test]
    fn the_title_names_the_sender_and_where() {
        assert_eq!(title("Bob", &Where::Direct), "Bob");
        assert_eq!(
            title("Bob", &Where::Group("Bob, Carol".into())),
            "Bob in Bob, Carol"
        );
        let general = Where::Channel {
            name: "general".into(),
            workspace: "Acme".into(),
        };
        assert_eq!(title("Bob", &general), "Bob in #general (Acme)");
    }

    #[test]
    fn a_preview_is_the_text_on_one_line() {
        assert_eq!(
            body(&says("hi @carol, lunch?"), false, true),
            "hi @carol, lunch?"
        );
        assert_eq!(
            body(&says("  first line\n\nsecond\tline  "), false, true),
            "first line second line"
        );
    }

    #[test]
    fn a_long_preview_is_cut_at_a_whole_character() {
        let long = "ab".repeat(100);
        let cut = body(&says(&long), false, true);
        assert_eq!(cut.chars().count(), PREVIEW_MAX + 1);
        assert!(cut.ends_with('…'));
        // A family emoji is one character to people: never split it.
        let family = "👨‍👩‍👧".repeat(PREVIEW_MAX + 5);
        let cut = body(&says(&family), false, true);
        assert!(cut.trim_end_matches('…').ends_with("👨‍👩‍👧"));
        let exact = "x".repeat(PREVIEW_MAX);
        assert_eq!(body(&says(&exact), false, true), exact, "nothing to cut");
    }

    #[test]
    fn a_message_without_text_says_what_it_is() {
        let gif = Content {
            gif: true,
            ..Content::default()
        };
        assert_eq!(body(&gif, false, true), "GIF");
        let photo = Content {
            files: Some("Photo".into()),
            ..Content::default()
        };
        assert_eq!(body(&photo, false, true), "Photo");
        assert_eq!(body(&photo, false, false), "New message", "previews off");
        assert_eq!(body(&photo, true, false), "Mentioned you");
        assert_eq!(body(&says("  "), false, true), "New message");
    }

    #[test]
    fn with_previews_off_nothing_the_message_says_shows() {
        let secret = Content {
            text: "the launch code is 1234".into(),
            files: Some("salaries 2027.xlsx".into()),
            ..Content::default()
        };
        assert_eq!(body(&secret, false, false), "New message");
        assert_eq!(body(&secret, true, false), "Mentioned you");
        let gif = Content {
            gif: true,
            ..Content::default()
        };
        assert_eq!(body(&gif, false, false), "New message");
    }

    #[test]
    fn a_call_says_who_is_calling() {
        assert_eq!(
            ring("Bob", None),
            ("Bob is calling you".to_owned(), "Voice call".to_owned())
        );
        assert_eq!(
            ring("Bob", Some("Bob, Carol")),
            ("Bob is calling you".to_owned(), "In Bob, Carol".to_owned())
        );
    }

    #[test]
    fn markup_in_names_and_messages_stays_text_for_freedesktop_servers() {
        assert_eq!(
            escape_markup(r#"<image src="x"/>Bob & co"#),
            "&lt;image src=&quot;x&quot;/&gt;Bob &amp; co"
        );
        assert_eq!(
            escape_markup("</text><action content='x'/>"),
            "&lt;/text&gt;&lt;action content=&apos;x&apos;/&gt;"
        );
        assert_eq!(escape_markup("plain words, 100%"), "plain words, 100%");
    }
}
