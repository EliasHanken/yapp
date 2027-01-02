//! Settings › Account › Recovery codes (beta slice 4): how many are left, and "Make new
//! codes" (with the password), which shows the new ones once (`recovery_sheet`). They
//! replace the old ones only once "I saved them" reaches the server; until then, and if
//! the app quits first, the old ones keep working.

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _,
};

use super::{SettingsPanel, section};
use crate::errors;
use crate::form;
use crate::recovery_sheet::{CodesDone, RecoverySheet};
use crate::remote::Remote;
use crate::shell::input_colors;
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::note::note;
use crate::ui::problem::{outcome, problem};
use crate::ui::waiting::loading;

pub(super) struct RecoveryCodesState {
    /// Codes left; `None` from a server that makes none.
    left: Remote<Option<u8>>,
    pub(super) password: Entity<TextInput>,
    busy: bool,
    note: Option<Result<String, String>>,
    /// New codes, shown once until "I saved them".
    sheet: Option<(Entity<RecoverySheet>, Subscription)>,
}

impl RecoveryCodesState {
    pub(super) fn new(theme: &Theme, cx: &mut Context<SettingsPanel>) -> RecoveryCodesState {
        let colors = input_colors(theme);
        RecoveryCodesState {
            left: Remote::Loading,
            password: cx.new(|cx| TextInput::new("Your password", colors, cx).masked()),
            busy: false,
            note: None,
            sheet: None,
        }
    }
}

/// What Settings says once the new codes' sheet is done.
fn codes_done_note(done: CodesDone) -> Result<String, String> {
    match done {
        CodesDone::Saved => Ok("New codes saved. The old ones no longer work.".into()),
        CodesDone::Expired | CodesDone::Later => Err(
            "Those codes weren't saved in time, so they don't work; your old ones still \
             do. Make new ones to try again."
                .into(),
        ),
    }
}

/// What changing the password says: that new codes are needed, if none work now (the
/// change ends the old ones, on a server that does), and that `still` bots and webhooks go on.
pub(super) fn password_changed_note(codes_needed: Option<bool>, still: usize) -> String {
    let mut changed = "Password changed. Your other devices were signed out.".to_owned();
    if still > 0 {
        changed.push_str(
            " Bots and webhooks you made go on: they're listed below, where you can end them.",
        );
    }
    match codes_needed {
        Some(true) => format!(
            "{changed} Recovery codes you saved before no longer work: make new ones below, \
             or you'd have no way back in if you forget this password."
        ),
        _ => changed,
    }
}

/// Whether the account has no saved recovery codes: Settings › Account gets a quiet dot
/// (after the one time the app asked, `codes_step`).
pub(super) fn needs_codes(left: &Remote<Option<u8>>) -> bool {
    matches!(left, Remote::Loaded(Some(0)))
}

impl RecoveryCodesState {
    #[cfg(test)]
    pub(super) fn pretend_left(&mut self, left: Remote<Option<u8>>) {
        self.left = left;
    }

    pub(super) fn needs_codes(&self) -> bool {
        needs_codes(&self.left)
    }
}

impl SettingsPanel {
    pub(super) fn load_codes_left(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.account().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let left = Remote::from_result(job.await.map(|r| r.map(|a| a.recovery_codes_left)));
            let _ = this.update(cx, |this, cx| {
                this.recovery.left = left;
                cx.notify();
            });
        }));
    }

    /// The password changed: count the codes again, and drop new ones still shown, which
    /// ended unsaved with the old.
    pub(super) fn password_changed_codes(
        &mut self,
        codes_needed: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        if codes_needed == Some(true) {
            self.recovery.sheet = None;
            self.recovery.note = None;
        }
        self.load_codes_left(cx);
    }

    pub(super) fn make_new_codes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.recovery.busy {
            return;
        }
        let password = self.recovery.password.read(cx).text().to_owned();
        if password.is_empty() {
            self.recovery.note = Some(Err("Enter your password to make new codes.".into()));
            cx.notify();
            return;
        }
        self.recovery.busy = true;
        self.recovery.note = None;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.new_recovery_codes(&password).await });
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = match job.await {
                Ok(r) => r.map_err(|e| errors::user_message(&e, "the server")),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.recovery.busy = false;
                this.recovery
                    .password
                    .update(cx, |p, cx| p.clear(window, cx));
                match result {
                    Ok(codes) => {
                        let (theme, rt, client) =
                            (this.theme, this.rt.clone(), this.client.clone());
                        let sheet = cx.new(|cx| RecoverySheet::new(codes, client, rt, theme, cx));
                        let sub = cx.subscribe(&sheet, |this, _, done: &CodesDone, cx| {
                            this.recovery.sheet = None;
                            this.recovery.note = Some(codes_done_note(*done));
                            this.load_codes_left(cx);
                            cx.notify();
                        });
                        this.recovery.sheet = Some((sheet, sub));
                    }
                    Err(e) => this.recovery.note = Some(Err(e)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn render_recovery(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let state = &self.recovery;
        if let Some((sheet, _)) = &state.sheet {
            return section(&t, "Recovery codes").child(sheet.clone());
        }
        let left = match &state.left {
            Remote::Loading => div().id("recovery-loading").child(loading("Loading…", &t)),
            Remote::Failed(e) => problem(e.clone(), &t),
            Remote::Loaded(None) => note("This server doesn't make recovery codes.", &t),
            Remote::Loaded(Some(0)) => note(
                "None left. Make new ones so you can set a new password if you forget it.",
                &t,
            ),
            Remote::Loaded(Some(n)) => note(
                format!("{n} left. Each sets a new password once, if you forget yours."),
                &t,
            ),
        };
        let went = state.note.clone().map(|r| outcome(r, &t));
        let offered = matches!(state.left, Remote::Loaded(Some(_)));
        let label = if state.busy {
            "Making…"
        } else {
            "Make new codes"
        };
        section(&t, "Recovery codes")
            .child(left)
            .when(offered, |d| {
                d.child(form::field("Password", &state.password, &t, window, cx))
                    .child(div().flex().child(
                        button::secondary_button("new-recovery-codes", label, &t).on_click(
                            cx.listener(|this, _, window, cx| this.make_new_codes(window, cx)),
                        ),
                    ))
            })
            .children(went)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_the_password_says_when_new_codes_are_needed() {
        let note = password_changed_note(Some(true), 0);
        assert!(note.contains("no longer work") && note.contains("make new ones"));
        // Codes that still work (an older server), or a server that didn't say.
        for unknown in [Some(false), None] {
            assert!(!password_changed_note(unknown, 0).contains("codes"));
        }
        assert!(!note.contains("webhooks"));
        for codes in [Some(true), None] {
            assert!(password_changed_note(codes, 2).contains("Bots and webhooks you made go on"));
        }
    }

    #[test]
    fn the_account_tab_has_a_dot_while_no_codes_are_saved() {
        assert!(needs_codes(&Remote::Loaded(Some(0))));
        assert!(!needs_codes(&Remote::Loaded(Some(3))));
        assert!(
            !needs_codes(&Remote::Loaded(None)),
            "a server that makes none"
        );
        assert!(!needs_codes(&Remote::Loading));
        assert!(!needs_codes(&Remote::Failed("offline".into())));
    }
}
