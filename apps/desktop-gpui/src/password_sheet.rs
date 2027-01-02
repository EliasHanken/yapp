//! Your password before something that works without signing in is made: a bot's token, a
//! webhook's address, a code that links a computer. One small sheet for all of them, which the
//! shell shows where it asks its questions (`confirming.rs`). It names what it's for, and asks
//! for a two-step code too where that's on.
//!
//! A page asks through [`Confirmation::for_a_key`] or [`first_prove`], gets what was typed as
//! [`Given`], and tells it how the server answered. While it's only the password, the code or
//! too many tries, the sheet stays open and says so ([`Given::asks_again`]); the page keeps
//! what's filled in. A server that asks for none is asked as it is, with no sheet.
//!
//! The password is in the field, and in the request while that is on its way. It goes with the
//! sheet, and nothing here writes it down.
//!
//! [`Confirmation::for_a_key`]: crate::confirm::Confirmation::for_a_key
//! [`first_prove`]: crate::confirm::first_prove

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, WeakEntity, Window, div, px,
};
use tokio::sync::oneshot;
use yapp_client_core::keys::Proof;
use yapp_client_core::two_factor::{self, NOT_A_CODE, WRONG_CODE};
use yapp_client_core::{ClientError, ClientHandle};

use crate::confirm::{self, Ask};
use crate::errors;
use crate::form;
use crate::job::Jobs;
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::in_view::in_view;
use crate::ui::problem::problem;

/// Does what was asked for, with what was typed.
pub type OnPassword = Rc<dyn Fn(Given, &mut Window, &mut App)>;

/// What was typed, for one request, and the sheet that waits to hear how that went. Dropped
/// before it did, as when the page that asked goes away, it closes the sheet.
pub struct Given {
    proof: Option<Proof>,
    sheet: Option<WeakEntity<PasswordSheet>>,
    _held: Option<oneshot::Sender<()>>,
}

impl Given {
    /// Nothing: the server doesn't ask.
    pub fn nothing() -> Given {
        Given {
            proof: None,
            sheet: None,
            _held: None,
        }
    }

    /// What the request sends, this once.
    pub fn proof(&mut self) -> Option<Proof> {
        self.proof.take()
    }

    /// The server answered. Whether the sheet asks again: then it says why, and there's nothing
    /// for the page to say. Otherwise it closes, or was closed meanwhile, and the page goes on.
    pub fn asks_again<T, E>(
        &self,
        answer: &Result<Result<T, ClientError>, E>,
        cx: &mut App,
    ) -> bool {
        self.asks_again_for(answer.as_ref().ok().and_then(|a| a.as_ref().err()), cx)
    }

    /// The same, given `why` the server didn't do it.
    pub fn asks_again_for(&self, why: Option<&ClientError>, cx: &mut App) -> bool {
        let sheet = self.sheet.as_ref().and_then(WeakEntity::upgrade);
        sheet.is_some_and(|sheet| sheet.update(cx, |sheet, cx| sheet.answered(why, cx)))
    }

    /// It never went to the server: close the sheet.
    pub fn over(&self, cx: &mut App) {
        self.asks_again_for(None, cx);
    }
}

/// What the sheet asks for next, given `why` the server didn't do it; `None` if another
/// password or code wouldn't help.
fn again(why: &ClientError) -> Option<Again> {
    let (says, field) = match why {
        ClientError::WrongPassword => ("That password is wrong.".to_owned(), Field::Password),
        ClientError::TwoFactorRequired => (NOT_A_CODE.to_owned(), Field::Code),
        ClientError::Refused(says) if says == WRONG_CODE || says == NOT_A_CODE => {
            (says.clone(), Field::Code)
        }
        ClientError::RateLimited { .. } => (
            errors::sentence(&errors::user_message(why, "the server")),
            Field::Password,
        ),
        _ => return None,
    };
    Some(Again { says, field })
}

struct Again {
    says: String,
    /// Where the keys go.
    field: Field,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Password,
    Code,
}

/// It's over: whoever showed the sheet closes it.
pub struct Over;

impl EventEmitter<Over> for PasswordSheet {}

