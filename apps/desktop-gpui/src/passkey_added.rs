//! "A passkey was added. Was this you?": what your other devices ask when one is added to
//! your account (T97), so nobody adds one to stay in unseen. Asked once on each device,
//! when its window is in front; one that was away or closed asks when it's back, and one
//! just signed in asks about the last days' too. So the words are calm, and say which one
//! and since when.

use gpui::{Context, Window};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_protocol::passkeys::PasskeyDto;

use crate::confirm::{Ask, Confirmation};
use crate::settings::SettingsTab;
use crate::settings::day;
use crate::settings::find::Found;
use crate::shell::Shell;

/// Enter, perhaps typed before the question was seen, only shows them.
fn was_this_you(added: &[PasskeyDto], now: OffsetDateTime, tz: &TimeZone) -> Ask {
    let each: Vec<String> = (added.iter())
        .map(|p| format!("“{}” was added {}.", p.name, since(p.created_at, now, tz)))
        .collect();
    let (title, rest) = match added.len() {
        0 | 1 => (
            "A passkey was added. Was this you?",
            "It signs in to your account without your password. If it was you, there's \
             nothing to do. If not, remove it, then change your password.",
        ),
        _ => (
            "Passkeys were added. Was this you?",
            "They sign in to your account without your password. If it was you, there's \
             nothing to do. If not, remove the ones you don't know, then change your \
             password.",
        ),
    };
    Ask {
        title: title.into(),
        detail: format!("{} {rest}", each.join(" ")),
        action: "Show my passkeys",
    }
}

/// "today", "yesterday", "2 days ago" or "on 22 Dec 2026".
pub(crate) fn since(at: OffsetDateTime, now: OffsetDateTime, tz: &TimeZone) -> String {
    let date = |at: OffsetDateTime| {
        let at = jiff::Timestamp::from_second(at.unix_timestamp()).ok()?;
        Some(at.to_zoned(tz.clone()).date())
    };
    let days = date(at)
        .zip(date(now))
        .and_then(|(at, now)| Some(at.until(now).ok()?.get_days()));
    match days {
        Some(..=0) => "today".into(),
        Some(1) => "yesterday".into(),
        Some(days @ 2..=7) => format!("{days} days ago"),
        _ => format!("on {}", day(tz, at)),
    }
}

impl Shell {
    /// Ask about what may let somebody else into the account, a recovery code first, if this
    /// window can be seen and no other question is open: then it waits for that one, and
    /// until you no longer try out a role, as Settings changes neither meanwhile.
    pub(crate) fn ask_was_this_you(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let seen = self.window_active && self.confirming.is_none();
        if !seen || self.client.is_trying_out() {
            return;
        }
        self.ask_about_recovery_code(window, cx);
        if self.confirming.is_none() {
            self.ask_about_added_passkey(window, cx);
        }
    }

    fn ask_about_added_passkey(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let added = self.client.take_passkeys_added();
        if added.is_empty() {
            return;
        }
        let ask = was_this_you(&added, OffsetDateTime::now_utc(), &self.tz);
        let show = Confirmation::new(ask, cx, |this: &mut Self, window, cx| {
            let passkeys = Found::on(SettingsTab::Account, "Passkeys");
            this.open_setting(passkeys, window, cx)
        });
        self.ask(show, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui::TestAppContext;
    use yapp_domain::PasskeyId;

    use super::*;
    use crate::confirm::Answer;
    use crate::form::testing::offline_client;

    fn passkey(name: &str, created_at: OffsetDateTime) -> PasskeyDto {
        PasskeyDto {
            id: PasskeyId::new(),
            name: name.into(),
            created_at,
            last_used_at: None,
            works: true,
        }
    }

    fn another() -> Ask {
        Ask {
            title: "Another question".into(),
            detail: "Answered first.".into(),
            action: "Yes",
        }
    }

    #[test]
    fn it_says_which_and_since_when() {
        let tz = TimeZone::UTC;
        let now = time::macros::datetime!(2026-12-22 09:00 UTC);
        let before = |hours| now - time::Duration::hours(hours);
        for (hours, said) in [
            (-1, "today"),
            (8, "today"),
            (10, "yesterday"),
            (32, "yesterday"),
            (34, "2 days ago"),
            (48, "2 days ago"),
            (71, "3 days ago"),
            (24 * 6, "6 days ago"),
            (24 * 9, "on 13 Dec 2026"),
        ] {
            assert_eq!(since(before(hours), now, &tz), said, "{hours} hours");
        }
        let two = [passkey("Desk", before(48)), passkey("Key", before(1))];
        let one = was_this_you(&two[..1], now, &tz).detail;
        assert!(one.starts_with("“Desk” was added 2 days ago. It signs in"));
        let both = was_this_you(&two, now, &tz).detail;
        assert!(both.starts_with("“Desk” was added 2 days ago. “Key” was added today. They"));
    }

    #[gpui::test]
    fn its_asked_once_when_the_window_is_in_front(cx: &mut TestAppContext) {
        let (rt, client, _dir) = offline_client();
        let (handle, held) = (crate::job::Jobs::on(rt.handle()), client.clone());
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell::new(handle, client, false, None, Rc::default(), window, cx)
        });
        let added = passkey("Passkey", OffsetDateTime::UNIX_EPOCH);
        held.pretend_passkeys(true, Some(vec![added]));
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.window_active = false;
                s.ask_was_this_you(window, cx);
                assert!(s.confirming.is_none(), "nobody would see it");
                s.window_active = true;
                let other = Confirmation::new(another(), cx, |_: &mut Shell, _, _| {});
                s.ask(other, window, cx);
                s.ask_was_this_you(window, cx);
                s.answered(Answer::No, window, cx);
                assert!(s.confirming.is_none());
                s.ask_was_this_you(window, cx);
                assert!(s.confirming.is_some(), "it waited for the other question");
                s.answered(Answer::Yes, window, cx);
                s.ask_was_this_you(window, cx);
                assert!(s.confirming.is_none(), "once");
            })
        });
        cx.run_until_parked();
        let shown = cx.update(|_, cx| shell.read(cx).settings_panel().is_some());
        assert!(shown, "their passkeys");
    }

    /// Added while the app was closed, and opened behind another window: it's asked when
    /// this one comes to the front, not before.
    #[gpui::test]
    fn one_from_before_it_opened_is_asked_about_on_coming_to_the_front(cx: &mut TestAppContext) {
        let (rt, client, _dir) = offline_client();
        let mut old_address = passkey("Desk", OffsetDateTime::UNIX_EPOCH);
        old_address.works = false;
        client.pretend_passkeys(true, Some(vec![old_address]));
        let handle = crate::job::Jobs::on(rt.handle());
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell::new(handle, client, false, None, Rc::default(), window, cx)
        });
        let asked = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                let active = window.is_window_active();
                (active, shell.read(cx).confirming.is_some())
            })
        };
        assert_eq!(asked(cx), (false, false));
        cx.update(|window, _| window.activate_window());
        assert_eq!(asked(cx), (true, true));
    }
}
