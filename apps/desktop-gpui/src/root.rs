//! The window's root view: opens the client, then shows the sign-in screen or the chat,
//! and switches between them on sign-in and sign-out. An account whose sign-up recovery
//! codes were never saved gets "Make your recovery codes" (`codes_step`) first. It also owns the paint probe that
//! startup marks and benchmarks read.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Subscription, Task, Window, div, px,
};
use yapp_client_core::{ClientConfig, ClientHandle};

use crate::appearance::{self, Chosen};
use crate::bench::{self, PaintProbe};
use crate::bridge::{self, Opened, Source};
use crate::codes_step::{CodesStep, CodesStepDone, Showing, after_check, show_at_start};
use crate::shell::{Shell, SignedOut, centered, mark_at, when_painted};
use crate::sign_in::{SignIn, SignedIn};

enum Screen {
    Opening,
    Failed(String),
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
        _sub: Subscription,
    },
}

pub struct Root {
    rt: tokio::runtime::Handle,
    bench: Option<bench::Mode>,
    /// How to sign in; `None` for a fixture, which has no server.
    config: Option<ClientConfig>,
    probe: Rc<Cell<Option<Instant>>>,
    screen: Screen,
    /// "Later" on the recovery codes, for this launch.
    codes_put_off: bool,
    _appearance: Subscription,
    _chosen_appearance: Subscription,
    _visibility: Subscription,
    _open: Task<()>,
    _codes_check: Option<Task<()>>,
}

impl Root {
    pub fn new(
        rt: tokio::runtime::Handle,
        source: Source,
        bench: Option<bench::Mode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let config = match &source {
            Source::Live { config } => Some(config.clone()),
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
            config,
            probe,
            screen: Screen::Opening,
            codes_put_off: false,
            _appearance: cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
            _chosen_appearance: cx.observe_global_in::<Chosen>(window, |_, _, cx| cx.notify()),
            // macOS draws only windows it reports visible; this shows when that changes.
            _visibility: window.observe_window_visibility(|visibility, _, _| {
                log::info!("window visibility: {visibility:?}")
            }),
            _open: open,
            _codes_check: None,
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
            Ok(Opened::Ready(client)) => self.signed_in(client, false, window, cx),
            Ok(Opened::SignedOut) => self.show_sign_in(None, None, window, cx),
        }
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
        if self.config.is_some() {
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
        cx.notify();
    }

    fn show_chat(&mut self, client: ClientHandle, window: &mut Window, cx: &mut Context<Self>) {
        let (rt, bench, probe) = (self.rt.clone(), self.bench, self.probe.clone());
        let fixture = self.config.is_none();
        appearance::choose(client.appearance(), cx);
        let shell = cx.new(|cx| Shell::new(rt, client, fixture, bench, probe, window, cx));
        let sub = cx.subscribe_in(&shell, window, |this, _, e: &SignedOut, window, cx| {
            this.show_sign_in(Some(e.username.clone()), e.notice.clone(), window, cx)
        });
        self.screen = Screen::Chat {
            view: shell,
            _sub: sub,
        };
        cx.notify();
    }

    fn show_sign_in(
        &mut self,
        username: Option<String>,
        notice: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(config) = self.config.clone() else {
            self.screen = Screen::Failed("Signed out.".into());
            cx.notify();
            return;
        };
        let rt = self.rt.clone();
        let view = cx.new(|cx| SignIn::new(rt, config, username, notice, window, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, e: &SignedIn, window, cx| {
            this.signed_in(e.client.clone(), e.codes_put_off, window, cx)
        });
        self.screen = Screen::SignIn { view, _sub: sub };
        cx.notify();
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = appearance::theme(window, cx);
        let content: AnyElement = match &self.screen {
            Screen::Opening => centered(&t, "Opening…".into()).into_any_element(),
            Screen::Failed(e) => centered(&t, e.clone()).into_any_element(),
            Screen::SignIn { view, .. } => view.clone().into_any_element(),
            Screen::Codes { view, .. } => view.clone().into_any_element(),
            Screen::Chat { view, .. } => view.clone().into_any_element(),
        };
        div()
            .size_full()
            .bg(t.colors.bg)
            .text_color(t.colors.text)
            .font_family(".SystemUIFont")
            .text_size(px(t.size.body))
            .child(content)
            .child(PaintProbe(self.probe.clone()))
    }
}
