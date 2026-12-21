//! **Add friend**: one field for their exact username, Send, and your own username to
//! give them (with Copy), so the exchange is easy both ways.
//!
//! What comes back is said in one of three ways, and no more: "Sent" whenever the server
//! took it (it never says whether the request will reach them), client-core's one
//! refusal sentence ([`yapp_client_core::friends::REFUSED`]) for any name that got no
//! request, whatever the reason, or what else went wrong (the limit, with when to try
//! again; being offline). So the dialog can't tell a sender more than the server does.

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    px,
};
use yapp_client_core::{ClientError, ClientHandle};
use yapp_protocol::friends::FriendRequestOutcome;

use crate::form;
use crate::icons::Icon;
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::icon_button;

/// The one thing said after any send the server took.
pub(crate) const SENT: &str = "Sent. They'll be in your friends once they accept.";
/// Said when they had asked you first: sending accepted theirs.
pub(crate) const NOW_FRIENDS: &str = "You're friends now: they had already asked you.";

pub(crate) enum AddFriendEvent {
    Dismiss,
    /// A send came back, with what the dialog says about it (for the shell, when the
    /// dialog was closed while it was on its way).
    Answered(Said),
}

impl EventEmitter<AddFriendEvent> for AddFriendDialog {}

/// What the dialog says about the last send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Said {
    /// It went (or they'd asked you): calm news.
    Done(&'static str),
    /// It didn't: why, in words.
    Problem(String),
}

impl Said {
    /// What to say for `result`. A sent request reads the same whatever became of it;
    /// a refusal reads as client-core wrote it, word for word; anything else as
    /// [`super::why`] says it (offline, [`super::OFFLINE`]).
    pub(crate) fn of(
        result: &Result<FriendRequestOutcome, ClientError>,
        client: &ClientHandle,
    ) -> Said {
        match result {
            Ok(FriendRequestOutcome::Sent | FriendRequestOutcome::Unknown) => Said::Done(SENT),
            Ok(FriendRequestOutcome::Friends) => Said::Done(NOW_FRIENDS),
            Err(ClientError::Refused(why)) => Said::Problem(why.clone()),
            Err(e) => Said::Problem(super::why(e, client)),
        }
    }

    pub(crate) fn words(&self) -> &str {
        match self {
            Said::Done(words) => words,
            Said::Problem(why) => why,
        }
    }
}

pub struct AddFriendDialog {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    name: Entity<TextInput>,
    /// A send is on its way.
    pub(super) busy: bool,
    pub(super) said: Option<Said>,
    /// Your username was just copied.
    copied: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    task: Option<Task<()>>,
}

impl AddFriendDialog {
    pub fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| TextInput::new("Their username", input_colors(&theme), cx));
        let subs = vec![
            cx.subscribe(&name, |this, _, _: &Submit, cx| this.send(cx)),
            cx.subscribe(&name, |_, _, _: &Cancel, cx| {
                cx.emit(AddFriendEvent::Dismiss)
            }),
            cx.subscribe(&name, |_, _, _: &Changed, cx| cx.notify()),
        ];
        window.focus(&name.focus_handle(cx), cx);
        AddFriendDialog {
            theme,
            rt,
            client,
            name,
            busy: false,
            said: None,
            copied: false,
            focus: cx.focus_handle(),
            _subs: subs,
            task: None,
        }
    }

    fn typed(&self, cx: &App) -> String {
        self.name.read(cx).text().to_owned()
    }

    /// Ask client-core to send a request to the name typed (it trims spaces and an `@`).
    pub(super) fn send(&mut self, cx: &mut Context<Self>) {
        let typed = self.typed(cx);
        if self.busy || typed.trim().is_empty() {
            return;
        }
        self.busy = true;
        self.said = None;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.send_friend_request(&typed).await });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(result) => result,
                Err(e) => Err(ClientError::Network(e.to_string())),
            };
            let _ = this.update(cx, |this, cx| this.answered(result, cx));
        }));
        cx.notify();
    }

    /// The send came back: say so; after one that went, the field is ready for the next.
    pub(super) fn answered(
        &mut self,
        result: Result<FriendRequestOutcome, ClientError>,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        let said = Said::of(&result, &self.client);
        if matches!(said, Said::Done(_)) {
            self.name.update(cx, |n, cx| n.set_text("", cx));
        }
        self.said = Some(said.clone());
        cx.emit(AddFriendEvent::Answered(said));
        cx.notify();
    }

    fn copy_username(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.client.username().to_owned()));
        self.copied = true;
        cx.notify();
    }

    fn render_said(&self) -> Option<impl IntoElement + use<>> {
        let c = self.theme.colors;
        self.said.as_ref().map(|said| {
            let words = said.words().to_owned();
            let (role, colour) = match said {
                Said::Done(_) => (Role::Status, c.text),
                Said::Problem(_) => (Role::Alert, c.danger),
            };
            div()
                .id("add-friend-said")
                .role(role)
                .aria_label(SharedString::from(words.clone()))
                .text_color(colour)
                .font_weight(FontWeight::MEDIUM)
                .child(words)
        })
    }
}

