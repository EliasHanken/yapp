//! Account panel (⌘, or click your name): change your password, and see and sign out the
//! devices signed in to your account.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, Window, div, px,
};
use jiff::tz::TimeZone;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{NewPassword, SessionId};
use yapp_protocol::http::SessionDto;

use crate::form::{self, FocusNextField, FocusPrevField};
use crate::shell::input_colors;
use crate::text_input::{Cancel, Submit, TextInput};
use crate::theme::Theme;

pub enum AccountEvent {
    Dismiss,
}

impl EventEmitter<AccountEvent> for AccountPanel {}

enum Sessions {
    Loading,
    Loaded(Vec<SessionDto>),
    Failed(String),
}

pub struct AccountPanel {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    tz: TimeZone,
    sessions: Sessions,
    current: Entity<TextInput>,
    new: Entity<TextInput>,
    confirm: Entity<TextInput>,
    /// Outcome of the last password change: a confirmation or an error.
    password_result: Option<Result<String, String>>,
    changing: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl AccountPanel {
    pub fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = input_colors(&theme);
        let current = cx.new(|cx| TextInput::new("Current password", colors, cx).masked());
        let new = cx.new(|cx| TextInput::new("At least 8 characters", colors, cx).masked());
        let confirm = cx.new(|cx| TextInput::new("Repeat the new password", colors, cx).masked());
        let mut subs = Vec::new();
        for input in [&current, &new, &confirm] {
            subs.push(
                cx.subscribe_in(input, window, |this, _, _: &Submit, window, cx| {
                    this.change_password(window, cx)
                }),
            );
            subs.push(cx.subscribe(input, |_, _, _: &Cancel, cx| cx.emit(AccountEvent::Dismiss)));
        }
        let mut panel = AccountPanel {
            theme,
            rt,
            client,
            tz: TimeZone::system(),
            sessions: Sessions::Loading,
            current,
            new,
            confirm,
            password_result: None,
            changing: false,
            focus: cx.focus_handle(),
            _subs: subs,
            _tasks: Vec::new(),
        };
        panel.load_sessions(cx);
        panel
    }

    fn fields(&self) -> [Entity<TextInput>; 3] {
        [self.current.clone(), self.new.clone(), self.confirm.clone()]
    }

    fn load_sessions(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.sessions().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let sessions = match job.await {
                Ok(Ok(list)) => Sessions::Loaded(list),
                Ok(Err(e)) => Sessions::Failed(account_error(&e)),
                Err(e) => Sessions::Failed(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.sessions = sessions;
                cx.notify();
            });
        }));
    }

    fn revoke(&mut self, id: SessionId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.revoke_session(id).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let failed = match job.await {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(account_error(&e)),
                Err(e) => Some(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| match failed {
                None => this.load_sessions(cx),
                Some(e) => {
                    this.sessions = Sessions::Failed(e);
                    cx.notify();
                }
            });
        }));
    }

    fn change_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.changing {
            return;
        }
        let current = self.current.read(cx).text().to_owned();
        let new = self.new.read(cx).text().to_owned();
        let confirm = self.confirm.read(cx).text().to_owned();
        if current.is_empty() {
            self.password_result = Some(Err("Enter your current password.".into()));
            cx.notify();
            return;
        }
        if let Err(problem) = check_new_password(&new, &confirm) {
            self.password_result = Some(Err(problem));
            cx.notify();
            return;
        }
        self.changing = true;
        self.password_result = None;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.change_password(&current, &new).await });
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = match job.await {
                Ok(r) => r.map_err(|e| account_error(&e)),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.changing = false;
                match result {
                    Ok(()) => {
                        for f in this.fields() {
                            f.update(cx, |f, cx| f.clear(window, cx));
                        }
                        this.password_result = Some(Ok(
                            "Password changed. Your other devices were signed out.".into(),
                        ));
                        this.load_sessions(cx);
                    }
                    Err(e) => this.password_result = Some(Err(e)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_sessions(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let body =
            match &self.sessions {
                Sessions::Loading => div().text_color(c.ink_muted).child("Loading…"),
                Sessions::Failed(e) => div().text_color(c.danger).child(e.clone()),
                Sessions::Loaded(list) => div().flex().flex_col().gap(Theme::space(2)).children(
                    list.iter().enumerate().map(|(i, s)| {
                        let id = s.id;
                        let signed_in = jiff::Timestamp::from_second(s.created_at.unix_timestamp())
                            .map(|ts| {
                                ts.to_zoned(self.tz.clone())
                                    .strftime("%-d %b %Y, %H:%M")
                                    .to_string()
                            })
                            .unwrap_or_default();
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(Theme::space(3))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(session_title(s)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(t.size.caption))
                                            .text_color(c.ink_muted)
                                            .child(format!("Signed in {signed_in}")),
                                    ),
                            )
                            .child(if s.current {
                                div()
                                    .id(("session", i))
                                    .text_size(px(t.size.caption))
                                    .text_color(c.ink_muted)
                                    .child("This device")
                            } else {
                                div()
                                    .id(("session", i))
                                    .role(Role::Button)
                                    .tab_stop(true)
                                    .text_size(px(t.size.small))
                                    .text_color(c.danger)
                                    .cursor_pointer()
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.revoke(id, cx)),
                                    )
                                    .child("Sign out")
                            })
                    }),
                ),
            };
        section(&t, "Signed-in devices").child(body)
    }
}

