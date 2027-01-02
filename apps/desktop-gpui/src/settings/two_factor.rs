//! Settings › Account › Two-step sign-in (`two_factor.v1`,
//! docs/plans/2026-12-19-two-factor.md). Off: **Turn on** asks for the password, then
//! shows a QR code for the authenticator app and its key to type in groups of four
//! (selectable, ⌘C copies it), then a code from the app turns it on: "On since 19 Dec".
//! On: **Turn off** asks for the password and a current code. Hidden on a server
//! without it.
//!
//! The secret is held only while it's shown: never logged (its `Debug` is redacted), and
//! dropped on Cancel, once it's on, and with Settings.

use std::ops::Range;

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, actions, div,
    prelude::FluentBuilder as _, px,
};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_client_core::{ClientError, two_factor};
use yapp_protocol::passkeys::PasskeyDto;
use yapp_protocol::two_factor::TwoFactorSetup;

use super::find::available;
use super::{SettingsPanel, SettingsTab, section};
use crate::errors;
use crate::form;
use crate::selectable_text::{SelectEvent, SelectableText};
use crate::shell::input_colors;
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::note::note;
use crate::ui::problem::problem;
use crate::ui::qr_code::{QrGrid, qr_code};
use crate::ui::waiting::loading;

actions!(
    yapp,
    [
        /// ⌘C on the setup key: what's selected of it, its spaces left out.
        CopySetupKey
    ]
);

/// The setup key's key context, where ⌘C copies it.
pub(crate) const KEY_CONTEXT: &str = "SetupKey";

/// A new secret while it's shown: its QR code and its key to type.
struct Shown {
    /// The key in groups of four ([`grouped_key`]).
    key: String,
    /// `None` only if the server's link were too long for a QR code.
    qr: Option<QrGrid>,
}

impl std::fmt::Debug for Shown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Shown(<redacted>)")
    }
}

impl Shown {
    fn new(setup: &TwoFactorSetup) -> Shown {
        Shown {
            key: grouped_key(&setup.secret),
            qr: QrGrid::new(&setup.uri),
        }
    }
}

/// Where the section is.
#[derive(Debug)]
enum Stage {
    Loading,
    /// The server lacks it (or isn't connected yet): the section isn't shown.
    Unsupported,
    /// It couldn't be read: why.
    Failed(String),
    Off,
    /// Turning on: the password first.
    Password,
    /// Turning on: scan it, then a code from the app.
    Scan(Shown),
    /// On since then.
    On(OffsetDateTime),
    /// Turning off (it's on since then): the password and a current code.
    TurningOff(OffsetDateTime),
}

pub(super) struct TwoFactorSection {
    stage: Stage,
    pub(super) password: Entity<TextInput>,
    pub(super) code: Entity<TextInput>,
    busy: bool,
    problem: Option<String>,
    /// The setup key, focused when it's pressed so ⌘C reaches it.
    key_focus: FocusHandle,
    key_selection: KeySelection,
}

impl TwoFactorSection {
    /// It's on the server and off for you.
    #[cfg(test)]
    pub(super) fn pretend_off(&mut self) {
        self.stage = Stage::Off;
    }

    pub(super) fn new(theme: &Theme, cx: &mut Context<SettingsPanel>) -> TwoFactorSection {
        let colors = input_colors(theme);
        TwoFactorSection {
            stage: Stage::Loading,
            password: cx.new(|cx| TextInput::new("Your password", colors, cx).masked()),
            code: cx.new(|cx| TextInput::new("123456", colors, cx)),
            busy: false,
            problem: None,
            key_focus: cx.focus_handle(),
            key_selection: KeySelection::default(),
        }
    }

    /// Go to `stage`, dropping any secret shown and what was typed.
    fn go(&mut self, stage: Stage, window: &mut Window, cx: &mut App) {
        self.stage = stage;
        self.problem = None;
        self.key_selection = KeySelection::default();
        self.password.update(cx, |p, cx| p.clear(window, cx));
        self.code.update(cx, |c, cx| c.clear(window, cx));
    }
}

/// The setup key as people type it: groups of four.
pub(super) fn grouped_key(secret: &str) -> String {
    secret
        .as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c))
        .collect::<Vec<_>>()
        .join(" ")
}