impl Focusable for AddFriendDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl Render for AddFriendDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let can_send = !self.busy && !self.typed(cx).trim().is_empty();
        let send_label = if self.busy { "Sending…" } else { "Send" };
        let me = self.client.username().to_owned();
        let close = icon_button("add-friend-close", Icon::Close, "Close", &t)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(AddFriendEvent::Dismiss)));
        form::trap_focus(div().id("add-friend"), &self.focus)
            .role(Role::Dialog)
            .aria_label("Add friend")
            .w(px(400.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(form::dialog_header(
                "Add friend",
                Some("Their exact username. They'll see your request and can accept it.".into()),
                close,
                &t,
            ))
            .child(form::field("Their username", &self.name, &t, window, cx))
            .children(self.render_said())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .text_color(c.muted)
                    .child("Your username:")
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.text)
                            .child(me),
                    )
                    .child(
                        button::ghost_button(
                            "add-friend-copy",
                            if self.copied { "Copied" } else { "Copy" },
                            &t,
                        )
                        .aria_label("Copy your username")
                        .on_click(cx.listener(|this, _, _, cx| this.copy_username(cx))),
                    ),
            )
            .child(
                div().flex().justify_end().gap(Theme::space(2)).child(
                    button::primary_button("add-friend-send", send_label, can_send, &t)
                        .debug_selector(|| "add-friend-send".to_owned())
                        .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};
    use yapp_client_core::friends::REFUSED;
    use yapp_protocol::http::RateLimitKind;

    use super::*;
    use crate::a11y_tree;
    use crate::form::testing::{distinct, offline_client, run_jobs_until, tab_stops};

    #[test]
    fn a_request_the_server_took_reads_the_same_whatever_became_of_it() {
        let (_rt, c, _dir) = offline_client();
        // The server says only "sent", for a request that waits on them and for one held
        // back (they blocked you, declined lately, or have too many waiting).
        assert_eq!(
            Said::of(&Ok(FriendRequestOutcome::Sent), &c),
            Said::Done(SENT)
        );
        assert_eq!(
            Said::of(&Ok(FriendRequestOutcome::Unknown), &c),
            Said::Done(SENT)
        );
        // Every refusal is client-core's one sentence, shown as it is.
        assert_eq!(
            Said::of(&Err(ClientError::Refused(REFUSED.into())), &c),
            Said::Problem(REFUSED.into())
        );
        assert_eq!(
            Said::of(&Ok(FriendRequestOutcome::Friends), &c),
            Said::Done(NOW_FRIENDS)
        );
    }

    #[test]
    fn the_limit_says_when_to_try_again() {
        let (_rt, c, _dir) = offline_client();
        let limited = ClientError::RateLimited {
            retry_after_s: 754,
            limit: Some(RateLimitKind::FriendRequests),
        };
        assert_eq!(
            Said::of(&Err(limited), &c),
            Said::Problem("Too many friend requests for now. Try again in 12:34.".into())
        );
    }

    #[test]
    fn offline_it_says_so_not_that_the_server_is_old() {
        // Before this run has connected, client-core can't tell "not yet connected" from
        // "a server without friends".
        let (_rt, c, _dir) = offline_client();
        for e in [
            ClientError::ServerOutdated,
            ClientError::Network("connection refused".into()),
        ] {
            assert_eq!(
                Said::of(&Err(e), &c),
                Said::Problem(crate::friends::OFFLINE.into())
            );
        }
    }

    struct Opened<'a> {
        view: Entity<AddFriendDialog>,
        cx: &'a mut VisualTestContext,
        rt: tokio::runtime::Runtime,
        _dir: tempfile::TempDir,
    }

    fn open(cx: &mut TestAppContext) -> Opened<'_> {
        cx.update(|cx| {
            form::bind_keys(cx);
            crate::text_input::bind_keys(cx);
        });
        let (rt, client, dir) = offline_client();
        let handle = rt.handle().clone();
        let (view, cx) = cx.add_window_view(|window, cx| {
            AddFriendDialog::new(handle, client, Theme::load(false), window, cx)
        });
        cx.run_until_parked();
        Opened {
            view,
            cx,
            rt,
            _dir: dir,
        }
    }

    fn type_name(o: &mut Opened<'_>, name: &str) {
        let input = o.cx.update(|_, cx| o.view.read(cx).name.clone());
        o.cx.update(|_, cx| input.update(cx, |i, cx| i.set_text(name.to_owned(), cx)));
        o.cx.run_until_parked();
    }

    fn said(o: &mut Opened<'_>) -> (String, String) {
        let tree = a11y_tree::tree(o.cx);
        let node = tree
            .nodes
            .iter()
            .find(|n| n.role == "Status" || n.role == "Alert")
            .expect("something said");
        (node.role.clone(), node.label.clone().unwrap_or_default())
    }

    #[gpui::test]
    fn two_different_names_the_server_took_get_the_same_words(cx: &mut TestAppContext) {
        let mut o = open(cx);
        let mut heard = Vec::new();
        for name in ["mira", "someone-who-blocked-you"] {
            type_name(&mut o, name);
            // As the server answers both: sent.
            o.cx.update(|_, cx| {
                o.view
                    .update(cx, |d, cx| d.answered(Ok(FriendRequestOutcome::Sent), cx))
            });
            o.cx.run_until_parked();
            heard.push(said(&mut o));
            let left = o.cx.update(|_, cx| o.view.read(cx).typed(cx));
            assert_eq!(left, "", "ready for the next name");
        }
        assert_eq!(heard[0], heard[1]);
        assert_eq!(heard[0], ("Status".to_owned(), SENT.to_owned()));
        // A refused name: the one sentence, as an alert, and the name stays to fix.
        type_name(&mut o, "mirra");
        o.cx.update(|_, cx| {
            o.view.update(cx, |d, cx| {
                d.answered(Err(ClientError::Refused(REFUSED.into())), cx)
            })
        });
        o.cx.run_until_parked();
        assert_eq!(said(&mut o), ("Alert".to_owned(), REFUSED.to_owned()));
        assert_eq!(o.cx.update(|_, cx| o.view.read(cx).typed(cx)), "mirra");
    }

    #[gpui::test]
    fn send_asks_client_core(cx: &mut TestAppContext) {
        let mut o = open(cx);
        // Nothing typed: nothing sent.
        o.cx.update(|_, cx| o.view.update(cx, |d, cx| d.send(cx)));
        assert!(!o.cx.update(|_, cx| o.view.read(cx).busy));
        type_name(&mut o, " @mira ");
        o.cx.simulate_keystrokes("enter");
        assert!(o.cx.update(|_, cx| o.view.read(cx).busy), "Enter sends");
        let view = o.view.clone();
        let done = run_jobs_until(&o.rt, o.cx, |cx| {
            cx.update(|_, cx| view.read(cx).said.is_some())
        });
        assert!(done, "client-core answered");
        // Offline, client-core sends nothing; the dialog says why, calmly.
        assert_eq!(
            said(&mut o),
            ("Alert".to_owned(), crate::friends::OFFLINE.to_owned())
        );
    }

    #[gpui::test]
    fn a_refusal_from_client_core_reads_word_for_word(cx: &mut TestAppContext) {
        let mut o = open(cx);
        // Only an `@`: client-core refuses it before anything else.
        type_name(&mut o, " @ ");
        o.cx.update(|_, cx| o.view.update(cx, |d, cx| d.send(cx)));
        let view = o.view.clone();
        let done = run_jobs_until(&o.rt, o.cx, |cx| {
            cx.update(|_, cx| view.read(cx).said.is_some())
        });
        assert!(done, "client-core answered");
        assert_eq!(
            said(&mut o),
            ("Alert".to_owned(), "Type their username.".to_owned())
        );
        assert_eq!(o.cx.update(|_, cx| o.view.read(cx).typed(cx)), " @ ");
    }

    #[gpui::test]
    fn tab_walks_the_field_copy_close_and_send_and_wraps(cx: &mut TestAppContext) {
        let mut o = open(cx);
        type_name(&mut o, "mira");
        let (dialog, field) = o.cx.update(|_, cx| {
            let d = o.view.read(cx);
            (d.focus.clone(), d.name.focus_handle(cx))
        });
        // From the field: Copy, Send, Close, the field, and Copy again.
        let stops = tab_stops(o.cx, &dialog, 5);
        assert_eq!(distinct(&stops), 4, "four controls");
        assert_eq!(stops[0], stops[4], "Tab wraps inside the dialog");
        assert!(stops.contains(&field));
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(tree.labelled("Their username").role, "TextInput");
        tree.labelled("Copy your username");
        tree.labelled("Send");
        tree.labelled("Close");
    }
}
