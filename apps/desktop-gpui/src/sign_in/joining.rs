//! Joining with an invite in two questions. The link comes first and is answered with
//! the place you're joining; then only a name and a password. The username is made from
//! the name (`username.rs`) and the server is the link's: both stand on one quiet line
//! each, to check and change.
//!
//! What keeps a made-up link from fooling anyone (docs/threat-model.md, invites):
//! - pasting a link asks its server nothing. The line under it says which server it is,
//!   and only going on asks what the invite is for;
//! - the place's name is that server's word for it, made plain, and never shown without
//!   the server's address right under it. A changed link or address takes the name away
//!   until the server it now names is asked.

use gpui::{
    AnyElement, Context, Focusable as _, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientError, ClientHandle};
use yapp_protocol::invite::AppInvite;

use super::server_field::INVITE_BRINGS_IT;
use super::username::suggested;
use super::{Mode, SignIn, address};
use crate::errors;
use crate::form;
use crate::invite_offer::{Here, Offer, Stage, form_fill};
use crate::root::host_of;
use crate::theme::Theme;
use crate::ui::focus::reachable;

/// The longest name a button says; a longer one stands in the title alone.
const BUTTON_NAME_CHARS: usize = 28;

/// Where joining is.
#[derive(Debug, Default)]
pub(super) enum Joining {
    /// The link is asked for.
    #[default]
    Link,
    /// The server is being asked what the invite is for.
    Asking,
    /// The place is known: your name and password.
    Place(Place),
}

/// The place an invite leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Place {
    /// The workspace's name, as its server says it, made plain. `None` when the server
    /// said none.
    name: Option<String>,
    /// The link and server this was answered for.
    invite: String,
    server: String,
}

impl Joining {
    pub(super) fn is_asking(&self) -> bool {
        matches!(self, Joining::Asking)
    }

    pub(super) fn place(&self) -> Option<&Place> {
        match self {
            Joining::Place(place) => Some(place),
            Joining::Link | Joining::Asking => None,
        }
    }

    /// The title, the button, and the button while it works.
    pub(super) fn words(&self) -> (String, String, &'static str) {
        match self {
            Joining::Link | Joining::Asking => {
                ("Join with an invite".into(), "Continue".into(), "Looking…")
            }
            Joining::Place(Place { name: None, .. }) => (
                "Create your account".into(),
                "Create account".into(),
                "Creating…",
            ),
            Joining::Place(Place {
                name: Some(name), ..
            }) => {
                let action = match name.chars().count() <= BUTTON_NAME_CHARS {
                    true => format!("Join {name}"),
                    false => "Join".into(),
                };
                (name.clone(), action, "Joining…")
            }
        }
    }
}

/// What the server's answer means for the screen.
enum Answer {
    Place(Option<String>),
    /// The invite is for people with an account on this app's own server.
    SignIn,
    Not(String),
}

impl SignIn {
    /// Whether the screen is asking for a new account's name and password.
    pub(super) fn at_place(&self) -> bool {
        self.mode == Mode::Register && self.joining.place().is_some()
    }

    /// Whether the server's field is shown in place of its line: asked for, or there's
    /// no address to say. Not before there's a link either: that one brings it.
    pub(super) fn server_shown(&self, cx: &gpui::App) -> bool {
        self.server_open || (self.server_typed(cx).is_err() && !self.link_to_come(cx))
    }

    /// Neither a link yet nor a server, as at the very first start.
    fn link_to_come(&self, cx: &gpui::App) -> bool {
        [&self.server, &self.invite].map(|i| i.read(cx).text().trim().is_empty()) == [true, true]
    }

    /// Whether the username's field is shown in place of its line: asked for, or the
    /// name typed suggests none.
    pub(super) fn username_shown(&self, cx: &gpui::App) -> bool {
        let name = self.text(&self.display_name, cx);
        self.username_open || (!name.trim().is_empty() && suggested(&name).is_none())
    }

