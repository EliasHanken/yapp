//! Sign-in screen: server address, username and password. On success it hands the
//! signed-in client to the root view (`SignedIn`), which opens the chat.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, Window, actions, div,
    prelude::FluentBuilder, px,
};
use url::Url;
use yapp_client_core::{ClientConfig, ClientError, ClientHandle};

use crate::shell::input_colors;
use crate::text_input::{Submit, TextInput};
use crate::theme::Theme;

actions!(yapp, [FocusNextField, FocusPrevField]);

pub const KEY_CONTEXT: &str = "SignIn";

/// Emitted with the new client once signing in succeeds.
pub struct SignedIn(pub ClientHandle);

impl EventEmitter<SignedIn> for SignIn {}

pub struct SignIn {
    theme: Theme,
    rt: tokio::runtime::Handle,
    config: ClientConfig,
    server: Entity<TextInput>,
    username: Entity<TextInput>,
    password: Entity<TextInput>,
    /// Why the user is here, e.g. their session was signed out elsewhere.
    notice: Option<String>,
    error: Option<String>,
    busy: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

impl SignIn {
    pub fn new(
        rt: tokio::runtime::Handle,
        config: ClientConfig,
        username: Option<String>,
        notice: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme = Theme::for_appearance(window.appearance());
        let colors = input_colors(&theme);
        let server_text = config
            .server_origin
            .as_str()
            .trim_end_matches('/')
            .to_owned();
        let server =
            cx.new(|cx| TextInput::new("http://127.0.0.1:7171", colors, cx).with_text(server_text));
        let username_known = username.is_some();
        let username = cx.new(|cx| {
            TextInput::new("Username", colors, cx).with_text(username.unwrap_or_default())
        });
        let password = cx.new(|cx| TextInput::new("Password", colors, cx).masked());
        let mut subs = vec![cx.observe_window_appearance(window, |this, window, cx| {
            this.theme = Theme::for_appearance(window.appearance());
            let colors = input_colors(&this.theme);
            for input in this.fields() {
                input.update(cx, |i, cx| i.set_colors(colors, cx));
            }
            cx.notify();
        })];
        for input in [&server, &username, &password] {
            subs.push(
                cx.subscribe_in(input, window, |this, _, _: &Submit, window, cx| {
                    this.submit(window, cx)
                }),
            );
        }
        let first = if username_known { &password } else { &username };
        window.focus(&first.focus_handle(cx), cx);
        SignIn {
            theme,
            rt,
            config,
            server,
            username,
            password,
            notice,
            error: None,
            busy: false,
            focus: cx.focus_handle(),
            _subs: subs,
            _task: None,
        }
    }

    fn fields(&self) -> [Entity<TextInput>; 3] {
        [
            self.server.clone(),
            self.username.clone(),
            self.password.clone(),
        ]
    }

    fn step_focus(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let fields = self.fields();
        let current = fields
            .iter()
            .position(|f| f.focus_handle(cx).is_focused(window))
            .unwrap_or(0);
        let next = (current as isize + by).rem_euclid(fields.len() as isize) as usize;
        window.focus(&fields[next].focus_handle(cx), cx);
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let server = self.server.read(cx).text().trim().to_owned();
        let username = self.username.read(cx).text().trim().to_owned();
        let password = self.password.read(cx).text().to_owned();
        if username.is_empty() || password.is_empty() {
            self.error = Some("Enter your username and password.".into());
            cx.notify();
            return;
        }
        let Ok(origin) = Url::parse(&server) else {
            self.error = Some(format!("“{server}” is not a server address."));
            cx.notify();
            return;
        };
        let mut config = self.config.clone();
        config.server_origin = origin;
        self.busy = true;
        self.error = None;
        let job = self
            .rt
            .spawn(async move { ClientHandle::login(config, &username, &password).await });
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match job.await {
                Ok(r) => r.map_err(|e| sign_in_error(&e, &server)),
                Err(e) => Err(format!("Signing in stopped unexpectedly: {e}")),
            };
            let _ = this.update_in(cx, |this, window, cx| this.finished(result, window, cx));
        }));
        cx.notify();
    }

    fn finished(
        &mut self,
        result: Result<ClientHandle, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match result {
            Ok(client) => cx.emit(SignedIn(client)),
            Err(e) => {
                self.error = Some(e);
                self.password.update(cx, |p, cx| p.clear(window, cx));
                window.focus(&self.password.focus_handle(cx), cx);
            }
        }
        cx.notify();
    }

    fn render_field(
        &self,
        label: &'static str,
        input: &Entity<TextInput>,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let focused = input.focus_handle(cx).is_focused(window);
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(
                div()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::MEDIUM)
                    .child(label),
            )
            .child(
                div()
                    .id(label)
                    .role(Role::TextInput)
                    .aria_label(label)
                    .px(Theme::space(3))
                    .py(Theme::space(2))
                    .rounded(px(t.radius.md))
                    .border_1()
                    .border_color(if focused { c.focus_ring } else { c.line })
                    .bg(c.surface_base)
                    .child(input.clone()),
            )
    }
}

