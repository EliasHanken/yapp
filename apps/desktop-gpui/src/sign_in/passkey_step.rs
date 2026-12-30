//! Signing in with a passkey (`passkeys.v1`, docs/plans/2026-12-22-passkeys.md): the
//! button, on servers that offer it, and waiting for the browser. The password form stays
//! as it is, and is where any failure leads back to.

use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Focusable as _, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use url::Url;
use yapp_client_core::passkeys::PasskeySignIn;
use yapp_client_core::server_address::{self, NotAnAddress};
use yapp_client_core::{ClientError, ClientHandle};

use super::code_step::Failed;
use super::{Done, Mode, SignIn, Unclaimed, address};
use crate::errors;
use crate::in_browser::{IN_BROWSER, InBrowser};
use crate::job::Answer;
use crate::theme::Theme;
use crate::ui::button;

pub(super) const TITLE: &str = "Sign in with a passkey";
/// The button beside Sign in, and the one under the two-step code.
const USE: &str = "Use a passkey";
const USE_INSTEAD: &str = "Use a passkey instead";
/// Beneath the main button, where a passkey was used before: the form as it was.
const USE_PASSWORD: &str = "Use your password";
/// How long the server's field rests before its address counts as typed.
const TYPED_AFTER: Duration = Duration::from_millis(600);
/// Puts the address passkeys work at, which the line above it names, in the form.
const USE_ADDRESS: &str = "Use that address";

type Finishing = Answer<Result<Unclaimed, ClientError>>;

impl SignIn {
    /// Ask the server this step is about whether passkeys can sign in there. Asked when the form
    /// opens, when typing the address stops and it reads as whole, and when its field is
    /// left. Only while signing in: joining asks an invite's server nothing before you go
    /// on.
    pub(super) fn ask_for_passkeys(&mut self, cx: &mut Context<Self>) {
        if !self.may_use_passkey() {
            return;
        }
        let Ok(server) = self.server_here(cx) else {
            return;
        };
        if self.passkeys_at.as_ref() == Some(&server) {
            return;
        }
        self._typing = None;
        let config = self.config_for(server.clone());
        let job = self
            .rt
            .spawn(async move { ClientHandle::passkey_sign_in_offered(&config).await });
        self._asking = Some(cx.spawn(async move |this, cx| {
            let offered = job.await.unwrap_or(false);
            let _ = this.update(cx, |this, cx| {
                this.passkeys_at = offered.then_some(server);
                cx.notify();
            });
        }));
    }