    /// The username to join as: the one typed, or the one the name suggests.
    pub(super) fn username_to_join(&self, cx: &gpui::App) -> String {
        match self.username_shown(cx) {
            true => self.text(&self.username, cx).trim().to_owned(),
            false => suggested(&self.text(&self.display_name, cx)).unwrap_or_default(),
        }
    }

    /// The link or the server changed: an answer about another one no longer counts, nor
    /// does why that one didn't work.
    pub(super) fn invite_changed(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        let (invite, server) = (self.text(&self.invite, cx), self.text(&self.server, cx));
        let stale = match &self.joining {
            Joining::Link => false,
            Joining::Asking => {
                self.stop_asking();
                true
            }
            Joining::Place(place) => place.invite != invite || place.server != server,
        };
        if stale {
            self.joining = Joining::Link;
        }
        cx.notify();
    }

    /// Stop asking what the invite is for: the answer is dropped with the task.
    pub(super) fn stop_asking(&mut self) {
        if self.joining.is_asking() {
            self.joining = Joining::Link;
            self._task = None;
            self.busy = false;
        }
    }

    /// The link and the server, as typed: what a place is an answer about.
    fn asked_about(&self, cx: &gpui::App) -> (String, String) {
        (self.text(&self.invite, cx), self.text(&self.server, cx))
    }

    /// The place is known (`name` is its workspace's): ask for a name and a password.
    pub(super) fn arrive(
        &mut self,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (invite, server) = self.asked_about(cx);
        self.joining = Joining::Place(Place {
            name,
            invite,
            server,
        });
        self.server_open = false;
        self.username_open = false;
        window.focus(&self.display_name.focus_handle(cx), cx);
        cx.notify();
    }

