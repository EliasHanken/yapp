//! Settings › Account › Recovery codes (beta slice 4): how many are left, and "Make new
//! codes" (with the password), which shows the new ones once (`recovery_sheet`) and
//! replaces those not yet used.

use gpui::{
    AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _,
};

use super::{SettingsPanel, section};
use crate::errors;
use crate::form;
use crate::recovery_sheet::{CodesSaved, RecoverySheet};
use crate::remote::Remote;
use crate::shell::input_colors;
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::ui::button;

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
                        let theme = this.theme;
                        let sheet = cx.new(|cx| RecoverySheet::new(codes, theme, cx));
                        let sub = cx.subscribe(&sheet, |this, _, _: &CodesSaved, cx| {
                            this.recovery.sheet = None;
                            this.recovery.note =
                                Some(Ok("New codes made. The old ones no longer work.".into()));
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
        let c = t.colors;
        let state = &self.recovery;
        if let Some((sheet, _)) = &state.sheet {
            return section(&t, "Recovery codes").child(sheet.clone());
        }
        let left = match &state.left {
            Remote::Loading => "Loading…".to_owned(),
            Remote::Failed(e) => e.clone(),
            Remote::Loaded(None) => "This server doesn't make recovery codes.".to_owned(),
            Remote::Loaded(Some(0)) => {
                "None left. Make new ones so you can set a new password if you forget it."
                    .to_owned()
            }
            Remote::Loaded(Some(n)) => {
                format!("{n} left. Each sets a new password once, if you forget yours.")
            }
        };
        let note = state.note.clone().map(|r| match r {
            Ok(msg) => div().text_color(c.muted).child(msg),
            Err(e) => div()
                .text_color(c.danger)
                .font_weight(FontWeight::MEDIUM)
                .child(e),
        });
        let offered = matches!(state.left, Remote::Loaded(Some(_)));
        let label = if state.busy {
            "Making…"
        } else {
            "Make new codes"
        };
        section(&t, "Recovery codes")
            .child(div().text_color(c.muted).child(left))
            .when(offered, |d| {
                d.child(form::field("Password", &state.password, &t, window, cx))
                    .child(div().flex().child(
                        button::secondary_button("new-recovery-codes", label, &t).on_click(
                            cx.listener(|this, _, window, cx| this.make_new_codes(window, cx)),
                        ),
                    ))
            })
            .children(note)
    }
}