/// "On since 19 Dec", in the local time zone.
pub(super) fn on_since(at: OffsetDateTime, tz: &TimeZone) -> String {
    let day = jiff::Timestamp::from_second(at.unix_timestamp())
        .map(|ts| ts.to_zoned(tz.clone()).strftime("%-d %b").to_string())
        .unwrap_or_default();
    format!("On since {day}")
}

/// What's selected of the setup key, as the pointer made it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct KeySelection {
    anchor: usize,
    head: usize,
    dragging: bool,
}

impl KeySelection {
    pub(super) fn apply(&mut self, event: SelectEvent) {
        match event {
            SelectEvent::Start(at) => {
                *self = KeySelection {
                    anchor: at,
                    head: at,
                    dragging: true,
                }
            }
            SelectEvent::Select(range) => {
                *self = KeySelection {
                    anchor: range.start,
                    head: range.end,
                    dragging: false,
                }
            }
            SelectEvent::Extend(at) if self.dragging => self.head = at,
            SelectEvent::Finish => self.dragging = false,
            SelectEvent::Extend(_) => {}
        }
    }

    /// What's selected, if anything.
    pub(super) fn range(&self) -> Option<Range<usize>> {
        let range = self.anchor.min(self.head)..self.anchor.max(self.head);
        (!range.is_empty()).then_some(range)
    }

    /// What ⌘C copies of `key`: the selected part, or all of it with nothing selected;
    /// without spaces, as apps take it.
    pub(super) fn copied(&self, key: &str) -> String {
        let part = self.range().and_then(|r| key.get(r)).unwrap_or(key);
        part.chars().filter(|c| !c.is_whitespace()).collect()
    }
}

/// What's beside two-step sign-in: passkeys, which ask for no code. One that somebody else
/// added before it was turned on would go on working, so they're named.
/// Ones for an address the server left sign in to nothing.
pub(super) fn passkeys_note(passkeys: &[PasskeyDto]) -> Option<String> {
    let names: Vec<_> = (passkeys.iter().filter(|p| p.works))
        .map(|p| p.name.as_str())
        .collect();
    (!names.is_empty()).then(|| {
        format!(
            "Signing in with a passkey asks for no code. Yours: {}. Remove any you don't know \
             under Passkeys.",
            names.join(", ")
        )
    })
}

/// Words for a failed step.
fn problem_text(e: &ClientError) -> String {
    match e {
        ClientError::WrongPassword => "That password is wrong.".into(),
        other => errors::user_message(other, "the server"),
    }
}

