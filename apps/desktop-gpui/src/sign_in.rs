//! Sign-in screen: sign in to an account, or create one with an invite link. On success
//! it hands the signed-in client to the root view (`SignedIn`), which opens the chat.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};
use url::Url;
use yapp_client_core::{ClientConfig, ClientHandle, NewAccount};

use crate::errors;
use crate::form::{self, FocusNextField, FocusPrevField};
use crate::shell::input_colors;
use crate::text_input::{Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::focus::reachable;

/// Emitted with the new client once signing in (or creating the account) succeeds.
pub struct SignedIn(pub ClientHandle);

impl EventEmitter<SignedIn> for SignIn {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    SignIn,
    /// Create an account with an invite.
    Register,
}

pub struct SignIn {
    theme: Theme,
    rt: tokio::runtime::Handle,
    config: ClientConfig,
    mode: Mode,
    server: Entity<TextInput>,
    invite: Entity<TextInput>,
    username: Entity<TextInput>,
    display_name: Entity<TextInput>,
    password: Entity<TextInput>,
    confirm: Entity<TextInput>,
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
        let theme = crate::appearance::theme(window, cx);
        let colors = input_colors(&theme);
        let server_text = config
            .server_origin
            .as_str()
            .trim_end_matches('/')
            .to_owned();
        let server = cx.new(|cx| {
            TextInput::new("https://chat.example.org", colors, cx).with_text(server_text)
        });
        let invite = cx.new(|cx| TextInput::new("Paste the invite link", colors, cx));
        let username_known = username.is_some();
        let username = cx.new(|cx| {
            TextInput::new("Username", colors, cx).with_text(username.unwrap_or_default())
        });
        let display_name = cx.new(|cx| TextInput::new("How others see you", colors, cx));
        let password = cx.new(|cx| TextInput::new("Password", colors, cx).masked());
        let confirm = cx.new(|cx| TextInput::new("Repeat the password", colors, cx).masked());
        let mut subs = vec![
            cx.observe_window_appearance(window, |this, window, cx| {
                this.theme = crate::appearance::theme(window, cx);
                let colors = input_colors(&this.theme);
                for input in this.all_inputs() {
                    input.update(cx, |i, cx| i.set_colors(colors, cx));
                }
                cx.notify();
            }),
            // A pasted link names its server: fill it in. Not when the link names the
            // inviter's own computer and a server that isn't this one is already given:
            // that link was made on the server's machine, and the code is what counts (#91).
            cx.subscribe(&invite, |this, invite, _: &Changed, cx| {
                let pasted = invite.read(cx).text().to_owned();
                if let Some(server) = yapp_protocol::invite::parse(&pasted).and_then(|l| l.server)
                    && keeps_link_server(&server, this.server.read(cx).text())
                {
                    this.server.update(cx, |s, cx| s.set_text(server, cx));
                }
            }),
        ];
        for input in [
            &server,
            &invite,
            &username,
            &display_name,
            &password,
            &confirm,
        ] {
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
            mode: Mode::SignIn,
            server,
            invite,
            username,
            display_name,
            password,
            confirm,
            notice,
            error: None,
            busy: false,
            focus: cx.focus_handle(),
            _subs: subs,
            _task: None,
        }
    }

    fn all_inputs(&self) -> [Entity<TextInput>; 6] {
        [
            self.server.clone(),
            self.invite.clone(),
            self.username.clone(),
            self.display_name.clone(),
            self.password.clone(),
            self.confirm.clone(),
        ]
    }

    /// The fields shown in the current mode, in Tab order.
    fn fields(&self) -> Vec<Entity<TextInput>> {
        match self.mode {
            Mode::SignIn => vec![
                self.server.clone(),
                self.username.clone(),
                self.password.clone(),
            ],
            Mode::Register => vec![
                self.invite.clone(),
                self.server.clone(),
                self.username.clone(),
                self.display_name.clone(),
                self.password.clone(),
                self.confirm.clone(),
            ],
        }
    }

    fn step_focus(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        form::step_focus(&self.fields(), by, window, cx);
        cx.notify();
    }

    fn switch_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = match self.mode {
            Mode::SignIn => Mode::Register,
            Mode::Register => Mode::SignIn,
        };
        self.error = None;
        self.notice = None;
        let first = self.fields()[0].clone();
        window.focus(&first.focus_handle(cx), cx);
        cx.notify();
    }

    fn text(&self, input: &Entity<TextInput>, cx: &App) -> String {
        input.read(cx).text().to_owned()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let server = self.text(&self.server, cx).trim().to_owned();
        let username = self.text(&self.username, cx).trim().to_owned();
        let password = self.text(&self.password, cx);
        let Ok(origin) = Url::parse(&server) else {
            return self.fail(format!("“{server}” is not a server address."), cx);
        };
        let mut config = self.config.clone();
        config.server_origin = origin;
        let job = match self.mode {
            Mode::SignIn => {
                if username.is_empty() || password.is_empty() {
                    return self.fail("Enter your username and password.".into(), cx);
                }
                self.rt
                    .spawn(async move { ClientHandle::login(config, &username, &password).await })
            }
            Mode::Register => {
                let invite = self.text(&self.invite, cx);
                let display_name = self.text(&self.display_name, cx);
                if let Err(problem) = form::check_invite(&invite).and_then(|()| {
                    form::check_new_password(&password, &self.text(&self.confirm, cx))
                }) {
                    return self.fail(problem, cx);
                }
                self.rt.spawn(async move {
                    let account = NewAccount {
                        invite: &invite,
                        username: &username,
                        display_name: &display_name,
                        password: &password,
                    };
                    ClientHandle::register(config, account).await
                })
            }
        };
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match job.await {
                Ok(r) => r.map_err(|e| errors::user_message(&e, &server)),
                Err(e) => Err(format!("Signing in stopped unexpectedly: {e}")),
            };
            let _ = this.update_in(cx, |this, window, cx| this.finished(result, window, cx));
        }));
        cx.notify();
    }

    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = Some(message);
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
                if self.mode == Mode::SignIn {
                    self.password.update(cx, |p, cx| p.clear(window, cx));
                    window.focus(&self.password.focus_handle(cx), cx);
                }
            }
        }
        cx.notify();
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
        let register = self.mode == Mode::Register;
        let (title, action, busy_label, switch) = if register {
            (
                "Create your account",
                "Create account",
                "Creating…",
                "Already have an account? Sign in",
            )
        } else {
            (
                "Sign in to YAPP",
                "Sign in",
                "Signing in…",
                "Have an invite? Create an account",
            )
        };
        let button: SharedString = if self.busy { busy_label } else { action }.into();
        div()
            .key_context(form::KEY_CONTEXT)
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
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.body))
            .child(
                div()
                    .id("sign-in")
                    .role(Role::Form)
                    .aria_label(title)
                    .w(px(340.0))
                    .flex()
                    .flex_col()
                    .gap(Theme::space(4))
                    .child(
                        div()
                            .text_size(px(t.size.title))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .when_some(self.notice.clone(), |d, notice| {
                        d.child(div().text_color(c.muted).child(notice))
                    })
                    .when(register, |d| {
                        d.child(form::field("Invite link", &self.invite, &t, window, cx))
                    })
                    .child(form::field("Server", &self.server, &t, window, cx))
                    .child(form::field("Username", &self.username, &t, window, cx))
                    .when(register, |d| {
                        d.child(form::field(
                            "Display name",
                            &self.display_name,
                            &t,
                            window,
                            cx,
                        ))
                    })
                    .child(form::field("Password", &self.password, &t, window, cx))
                    .when(register, |d| {
                        d.child(form::field(
                            "Repeat password",
                            &self.confirm,
                            &t,
                            window,
                            cx,
                        ))
                    })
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
                        button::primary_button("sign-in-button", button, !self.busy, &t)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    )
                    .child(
                        div()
                            .id("switch-mode")
                            .role(Role::Button)
                            .map(reachable)
                            .text_size(px(t.size.small))
                            .text_color(c.accent_text)
                            .cursor_pointer()
                            .flex()
                            .justify_center()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.switch_mode(window, cx)),
                            )
                            .child(switch),
                    ),
            )
    }
}

/// Whether a pasted invite link's `server` should replace the server field's `current`
/// text: always, unless the link names its maker's own computer while the field names
/// another server.
fn keeps_link_server(server: &str, current: &str) -> bool {
    use yapp_protocol::invite::is_loopback;
    let current = current.trim();
    !is_loopback(server) || current.is_empty() || is_loopback(current)
}

#[cfg(test)]
mod link_server_tests {
    use super::keeps_link_server;

    #[test]
    fn a_link_to_its_makers_computer_doesnt_replace_a_real_server() {
        let tailnet = "https://host.tail1.ts.net";
        assert!(!keeps_link_server("http://127.0.0.1:7292", tailnet));
        assert!(keeps_link_server(tailnet, "http://127.0.0.1:7171"));
        assert!(keeps_link_server("https://chat.example.org", tailnet));
        assert!(keeps_link_server(
            "http://127.0.0.1:7292",
            "http://127.0.0.1:7171"
        ));
        assert!(keeps_link_server("http://127.0.0.1:7292", "  "));
    }
}