/// The sheet's card. The shell draws it over a dimmed app, as it does a question.
pub struct PasswordSheet {
    ask: Ask,
    theme: Theme,
    on_password: OnPassword,
    focus: FocusHandle,
    cancel: FocusHandle,
    password: Entity<TextInput>,
    code: Entity<TextInput>,
    /// Two-step sign-in is on, or the server asked for a code.
    needs_code: bool,
    problem: Option<String>,
    /// The server is being asked.
    busy: bool,
    /// Where the keys go in the next draw: a field may only be there then.
    keys_to: Option<Field>,
    _subs: Vec<Subscription>,
    _status: Option<Task<()>>,
    /// Closes this when what was [`Given`] is dropped with no answer.
    _dropped: Option<Task<()>>,
}

impl PasswordSheet {
    pub fn new(
        ask: Ask,
        on_password: OnPassword,
        (rt, client): (&Jobs, &ClientHandle),
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = input_colors(&theme);
        let password = cx.new(|cx| TextInput::new("", colors, cx).masked());
        let code = cx.new(|cx| TextInput::new("123456", colors, cx));
        let mut subs = Vec::new();
        for input in [&password, &code] {
            subs.push(
                cx.subscribe_in(input, window, |this, _, _: &Submit, window, cx| {
                    this.submit(window, cx)
                }),
            );
            subs.push(cx.subscribe(input, |_, _, _: &Cancel, cx| cx.emit(Over)));
        }
        subs.push(cx.subscribe(&code, |_, code, _: &Changed, cx| {
            code.update(cx, |code, cx| {
                let kept = form::code_digits(code.text());
                if kept != code.text() {
                    code.set_text(kept, cx);
                }
            })
        }));
        PasswordSheet {
            ask,
            theme,
            on_password,
            focus: cx.focus_handle(),
            cancel: cx.focus_handle().tab_stop(true),
            password,
            code,
            needs_code: false,
            problem: None,
            busy: false,
            keys_to: None,
            _subs: subs,
            _status: Self::learn_status(rt, client, cx),
            _dropped: None,
        }
    }

    /// Whether to ask for a code from the start. Unknown, the server says so if it needs one.
    fn learn_status(rt: &Jobs, client: &ClientHandle, cx: &mut Context<Self>) -> Option<Task<()>> {
        if !client.server_has_two_factor() {
            return None;
        }
        let client = client.clone();
        let job = rt.spawn(async move { client.two_factor_status().await });
        Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(_))) = job.await {
                let _ = this.update(cx, |this, cx| {
                    this.needs_code = true;
                    cx.notify();
                });
            }
        }))
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        let colors = input_colors(&theme);
        for input in [&self.password, &self.code] {
            input.update(cx, |input, cx| input.set_colors(colors, cx));
        }
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let password = self.password.read(cx).text().to_owned();
        if password.is_empty() {
            return self.ask_for(Field::Password, "Enter your password.".into(), cx);
        }
        let code = match self.needs_code {
            true => match two_factor::code(self.code.read(cx).text()) {
                Some(code) => Some(code),
                None => return self.ask_for(Field::Code, NOT_A_CODE.into(), cx),
            },
            false => None,
        };
        self.busy = true;
        self.problem = None;
        let (held, dropped) = oneshot::channel();
        self._dropped = Some(cx.spawn(async move |this, cx| {
            let _ = dropped.await;
            let _ = this.update(cx, |_, cx| cx.emit(Over));
        }));
        let given = Given {
            proof: Some(Proof { password, code }),
            sheet: Some(cx.weak_entity()),
            _held: Some(held),
        };
        let does = self.on_password.clone();
        // Afterwards: it may answer the sheet, which is being changed now.
        window.defer(cx, move |window, cx| does(given, window, cx));
        cx.notify();
    }

    fn ask_for(&mut self, field: Field, why: String, cx: &mut Context<Self>) {
        self.problem = Some(why);
        self.keys_to = Some(field);
        cx.notify();
    }

    /// How the server answered; whether this goes on asking.
    fn answered(&mut self, why: Option<&ClientError>, cx: &mut Context<Self>) -> bool {
        self.busy = false;
        self._dropped = None;
        let Some(Again { says, field }) = why.and_then(again) else {
            cx.emit(Over);
            return false;
        };
        if field == Field::Code {
            self.needs_code = true;
        }
        if matches!(why, Some(ClientError::WrongPassword)) {
            self.password.update(cx, |p, cx| p.set_text("", cx));
        }
        // A code works once.
        self.code.update(cx, |code, cx| code.set_text("", cx));
        self.ask_for(field, says, cx);
        true
    }
}