impl SettingsPanel {
    /// Whether it's on, from a server that has it.
    pub(super) fn load_two_factor(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.two_factor_status().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let stage = match job.await {
                Ok(Ok(Some(since))) => Stage::On(since),
                Ok(Ok(None)) => Stage::Off,
                Ok(Err(ClientError::ServerOutdated)) => Stage::Unsupported,
                Ok(Err(e)) => Stage::Failed(errors::user_message(&e, "the server")),
                Err(e) => Stage::Failed(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.two_factor.stage = stage;
                cx.notify();
            });
        }));
    }

    fn two_factor_go(&mut self, stage: Stage, window: &mut Window, cx: &mut Context<Self>) {
        if self.two_factor.busy {
            return;
        }
        let first = match stage {
            Stage::Password | Stage::TurningOff(_) => Some(self.two_factor.password.clone()),
            _ => None,
        };
        self.two_factor.go(stage, window, cx);
        if let Some(input) = first {
            window.focus(&input.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// Enter in a field, or the section's main button: the step it's at.
    pub(super) fn two_factor_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.two_factor.stage {
            Stage::Password => self.two_factor_setup(window, cx),
            Stage::Scan(_) => self.two_factor_enable(window, cx),
            Stage::TurningOff(_) => self.two_factor_disable(window, cx),
            _ => {}
        }
    }

    /// The code field changed: digits only; at the sixth, turning on goes by itself.
    pub(super) fn two_factor_code_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.two_factor.code.read(cx).text().to_owned();
        let kept = form::code_digits(&typed);
        if kept != typed {
            // Changed again, with only the digits: that one goes on.
            self.two_factor
                .code
                .update(cx, |c, cx| c.set_text(kept, cx));
        } else if matches!(self.two_factor.stage, Stage::Scan(_))
            && two_factor::code(&kept).is_some()
        {
            self.two_factor_enable(window, cx);
        }
    }

    fn two_factor_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.two_factor;
        if state.busy {
            return;
        }
        let password = state.password.read(cx).text().to_owned();
        if password.is_empty() {
            state.problem = Some("Enter your password to turn it on.".into());
            cx.notify();
            return;
        }
        state.busy = true;
        state.problem = None;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.two_factor_setup(&password).await });
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let state = &mut this.two_factor;
                state.busy = false;
                state.password.update(cx, |p, cx| p.clear(window, cx));
                match result {
                    // Only the QR code and the key are kept, for as long as they're shown.
                    Ok(Ok(setup)) => {
                        state.go(Stage::Scan(Shown::new(&setup)), window, cx);
                        window.focus(&state.code.focus_handle(cx), cx);
                    }
                    Ok(Err(e)) => state.problem = Some(problem_text(&e)),
                    Err(e) => state.problem = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn two_factor_enable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.two_factor;
        if state.busy {
            return;
        }
        let typed = state.code.read(cx).text().to_owned();
        let Some(code) = two_factor::code(&typed) else {
            state.problem = Some(two_factor::NOT_A_CODE.into());
            cx.notify();
            return;
        };
        state.busy = true;
        state.problem = None;
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            client.two_factor_enable(&code).await?;
            // It's on; since when is only for showing.
            Ok::<_, ClientError>(client.two_factor_status().await.ok().flatten())
        });
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let state = &mut this.two_factor;
                state.busy = false;
                match result {
                    Ok(Ok(since)) => {
                        let since = since.unwrap_or_else(OffsetDateTime::now_utc);
                        state.go(Stage::On(since), window, cx)
                    }
                    Ok(Err(e)) => {
                        state.problem = Some(problem_text(&e));
                        state.code.update(cx, |c, cx| c.clear(window, cx));
                    }
                    Err(e) => state.problem = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn two_factor_disable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.two_factor;
        if state.busy {
            return;
        }
        let password = state.password.read(cx).text().to_owned();
        let typed = state.code.read(cx).text().to_owned();
        if password.is_empty() {
            state.problem = Some("Enter your password to turn it off.".into());
            cx.notify();
            return;
        }
        let Some(code) = two_factor::code(&typed) else {
            state.problem = Some(two_factor::NOT_A_CODE.into());
            cx.notify();
            return;
        };
        state.busy = true;
        state.problem = None;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.two_factor_disable(&password, &code).await });
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let state = &mut this.two_factor;
                state.busy = false;
                match result {
                    Ok(Ok(())) => state.go(Stage::Off, window, cx),
                    Ok(Err(e)) => {
                        state.problem = Some(problem_text(&e));
                        state.code.update(cx, |c, cx| c.clear(window, cx));
                    }
                    Err(e) => state.problem = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn select_setup_key(&mut self, event: SelectEvent, cx: &mut Context<Self>) {
        self.two_factor.key_selection.apply(event);
        cx.notify();
    }

    fn copy_setup_key(&mut self, cx: &mut Context<Self>) {
        if let Stage::Scan(shown) = &self.two_factor.stage {
            let key = self.two_factor.key_selection.copied(&shown.key);
            cx.write_to_clipboard(ClipboardItem::new_string(key));
        }
    }

    /// The section, or nothing on a server without it.
    pub(super) fn render_two_factor(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let state = &self.two_factor;
        let there = available(&self.client, SettingsTab::Account, "Two-step sign-in");
        if matches!(state.stage, Stage::Unsupported) || !there {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let muted = |text: SharedString| note(text, &t);
        let unread = |why: &String| problem(why.clone(), &t).text_color(c.muted);
        let problem = state
            .problem
            .clone()
            .map(|e| problem(e, &t).font_weight(FontWeight::MEDIUM));
        let busy = state.busy;
        let body = match &state.stage {
            Stage::Loading => div().child(loading("Loading…", &t)),
            Stage::Failed(why) => div().child(unread(why)),
            Stage::Unsupported => return None,
            Stage::Off => div()
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .child(muted(
                    "Off. With it on, signing in also asks for a code from an \
                     authenticator app on your phone, so a stolen password alone isn't \
                     enough."
                        .into(),
                ))
                .child(div().flex().child(
                    button::secondary_button("two-factor-turn-on", "Turn on", &t).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.two_factor_go(Stage::Password, window, cx)
                        }),
                    ),
                )),
            Stage::Password => div()
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .child(muted("First, your password.".into()))
                .child(form::field("Password", &state.password, &t, window, cx))
                .children(problem)
                .child(step_buttons(
                    ("two-factor-continue", "Continue", "Checking…"),
                    busy,
                    &t,
                    cx,
                )),
            Stage::Scan(shown) => div()
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .child(muted(
                    "Scan this with your authenticator app (such as 1Password, Google \
                     Authenticator or Authy)."
                        .into(),
                ))
                .when_some(shown.qr.as_ref(), |d, grid| {
                    d.child(
                        div()
                            .id("two-factor-qr")
                            .role(Role::Image)
                            .aria_label("QR code for your authenticator app")
                            .flex()
                            .child(qr_code(grid)),
                    )
                })
                .child(self.render_setup_key(shown, cx))
                .child(form::field(
                    "Enter the 6-digit code your app shows",
                    &state.code,
                    &t,
                    window,
                    cx,
                ))
                .children(problem)
                .child(step_buttons(
                    ("two-factor-enable", "Turn on", "Turning on…"),
                    busy,
                    &t,
                    cx,
                )),
            Stage::On(since) => {
                let since = *since;
                let passkeys = self.client.passkeys().unwrap_or_default();
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    .child(muted(
                        format!(
                            "{}. Signing in asks for a code from your authenticator app.",
                            on_since(since, &self.tz)
                        )
                        .into(),
                    ))
                    .children(passkeys_note(&passkeys).map(|note| muted(note.into())))
                    .child(div().flex().child(
                        button::secondary_button("two-factor-turn-off", "Turn off", &t).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.two_factor_go(Stage::TurningOff(since), window, cx)
                            }),
                        ),
                    ))
            }
            Stage::TurningOff(since) => {
                let since = *since;
                let label = if state.busy {
                    "Turning off…"
                } else {
                    "Turn off"
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    .child(muted(
                        "Your password and a current code from your authenticator app.".into(),
                    ))
                    .child(form::field("Password", &state.password, &t, window, cx))
                    .child(form::field("Code", &state.code, &t, window, cx))
                    .children(problem)
                    .child(
                        div()
                            .flex()
                            .gap(Theme::space(2))
                            .child(
                                button::danger_button_if(
                                    !state.busy,
                                    "two-factor-disable",
                                    label,
                                    &t,
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.two_factor_submit(window, cx),
                                )),
                            )
                            .child(
                                button::ghost_button("two-factor-cancel", "Cancel", &t).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        this.two_factor_go(Stage::On(since), window, cx)
                                    }),
                                ),
                            ),
                    )
            }
        };
        Some(section(&t, "Two-step sign-in").child(body))
    }

    /// The key to type, in groups of four: selectable, and ⌘C copies it.
    fn render_setup_key(&self, shown: &Shown, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let state = &self.two_factor;
        let this = cx.weak_entity();
        let focus = state.key_focus.clone();
        let key = SelectableText::new(shown.key.clone(), c.text, move |event, window, cx| {
            if matches!(event, SelectEvent::Start(_) | SelectEvent::Select(_)) {
                window.focus(&focus, cx);
            }
            let _ = this.update(cx, |this, cx| this.select_setup_key(event, cx));
        })
        .highlight(state.key_selection.range(), c.selection);
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(
                div()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Can't scan it? Type this key"),
            )
            .child(
                div()
                    .id("two-factor-key")
                    .role(Role::Group)
                    .aria_label(SharedString::from(format!("Setup key: {}", shown.key)))
                    .key_context(KEY_CONTEXT)
                    .track_focus(&state.key_focus)
                    .on_action(cx.listener(|this, _: &CopySetupKey, _, cx| this.copy_setup_key(cx)))
                    .font_family(crate::rich_text::MONO)
                    .child(key),
            )
    }
}

