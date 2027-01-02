//! The window's root view: opens the client, then shows the sign-in screen or the chat,
//! and switches between them on sign-in and sign-out. An account whose sign-up recovery
//! codes were never saved gets "Make your recovery codes" (`codes_step`) first. A
//! `yapp://` invite (`app_links`) is asked about over whichever screen can act on it
//! (`invite_offer`); until there is one, it waits. It also owns the paint probe that
//! startup marks and benchmarks read.

use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement, Render, Styled, Subscription, Task,
    Window, div, prelude::FluentBuilder as _, px,
};
use url::Url;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_protocol::invite::AppInvite;

use crate::app_links::Arrival;
use crate::appearance::{self, Chosen};
use crate::bench::{self, PaintProbe};
use crate::bridge::{self, Opened, Source};
use crate::codes_step::{CodesStep, CodesStepDone, Showing, after_check, show_at_start};
use crate::invite_offer::{Here, InviteOffer, Offer, OfferEvent};
use crate::older_yapp::OlderYapp;
use crate::quick_capture::{self, QuickCaptureEvent};
use crate::servers::Servers;
use crate::shell::{Shell, SignedOut, centered, mark_at, when_painted};
use crate::sign_in::{SignIn, SignedIn, TooOld};

#[cfg(test)]
mod tests;

enum Screen {
    Opening,
    Failed(String),
    /// A newer YAPP was used here.
    TooOld(Entity<OlderYapp>),
    SignIn {
        view: Entity<SignIn>,
        _sub: Subscription,
    },
    /// Before the chat: the account's recovery codes weren't saved.
    Codes {
        view: Entity<CodesStep>,
        _sub: Subscription,
    },
    Chat {
        view: Entity<Shell>,
        client: ClientHandle,
        _sub: Subscription,
        /// "Show message" on a capture sent, while there is quick capture.
        _capture: Option<Subscription>,
    },
}

pub struct Root {
    rt: crate::job::Jobs,
    bench: Option<bench::Mode>,
    /// How to sign in; `None` for a fixture, which has no server.
    servers: Option<Servers>,
    probe: Rc<Cell<Option<Instant>>>,
    screen: Screen,
    /// "Later" on the recovery codes, for this launch.
    codes_put_off: bool,
    /// The invite being asked about, over the screen.
    offer: Option<(Entity<InviteOffer>, Subscription)>,
    /// What had the keys before the card took them.
    keys_before_offer: Option<FocusHandle>,
    /// Invites waiting for a screen that can act on them, or for a join in progress.
    pending: VecDeque<AppInvite>,
    /// Joining with the card's invite.
    _join: Option<Task<()>>,
    _appearance: Subscription,
    _chosen_appearance: Subscription,
    _visibility: Subscription,
    _in_front: Subscription,
    _open: Task<()>,
    _codes_check: Option<Task<()>>,
    _links: Task<()>,
}

impl Root {
    pub fn new(
        rt: crate::job::Jobs,
        source: Source,
        bench: Option<bench::Mode>,
        mut links: tokio::sync::mpsc::UnboundedReceiver<Arrival>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let servers = match &source {
            Source::Live { servers } => Some(Servers::clone(servers)),
            Source::Fixture { .. } => None,
        };
        let opening = rt.spawn(bridge::open(source));
        let open = cx.spawn_in(window, async move |this, cx| {
            let result = match opening.await {
                Ok(r) => r,
                Err(e) => Err(format!("startup task failed: {e}")),
            };
            let _ = this.update_in(cx, |this, window, cx| this.opened(result, window, cx));
        });
        let probe: Rc<Cell<Option<Instant>>> = Rc::default();
        when_painted(window, probe.clone(), Instant::now(), |at, _, _| {
            mark_at("first_frame", at)
        });
        Root {
            rt,
            bench,
            servers,
            probe,
            screen: Screen::Opening,
            codes_put_off: false,
            offer: None,
            keys_before_offer: None,
            pending: VecDeque::new(),
            _join: None,
            _appearance: cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
            _chosen_appearance: cx.observe_global_in::<Chosen>(window, |_, _, cx| cx.notify()),
            // macOS draws only windows it reports visible; this shows when that changes.
            _visibility: window.observe_window_visibility(|visibility, _, _| {
                log::info!("window visibility: {visibility:?}")
            }),
            _in_front: cx.observe_window_activation(window, |_, window, cx| {
                if !window.is_window_active() {
                    crate::keys::window_left(cx)
                }
            }),
            _open: open,
            _codes_check: None,
            _links: cx.spawn_in(window, async move |this, cx| {
                while let Some(arrival) = links.recv().await {
                    let delivered = this.update_in(cx, |this, window, cx| match arrival {
                        Arrival::Show => {
                            crate::lifecycle::come_forward(window, cx);
                        }
                        Arrival::Invite(invite) => this.invite_arrived(invite, window, cx),
                    });
                    if delivered.is_err() {
                        break;
                    }
                }
            }),
        }
    }

