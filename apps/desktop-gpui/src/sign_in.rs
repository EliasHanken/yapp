//! Sign-in screen: sign in to an account, create one with an invite link, or set a new
//! password with a recovery code ("Forgot password?"). On success it hands the
//! signed-in client to the root view (`SignedIn`), which opens the chat. A new account's
//! recovery codes are shown first (`recovery_sheet`), and dropped once saved. If they
//! weren't (they waited too long), the client says so and the root asks for new ones.
//! An account with two-step sign-in is asked for its code after the password
//! (`code_step`). Joining with an invite asks for the link, then a name and a password
//! (`joining`). Where the server offers it, a passkey signs in instead (`passkey_step`),
//! and comes first where one was used on this computer. The server starts as the last one
//! used, with the others at its field's end (`server_field`).

mod attempt;
mod code_step;
mod joining;
mod passkey_step;
mod server_field;
#[cfg(test)]
mod tests;
mod username;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, MouseButton, NavigationDirection, ParentElement,
    Render, Role, SharedString, StatefulInteractiveElement as _, Styled, Subscription, Task,
    Window, div, prelude::FluentBuilder, px,
};
use url::Url;
use yapp_client_core::known_servers::KnownServer;
use yapp_client_core::server_address::{self, NotAnAddress, is_this_computer};
use yapp_client_core::{ClientConfig, ClientHandle, NewAccount, SignedUp};
use yapp_protocol::invite::AppInvite;

use crate::in_browser::InBrowser;
use crate::invite_offer::FormFill;

use crate::form::{self, FocusNextField, FocusPrevField};
use crate::icons::Icon;
use crate::recovery_sheet::{CodesDone, RecoverySheet};
use crate::servers::Servers;
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::ContextMenu;
use crate::ui::problem::problem;
use crate::ui::way_back::GoBack;
use attempt::{Attempt, Unclaimed};
use joining::Joining;
use server_field::Forgetting;

pub(crate) const KEY_CONTEXT: &str = "SignIn";

/// A window lower than this has its lines closer together.
const LOW: f32 = 560.0;

/// Beside the recovery code's label, for someone who has none (#847).
const NO_CODE: &str = "No code? Ask whoever runs your server.";

/// Emitted with the new client once signing in (or creating the account) succeeds.
pub struct SignedIn {
    pub client: ClientHandle,
    /// The new account's recovery codes were put off ("Later"): not asked for again
    /// until the next launch.
    pub codes_put_off: bool,
}

impl SignedIn {
    fn new(client: ClientHandle) -> SignedIn {
        SignedIn {
            client,
            codes_put_off: false,
        }
    }
}

impl EventEmitter<SignedIn> for SignIn {}

/// The password was right, but a newer YAPP kept this account here, and this one can't read that.
pub(crate) struct TooOld;

impl EventEmitter<TooOld> for SignIn {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    SignIn,
    /// Create an account with an invite.
    Register,
    /// Set a new password with a recovery code.
    Recover,
    /// The two-step code, after a right password (held in its field until this ends).
    Code,
    /// A passkey's page is open in the browser: waiting, with no fields.
    Passkey,
}

impl Mode {
    /// Which step of signing in its failures come from.
    fn step(self) -> code_step::Step {
        match self {
            Mode::Code => code_step::Step::Code,
            Mode::SignIn | Mode::Register | Mode::Recover | Mode::Passkey => {
                code_step::Step::Password
            }
        }
    }
}

/// What a submit came back with.
enum Done {
    SignedIn(ClientHandle),
    SignedUp(SignedUp),
}

impl Done {
    fn client(&self) -> &ClientHandle {
        match self {
            Done::SignedIn(client) => client,
            Done::SignedUp(new) => &new.client,
        }
    }
}

