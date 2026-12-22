//! "A passkey was added. Was this you?": what your other devices ask when one is added to
//! your account (T97), so nobody adds one to stay in unseen. Asked once on each device,
//! when its window is in front; one that was away or closed asks when it's back.

use gpui::{Context, Window};

use crate::confirm::{Ask, Confirmation};
use crate::settings::SettingsTab;
use crate::settings::find::Found;
use crate::shell::Shell;

/// Enter, perhaps typed before the question was seen, only shows them.
fn was_this_you() -> Ask {
    Ask {
        title: "A passkey was added. Was this you?".into(),
        detail: "It signs in to your account without your password. If it wasn't you, remove \
                 it, then change your password. If it was, there's nothing to do."
            .into(),
        action: "Show my passkeys",
    }
}

impl Shell {
    /// Ask, if one was added elsewhere, this window can be seen and no other question is
    /// open: then it waits for that one.
    pub(crate) fn ask_about_added_passkey(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let seen = self.window_active && self.confirming.is_none();
        if !seen || !self.client.take_passkey_added() {
            return;
        }
        let show = Confirmation::new(was_this_you(), cx, |this: &mut Self, window, cx| {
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
    use time::OffsetDateTime;
    use yapp_domain::PasskeyId;
    use yapp_protocol::passkeys::PasskeyDto;

    use super::*;
    use crate::confirm::Answer;
    use crate::form::testing::offline_client;

    #[gpui::test]
    fn its_asked_once_when_the_window_is_in_front(cx: &mut TestAppContext) {
        let (rt, client, _dir) = offline_client();
        let (handle, held) = (rt.handle().clone(), client.clone());
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell::new(handle, client, false, None, Rc::default(), window, cx)
        });
        let added = PasskeyDto {
            id: PasskeyId::new(),
            name: "Passkey".into(),
            created_at: OffsetDateTime::UNIX_EPOCH,
            last_used_at: None,
            works: true,
        };
        held.pretend_passkeys(true, Some(vec![added]));
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.window_active = false;
                s.ask_about_added_passkey(window, cx);
                assert!(s.confirming.is_none(), "nobody would see it");
                s.window_active = true;
                let other = Confirmation::new(was_this_you(), cx, |_: &mut Shell, _, _| {});
                s.ask(other, window, cx);
                s.ask_about_added_passkey(window, cx);
                s.answered(Answer::No, window, cx);
                assert!(s.confirming.is_none());
                s.ask_about_added_passkey(window, cx);
                assert!(s.confirming.is_some(), "it waited for the other question");
                s.answered(Answer::Yes, window, cx);
                s.ask_about_added_passkey(window, cx);
                assert!(s.confirming.is_none(), "once");
            })
        });
        cx.run_until_parked();
        let shown = cx.update(|_, cx| shell.read(cx).settings_panel().is_some());
        assert!(shown, "their passkeys");
    }
}