    /// As if "Later" was said to the recovery codes, before there's a chat they'd cover.
    #[cfg(all(debug_assertions, any(test, feature = "drawing-bench")))]
    pub(crate) fn without_codes(mut self) -> Self {
        self.codes_put_off = true;
        self
    }

    /// The chat, while that's the screen.
    #[cfg(all(debug_assertions, any(test, feature = "drawing-bench")))]
    pub(crate) fn chat(&self) -> Option<&Entity<Shell>> {
        match &self.screen {
            Screen::Chat { view, .. } => Some(view),
            _ => None,
        }
    }

    fn opened(
        &mut self,
        result: Result<Opened, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        log::info!(
            "startup finished (window visibility {:?}, active {})",
            window.visibility(),
            window.is_window_active()
        );
        match result {
            Err(e) => {
                self.screen = Screen::Failed(e);
                cx.notify();
            }
            Ok(Opened::Ready(client)) => self.signed_in(client, self.codes_put_off, window, cx),
            Ok(Opened::SignedOut) => {
                let server = self.servers.as_ref().and_then(|servers| servers.usual());
                crate::going_here::no_session_at(server.as_ref(), cx);
                self.show_sign_in(None, None, window, cx)
            }
            Ok(Opened::TooOld) => self.show_too_old(window, cx),
        }
    }

    /// What a newer YAPP saved here is left alone, and the ways to that one are shown.
    fn show_too_old(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(OlderYapp::new);
        window.focus(&view.focus_handle(cx), cx);
        self.screen = Screen::TooOld(view);
        self.screen_changed(window, cx);
    }

    /// The chat, or first "Make your recovery codes" if the saved hint says the account
    /// has none; then the server's answer decides (`codes_step::after_check`).
    fn signed_in(
        &mut self,
        client: ClientHandle,
        codes_put_off: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.codes_put_off = codes_put_off;
        let asked = client.recovery_codes_asked();
        if show_at_start(client.recovery_codes_unsaved(), asked) && !codes_put_off {
            self.show_codes(client.clone(), window, cx);
        } else {
            self.show_chat(client.clone(), window, cx);
        }
        if self.servers.is_some() {
            self.check_codes(client, window, cx);
        }
    }

    /// Ask the server whether the account needs recovery codes, and switch if so.
    fn check_codes(&mut self, client: ClientHandle, window: &mut Window, cx: &mut Context<Self>) {
        let asking = client.clone();
        let job = self
            .rt
            .spawn(async move { asking.recovery_codes_needed().await });
        self._codes_check = Some(cx.spawn_in(window, async move |this, cx| {
            let needed = job.await.ok().flatten();
            let _ = this.update_in(cx, |this, window, cx| {
                let showing = match &this.screen {
                    Screen::Chat { .. } => Showing::Chat,
                    Screen::Codes { .. } => Showing::Codes,
                    _ => Showing::Other,
                };
                let asked = client.recovery_codes_asked();
                match after_check(needed, showing, this.codes_put_off, asked) {
                    Some(Showing::Codes) => this.show_codes(client, window, cx),
                    Some(Showing::Chat) => this.show_chat(client, window, cx),
                    _ => {}
                }
            });
        }));
    }

    fn show_codes(&mut self, client: ClientHandle, window: &mut Window, cx: &mut Context<Self>) {
        // Asked once on this device; after that, Settings › Account has a dot.
        let marking = client.clone();
        self.rt.spawn(async move {
            if let Err(e) = marking.mark_recovery_codes_asked().await {
                log::warn!("couldn't keep that recovery codes were asked for: {e}");
            }
        });
        let rt = self.rt.clone();
        let for_chat = client.clone();
        let view = cx.new(|cx| CodesStep::new(rt, client, window, cx));
        let sub = cx.subscribe_in(
            &view,
            window,
            move |this, _, _: &CodesStepDone, window, cx| {
                // Saved, or "Later": not asked again this launch.
                this.codes_put_off = true;
                this.show_chat(for_chat.clone(), window, cx)
            },
        );
        self.screen = Screen::Codes { view, _sub: sub };
        self.screen_changed(window, cx);
    }

