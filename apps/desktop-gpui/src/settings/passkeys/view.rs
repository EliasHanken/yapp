//! How Settings › Account › Passkeys looks: a row per passkey with when it was added and
//! last used, and under them the Add button or the step under way. And the ticked list
//! the password change shows.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_domain::PasskeyId;
use yapp_protocol::passkeys::{MAX_PASSKEYS, PasskeyDto};

use super::super::ai_tools::{day, notice_line};
use super::super::{SettingsPanel, helper_text, section};
use super::{PasskeysSection, Step};
use crate::form;
use crate::in_browser::IN_BROWSER;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::check_box::check_row;
use crate::ui::load_failed::{load_failed, retry_button};

const INTRO: &str = "Sign in with Touch ID, Windows Hello or a security key, without your \
    password or a code. You can still use your password.";
const NEW_NAME: &str = "Give it a name you'll know it by, such as the computer or key it's on. \
    If your browser said it didn't work, this one isn't yours: remove it.";
/// One made for an address the server has left.
const OLD_ADDRESS: &str = "Made for this server's old address. Add it again to use it here.";
/// Said where one is added: it's never the only way in.
pub(super) const PASSWORD_STAYS: &str = "Your password goes on working too.";
/// What the password change says when the list couldn't be read.
pub(super) const ALL_GO: &str = "Your passkeys couldn't be loaded, so changing your password \
    removes them all.";

/// "Added 22 Dec 2026 · used today".
pub(super) fn when_line(passkey: &PasskeyDto, now: OffsetDateTime, tz: &TimeZone) -> String {
    let used = match passkey.last_used_at.map(|at| day(tz, at)) {
        None => "never used".to_owned(),
        Some(on) if on == day(tz, now) => "used today".to_owned(),
        Some(on) => format!("used {on}"),
    };
    format!("Added {} · {used}", day(tz, passkey.created_at))
}

impl Render for PasskeysSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let body = match &self.list {
            Remote::Loading => vec![helper_text("Loading…", &t).into_any_element()],
            Remote::Failed(why) => vec![
                load_failed(
                    why.clone(),
                    retry_button("passkeys-retry", &t)
                        .on_click(cx.listener(|this, _, window, cx| this.retry(window, cx))),
                    &t,
                )
                .into_any_element(),
            ],
            Remote::Loaded(list) => {
                let rows: Vec<_> = list.iter().map(|p| self.row(p, cx)).collect();
                let mut body = form::with_dividers(rows, &t);
                body.extend(
                    notice_line("passkeys-notice", self.notice.clone(), &t)
                        .map(IntoElement::into_any_element),
                );
                let working = list.iter().filter(|p| p.works).count();
                let step = self.render_step(working, window, cx);
                let step = div().relative().child(step).child(self.step_in_view.spot());
                body.push(step.into_any_element());
                body
            }
        };
        section(&t, "Passkeys")
            .child(div().text_color(t.colors.muted).child(INTRO))
            .children(body)
    }
}

