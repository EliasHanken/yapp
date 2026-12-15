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
            Post::Show(notice) => out.show(system_notification(notice)),
            Post::Dismiss(tag) => out.dismiss(&tag.encode()),
        }
    }
}

/// The notice as GPUI posts it: a call gets its buttons.
fn system_notification(notice: rules::Notice) -> SystemNotification {
    let actions = match notice.tag {
        Tag::Call(_) => [(ANSWER, "Answer"), (DECLINE, "Decline")]
            .into_iter()
            .map(|(id, label)| SystemNotificationAction {
                id: SharedString::new_static(id),
                label: SharedString::new_static(label),
            })
            .collect(),
        Tag::Message(_) => Vec::new(),
    };
    // A freedesktop server may read markup in the body; message text must stay text.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    let body = text::escape_markup(&notice.body);
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let body = notice.body;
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
    use rules::Notice;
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
            vec![Post::Show(notice(Tag::Call(ch), "Voice call"))],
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
        deliver(vec![Post::Dismiss(Tag::Call(ch))], &mut out);
        assert_eq!(out.dismissed, [Tag::Call(ch).encode()]);
        assert!(out.shown.is_empty());
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    #[test]
    fn on_linux_the_body_goes_out_as_text_not_markup() {
        let mut out = Fake::default();
        let ch = ChannelId::new();
        deliver(
            vec![Post::Show(notice(Tag::Message(ch), "<b>x</b>"))],
            &mut out,
        );
        assert_eq!(out.shown[0].body.as_ref(), "&lt;b&gt;x&lt;/b&gt;");
    }
}
