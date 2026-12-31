//! "A recovery code was made for you. Did you ask for it?": what your devices ask when whoever
//! runs the server made a code that lets someone into your account (#847). They make one
//! for a person who asks them, and that may have been somebody else. Asked once on each
//! device, as a passkey added elsewhere is (`passkey_added.rs`), used or not: so on the
//! device that got back in with it too, and the words fit both.

use gpui::{Context, Window};
use jiff::tz::TimeZone;
use time::OffsetDateTime;

use crate::confirm::{Ask, Confirmation};
use crate::passkey_added::since;
use crate::settings::SettingsTab;
use crate::settings::find::Found;
use crate::shell::Shell;

/// Enter, perhaps typed before the question was seen, only shows where to change it.
fn did_you_ask(made: OffsetDateTime, now: OffsetDateTime, tz: &TimeZone) -> Ask {
    Ask {
        title: "A recovery code was made for you. Did you ask for it?".into(),
        detail: format!(
            "Whoever runs this server made it {}, to let you back in without your password. \
             If you asked, there's nothing to do. If not, change your password now, which ends \
             the code, and tell them somebody else asked.\n\n\
             Don't know your password? Sign out and use one of your own recovery codes under \
             \"Forgot password?\", which ends it too, or tell whoever runs the server.",
            since(made, now, tz)
        ),
        action: "Change my password",
    }
}

impl Shell {
    /// Ask, if there's one to ask about; [`Shell::ask_was_this_you`] says when.
    pub(crate) fn ask_about_recovery_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(made) = self.client.take_recovery_code_made() else {
            return;
        };
        let ask = did_you_ask(made, OffsetDateTime::now_utc(), &self.tz);
        let show = Confirmation::new(ask, cx, |this: &mut Self, window, cx| {
            let password = Found::on(SettingsTab::Account, "Change password");
            this.open_setting(password, window, cx)
        });
        self.ask(show, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui::{TestAppContext, px, size};

    use super::*;
    use crate::a11y_tree;
    use crate::confirm::Answer;
    use crate::form::testing::offline_client;

    #[test]
    fn it_says_who_made_it_when_and_what_to_do() {
        let now = time::macros::datetime!(2026-12-28 09:00 UTC);
        let ask = did_you_ask(now - time::Duration::hours(10), now, &TimeZone::UTC);
        for said in ["runs this server", "yesterday", "change your password"] {
            assert!(ask.detail.contains(said), "{said}: {}", ask.detail);
        }
        // Nor does everyone know the password that ends it.
        let (_, unknown) = ask.detail.split_once("Don't know your password?").unwrap();
        for said in [
            "your own recovery codes",
            "Forgot password?",
            "tell whoever runs",
        ] {
            assert!(unknown.contains(said), "{said}: {unknown}");
        }
    }

    #[gpui::test]
    fn its_asked_once_and_leads_to_the_password(cx: &mut TestAppContext) {
        let (rt, client, _dir) = offline_client();
        let (handle, held) = (crate::job::Jobs::on(rt.handle()), client.clone());
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell::new(handle, client, false, None, Rc::default(), window, cx)
        });
        let made = OffsetDateTime::now_utc();
        held.pretend_recovery_code_made(made);
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.window_active = false;
                s.ask_was_this_you(window, cx);
                assert!(s.confirming.is_none(), "nobody would see it");
                s.window_active = true;
                s.ask_was_this_you(window, cx);
                assert!(s.confirming.is_some());
            })
        });
        cx.run_until_parked();
        assert!(a11y_tree::tree(cx).has("Button", "Change my password"));
        // Its words are many: the buttons are in sight in the smallest window too.
        cx.simulate_resize(size(px(crate::NARROWEST_WINDOW), px(400.0)));
        cx.run_until_parked();
        let yes = cx.debug_bounds("confirm-yes").expect("the button");
        assert!(yes.bottom() < px(400.0), "{yes:?}");
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.answered(Answer::Yes, window, cx);
                s.ask_was_this_you(window, cx);
                assert!(s.confirming.is_none(), "once");
            })
        });
        cx.run_until_parked();
        let shown = cx.update(|_, cx| shell.read(cx).settings_panel().is_some());
        assert!(shown, "where the password is changed");
    }
}