pub struct SignIn {
    theme: Theme,
    rt: crate::job::Jobs,
    servers: Servers,
    /// The server this start goes to, and the ones this computer signed in to before.
    usual: Option<Url>,
    known: Vec<KnownServer>,
    /// The list of those, at the server's field.
    server_menu: ContextMenu<()>,
    /// The question before one of them is forgotten with what it left here.
    forgetting: Option<Forgetting>,
    mode: Mode,
    server: Entity<TextInput>,
    invite: Entity<TextInput>,
    username: Entity<TextInput>,
    display_name: Entity<TextInput>,
    password: Entity<TextInput>,
    confirm: Entity<TextInput>,
    recovery_code: Entity<TextInput>,
    /// The two-step code (`Mode::Code`).
    code: Entity<TextInput>,
    /// A new account's recovery codes, shown before the chat opens; its client waits.
    codes: Option<(Entity<RecoverySheet>, ClientHandle, Subscription)>,
    /// The server that said passkeys can sign in there.
    passkeys_at: Option<Url>,
    /// The server passkeys were asked of, and the address it said they work at instead.
    passkeys_elsewhere: Option<(Url, Url)>,
    /// The server the password was asked for, where the passkey comes first.
    password_for: Option<Url>,
    /// The passkey's button, where the keys start then.
    passkey_button: FocusHandle,
    /// The passkey page being waited for (`Mode::Passkey`).
    in_browser: Option<InBrowser>,
    /// How far joining with an invite is (`Mode::Register`).
    joining: Joining,
    /// "Change" was pressed on the server's or the username's line: its field shows.
    server_open: bool,
    username_open: bool,
    /// Why the user is here, e.g. their session was signed out elsewhere.
    notice: Option<String>,
    /// A join-only invite link that asked to sign in first: asked about again after.
    follow_up: Option<AppInvite>,
    error: Option<String>,
    busy: bool,
    /// What's on its way, and to which server.
    attempt: Option<Attempt>,
    /// The server the two-step code is for: the one that took the password (`Mode::Code`).
    code_for: Option<Url>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
    /// Asking the server whether it offers passkeys.
    _asking: Option<Task<()>>,
    /// Asks it once typing its address stops.
    _typing: Option<Task<()>>,
}