/// What to tell the user when signing in fails.
fn sign_in_error(e: &ClientError, server: &str) -> String {
    match e {
        ClientError::InvalidCredentials => "Wrong username or password.".into(),
        ClientError::RateLimited { retry_after_s } => {
            format!("Too many attempts. Try again in {retry_after_s} s.")
        }
        ClientError::Network(_) => format!("Can't reach {server}. Is the server running?"),
        ClientError::UnsupportedOrigin(why) => format!("This server can't be used yet: {why}"),
        other => other.to_string(),
    }
}

impl Focusable for SignIn {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SignIn {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let button: SharedString = if self.busy {
            "Signing in…".into()
        } else {
            "Sign in".into()
        };
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &FocusNextField, window, cx| this.step_focus(1, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &FocusPrevField, window, cx| this.step_focus(-1, window, cx)),
            )
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(c.surface_base)
            .text_color(c.ink)
            .text_size(px(t.size.body))
            .child(
                div()
                    .id("sign-in")
                    .role(Role::Form)
                    .aria_label("Sign in")
                    .w(px(340.0))
                    .flex()
                    .flex_col()
                    .gap(Theme::space(4))
                    .child(
                        div()
                            .text_size(px(t.size.title))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Sign in to YAPP"),
                    )
                    .when_some(self.notice.clone(), |d, notice| {
                        d.child(div().text_color(c.ink_muted).child(notice))
                    })
                    .child(self.render_field("Server", &self.server, window, cx))
                    .child(self.render_field("Username", &self.username, window, cx))
                    .child(self.render_field("Password", &self.password, window, cx))
                    .when_some(self.error.clone(), |d, e| {
                        d.child(
                            div()
                                .id("sign-in-error")
                                .role(Role::Alert)
                                .text_color(c.danger)
                                .font_weight(FontWeight::MEDIUM)
                                .child(e),
                        )
                    })
                    .child(
                        div()
                            .id("sign-in-button")
                            .role(Role::Button)
                            .tab_stop(true)
                            .py(Theme::space(2))
                            .rounded(px(t.radius.md))
                            .bg(c.accent)
                            .text_color(c.surface_base)
                            .font_weight(FontWeight::SEMIBOLD)
                            .flex()
                            .justify_center()
                            .when(self.busy, |d| d.opacity(0.6))
                            .when(!self.busy, |d| d.cursor_pointer())
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                            .child(button),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_failures_read_as_advice_not_internals() {
        let s = "http://127.0.0.1:7171";
        assert_eq!(
            sign_in_error(&ClientError::InvalidCredentials, s),
            "Wrong username or password."
        );
        assert_eq!(
            sign_in_error(&ClientError::RateLimited { retry_after_s: 30 }, s),
            "Too many attempts. Try again in 30 s."
        );
        assert_eq!(
            sign_in_error(&ClientError::Network("error sending request".into()), s),
            "Can't reach http://127.0.0.1:7171. Is the server running?"
        );
    }
}