fn section(t: &Theme, title: &'static str) -> gpui::Div {
    div().flex().flex_col().gap(Theme::space(3)).child(
        div()
            .text_size(px(t.size.body))
            .font_weight(FontWeight::SEMIBOLD)
            .child(title),
    )
}

fn session_title(s: &SessionDto) -> String {
    s.label.clone().unwrap_or_else(|| "Unknown device".into())
}

/// Why `new` can't become the password, checked before asking the server.
fn check_new_password(new: &str, confirm: &str) -> Result<(), String> {
    NewPassword::parse(new).map_err(|e| capitalize(&e.to_string()) + ".")?;
    if new != confirm {
        return Err("The new passwords don't match.".into());
    }
    Ok(())
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars
        .next()
        .map(|f| f.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn account_error(e: &ClientError) -> String {
    match e {
        ClientError::WrongPassword => "The current password is wrong.".into(),
        ClientError::InvalidPassword(why) => capitalize(why) + ".",
        ClientError::RateLimited { retry_after_s } => {
            format!("Too many attempts. Try again in {retry_after_s} s.")
        }
        ClientError::Network(_) => "Can't reach the server.".into(),
        other => other.to_string(),
    }
}

impl Focusable for AccountPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.current.focus_handle(cx)
    }
}

impl Render for AccountPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let button: SharedString = if self.changing {
            "Changing…".into()
        } else {
            "Change password".into()
        };
        let result = self.password_result.clone().map(|r| match r {
            Ok(msg) => div().text_color(c.ink_muted).child(msg),
            Err(e) => div()
                .text_color(c.danger)
                .font_weight(FontWeight::MEDIUM)
                .child(e),
        });
        div()
            .id("account")
            .key_context(form::KEY_CONTEXT)
            .track_focus(&self.focus)
            .role(Role::Dialog)
            .aria_label("Account")
            .on_action(cx.listener(|this, _: &FocusNextField, window, cx| {
                form::step_focus(&this.fields(), 1, window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FocusPrevField, window, cx| {
                form::step_focus(&this.fields(), -1, window, cx);
                cx.notify();
            }))
            .w(px(440.0))
            .max_h(px(620.0))
            .overflow_y_scroll()
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(5))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.surface_base)
            .text_color(c.ink)
            .text_size(px(t.size.small))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(t.size.title))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Account"),
                    )
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.ink_muted)
                            .child(format!("@{}", self.client.user().username)),
                    ),
            )
            .child(
                section(&t, "Change password")
                    .child(form::field(
                        "Current password",
                        &self.current,
                        &t,
                        window,
                        cx,
                    ))
                    .child(form::field("New password", &self.new, &t, window, cx))
                    .child(form::field(
                        "Repeat new password",
                        &self.confirm,
                        &t,
                        window,
                        cx,
                    ))
                    .children(result)
                    .child(
                        div().flex().child(
                            form::primary_button("change-password", button, !self.changing, &t)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.change_password(window, cx)
                                })),
                        ),
                    ),
            )
            .child(self.render_sessions(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_password_is_checked_for_length_and_typos_before_sending() {
        assert_eq!(
            check_new_password("short", "short"),
            Err("Password must be at least 8 characters.".into())
        );
        assert_eq!(
            check_new_password("long enough", "long enuogh"),
            Err("The new passwords don't match.".into())
        );
        assert_eq!(check_new_password("long enough", "long enough"), Ok(()));
    }

    #[test]
    fn account_failures_read_as_advice() {
        assert_eq!(
            account_error(&ClientError::WrongPassword),
            "The current password is wrong."
        );
        assert_eq!(
            account_error(&ClientError::RateLimited { retry_after_s: 5 }),
            "Too many attempts. Try again in 5 s."
        );
    }
}
