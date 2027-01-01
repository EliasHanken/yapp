//! System notifications: a message for you or a call ringing you while you aren't
//! looking. Which ones ([`rules`]), what they say ([`text`]), and posting them through
//! GPUI's notification support ([`Notifier`]): UNUserNotificationCenter on macOS (only
//! from an app bundle; permission is asked with the first notification), toasts on
//! Windows (under the AppUserModelID set in `main`), and the freedesktop D-Bus service
//! on Linux.

use gpui::{App, SharedString, SystemNotification, SystemNotificationAction};
use yapp_client_core::AccountKey;

pub(crate) mod hooks;
pub mod room_bells;
pub mod rules;
#[cfg(test)]
mod shell_tests;
pub mod text;

pub use rules::Notices;
use rules::{ANSWER, Click, DECLINE, Post, Tag, join_button};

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

/// `tag` as the system gets it: with whose it is, or a server that hands out the same ids
/// would replace another's notification, take it away or have its click.
fn system_tag(whose: AccountKey, tag: Tag) -> String {
    format!("{whose}/{}", tag.encode())
}

/// Whose notification was pressed (an [`AccountKey`], written), and what that asks for.
/// Nothing for one that a YAPP before 0.0.16 left behind: it doesn't say whose it is.
pub fn pressed<'a>(system_tag: &'a str, action: Option<&str>) -> Option<(&'a str, Click)> {
    let (whose, tag) = system_tag.split_once('/')?;
    Some((whose, rules::clicked(tag, action)?))
}

/// Carry out what the rules decided for the account `whose`.
pub fn deliver(whose: AccountKey, posts: Vec<Post>, out: &mut impl Notifier) {
    for post in posts {
        match post {
            Post::Show(notice) => out.show(system_notification(whose, notice, READS_MARKUP)),
            Post::Dismiss(tag) => out.dismiss(&system_tag(whose, tag)),
        }
    }
}

/// The notice as GPUI posts it, with its buttons: a call's, and what joins an event's voice
/// channel or a room you have a bell on.
fn system_notification(
    whose: AccountKey,
    notice: rules::Notice,
    reads_markup: bool,
) -> SystemNotification {
    let buttons = match notice.tag {
        Tag::Call(_) => vec![(ANSWER, "Answer"), (DECLINE, "Decline")],
        Tag::Event { .. } | Tag::Room(_) => {
            (notice.joins.and_then(join_button)).into_iter().collect()
        }
        Tag::Message(_)
        | Tag::Reminder { .. }
        | Tag::Moved(_)
        | Tag::Disconnected(_)
        | Tag::NotHeard
        | Tag::StillHere => Vec::new(),
    };
    let actions = (buttons.into_iter())
        .map(|(id, label)| SystemNotificationAction {
            id: SharedString::new_static(id),
            label: SharedString::new_static(label),
        })
        .collect();
    // Message text is other people's: it must stay text. (The summary is plain text
    // to a freedesktop server already.)
    let body = match reads_markup {
        true => text::escape_markup(&notice.body),
        false => notice.body,
    };
    SystemNotification {
        tag: system_tag(whose, notice.tag).into(),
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

    fn ida() -> AccountKey {
        crate::equal_ids_tests::keys()[0]
    }

    fn notice(tag: Tag, body: &str) -> Notice {
        Notice {
            tag,
            title: "Bob".into(),
            body: body.into(),
            joins: None,
        }
    }

    #[test]
    fn a_message_shows_without_buttons_under_its_conversations_tag() {
        let ch = ChannelId::new();
        let mut out = Fake::default();
        let posts = vec![Post::Show(notice(Tag::Message(ch), "hi"))];
        deliver(ida(), posts, &mut out);
        assert_eq!(
            out.shown,
            [SystemNotification {
                tag: system_tag(ida(), Tag::Message(ch)).into(),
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
            ida(),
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
    fn an_event_offers_join_only_while_theres_a_way_in() {
        let tag = Tag::Event {
            channel: ChannelId::new(),
            message: yapp_domain::MessageId::new(),
        };
        let mut out = Fake::default();
        for joins in [Some("Join"), Some("Switch"), None] {
            let notice = Notice {
                joins,
                ..notice(tag, "Fri 8 January")
            };
            deliver(ida(), vec![Post::Show(notice)], &mut out);
        }
        let labels = |n: &SystemNotification| -> Vec<String> {
            n.actions.iter().map(|a| a.label.to_string()).collect()
        };
        assert_eq!(labels(&out.shown[0]), ["Join"]);
        assert_eq!(
            labels(&out.shown[1]),
            ["Switch"],
            "it takes you out of a call"
        );
        assert!(labels(&out.shown[2]).is_empty());
    }

    #[test]
    fn a_room_with_a_bell_offers_join_to_those_who_may() {
        let mut out = Fake::default();
        for joins in [Some("Switch"), None] {
            let notice = Notice {
                joins,
                ..notice(Tag::Room(ChannelId::new()), "Home")
            };
            deliver(ida(), vec![Post::Show(notice)], &mut out);
        }
        assert_eq!(out.shown[0].actions[0].label.as_ref(), "Switch");
        assert!(out.shown[1].actions.is_empty());
    }

    #[test]
    fn taking_one_away_names_its_tag() {
        let ch = ChannelId::new();
        let mut out = Fake::default();
        deliver(
            ida(),
            vec![Post::Dismiss(Tag::Call(RingId {
                channel: ch,
                since_ms: 1,
            }))],
            &mut out,
        );
        assert_eq!(
            out.dismissed,
            [system_tag(
                ida(),
                Tag::Call(RingId {
                    channel: ch,
                    since_ms: 1
                })
            )]
        );
        assert!(out.shown.is_empty());
    }

    fn crafted() -> Notice {
        Notice {
            tag: Tag::Message(ChannelId::new()),
            title: r#"<image src="x"/>Bob & co"#.into(),
            body: "</text><action content='x'/>".into(),
            joins: None,
        }
    }

    #[test]
    fn for_a_server_that_reads_markup_message_text_stays_text() {
        let n = system_notification(ida(), crafted(), true);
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
        let n = system_notification(ida(), crafted(), false);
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