impl Focusable for PasswordSheet {
    /// The password: you can type at once.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.password.focus_handle(cx)
    }
}

impl Render for PasswordSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(field) = self.keys_to.take() {
            let input = match field {
                Field::Password => &self.password,
                Field::Code => &self.code,
            };
            window.focus(&input.focus_handle(cx), cx);
        }
        let t = self.theme;
        let c = t.colors;
        let title = SharedString::from(self.ask.title.clone());
        let code = (self.needs_code)
            .then(|| form::field("Two-step code", &self.code, &t, window, cx).into_any_element());
        let fields = div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(form::field("Your password", &self.password, &t, window, cx))
            .children(code)
            .children(self.problem.clone().map(|why| problem(why, &t)));
        let action = if self.busy {
            "Checking…"
        } else {
            self.ask.action
        };
        form::trap_focus(div().id("password-sheet"), &self.focus)
            // Both: Enter and Escape as in a question, and Tab walks the fields.
            .key_context(format!("{} {}", confirm::KEY_CONTEXT, form::KEY_CONTEXT).as_str())
            .role(Role::Dialog)
            .aria_label(title.clone())
            .aria_description(self.ask.detail.clone())
            .on_action(cx.listener(|this, _: &confirm::Yes, window, cx| {
                match this.cancel.is_focused(window) {
                    true => cx.emit(Over),
                    false => this.submit(window, cx),
                }
            }))
            .on_action(cx.listener(|_, _: &confirm::No, _, cx| cx.emit(Over)))
            .w(px(400.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .shadow_lg()
            .child(
                div()
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(div().text_color(c.muted).child(self.ask.detail.clone()))
            .child(in_view("password-fields", fields))
            .child(in_view(
                "password-buttons",
                div()
                    .pt(Theme::space(2))
                    .flex()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        secondary_button("password-cancel", "Cancel", &t)
                            .debug_selector(|| "password-cancel".into())
                            .track_focus(&self.cancel)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Over))),
                    )
                    .child(
                        primary_button("password-go", action, !self.busy, &t)
                            .debug_selector(|| "password-go".into())
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            ))
    }
}

#[cfg(test)]
pub(crate) mod testing {
    //! Typing a password where a page asks for one, without the shell around it.

    use gpui::VisualTestContext;

    use super::*;
    use crate::confirm::Confirmation;
    use crate::theme::Theme;

    /// The sheet for `asked`, with `password` typed and sent. It goes on answering the page's
    /// request while this is held.
    pub(crate) fn give(
        asked: &Confirmation,
        password: &str,
        rt: &tokio::runtime::Runtime,
        client: &ClientHandle,
        cx: &mut VisualTestContext,
    ) -> Entity<PasswordSheet> {
        let does = asked.on_password.clone().expect("it takes a password");
        let rt = Jobs::on(rt.handle());
        let sheet = cx.update(|window, cx| {
            cx.new(|cx| {
                let on = (&rt, client);
                PasswordSheet::new(asked.ask.clone(), does, on, Theme::load(false), window, cx)
            })
        });
        again(&sheet, password, cx);
        sheet
    }

    /// Type and send another.
    pub(crate) fn again(sheet: &Entity<PasswordSheet>, password: &str, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            sheet.update(cx, |sheet, cx| {
                sheet
                    .password
                    .update(cx, |p, cx| p.set_text(password.to_owned(), cx));
                sheet.submit(window, cx);
            })
        });
        cx.run_until_parked();
    }

    /// What it says is wrong.
    pub(crate) fn says(
        sheet: &Entity<PasswordSheet>,
        cx: &mut VisualTestContext,
    ) -> Option<String> {
        sheet.read_with(cx, |sheet, _| sheet.problem.clone())
    }
}

#[cfg(test)]
mod tests;