    fn show_chat(&mut self, client: ClientHandle, window: &mut Window, cx: &mut Context<Self>) {
        let (rt, bench, probe) = (self.rt.clone(), self.bench, self.probe.clone());
        let fixture = self.servers.is_none();
        if !fixture {
            crate::games::forget_lost(&self.rt, cx);
        }
        appearance::choose(client.appearance(), cx);
        let shell = cx.new(|cx| Shell::new(rt, client.clone(), fixture, bench, probe, window, cx));
        shell.update(cx, |s, cx| {
            s.welcome_back_if_staying(cx);
            s.say_what_recovery_ended(cx);
            s.ask_was_this_you(window, cx);
        });
        let sub = cx.subscribe_in(&shell, window, |this, _, e: &SignedOut, window, cx| {
            this.show_sign_in(Some(e.username.clone()), e.notice.clone(), window, cx)
        });
        if !fixture {
            crate::staying::follow(&shell, cx);
        }
        // A fixture is in no call.
        if !fixture {
            crate::going_here::signed_in(&client, &self.rt, cx);
        }
        crate::terminal_door::leads_to((!fixture).then(|| client.clone()), cx);
        // A fixture has nowhere to send a picture.
        let capture = (!fixture)
            .then(|| quick_capture::begin(client.clone(), self.rt.clone(), cx))
            .flatten();
        let capture = capture.map(|capture| {
            cx.subscribe_in(&capture, window, |this, _, event, window, cx| {
                let QuickCaptureEvent::Show(channel) = *event;
                this.show_captured(channel, cx);
                crate::lifecycle::come_forward(window, cx);
            })
        });
        self.screen = Screen::Chat {
            view: shell,
            client,
            _sub: sub,
            _capture: capture,
        };
        self.screen_changed(window, cx);
    }

    fn show_sign_in(
        &mut self,
        username: Option<String>,
        notice: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        quick_capture::end(cx);
        crate::terminal_door::leads_to(None, cx);
        crate::staying::signed_out(cx);
        crate::going_here::signed_out(cx);
        crate::games::forget_lost(&self.rt, cx);
        let Some(servers) = self.servers.clone() else {
            self.screen = Screen::Failed("Signed out.".into());
            cx.notify();
            return;
        };
        let rt = self.rt.clone();
        let view = cx.new(|cx| SignIn::new(rt, servers, username, notice, window, cx));
        let sub = cx.subscribe_in(&view, window, |this, view, e: &SignedIn, window, cx| {
            // A join-only link that asked to sign in first is asked about again now.
            if let Some(invite) = view.update(cx, |v, _| v.take_follow_up()) {
                this.pending.push_back(invite);
            }
            this.signed_in(e.client.clone(), e.codes_put_off, window, cx)
        });
        let too_old = cx.subscribe_in(&view, window, |this, _, _: &TooOld, window, cx| {
            this.show_too_old(window, cx)
        });
        let sub = Subscription::join(sub, too_old);
        self.screen = Screen::SignIn { view, _sub: sub };
        self.screen_changed(window, cx);
    }

    /// A new link: it takes the card's place, unless that one is joining (then it
    /// waits its turn).
    fn invite_arrived(&mut self, invite: AppInvite, window: &mut Window, cx: &mut Context<Self>) {
        let busy = self
            .offer
            .as_ref()
            .is_some_and(|(o, _)| !o.read(cx).replaceable());
        if !busy {
            self.offer = None;
        }
        self.pending.push_back(invite);
        self.offer_pending(window, cx);
    }

    /// Show `channel`, where a picture was just sent from anywhere on the screen.
    fn show_captured(&self, channel: yapp_domain::ChannelId, cx: &mut Context<Self>) {
        if let Screen::Chat { view, .. } = &self.screen {
            view.update(cx, |v, cx| v.go_and_read(channel, cx));
        }
    }

