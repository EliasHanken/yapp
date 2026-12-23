//! System notifications: a message for you or a call ringing you while you aren't
//! looking. Which ones ([`rules`]), what they say ([`text`]), and posting them through
//! GPUI's notification support ([`Notifier`]): UNUserNotificationCenter on macOS (only
//! from an app bundle; permission is asked with the first notification), toasts on
//! Windows (under the AppUserModelID set in `main`), and the freedesktop D-Bus service
//! on Linux.

use gpui::{App, SharedString, SystemNotification, SystemNotificationAction};

mod hooks;
pub mod rules;
pub mod text;

pub use rules::Notices;
use rules::{ANSWER, DECLINE, Post, Tag};

/// The Windows AppUserModelID and the name the system shows for the app.
pub const APP_ID: &str = "YAPP.Desktop";
pub const APP_NAME: &str = "YAPP";

/// Whether the system's notification server reads markup in a notification's body: the
/// freedesktop ones may (the summary is plain text). Windows gets text nodes
/// (GPUI builds the toast's XML with `SetInnerText`) and macOS plain strings.
const READS_MARKUP: bool = cfg!(any(target_os = "linux", target_os = "freebsd"));

/// Where notifications go: the system, or a fake in tests.
pub trait Notifier {
    fn show(&mut self, notification: SystemNotification);
    fn dismiss(&mut self, tag: &str);
}

impl Notifier for App {
    fn show(&mut self, notification: SystemNotification) {
        self.show_system_notification(notification);
    }

    fn dismiss(&mut self, tag: &str) {
        // Best effort, and it carries on if the task is dropped.
        drop(self.dismiss_system_notification(tag));
    }
}

/// Carry out what the rules decided.
pub fn deliver(posts: Vec<Post>, out: &mut impl Notifier) {
    for post in posts {
        match post {
            Post::Show(notice) => out.show(system_notification(notice, READS_MARKUP)),
            Post::Dismiss(tag) => out.dismiss(&tag.encode()),
        }
    }
}

/// The notice as GPUI posts it: a call gets its buttons.
fn system_notification(notice: rules::Notice, reads_markup: bool) -> SystemNotification {
    let actions = match notice.tag {
        Tag::Call(_) => [(ANSWER, "Answer"), (DECLINE, "Decline")]
            .into_iter()
            .map(|(id, label)| SystemNotificationAction {
                id: SharedString::new_static(id),
                label: SharedString::new_static(label),
            })
            .collect(),
        Tag::Message(_)
        | Tag::Reminder { .. }
        | Tag::Event { .. }
        | Tag::Moved(_)
        | Tag::Disconnected(_) => Vec::new(),
    };
    // Message text is other people's: it must stay text. (The summary is plain text
    // to a freedesktop server already.)
    let body = match reads_markup {
        true => text::escape_markup(&notice.body),
        false => notice.body,
    };
    SystemNotification {
        tag: notice.tag.encode().into(),
        title: notice.title.into(),
        body: body.into(),
        actions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rules::{Notice, RingId};
    use yapp_domain::ChannelId;

    #[derive(Default)]
    struct Fake {
        shown: Vec<SystemNotification>,
        dismissed: Vec<String>,
    }

    impl Notifier for Fake {
        fn show(&mut self, notification: SystemNotification) {
            self.shown.push(notification);
        }

        fn dismiss(&mut self, tag: &str) {
            self.dismissed.push(tag.to_owned());
        }
    }

    fn notice(tag: Tag, body: &str) -> Notice {
        Notice {
            tag,
            title: "Bob".into(),
            body: body.into(),
        }
    }

    #[test]
    fn a_message_shows_without_buttons_under_its_conversations_tag() {
        let ch = ChannelId::new();
        let mut out = Fake::default();
        deliver(vec![Post::Show(notice(Tag::Message(ch), "hi"))], &mut out);
        assert_eq!(
            out.shown,
            [SystemNotification {
                tag: Tag::Message(ch).encode().into(),
                title: "Bob".into(),
                body: "hi".into(),
                actions: vec![],
            }]
        );
    }

    #[test]
    fn a_call_offers_answer_and_decline() {
        let ch = ChannelId::new();
        let mut out = Fake::default();
        deliver(
            vec![Post::Show(notice(
                Tag::Call(RingId {
                    channel: ch,
                    since_ms: 1,
                }),
                "Voice call",
            ))],
            &mut out,
        );
        let ids: Vec<&str> = out.shown[0].actions.iter().map(|a| a.id.as_ref()).collect();
        let labels: Vec<&str> = (out.shown[0].actions.iter())
            .map(|a| a.label.as_ref())
            .collect();
        assert_eq!(ids, [ANSWER, DECLINE]);
        assert_eq!(labels, ["Answer", "Decline"]);
    }

    #[test]
    fn taking_one_away_names_its_tag() {
        let ch = ChannelId::new();
        let mut out = Fake::default();
        deliver(
            vec![Post::Dismiss(Tag::Call(RingId {
                channel: ch,
                since_ms: 1,
            }))],
            &mut out,
        );
        assert_eq!(
            out.dismissed,
            [Tag::Call(RingId {
                channel: ch,
                since_ms: 1
            })
            .encode()]
        );
        assert!(out.shown.is_empty());
    }

    fn crafted() -> Notice {
        Notice {
            tag: Tag::Message(ChannelId::new()),
            title: r#"<image src="x"/>Bob & co"#.into(),
            body: "</text><action content='x'/>".into(),
        }
    }

    #[test]
    fn for_a_server_that_reads_markup_message_text_stays_text() {
        let n = system_notification(crafted(), true);
        // The freedesktop summary is plain text already: escaping it would show `&amp;`.
        assert_eq!(n.title.as_ref(), r#"<image src="x"/>Bob & co"#);
        assert_eq!(
            n.body.as_ref(),
            "&lt;/text&gt;&lt;action content=&apos;x&apos;/&gt;"
        );
    }

    #[test]
    fn elsewhere_text_goes_out_as_is() {
        // macOS takes plain strings, and GPUI builds Windows' toast XML node by node
        // (`SetInnerText`), so escaping there would show `&amp;` on screen.
        let n = system_notification(crafted(), false);
        assert_eq!(n.title.as_ref(), r#"<image src="x"/>Bob & co"#);
        assert_eq!(n.body.as_ref(), "</text><action content='x'/>");
    }

    #[test]
    fn only_freedesktop_servers_get_escaped_text() {
        assert_eq!(
            READS_MARKUP,
            cfg!(any(target_os = "linux", target_os = "freebsd"))
        );
    }
}