    /// Ask the link's server what the invite is for. Nothing is used by asking.
    pub(super) fn ask_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pasted = self.text(&self.invite, cx);
        if let Err(problem) = form::check_invite(&pasted) {
            return self.fail(problem, cx);
        }
        let Some(link) = yapp_protocol::invite::parse(&pasted) else {
            let why = errors::user_message(&ClientError::NotAnInvite, "");
            return self.fail(why, cx);
        };
        let server = match self.server_typed(cx) {
            Ok(server) => server,
            Err(why) => return self.fail(why.to_string(), cx),
        };
        let host = host_of(&server);
        let current = self.usual.as_ref().map(host_of);
        let known = current.as_deref() == Some(host.as_str());
        let invite = AppInvite {
            origin: address(&server),
            host,
            code: link.code.clone(),
        };
        let mut offer = Offer::new(
            invite.clone(),
            Here::Out {
                current: current.clone(),
                known,
            },
        );
        // Pressing Continue with the server's address in view is the yes it takes.
        offer.trust();
        let config = self.config_for(server);
        let job = self
            .rt
            .spawn(async move { ClientHandle::preview_invite(config, &link.code).await });
        let asked = self.asked_about(cx);
        self.joining = Joining::Asking;
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            offer.previewed(job.await.unwrap_or(Err(ClientError::Closed)));
            let answer = match &offer.stage {
                Stage::Ask {
                    creates_accounts: true,
                } => Answer::Place(offer.workspace().map(str::to_owned)),
                Stage::Failed(why) => Answer::Not(why.clone()),
                _ => Answer::SignIn,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                this.joining = Joining::Link;
                if asked != this.asked_about(cx) {
                    return cx.notify();
                }
                match answer {
                    Answer::Place(name) => this.arrive(name, window, cx),
                    Answer::Not(why) => this.fail(why, cx),
                    Answer::SignIn => {
                        if let Some(fill) = form_fill(&invite, false, known, current.as_deref()) {
                            this.use_invite(&fill, window, cx)
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// "Change" beside the server: back to the link, with the address to edit. The place
    /// was that server's answer, so it goes, as does what's on its way there and the
    /// password chosen for it, which isn't in view while another server is typed.
    fn change_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.give_up();
        self.stop_asking();
        self.forget_secrets(window, cx);
        self.joining = Joining::Link;
        self.server_open = true;
        self.error = None;
        window.focus(&self.server.focus_handle(cx), cx);
        cx.notify();
    }

    /// "Change" beside the username, or it was taken: its field, holding the one that
    /// would have been used.
    pub(super) fn change_username(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let username = self.username_to_join(cx);
        self.username
            .update(cx, |input, cx| input.set_text(username, cx));
        self.username_open = true;
        window.focus(&self.username.focus_handle(cx), cx);
        cx.notify();
    }

    /// What's under the title while joining: the link, or the name and password.
    pub(super) fn render_joining(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = self.theme;
        if self.joining.place().is_none() {
            let link = form::field("Invite link", &self.invite, &t, window, cx);
            return vec![link.into_any_element(), self.render_server(window, cx)];
        }
        let name = form::field(
            "What should we call you?",
            &self.display_name,
            &t,
            window,
            cx,
        );
        let username = match self.username_shown(cx) {
            true => {
                Some(form::field("Username", &self.username, &t, window, cx).into_any_element())
            }
            false => self.render_username(cx),
        };
        let password = self.render_password("Choose a password", window, cx);
        std::iter::once(name.into_any_element())
            .chain(username)
            .chain([password])
            .collect()
    }

    /// The server: its field, or a line that says it.
    fn render_server(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.link_to_come(cx) && !self.server_open {
            return said("join-server", INVITE_BRINGS_IT.into(), &self.theme).into_any_element();
        }
        if self.server_shown(cx) {
            return self.render_server_field(window, cx);
        }
        self.render_server_line("Server: ", cx)
    }

    /// The server's address after `lead`, and Change.
    pub(super) fn render_server_line(
        &self,
        lead: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let host =
            (self.server_typed(cx)).map_or_else(|_| String::new(), |server| host_of(&server));
        let change = change("change-server", "Change the server", &self.theme)
            .on_click(cx.listener(|this, _, window, cx| this.change_server(window, cx)));
        said("join-server", format!("{lead}{host}"), &self.theme)
            .child(change)
            .into_any_element()
    }

    /// The username the name suggests, and Change. Nothing before there's a name.
    fn render_username(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let username = suggested(&self.text(&self.display_name, cx))?;
        let line = format!("Your username will be @{username}");
        let change = change("change-username", "Change your username", &self.theme)
            .on_click(cx.listener(|this, _, window, cx| this.change_username(window, cx)));
        Some(
            said("join-username", line, &self.theme)
                // Close under the name it comes from.
                .mt(-Theme::space(2))
                .child(change)
                .into_any_element(),
        )
    }

    /// Over the place's name: that it's an invitation. Under it: whose word the name is. At
    /// the two-step code: which server it goes to.
    pub(super) fn render_place_title(
        &self,
        title: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let place = self.joining.place().filter(|_| self.at_place());
        let invited = place.is_some_and(|p| p.name.is_some());
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .when(invited, |d| {
                d.child(
                    div()
                        .text_size(px(t.size.small))
                        .text_color(c.muted)
                        .child("You’re invited to join"),
                )
            })
            .child(
                div()
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when(place.is_some(), |d| {
                d.child(self.render_server_line("on ", cx))
            })
            .when_some(self.code_for.as_ref(), |d, server| {
                d.child(said("code-server", format!("on {}", host_of(server)), &t))
            })
            .into_any_element()
    }
}

/// A quiet line that says `words`, read out as they change. All of them, on more lines if
/// need be: an address says at its end whose it is.
fn said(id: &'static str, words: String, t: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(|| id.to_owned())
        .role(Role::Status)
        .aria_label(words.clone())
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .text_size(px(t.size.small))
        .text_color(t.colors.muted)
        .child(div().min_w_0().child(words))
}

/// "Change" at the end of such a line, called `name`. Tab gets there after the fields
/// and the buttons, so it doesn't stand between a name and its password.
fn change(id: &'static str, name: &'static str, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(name)
        .map(reachable)
        .tab_index(1)
        .flex_none()
        .rounded(px(t.radius.xs))
        .border_1()
        .border_color(gpui::transparent_black())
        .text_color(c.accent_text)
        .cursor_pointer()
        .hover(|s| s.underline())
        .focus_visible(|s| s.border_color(c.focus_ring))
        .child("Change")
}