    /// A new screen: an invite being asked about is asked again for it (signed in or
    /// out, the answer differs), first; one joining is left to finish.
    fn screen_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keys_before_offer = None;
        if let Some((offer, _)) = self.offer.take() {
            let offer = offer.read(cx);
            if offer.replaceable() {
                self.pending.push_front(offer.invite().clone());
            }
        }
        self.offer_pending(window, cx);
        cx.notify();
    }

    /// Ask about the next waiting invite, if no card is up and this screen can act, and have
    /// the chat know whether one is.
    fn offer_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.offer_next(window, cx);
        if let Screen::Chat { view, .. } = &self.screen {
            let over = self.offer.is_some();
            view.update(cx, |shell, cx| shell.set_invite_over(over, cx));
        }
    }

    fn offer_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(servers) = self.servers.clone() else {
            // A fixture has no server.
            self.pending.clear();
            return;
        };
        if self.offer.is_some() {
            return;
        }
        let here = match &self.screen {
            Screen::SignIn { .. } => None,
            Screen::Chat { client, .. } => Some(client.clone()),
            Screen::Opening | Screen::Failed(_) | Screen::TooOld(_) | Screen::Codes { .. } => {
                return;
            }
        };
        let Some(invite) = self.pending.pop_front() else {
            return;
        };
        let offer = match &here {
            None => {
                let usual = servers.usual();
                let its = |s: &Url| s.origin().ascii_serialization() == invite.origin;
                let here = Here::Out {
                    known: usual.as_ref().is_some_and(its),
                    current: usual.as_ref().map(host_of),
                };
                Offer::new(invite, here)
            }
            Some(client) if client.serves(&invite.origin) => Offer::new(invite, Here::OnItsServer),
            Some(client) => Offer::new(
                invite,
                Here::OnAnotherServer {
                    host: client.server_host(),
                },
            ),
        };
        let rt = self.rt.clone();
        let view = cx.new(|cx| InviteOffer::new(offer, rt, servers, cx));
        let sub = cx.subscribe_in(
            &view,
            window,
            |this, card, e: &OfferEvent, window, cx| match e {
                OfferEvent::Dismiss => this.close_offer(window, cx),
                OfferEvent::Fill(fill) => {
                    if let Screen::SignIn { view, .. } = &this.screen {
                        view.update(cx, |v, cx| v.use_invite(fill, window, cx));
                    }
                    this.close_offer(window, cx);
                }
                OfferEvent::Join(invite) => this.join(card.clone(), invite, window, cx),
            },
        );
        // Not another card's: that one is gone.
        if self.keys_before_offer.is_none() {
            self.keys_before_offer = window.focused(cx);
        }
        window.focus(&view.focus_handle(cx), cx);
        self.offer = Some((view, sub));
        cx.notify();
    }

    fn close_offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let card = self.offer.as_ref().map(|(card, _)| card.focus_handle(cx));
        let card_has_keys = card.is_some_and(|card| card.contains_focused(window, cx));
        self.offer = None;
        self.offer_pending(window, cx);
        // Back to what had the keys, unless the form this filled in took them.
        if self.offer.is_none()
            && let Some(before) = self.keys_before_offer.take()
            && card_has_keys
        {
            window.focus(&before, cx);
        }
        cx.notify();
    }

    /// Join with the card's invite; the card shows "Joining…" until the answer, which
    /// opens the workspace or tells the card why not.
    fn join(
        &mut self,
        card: Entity<InviteOffer>,
        invite: &AppInvite,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Screen::Chat { client, .. } = &self.screen else {
            return;
        };
        let client = client.clone();
        let link = yapp_protocol::invite::link(&invite.origin, &invite.code);
        let host = invite.host.clone();
        let job = self
            .rt
            .spawn(async move { client.join_workspace(&link).await });
        self._join = Some(cx.spawn_in(window, async move |this, cx| {
            let result = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update_in(cx, |this, window, cx| {
                let shown = this.offer.as_ref().is_some_and(|(o, _)| *o == card);
                match result {
                    Ok(joined) => {
                        if let Screen::Chat { view, .. } = &this.screen {
                            view.update(cx, |v, cx| {
                                v.open_joined(joined.workspace, joined.landing, cx)
                            });
                        }
                        if shown {
                            this.close_offer(window, cx);
                        }
                    }
                    Err(e) => card.update(cx, |c, cx| {
                        c.join_failed(crate::errors::user_message(&e, &host), window, cx)
                    }),
                }
            });
        }));
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = appearance::theme(window, cx);
        let content: AnyElement = match &self.screen {
            Screen::Opening => centered(&t, "Opening…").into_any_element(),
            Screen::Failed(e) => {
                let why = crate::ui::problem::problem(e.clone(), &t).text_color(t.colors.muted);
                centered(&t, why).into_any_element()
            }
            Screen::TooOld(view) => view.clone().into_any_element(),
            Screen::SignIn { view, .. } => view.clone().into_any_element(),
            Screen::Codes { view, .. } => view.clone().into_any_element(),
            Screen::Chat { view, .. } => view.clone().into_any_element(),
        };
        crate::keys::tells(div())
            .size_full()
            .relative()
            .bg(t.colors.bg)
            .text_color(t.colors.text)
            .font(crate::ui_font::ui_font())
            .text_size(px(t.size.body))
            .child(crate::ui::grows::leaving())
            .child(content)
            // Over everything, and nothing under it takes clicks: an invite is answered
            // or cancelled on its card.
            .when_some(self.offer.as_ref(), |d, (offer, _)| {
                d.child(
                    div()
                        .id("invite-offer-scrim")
                        .absolute()
                        .inset_0()
                        .bg(t.colors.scrim)
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(offer.clone()),
                )
            })
            .child(PaintProbe(self.probe.clone()))
    }
}

/// A server's host (and port) as people read it.
pub(crate) fn host_of(origin: &url::Url) -> String {
    let host = origin.host_str().unwrap_or_default();
    match origin.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}