impl SignIn {
    pub fn new(
        rt: crate::job::Jobs,
        servers: Servers,
        username: Option<String>,
        notice: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme = crate::appearance::theme(window, cx);
        let colors = input_colors(&theme);
        let (usual, known) = (servers.usual(), servers.known());
        let server_text = usual.as_ref().map(address).unwrap_or_default();
        let server =
            cx.new(|cx| TextInput::new("chat.example.org", colors, cx).with_text(server_text));
        let invite = cx.new(|cx| TextInput::new("Paste the invite link", colors, cx));
        let username = cx.new(|cx| {
            TextInput::new("Username", colors, cx).with_text(username.unwrap_or_default())
        });
        let display_name = cx.new(|cx| TextInput::new("How others see you", colors, cx));
        let password = cx.new(|cx| TextInput::new("Password", colors, cx).masked());
        let confirm = cx.new(|cx| TextInput::new("Repeat the password", colors, cx).masked());
        let recovery_code = cx.new(|cx| TextInput::new("yapp_r_…", colors, cx));
        let code = cx.new(|cx| TextInput::new("123456", colors, cx));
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
            cx.subscribe_in(&invite, window, |this, invite, _: &Changed, window, cx| {
                let pasted = invite.read(cx).text().to_owned();
                if let Some(server) = yapp_protocol::invite::parse(&pasted).and_then(|l| l.server)
                    && keeps_link_server(&server, this.server.read(cx).text())
                {
                    this.set_server(server, window, cx);
                }
                this.invite_changed(cx);
            }),
            cx.subscribe(&server, |this, _, _: &Changed, cx| {
                this.invite_changed(cx);
                this.server_changed(cx);
            }),
            // The username follows it.
            cx.subscribe(&display_name, |_, _, _: &Changed, cx| cx.notify()),
            // Digits only, and it goes by itself at the sixth.
            cx.subscribe_in(&code, window, |this, code, _: &Changed, window, cx| {
                let typed = code.read(cx).text().to_owned();
                let kept = form::code_digits(&typed);
                if kept != typed {
                    // Changed again, with only the digits: that one goes on.
                    code.update(cx, |c, cx| c.set_text(kept, cx));
                } else if this.mode == Mode::Code && code_step::complete(&kept).is_some() {
                    this.submit(window, cx);
                }
            }),
            cx.subscribe_in(&code, window, |this, _, _: &Cancel, window, cx| {
                this.back_to_password(window, cx)
            }),
        ];
        for input in [
            &server,
            &invite,
            &username,
            &display_name,
            &password,
            &confirm,
            &recovery_code,
            &code,
        ] {
            subs.push(
                cx.subscribe_in(input, window, |this, _, _: &Submit, window, cx| {
                    this.submit(window, cx)
                }),
            );
        }
        subs.push(cx.on_blur(&server.focus_handle(cx), window, |this, _, cx| {
            this.ask_for_passkeys(cx)
        }));
        let mut form = SignIn {
            theme,
            rt,
            servers,
            usual,
            known,
            server_menu: ContextMenu::new(cx),
            forgetting: None,
            mode: Mode::SignIn,
            server,
            invite,
            username,
            display_name,
            password,
            confirm,
            recovery_code,
            code,
            codes: None,
            passkeys_at: None,
            passkeys_elsewhere: None,
            password_for: None,
            passkey_button: cx.focus_handle(),
            in_browser: None,
            joining: Joining::default(),
            server_open: false,
            username_open: false,
            notice,
            follow_up: None,
            error: None,
            busy: false,
            attempt: None,
            code_for: None,
            focus: cx.focus_handle(),
            _subs: subs,
            _task: None,
            _asking: None,
            _typing: None,
        };
        window.focus(&form.first_at_start(cx), cx);
        form.ask_for_passkeys(cx);
        form
    }

    fn all_inputs(&self) -> [Entity<TextInput>; 8] {
        [
            self.server.clone(),
            self.invite.clone(),
            self.username.clone(),
            self.display_name.clone(),
            self.password.clone(),
            self.confirm.clone(),
            self.recovery_code.clone(),
            self.code.clone(),
        ]
    }

    /// Where the keys start in the current mode.
    fn first_focus(&self, cx: &App) -> FocusHandle {
        let first = match self.mode {
            Mode::Passkey => return self.focus.clone(),
            Mode::SignIn if self.passkey_first(cx) => return self.passkey_button.clone(),
            Mode::SignIn | Mode::Recover => &self.server,
            Mode::Register if self.at_place() => &self.display_name,
            Mode::Register => &self.invite,
            Mode::Code => &self.code,
        };
        first.focus_handle(cx)
    }

    /// Where they start when the screen opens: at what isn't known yet.
    fn first_at_start(&self, cx: &App) -> FocusHandle {
        let empty = |input: &Entity<TextInput>| input.read(cx).text().is_empty();
        let first = match (self.passkey_first(cx), empty(&self.server)) {
            (true, _) => return self.passkey_button.clone(),
            (_, true) => &self.server,
            _ if empty(&self.username) => &self.username,
            _ => &self.password,
        };
        first.focus_handle(cx)
    }

    /// Tab, through the fields and then the buttons.
    fn step_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        form::step_focus_within(&self.focus, forward, window, cx);
        cx.notify();
    }

    fn switch_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let to = match self.mode {
            Mode::SignIn => Mode::Register,
            Mode::Register | Mode::Recover | Mode::Code | Mode::Passkey => Mode::SignIn,
        };
        self.set_mode(to, window, cx);
    }

    /// An invite link the person chose to use (`invite_offer::form_fill`): its server,
    /// said plainly, then the sign-up form with the invite, or (for the usual server
    /// only) signing in, after which it's asked about again ([`Self::take_follow_up`]).
    pub fn use_invite(&mut self, fill: &FormFill, window: &mut Window, cx: &mut Context<Self>) {
        self.set_server(fill.server.clone(), window, cx);
        if fill.clear_username {
            self.username.update(cx, |i, cx| i.clear(window, cx));
        }
        let mode = match &fill.register_with {
            Some(link) => {
                self.invite.update(cx, |i, cx| i.set_text(link.clone(), cx));
                Mode::Register
            }
            None => Mode::SignIn,
        };
        self.follow_up = fill.then_ask.clone();
        self.set_mode(mode, window, cx);
        // The server and invite are in; what's left is the person's own.
        match mode {
            Mode::Register => {
                // The usual server stands on its line; another one is worth a sentence.
                self.notice = fill.clear_username.then(|| fill.notice.clone());
                self.arrive(fill.workspace.clone(), window, cx);
            }
            _ => {
                self.notice = Some(fill.notice.clone());
                self.ask_for_passkeys(cx);
                window.focus(&self.username.focus_handle(cx), cx);
            }
        }
    }

    /// The invite to ask about again once signed in.
    pub fn take_follow_up(&mut self) -> Option<AppInvite> {
        self.follow_up.take()
    }

    fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        self.give_up();
        if self.mode == Mode::Code {
            self.end_code_step(window, cx);
        }
        self.mode = mode;
        // Leaving the wait for the browser stops it.
        self.in_browser = None;
        self.stop_asking();
        self.joining = Joining::Link;
        self.forgetting = None;
        self.server_open = false;
        self.show_password(false, cx);
        // A typed code or new password isn't kept for another form.
        self.recovery_code.update(cx, |i, cx| i.clear(window, cx));
        self.error = None;
        self.passkeys_elsewhere = None;
        self.notice = None;
        window.focus(&self.first_focus(cx), cx);
        cx.notify();
    }

    /// The password was right at `server`: ask for the two-step code, holding the password
    /// (in its field, not shown) until this step ends. Both go to that server only.
    fn ask_code(&mut self, server: Url, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = Mode::Code;
        self.code_for = Some(server);
        self.error = None;
        self.notice = None;
        self.code.update(cx, |i, cx| i.clear(window, cx));
        window.focus(&self.code.focus_handle(cx), cx);
        // It may not have been asked yet, or not have answered.
        self.ask_for_passkeys(cx);
        cx.notify();
    }

    /// The code step is over: the password it held and the code are forgotten.
    fn end_code_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.code_for = None;
        self.forget_secrets(window, cx);
    }

    /// Empty every field that holds one.
    fn forget_secrets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_password(false, cx);
        for input in [
            &self.password,
            &self.confirm,
            &self.recovery_code,
            &self.code,
        ] {
            input.update(cx, |i, cx| i.clear(window, cx));
        }
    }

    /// Show the password as typed, or as dots.
    fn show_password(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.password.update(cx, |i, cx| i.set_masked(!shown, cx));
        cx.notify();
    }

    /// The password's field, called `label`, with the eye that shows what's typed.
    fn render_password(
        &self,
        label: &'static str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shown = !self.password.read(cx).is_masked();
        let (glyph, name) = match shown {
            true => (Icon::Hide, "Hide password"),
            false => (Icon::Show, "Show password"),
        };
        let eye = IconButton::new("password-eye", glyph, name)
            .build(&self.theme)
            .size(px(22.0))
            .on_click(cx.listener(move |this, _, _, cx| this.show_password(!shown, cx)))
            .into_any_element();
        form::field_ending(label, &self.password, eye, &self.theme, window, cx).into_any_element()
    }

    /// Sign in (or this form's `action`), and the passkey where the server offers it.
    fn render_buttons(&self, action: SharedString, cx: &mut Context<Self>) -> AnyElement {
        let code = self.mode == Mode::Code;
        div()
            .flex()
            // Side by side, as wide as each other. With the code there are more words, so
            // one stands over the other.
            .when(code, |d| d.flex_col())
            .gap(Theme::space(2))
            .child(
                button::primary_button("sign-in-button", action, !self.busy, &self.theme)
                    .debug_selector(|| "sign-in-button".to_owned())
                    .when(!code, |d| d.flex_1())
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
            )
            .children(self.render_passkey_button(cx))
            .into_any_element()
    }

    /// Back from the code step to the username and password.
    fn back_to_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode != Mode::Code || self.busy {
            return;
        }
        self.set_mode(Mode::SignIn, window, cx);
        window.focus(&self.password.focus_handle(cx), cx);
    }

    fn text(&self, input: &Entity<TextInput>, cx: &App) -> String {
        input.read(cx).text().to_owned()
    }

    /// The server its field names. Every use of the field reads it here.
    fn server_typed(&self, cx: &App) -> Result<Url, NotAnAddress> {
        server_address::read(self.server.read(cx).text())
    }

    /// The server this step is about: the field's, or with the code, the one that took the
    /// password.
    fn server_here(&self, cx: &App) -> Result<Url, NotAnAddress> {
        match &self.code_for {
            Some(server) => Ok(server.clone()),
            None => self.server_typed(cx),
        }
    }

    /// Put `server` in its field for the person: picked, or from a link. What they typed
    /// for another one isn't for this one. (Typing in the field themselves, they see both.)
    fn set_server(&mut self, server: String, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.server_typed(cx).ok();
        self.server.update(cx, |s, cx| s.set_text(server, cx));
        if self.server_typed(cx).ok() != before {
            self.give_up();
            self.forget_secrets(window, cx);
        }
    }

    /// What to connect to `server` with.
    fn config_for(&self, server: Url) -> ClientConfig {
        self.servers.config(server)
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.mode == Mode::Register && !self.at_place() {
            return self.ask_place(window, cx);
        }
        if self.passkey_first(cx) {
            return self.start_passkey(window, cx);
        }
        let server = match self.server_here(cx) {
            Ok(server) => server,
            Err(why) => return self.fail(why.to_string(), cx),
        };
        let username = self.text(&self.username, cx).trim().to_owned();
        let password = self.text(&self.password, cx);
        let config = self.config_for(server.clone());
        let job = match self.mode {
            Mode::Passkey => return,
            Mode::SignIn => {
                if username.is_empty() || password.is_empty() {
                    return self.fail("Enter your username and password.".into(), cx);
                }
                self.rt.spawn(async move {
                    ClientHandle::login(config, &username, &password, None)
                        .await
                        .map(|client| Unclaimed::new(Done::SignedIn(client)))
                })
            }
            Mode::Code => {
                let Some(code) = code_step::complete(&self.text(&self.code, cx)) else {
                    return self.fail(yapp_client_core::two_factor::NOT_A_CODE.into(), cx);
                };
                self.rt.spawn(async move {
                    ClientHandle::login(config, &username, &password, Some(&code))
                        .await
                        .map(|client| Unclaimed::new(Done::SignedIn(client)))
                })
            }
            Mode::Recover => {
                let code = self.text(&self.recovery_code, cx);
                if username.is_empty() {
                    return self.fail("Enter your username.".into(), cx);
                }
                if let Err(problem) = form::check_recovery_code(&code).and_then(|()| {
                    form::check_new_password(&password, &self.text(&self.confirm, cx))
                }) {
                    return self.fail(problem, cx);
                }
                self.rt.spawn(async move {
                    ClientHandle::recover(config, &username, &code, &password)
                        .await
                        .map(|client| Unclaimed::new(Done::SignedIn(client)))
                })
            }
            Mode::Register => {
                let invite = self.text(&self.invite, cx);
                let display_name = self.text(&self.display_name, cx);
                if display_name.trim().is_empty() {
                    window.focus(&self.display_name.focus_handle(cx), cx);
                    return self.fail("Say what we should call you.".into(), cx);
                }
                // Enter after the name goes on to the password.
                if password.is_empty() {
                    self.error = None;
                    window.focus(&self.password.focus_handle(cx), cx);
                    return cx.notify();
                }
                let username = self.username_to_join(cx);
                // One entry: the eye shows it, and recovery codes help if it's lost.
                if let Err(problem) = form::check_new_password(&password, &password) {
                    window.focus(&self.password.focus_handle(cx), cx);
                    return self.fail(problem, cx);
                }
                self.rt.spawn(async move {
                    let account = NewAccount {
                        invite: &invite,
                        username: &username,
                        display_name: &display_name,
                        password: &password,
                    };
                    ClientHandle::register(config, account)
                        .await
                        .map(|new| Unclaimed::new(Done::SignedUp(new)))
                })
            }
        };
        self.sent(server.clone(), job.abort_handle());
        self.error = None;
        self.passkeys_elsewhere = None;
        let step = self.mode.step();
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match job.await.map(|r| r.map(Unclaimed::take)) {
                Ok(r) => r.map_err(|e| code_step::after_failure(step, &e, &address(&server))),
                Err(e) => {
                    let why = format!("Signing in stopped unexpectedly: {e}");
                    Err(match step {
                        code_step::Step::Code => code_step::Failed::AnotherCode(why),
                        code_step::Step::Password => code_step::Failed::Password(why),
                    })
                }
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
        result: Result<Done, code_step::Failed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let server = self.answered();
        if let Ok(done) = &result {
            // Now, not once the recovery codes are read: the app may be quit there.
            self.servers.signed_in(done.client());
        }
        match result {
            Ok(Done::SignedIn(client)) => {
                self.end_code_step(window, cx);
                cx.emit(SignedIn::new(client))
            }
            Ok(Done::SignedUp(SignedUp {
                client,
                recovery_codes,
            })) => {
                match recovery_codes {
                    // A server that makes none.
                    None => cx.emit(SignedIn::new(client)),
                    Some(codes) => {
                        let (theme, rt, owner) = (self.theme, self.rt.clone(), client.clone());
                        // "Later" too: offline, a confirm that keeps failing isn't a dead
                        // end; the app asks again next launch.
                        let sheet = cx
                            .new(|cx| RecoverySheet::new(codes, owner, rt, theme, cx).with_later());
                        let sub = cx.subscribe(&sheet, |this, _, done: &CodesDone, cx| {
                            // The sheet dropped the codes; now the chat (or, if they
                            // weren't saved in time, the root asks for new ones).
                            if let Some((_, client, _)) = this.codes.take() {
                                cx.emit(SignedIn {
                                    client,
                                    codes_put_off: *done == CodesDone::Later,
                                });
                            }
                        });
                        window.focus(&sheet.focus_handle(cx), cx);
                        self.codes = Some((sheet, client, sub));
                    }
                }
            }
            Err(code_step::Failed::TooOld) => cx.emit(TooOld),
            Err(code_step::Failed::AskCode) => {
                if let Some(server) = server {
                    self.ask_code(server, window, cx)
                }
            }
            Err(code_step::Failed::AnotherUsername(e)) => {
                self.change_username(window, cx);
                self.error = Some(e);
            }
            Err(code_step::Failed::AnotherCode(e)) => {
                self.error = Some(e);
                if self.mode == Mode::Code {
                    self.code.update(cx, |c, cx| c.clear(window, cx));
                    window.focus(&self.code.focus_handle(cx), cx);
                }
            }
            Err(code_step::Failed::Password(e)) => {
                if self.mode == Mode::Code {
                    self.set_mode(Mode::SignIn, window, cx);
                }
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
        let recover = self.mode == Mode::Recover;
        let (joining_title, joining_action, joining_busy) = self.joining.words();
        let (title, action, busy_label, switch): (SharedString, SharedString, _, _) =
            match self.mode {
                Mode::Register => (
                    joining_title.into(),
                    joining_action.into(),
                    joining_busy,
                    "Already have an account? Sign in",
                ),
                Mode::SignIn => (
                    "Sign in to YAPP".into(),
                    "Sign in".into(),
                    "Signing in…",
                    "Have an invite? Create an account",
                ),
                Mode::Recover => (
                    "Set a new password".into(),
                    "Set password and sign in".into(),
                    "Setting…",
                    "Remembered it? Sign in",
                ),
                Mode::Passkey => (passkey_step::TITLE.into(), "".into(), "", ""),
                // The way back is at its top.
                Mode::Code => (code_step::TITLE.into(), "Verify".into(), "Verifying…", ""),
            };
        let code = self.mode == Mode::Code;
        let password_label = match recover {
            true => "New password",
            false => "Password",
        };
        let screen = div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.body));
        if let Some((sheet, _, _)) = &self.codes {
            return screen.child(div().w(px(420.0)).child(sheet.clone()));
        }
        let screen =
            screen
                .key_context(format!("{KEY_CONTEXT} {}", form::KEY_CONTEXT).as_str())
                .track_focus(&self.focus)
                .on_action(
                    cx.listener(|this, _: &GoBack, window, cx| this.back_to_password(window, cx)),
                )
                .on_mouse_down(
                    MouseButton::Navigate(NavigationDirection::Back),
                    cx.listener(|this, _, window, cx| this.back_to_password(window, cx)),
                )
                .on_action(cx.listener(|this, _: &FocusNextField, window, cx| {
                    this.step_focus(true, window, cx)
                }))
                .on_action(cx.listener(|this, _: &FocusPrevField, window, cx| {
                    this.step_focus(false, window, cx)
                }));
        if self.mode == Mode::Passkey {
            return screen.child(self.render_passkey_step(cx));
        }
        self.server_menu.settle(window, cx);
        let passkey_first = self.passkey_first(cx);
        let password_form = !code && !register && !passkey_first;
        // Room for every line in the lowest window too.
        let low = window.viewport_size().height < px(LOW);
        let button = match self.busy {
            true => busy_label.into(),
            false => action,
        };
        let screen = screen.child(
            div()
                .id("sign-in")
                .debug_selector(|| "sign-in".to_owned())
                .role(Role::Form)
                .aria_label(title.clone())
                .w(px(340.0))
                .flex()
                .flex_col()
                .gap(Theme::space(if low { 2 } else { 4 }))
                .child(match code {
                    true => self.render_code_title(cx),
                    false => self.render_place_title(title, cx),
                })
                .when_some(self.notice.clone(), |d, notice| {
                    d.child(div().text_color(c.muted).child(notice))
                })
                .when(code, |d| {
                    d.child(
                        div()
                            .text_color(c.muted)
                            .child("Enter the 6-digit code from your authenticator app."),
                    )
                    .child(form::field("Code", &self.code, &t, window, cx))
                })
                .when(register, |d| d.children(self.render_joining(window, cx)))
                .when(!code && !register, |d| {
                    d.child(self.render_server_field(window, cx))
                })
                .when(password_form, |d| {
                    d.child(form::field("Username", &self.username, &t, window, cx))
                })
                .when(recover, |d| {
                    let label = "Recovery code";
                    let hint = div()
                        .id("no-recovery-code")
                        .debug_selector(|| "no-recovery-code".to_owned())
                        .role(Role::Note)
                        .aria_label(NO_CODE)
                        // On the label's line: the lowest window has none to spare. Clear
                        // of the label in a wider font too.
                        .absolute()
                        .top_0()
                        .left(px(100.0))
                        .right_0()
                        .text_right()
                        .truncate()
                        .text_size(px(t.size.small))
                        .text_color(c.muted)
                        .child(NO_CODE);
                    d.child(
                        div()
                            .relative()
                            .child(form::field(label, &self.recovery_code, &t, window, cx))
                            .child(hint),
                    )
                })
                .when(password_form, |d| {
                    d.child(self.render_password(password_label, window, cx))
                })
                .when(recover, |d| {
                    let label = "Repeat new password";
                    d.child(form::field(label, &self.confirm, &t, window, cx))
                })
                .when_some(self.error.clone(), |d, e| {
                    d.child(problem(e, &t).font_weight(FontWeight::MEDIUM))
                })
                .children(self.render_passkeys_elsewhere(cx))
                .child(match passkey_first {
                    true => self.render_passkey_first(cx),
                    false => self.render_buttons(button, cx),
                })
                .when(!code, |d| {
                    let press = cx.listener(|this, _, window, cx| this.switch_mode(window, cx));
                    d.child(
                        div()
                            .id("switch-mode")
                            .role(Role::Button)
                            .aria_label(switch)
                            .map(reachable)
                            .focus_visible(|s| s.underline())
                            .text_size(px(t.size.small))
                            .text_color(c.accent_text)
                            .cursor_pointer()
                            .flex()
                            .justify_center()
                            .on_click(press)
                            .child(switch),
                    )
                })
                .when((self.mode == Mode::SignIn && password_form) || code, |d| {
                    let forgot = match code {
                        true => "Lost your phone? Use a recovery code",
                        false => "Forgot password? Use a recovery code",
                    };
                    d.child(
                        div()
                            .id("forgot-password")
                            .role(Role::Button)
                            .aria_label(forgot)
                            .map(reachable)
                            .focus_visible(|s| s.underline())
                            .text_size(px(t.size.small))
                            .text_color(c.muted)
                            .cursor_pointer()
                            .flex()
                            .justify_center()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_mode(Mode::Recover, window, cx)
                            }))
                            .child(forgot),
                    )
                }),
        );
        screen.children(self.render_forgetting())
    }
}

/// `server`'s address in full, as the form and what goes wrong say it.
fn address(server: &Url) -> String {
    server.origin().ascii_serialization()
}

/// Whether a pasted invite link's `server` should replace the server field's `current`
/// text: always, unless the link names its maker's own computer while the field names
/// another server.
fn keeps_link_server(server: &str, current: &str) -> bool {
    let is_here = |typed| server_address::read(typed).map(|s| is_this_computer(&s));
    is_here(server) != Ok(true) || is_here(current) != Ok(false)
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
        // Typed without a scheme it's the same server.
        assert!(!keeps_link_server(
            "http://127.0.0.1:7292",
            "host.tail1.ts.net"
        ));
        assert!(keeps_link_server("http://127.0.0.1:7292", "localhost:7171"));
    }
}