impl PasskeysSection {
    fn row(&self, passkey: &PasskeyDto, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let id = passkey.id;
        let line = match passkey.works {
            true => when_line(passkey, OffsetDateTime::now_utc(), &self.tz),
            false => OLD_ADDRESS.to_owned(),
        };
        let name = &passkey.name;
        let action =
            |what: &'static str,
             said: String,
             does: fn(&mut Self, PasskeyId, &mut Window, &mut Context<Self>)| {
                button::ghost_button(SharedString::from(format!("passkey-{what}-{id}")), what, &t)
                    .aria_label(SharedString::from(said))
                    .on_click(cx.listener(move |this, _, window, cx| does(this, id, window, cx)))
            };
        let first = match passkey.works {
            true => action(
                "Rename",
                format!("Rename {name}"),
                |this, id, window, cx| this.open_rename(id, window, cx),
            ),
            false => action("Add", format!("Add {name} again"), |this, _, window, cx| {
                this.open(Step::Password, window, cx)
            }),
        };
        div()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(passkey.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(line),
                    ),
            )
            .child(first)
            .child(action(
                "Remove",
                format!("Remove {name}"),
                |this, id, window, cx| this.open(Step::Remove(id), window, cx),
            ))
            .into_any_element()
    }

    /// What's under the list: the Add button, or the step under way. `working`: how many
    /// passkeys there are for the address the server has now.
    fn render_step(
        &self,
        working: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let form = || div().flex().flex_col().gap(Theme::space(3));
        match &self.step {
            Step::List if working >= MAX_PASSKEYS => helper_text(
                format!(
                    "You have {MAX_PASSKEYS}, the most there can be. Remove one to add another."
                ),
                &t,
            )
            .into_any_element(),
            Step::List => div()
                .flex()
                .child(
                    button::secondary_button("passkey-add", "Add a passkey", &t).on_click(
                        cx.listener(|this, _, window, cx| this.open(Step::Password, window, cx)),
                    ),
                )
                .into_any_element(),
            Step::Password => {
                let code = (self.needs_code)
                    .then(|| form::field("Two-step code", &self.code, &t, window, cx));
                form()
                    .child(helper_text(
                        "First, your password. Then your browser opens, where you make the \
                         passkey.",
                        &t,
                    ))
                    .child(
                        helper_text(PASSWORD_STAYS, &t)
                            .id("password-stays")
                            .role(Role::Label)
                            .aria_label(PASSWORD_STAYS),
                    )
                    .child(form::field("Password", &self.password, &t, window, cx))
                    .children(code)
                    .child(self.buttons(("Continue", "Checking…"), "Cancel", false, cx))
                    .into_any_element()
            }
            Step::Browser(_) => form()
                .child(
                    div()
                        .id("passkey-in-browser")
                        .role(Role::Status)
                        .aria_label(IN_BROWSER)
                        .child(IN_BROWSER),
                )
                .child(
                    div()
                        .flex()
                        .gap(Theme::space(2))
                        .child(
                            button::secondary_button("passkey-again", "Open the page again", &t)
                                .on_click(cx.listener(|this, _, _, cx| this.open_page_again(cx))),
                        )
                        .child(self.back_button("Cancel", cx)),
                )
                .into_any_element(),
            Step::Name { id, new } => {
                let (id, new) = (*id, *new);
                let remove = new.then(|| {
                    button::ghost_button("passkey-not-mine", "Remove it", &t).on_click(cx.listener(
                        move |this, _, window, cx| this.open(Step::Remove(id), window, cx),
                    ))
                });
                let back = if new { "Not now" } else { "Cancel" };
                form()
                    .when(new, |d| d.child(helper_text(NEW_NAME, &t)))
                    .child(form::field("Name", &self.name, &t, window, cx))
                    .child(
                        self.buttons(("Save", "Saving…"), back, false, cx)
                            .children(remove),
                    )
                    .into_any_element()
            }
            Step::Remove(id) => form()
                .child(helper_text(
                    format!(
                        "Remove “{}”? Your password, so nobody else can.",
                        self.name_of(*id)
                    ),
                    &t,
                ))
                .child(form::field("Password", &self.password, &t, window, cx))
                .child(self.buttons(("Remove", "Removing…"), "Cancel", true, cx))
                .into_any_element(),
        }
    }

    /// The step's main button (`label`, or what it says while busy) and the way back.
    fn buttons(
        &self,
        (label, busy): (&'static str, &'static str),
        back: &'static str,
        danger: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme;
        let label = if self.busy { busy } else { label };
        let main = match danger {
            true => button::danger_button("passkey-go", label, &t)
                .when(self.busy, |d| d.opacity(0.6).cursor_default()),
            false => button::primary_button("passkey-go", label, !self.busy, &t),
        };
        div()
            .flex()
            .gap(Theme::space(2))
            .child(
                main.debug_selector(|| "passkey-go".into())
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
            )
            .child(self.back_button(back, cx))
    }

    fn back_button(&self, label: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        button::ghost_button("passkey-back", label, &self.theme)
            .on_click(cx.listener(|this, _, window, cx| this.open(Step::List, window, cx)))
    }

    /// For the password change: your passkeys, ticked to keep. Nothing without any.
    pub(in crate::settings) fn keep_list(&self, cx: &Context<SettingsPanel>) -> Option<AnyElement> {
        let t = self.theme;
        if !self.client.server_has_passkeys() {
            return None;
        }
        let list = match &self.list {
            Remote::Loading => return None,
            Remote::Failed(_) => return Some(helper_text(ALL_GO, &t).into_any_element()),
            Remote::Loaded(list) if list.is_empty() => return None,
            Remote::Loaded(list) => list,
        };
        let rows = list.iter().map(|p| {
            let (id, keep) = (p.id, !self.let_go.contains(&p.id));
            // Two can have the same name.
            let when = when_line(p, OffsetDateTime::now_utc(), &self.tz);
            check_row(
                SharedString::from(format!("keep-passkey-{id}")),
                p.name.clone(),
                keep,
                &t,
            )
            .aria_label(SharedString::from(format!("{}. {when}", p.name)))
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(t.colors.muted)
                    .child(when),
            )
            .on_click(cx.listener(move |panel, _, _, cx| {
                panel.passkeys.update(cx, |p, cx| p.keep(id, !keep, cx));
                cx.notify();
            }))
        });
        Some(
            div()
                .id("keep-passkeys")
                .role(Role::Group)
                .aria_label("Passkeys to keep")
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .child(
                    div()
                        .text_size(px(t.size.small))
                        .font_weight(FontWeight::MEDIUM)
                        .child("Passkeys to keep"),
                )
                .children(rows)
                .child(helper_text(
                    "Untick any you don't know: they're removed with the old password.",
                    &t,
                ))
                .into_any_element(),
        )
    }
}