/// A turning-on step's main button, `(id, label, label while busy)`, and Cancel, back
/// to off.
fn step_buttons(
    (id, label, busy_label): (&'static str, &'static str, &'static str),
    busy: bool,
    t: &Theme,
    cx: &mut Context<SettingsPanel>,
) -> impl IntoElement + use<> {
    let label = if busy { busy_label } else { label };
    div()
        .flex()
        .gap(Theme::space(2))
        .child(
            button::primary_button(id, label, !busy, t)
                .on_click(cx.listener(|this, _, window, cx| this.two_factor_submit(window, cx))),
        )
        .child(
            button::ghost_button("two-factor-cancel", "Cancel", t).on_click(
                cx.listener(|this, _, window, cx| this.two_factor_go(Stage::Off, window, cx)),
            ),
        )
}

#[cfg(test)]
mod tests {
    use super::super::tests::{everything_on, panel};
    use super::*;
    use crate::a11y_tree;
    use time::macros::datetime;

    #[gpui::test]
    fn why_it_couldnt_be_read_is_said_at_once(cx: &mut gpui::TestAppContext) {
        const WHY: &str = "Can't reach the server.";
        let (view, cx, rt, client) = panel(cx, SettingsTab::Account);
        everything_on(&view, cx, &rt, &client);
        view.update(cx, |p, cx| {
            p.two_factor.stage = Stage::Failed(WHY.into());
            cx.notify();
        });
        let tree = a11y_tree::tree(cx);
        assert!(
            tree.said().contains(&("Assertive", WHY)),
            "{:?}",
            tree.said()
        );
        assert_eq!(tree.times_said(WHY), 1);
    }

    #[test]
    fn the_key_is_typed_in_groups_of_four() {
        assert_eq!(
            grouped_key("JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP"),
            "JBSW Y3DP EHPK 3PXP JBSW Y3DP EHPK 3PXP"
        );
        assert_eq!(grouped_key("ABCDEF"), "ABCD EF");
        assert_eq!(grouped_key(""), "");
    }

    #[test]
    fn it_says_since_when_its_on() {
        assert_eq!(
            on_since(datetime!(2026-12-19 10:00:00 UTC), &TimeZone::UTC),
            "On since 19 Dec"
        );
    }

    #[test]
    fn copying_the_key_takes_whats_selected_without_spaces() {
        let key = grouped_key("JBSWY3DPEHPK3PXP");
        let mut sel = KeySelection::default();
        assert_eq!(sel.range(), None);
        assert_eq!(
            sel.copied(&key),
            "JBSWY3DPEHPK3PXP",
            "nothing selected: all of it"
        );

        // A drag from the 2nd group to into the 3rd, backwards.
        sel.apply(SelectEvent::Start(12));
        sel.apply(SelectEvent::Extend(5));
        sel.apply(SelectEvent::Finish);
        assert_eq!(sel.range(), Some(5..12));
        assert_eq!(sel.copied(&key), "Y3DPEH");
        // Moves after the button is up don't change it.
        sel.apply(SelectEvent::Extend(0));
        assert_eq!(sel.range(), Some(5..12));

        // Triple click: everything.
        sel.apply(SelectEvent::Select(0..key.len()));
        assert_eq!(sel.copied(&key), "JBSWY3DPEHPK3PXP");

        // A click alone selects nothing.
        sel.apply(SelectEvent::Start(3));
        sel.apply(SelectEvent::Finish);
        assert_eq!(sel.range(), None);
    }

    #[test]
    fn a_secret_shown_is_never_printed() {
        let setup = TwoFactorSetup {
            secret: "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP".into(),
            uri: "otpauth://totp/YAPP:alice?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP".into(),
        };
        let stage = Stage::Scan(Shown::new(&setup));
        let printed = format!("{stage:?}");
        assert!(!printed.contains("JBSW"), "{printed}");
    }

    #[test]
    fn passkeys_that_need_no_code_are_named_beside_it() {
        let passkey = |name: &str| PasskeyDto {
            id: yapp_domain::PasskeyId::new(),
            name: name.into(),
            created_at: OffsetDateTime::UNIX_EPOCH,
            last_used_at: None,
            works: true,
        };
        assert_eq!(passkeys_note(&[]), None);
        let old = PasskeyDto {
            works: false,
            ..passkey("Old")
        };
        assert_eq!(passkeys_note(&[old]), None, "it signs in to nothing");
        let note = passkeys_note(&[passkey("Desk"), passkey("Blue key")]).unwrap();
        assert!(
            note.contains("no code") && note.contains("Desk, Blue key"),
            "{note}"
        );
    }
}
