//! "Restart to update", from the notice, from Settings and from ⌘K.
//!
//! It never comes in a call or a share, nor while one starts: pressed then, it comes once
//! that's over, and can be taken back until it does. Signing out takes it back: it would cut off
//! deleting what's kept here. Your drafts are saved first. If that takes long it says so, and
//! can go without. How far it is, [`Updates`](crate::updates::Updates) keeps and both places
//! show.

use gpui::{Context, Window};

use crate::confirm::asks::Unsent;
use crate::settings::SettingsTab;
use crate::settings::find::Found;
use crate::shell::Shell;
use crate::sidebar::Sits;
use crate::updates::{self, AFTER_A_CALL, RestartPress, SLOW_AFTER};

#[cfg(test)]
mod tests;

/// Why a restart that nobody just pressed for left `unsent` alone.
fn held_back_by(unsent: Unsent) -> &'static str {
    if unsent.voice {
        "YAPP didn't restart: your voice message isn't sent yet."
    } else if unsent.files {
        "YAPP didn't restart: what you attached to a message isn't sent yet."
    } else {
        "YAPP didn't restart: what you wrote in Docs isn't saved yet."
    }
}

impl Shell {
    /// The restart's button was pressed, and offered `press`.
    pub(crate) fn restart_pressed(
        &mut self,
        press: RestartPress,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match press {
            // What it said a moment ago may not hold any more: the call is looked at again.
            RestartPress::Now | RestartPress::WhenCallEnds => self.ask_to_restart(window, cx),
            RestartPress::Anyway => {
                self.before_quitting(window, cx, |this, cx| this.restart_now(cx));
            }
            RestartPress::TakeBack => self.no_restart(cx),
        }
    }

    /// Take back the restart that was asked for, if one was.
    pub(crate) fn no_restart(&mut self, cx: &mut Context<Self>) {
        if let Some(updates) = updates::updates(cx) {
            updates.update(cx, |u, cx| {
                u.take_back_restart();
                cx.notify();
            });
        }
    }

    /// "Restart to update" from ⌘K. What comes of it has to be seen somewhere.
    pub(crate) fn restart_from_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The notice is in the sidebar, and a full page's list is there instead.
        let unseen = self.sidebar_is() == Sits::Away || self.has_full_page();
        let restart = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if unseen {
                this.open_setting(Found::on(SettingsTab::About, "Updates"), window, cx);
            }
            this.ask_to_restart(window, cx);
        };
        match self.settings_page() {
            // They ask by themselves.
            Some(_) => restart(self, window, cx),
            // What isn't copied would go with the page, and with YAPP.
            None => self.once_nothing_is_lost(window, cx, restart),
        }
    }

    /// Restart, or once the call is over. It asks first if something would be lost.
    fn ask_to_restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.restart_has_to_wait() {
            return self.restart_later(cx);
        }
        self.before_quitting(window, cx, |this, cx| this.restart_to_update(cx));
    }

    /// Whether a restart would cut a call or a share, or one that's just starting. Or the
    /// question whether the account is to be deleted, which may end in signing out.
    pub(crate) fn restart_has_to_wait(&self) -> bool {
        updates::restart_has_to_wait(&self.client)
            || self.voice_jobs > 0
            || self.leaving.is_asking()
    }

    /// Restart once the call is over.
    fn restart_later(&mut self, cx: &mut Context<Self>) {
        if self.signing_out {
            return;
        }
        if let Some(updates) = updates::updates(cx) {
            updates.update(cx, |u, cx| {
                u.restart_when_call_ends();
                cx.notify();
            });
        }
    }

    /// A call or a share may have started or ended.
    pub(crate) fn restart_may_wait(&mut self, cx: &mut Context<Self>) {
        if let Some(updates) = updates::updates(cx).filter(|_| !self.signing_out) {
            let waits = self.restart_has_to_wait();
            let due = updates.update(cx, |u, cx| {
                if u.call_goes_on(waits) {
                    cx.notify();
                }
                u.restart_is_due()
            });
            if due {
                self.restart_after_the_call(cx);
            }
        }
        self.redraw_modal(cx);
    }

    /// The call is over, and a restart waited for that. A moment later, if it still is: going
    /// over to another room, or being called back, isn't the end.
    fn restart_after_the_call(&mut self, cx: &mut Context<Self>) {
        let Some(updates) = updates::updates(cx) else {
            return;
        };
        let waits = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AFTER_A_CALL).await;
                let ringing = this.update(cx, |this, cx| {
                    let ringing = !this.client.incoming_calls().is_empty();
                    if !ringing {
                        this.restart_by_itself(cx);
                    }
                    ringing
                });
                if !matches!(ringing, Ok(true)) {
                    break;
                }
            }
        });
        updates.update(cx, |u, _| u.restart_is_on_its_way([waits]));
    }

    /// The restart that waited for the call, with nobody there to ask: over something that
    /// isn't sent it doesn't come.
    fn restart_by_itself(&mut self, cx: &mut Context<Self>) {
        if self.signing_out {
            return;
        }
        if self.restart_has_to_wait() {
            return self.restart_later(cx);
        }
        match self.unsent(cx) {
            unsent if unsent == Unsent::default() => self.restart_to_update(cx),
            unsent => self.hold_restart_back(unsent, cx),
        }
    }

    /// Save the drafts, then restart. What isn't sent now may go: it was asked about.
    fn restart_to_update(&mut self, cx: &mut Context<Self>) {
        if self.signing_out {
            return;
        }
        if self.restart_has_to_wait() {
            return self.restart_later(cx);
        }
        let Some(updates) = updates::updates(cx) else {
            return;
        };
        // One restart, however often it's clicked.
        let begins = updates.update(cx, |u, cx| {
            cx.notify();
            u.begin_restart()
        });
        if !begins {
            return;
        }
        let may_go = self.unsent(cx);
        self.keep_drafts_now(cx);
        let saved = self.drafts.flush();
        let restarts = cx.spawn(async move |this, cx| {
            let _ = saved.await;
            let _ = this.update(cx, |this, cx| match this.unsent(cx) {
                // Begun while the drafts were being saved.
                new if new.goes_beyond(may_go) => this.hold_restart_back(new, cx),
                _ => this.restart_now(cx),
            });
        });
        let watched = updates.downgrade();
        let says_so = cx.spawn(async move |_, cx| {
            cx.background_executor().timer(SLOW_AFTER).await;
            let _ = watched.update(cx, |u, cx| {
                u.saving_takes_long();
                cx.notify();
            });
        });
        updates.update(cx, |u, _| u.restart_is_on_its_way([restarts, says_so]));
    }

    /// Restart, whether or not the drafts are saved.
    fn restart_now(&mut self, cx: &mut Context<Self>) {
        if self.signing_out {
            return;
        }
        if self.restart_has_to_wait() {
            return self.restart_later(cx);
        }
        if let Some(updates) = updates::updates(cx) {
            updates.update(cx, |u, cx| u.restart(cx));
        }
    }

    /// Don't restart, because of what's `unsent`, and say so.
    fn hold_restart_back(&mut self, unsent: Unsent, cx: &mut Context<Self>) {
        if let Some(updates) = updates::updates(cx) {
            updates.update(cx, |u, cx| {
                u.restart_failed(held_back_by(unsent).into());
                cx.notify();
            });
        }
    }
}