    /// The server's field changed: what another server said no longer counts, and this one
    /// is asked once typing stops. Nor does what's still on its way to that one.
    pub(super) fn server_changed(&mut self, cx: &mut Context<Self>) {
        self.give_up_elsewhere(cx);
        self._asking = None;
        if !self.is_here(self.passkeys_at.as_ref(), cx) {
            self.passkeys_at = None;
        }
        self._typing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPED_AFTER).await;
            let _ = this.update(cx, |this, cx| {
                if server_address::read_whole(this.server.read(cx).text()).is_some() {
                    this.ask_for_passkeys(cx)
                }
            });
        }));
    }

    /// Whether this step is one a passkey can take the place of.
    fn may_use_passkey(&self) -> bool {
        matches!(self.mode, Mode::SignIn | Mode::Code)
    }

    /// Whether the server this step is about is the one that said yes. It says so to everyone: a
    /// button here tells nothing about an account.
    fn offers_passkeys(&self, cx: &App) -> bool {
        self.may_use_passkey() && self.is_here(self.passkeys_at.as_ref(), cx)
    }

    /// The button, where the server offers it: as wide as Sign in beside it, or under the
    /// two-step code.
    pub(super) fn render_passkey_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let instead = self.mode == Mode::Code;
        self.offers_passkeys(cx).then(|| {
            let words = if instead { USE_INSTEAD } else { USE };
            button::secondary_button("sign-in-passkey", words, &self.theme)
                .debug_selector(|| "sign-in-passkey".to_owned())
                .when(!instead, |d| d.flex_1())
                .on_click(cx.listener(|this, _, window, cx| {
                    // From the code step: that step's server, and the password it holds is
                    // forgotten first.
                    let server = this.server_here(cx);
                    this.back_to_password(window, cx);
                    this.start_passkey_at(server, window, cx)
                }))
                .into_any_element()
        })
    }

    /// Whether signing in starts with the passkey: one was added or used on this computer
    /// for the server in the form, and the password wasn't asked for.
    pub(super) fn passkey_first(&self, cx: &App) -> bool {
        let Ok(server) = self.server_typed(cx) else {
            return false;
        };
        self.mode == Mode::SignIn
            && self.password_for.as_ref() != Some(&server)
            && (self.known.iter()).any(|k| k.passkey && k.address == server)
    }

    /// The username and password after all, for this server.
    pub(super) fn use_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.password_for = self.server_typed(cx).ok();
        let first = match self.text(&self.username, cx).is_empty() {
            true => &self.username,
            false => &self.password,
        };
        window.focus(&first.focus_handle(cx), cx);
        cx.notify();
    }

    /// The passkey as the main button, and the way to the password beneath.
    pub(super) fn render_passkey_first(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(
                button::primary_button("sign-in-passkey", TITLE, !self.busy, &t)
                    .track_focus(&self.passkey_button)
                    .on_click(cx.listener(|this, _, window, cx| this.start_passkey(window, cx))),
            )
            .child(
                button::ghost_button("sign-in-password", USE_PASSWORD, &t)
                    .on_click(cx.listener(|this, _, window, cx| this.use_password(window, cx))),
            )
            .into_any_element()
    }

    /// Whether this step is about `server`.
    fn is_here(&self, server: Option<&Url>, cx: &App) -> bool {
        server.is_some() && self.server_here(cx).ok().as_ref() == server
    }

    /// The button: get a page, open it, and wait for what it hands back.
    pub(super) fn start_passkey(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_passkey_at(self.server_here(cx), window, cx)
    }

    fn start_passkey_at(
        &mut self,
        server: Result<Url, NotAnAddress>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let server = match server {
            Ok(server) => server,
            Err(why) => return self.fail(why.to_string(), cx),
        };
        let config = self.config_for(server.clone());
        self.error = None;
        self.passkeys_elsewhere = None;
        let start = self.rt.spawn(ClientHandle::start_passkey_sign_in(config));
        self.sent(server.clone(), start.abort_handle());
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let started = joined(start.await);
            let _ = this.update_in(cx, |this, window, cx| {
                this.answered();
                match started {
                    Some(Ok(signing_in)) => this.open_passkey_page(signing_in, server, window, cx),
                    Some(Err(e)) => this.passkey_not_started(e, server, window, cx),
                    None => {}
                }
            });
        }));
        cx.notify();
    }

    /// `server` gave no page to open. If its passkeys work at another address of its, that
    /// one is offered.
    fn passkey_not_started(
        &mut self,
        e: ClientError,
        server: Url,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let why = errors::user_message(&e, &address(&server));
        if let ClientError::PasskeysElsewhere(at) = e {
            self.passkeys_elsewhere = Some((server, at));
        }
        self.passkey_failed(why, window, cx);
    }

    /// It didn't work: why, over the password form, which always does.
    fn passkey_failed(&mut self, why: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.passkey_first(cx) {
            self.use_password(window, cx);
        }
        self.fail(why, cx);
    }

    /// Put the address passkeys work at in the server's field. Going on is up to the
    /// person: it's only what the other address said.
    fn use_passkeys_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, at)) = self.passkeys_elsewhere.take() else {
            return;
        };
        self.error = None;
        self.set_server(address(&at), window, cx);
        window.focus(&self.server.focus_handle(cx), cx);
        self.ask_for_passkeys(cx);
        cx.notify();
    }

    /// Under what went wrong, while the server's field still has what it's about.
    pub(super) fn render_passkeys_elsewhere(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let (asked, _) = self.passkeys_elsewhere.as_ref()?;
        let shown = self.mode == Mode::SignIn && self.is_here(Some(asked), cx);
        shown.then(|| {
            button::secondary_button("use-passkeys-address", USE_ADDRESS, &self.theme)
                .on_click(cx.listener(|this, _, window, cx| this.use_passkeys_address(window, cx)))
        })
    }

    fn open_passkey_page(
        &mut self,
        signing_in: PasskeySignIn,
        server: Url,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let address = signing_in.address().to_owned();
        let finishing = self.rt.spawn(async move {
            let client = ClientHandle::finish_passkey_sign_in(signing_in).await?;
            Ok(Unclaimed::new(Done::SignedIn(client)))
        });
        self.set_mode(Mode::Passkey, window, cx);
        self.in_browser = Some(InBrowser::open(address, finishing.abort_handle(), cx));
        self.wait_for_passkey(finishing, server, window, cx);
    }

    /// Until the browser is done, or the person goes on without it: then `finishing` is
    /// given up like any other attempt.
    fn wait_for_passkey(
        &mut self,
        finishing: Finishing,
        server: Url,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sent(server.clone(), finishing.abort_handle());
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let Some(finished) = joined(finishing.await) else {
                return;
            };
            let too_old = matches!(finished, Err(ClientError::IncompatibleCache { .. }));
            let finished = (finished.map(Unclaimed::take))
                .map_err(|e| errors::user_message(&e, &address(&server)));
            let _ = this.update_in(cx, |this, window, cx| {
                if too_old {
                    crate::lifecycle::come_forward(window, cx);
                    this.in_browser = None;
                    return this.finished(Err(Failed::TooOld), window, cx);
                }
                this.passkey_answered(finished, window, cx)
            });
        }));
    }

    /// Back from the browser: signed in, or why not, beside the password form.
    pub(super) fn passkey_answered(
        &mut self,
        finished: Result<Done, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.answered();
        self.in_browser = None;
        match finished {
            Ok(done) => {
                // They're looking at the browser: come back to the front.
                crate::lifecycle::come_forward(window, cx);
                self.finished(Ok(done), window, cx);
            }
            Err(why) => {
                self.set_mode(Mode::SignIn, window, cx);
                self.passkey_failed(why, window, cx);
            }
        }
    }

    pub(super) fn render_passkey_step(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div()
            .id("sign-in")
            .role(Role::Form)
            .aria_label(TITLE)
            .w(px(340.0))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(
                div()
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(TITLE),
            )
            .child(
                div()
                    .id("passkey-in-browser")
                    .role(Role::Status)
                    .aria_label(IN_BROWSER)
                    .text_color(t.colors.muted)
                    .child(IN_BROWSER),
            )
            .child(
                div()
                    .flex()
                    .gap(Theme::space(2))
                    .child(
                        button::secondary_button("passkey-again", "Open the page again", &t)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(page) = &this.in_browser {
                                    page.open_again(cx);
                                }
                            })),
                    )
                    .child(button::ghost_button("passkey-back", "Cancel", &t).on_click(
                        cx.listener(|this, _, window, cx| this.set_mode(Mode::SignIn, window, cx)),
                    )),
            )
    }
}

/// What a job came back with; `None` if it was stopped.
fn joined<T>(
    job: Result<Result<T, ClientError>, tokio::task::JoinError>,
) -> Option<Result<T, ClientError>> {
    match job {
        Ok(done) => Some(done),
        Err(e) if e.is_cancelled() => None,
        Err(e) => Some(Err(ClientError::Server(e.to_string()))),
    }
}

#[cfg(test)]
#[path = "passkey_step_tests.rs"]
mod tests;
