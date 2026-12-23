//! Signing in with a passkey (`passkeys.v1`, docs/plans/2026-12-22-passkeys.md): the
//! button, on servers that offer it, and waiting for the browser. The password form stays
//! as it is, and is where any failure leads back to.

use gpui::{
    App, Context, Focusable as _, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use tokio::task::JoinHandle;
use url::Url;
use yapp_client_core::passkeys::PasskeySignIn;
use yapp_client_core::{ClientError, ClientHandle};

use super::{Done, Mode, SignIn, address};
use crate::errors;
use crate::in_browser::{IN_BROWSER, InBrowser};
use crate::theme::Theme;
use crate::ui::button;

pub(super) const TITLE: &str = "Sign in with a passkey";
/// Puts the address passkeys work at, which the line above it names, in the form.
const USE_ADDRESS: &str = "Use that address";

type Finishing = JoinHandle<Result<ClientHandle, ClientError>>;

impl SignIn {
    /// Ask the server in the form whether passkeys can sign in there. Asked when the form
    /// opens and when the server's field is left, not of half an address being typed. Only
    /// while signing in: joining asks an invite's server nothing before you go on.
    pub(super) fn ask_for_passkeys(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::SignIn {
            return;
        }
        let Ok(server) = self.server_typed(cx) else {
            return;
        };
        if self.passkeys_at.as_ref() == Some(&server) {
            return;
        }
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

    /// Whether the server in the form is the one that said yes.
    pub(super) fn offers_passkeys(&self, cx: &App) -> bool {
        self.mode == Mode::SignIn && self.is_typed(self.passkeys_at.as_ref(), cx)
    }

    /// Whether the form's field names `server`.
    fn is_typed(&self, server: Option<&Url>, cx: &App) -> bool {
        server.is_some() && self.server_typed(cx).ok().as_ref() == server
    }

    /// The button: get a page, open it, and wait for what it hands back.
    pub(super) fn start_passkey(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let server = match self.server_typed(cx) {
            Ok(server) => server,
            Err(why) => return self.fail(why.to_string(), cx),
        };
        let config = self.config_for(server.clone());
        self.busy = true;
        self.error = None;
        self.passkeys_elsewhere = None;
        let start = self.rt.spawn(ClientHandle::start_passkey_sign_in(config));
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let started = joined(start.await);
            let finishing = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match started? {
                    // They went on to another form meanwhile.
                    Ok(_) if this.mode != Mode::SignIn => None,
                    Ok(signing_in) => Some(this.wait_for_passkey(signing_in, window, cx)),
                    Err(e) => {
                        this.passkey_not_started(e, server.clone(), cx);
                        None
                    }
                }
            });
            let Ok(Some(finishing)) = finishing else {
                return;
            };
            let Some(finished) = joined(finishing.await) else {
                return;
            };
            let finished = finished.map_err(|e| errors::user_message(&e, &address(&server)));
            let _ = this.update_in(cx, |this, window, cx| {
                this.passkey_answered(finished, window, cx)
            });
        }));
        cx.notify();
    }

    /// `server` gave no page to open. If its passkeys work at another address of its, that
    /// one is offered.
    fn passkey_not_started(&mut self, e: ClientError, server: Url, cx: &mut Context<Self>) {
        let why = errors::user_message(&e, &address(&server));
        if let ClientError::PasskeysElsewhere(at) = e {
            self.passkeys_elsewhere = Some((server, at));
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
        self.server.update(cx, |s, cx| s.set_text(address(&at), cx));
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
        let shown = self.mode == Mode::SignIn && self.is_typed(Some(asked), cx);
        shown.then(|| {
            button::secondary_button("use-passkeys-address", USE_ADDRESS, &self.theme)
                .on_click(cx.listener(|this, _, window, cx| this.use_passkeys_address(window, cx)))
        })
    }

    fn wait_for_passkey(
        &mut self,
        signing_in: PasskeySignIn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Finishing {
        let address = signing_in.address().to_owned();
        let finishing = self
            .rt
            .spawn(ClientHandle::finish_passkey_sign_in(signing_in));
        self.set_mode(Mode::Passkey, window, cx);
        self.in_browser = Some(InBrowser::open(address, finishing.abort_handle(), cx));
        finishing
    }

    /// Back from the browser: signed in, or why not, beside the password form.
    pub(super) fn passkey_answered(
        &mut self,
        finished: Result<ClientHandle, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.in_browser = None;
        match finished {
            Ok(client) => {
                // They're looking at the browser: come back to the front.
                window.activate_window();
                cx.activate(true);
                self.finished(Ok(Done::SignedIn(client)), window, cx);
            }
            Err(why) => {
                self.set_mode(Mode::SignIn, window, cx);
                self.fail(why, cx);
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
