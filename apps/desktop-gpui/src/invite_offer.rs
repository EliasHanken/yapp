//! "Join <workspace> on <host>?" (beta slice 4): what a `yapp://invite/…` link opens. A
//! link comes from anywhere, so it never acts by itself:
//! - the host is the largest thing on the card, and the workspace's name (which the
//!   inviting server chose) is shown as its words only, cut short, never styled as ours;
//! - a host this app doesn't use is said plainly first, and nothing is asked of it until
//!   "Continue to <host>";
//! - then the server is asked what the invite is for (nothing is used), and only then
//!   comes the one button that acts: Join, or filling in the sign-up form;
//! - signed in to another server, it only says so (one server per app for now).
//!
//! `Offer` is the decision, kept apart from the view so it's tested on its own.

use gpui::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use yapp_client_core::{ClientConfig, ClientError, ClientHandle, JoinedWorkspace};
use yapp_protocol::http::InvitePreviewResponse;
use yapp_protocol::invite::AppInvite;

use crate::errors;
use crate::theme::Theme;
use crate::ui::button;

/// The most of a workspace's name the card shows.
const NAME_CHARS: usize = 60;

/// Where the app is when a link arrives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Here {
    /// Signed out; `known` says whether the link's server is the one this app uses.
    Out { known: bool },
    /// Signed in to the link's server.
    OnItsServer,
    /// Signed in to another server, `host`.
    OnAnotherServer { host: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stage {
    /// A server this app doesn't use: said plainly, nothing asked of it yet.
    Unknown,
    /// Asking the server what the invite is for.
    Checking,
    /// Waiting for the one click that acts.
    Ask { creates_accounts: bool },
    /// The click came; joining.
    Acting,
    /// The link doesn't work, or something went wrong; nothing to do.
    Failed(String),
    /// Signed in to another server: nothing to do here.
    Elsewhere { host: String },
}

pub(crate) struct Offer {
    pub(crate) invite: AppInvite,
    signed_in: bool,
    pub(crate) stage: Stage,
    /// The workspace's name as the server said it, made plain ([`shown_name`]).
    workspace: Option<String>,
}

impl Offer {
    pub(crate) fn new(invite: AppInvite, here: Here) -> Offer {
        let (signed_in, stage) = match here {
            Here::Out { known: true } => (false, Stage::Checking),
            Here::Out { known: false } => (false, Stage::Unknown),
            Here::OnItsServer => (true, Stage::Checking),
            Here::OnAnotherServer { host } => (true, Stage::Elsewhere { host }),
        };
        Offer {
            invite,
            signed_in,
            stage,
            workspace: None,
        }
    }

    /// "Continue to <host>": the server may now be asked.
    pub(crate) fn trust(&mut self) {
        if self.stage == Stage::Unknown {
            self.stage = Stage::Checking;
        }
    }

    pub(crate) fn needs_preview(&self) -> bool {
        self.stage == Stage::Checking
    }

    /// What the server said about the invite.
    pub(crate) fn previewed(&mut self, result: Result<Option<InvitePreviewResponse>, ClientError>) {
        if self.stage != Stage::Checking {
            return;
        }
        self.stage = match result {
            Ok(Some(p)) => {
                self.workspace = p.workspace_name.as_deref().map(shown_name);
                Stage::Ask {
                    creates_accounts: p.creates_accounts,
                }
            }
            // A server too old to say: still asked, without a name.
            Ok(None) => Stage::Ask {
                creates_accounts: true,
            },
            Err(ClientError::InvalidInvite) => Stage::Failed(
                "This invite link doesn’t work. It may be used up, expired or taken back. \
                 Ask for a new one."
                    .into(),
            ),
            Err(e) => Stage::Failed(errors::user_message(&e, &self.invite.host)),
        };
    }

    /// Whether the one button that acts is offered now.
    pub(crate) fn may_act(&self) -> bool {
        matches!(self.stage, Stage::Ask { .. })
    }

    /// The click: true when it should go ahead (once only).
    pub(crate) fn act(&mut self) -> bool {
        if !self.may_act() {
            return false;
        }
        if self.signed_in {
            self.stage = Stage::Acting;
        }
        true
    }

    /// Joining didn't work.
    pub(crate) fn failed(&mut self, message: String) {
        self.stage = Stage::Failed(message);
    }

    /// The question, with the workspace's name as words only.
    pub(crate) fn question(&self) -> String {
        let host = &self.invite.host;
        match (&self.stage, &self.workspace) {
            (Stage::Unknown, _) => format!("Open an invite from {host}?"),
            (Stage::Elsewhere { .. }, _) => format!("This invite is for {host}"),
            (Stage::Failed(_), _) => "This invite can’t be used".into(),
            (_, Some(name)) => format!("Join “{name}” on {host}?"),
            (_, None) => format!("Join a workspace on {host}?"),
        }
    }

    /// The acting button's words.
    pub(crate) fn action(&self) -> &'static str {
        match (&self.stage, self.signed_in) {
            (Stage::Acting, _) => "Joining…",
            (_, true) => "Join",
            (
                Stage::Ask {
                    creates_accounts: false,
                    ..
                },
                false,
            ) => "Sign in to join",
            (_, false) => "Create an account",
        }
    }

    /// What the card says under the question.
    pub(crate) fn detail(&self) -> String {
        let host = &self.invite.host;
        match &self.stage {
            Stage::Unknown => format!(
                "This app doesn’t use {host} yet. Only go on if you trust whoever sent you \
                 this link: that server will see that you opened it."
            ),
            Stage::Checking => format!("Asking {host} about this invite…"),
            Stage::Ask { .. } | Stage::Acting => format!(
                "The workspace’s name comes from {host}. Make sure that’s the server you \
                 expect."
            ),
            Stage::Failed(why) => why.clone(),
            Stage::Elsewhere { host: current } => format!(
                "You’re signed in to {current}. This app uses one server at a time for now: \
                 sign out first to use {host}."
            ),
        }
    }
}

/// A server-chosen name as plain words: no control, formatting or direction marks (which
/// could make it read as something else), spaces collapsed, and cut short.
pub(crate) fn shown_name(name: &str) -> String {
    let words: String = name
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control() && !is_format_mark(*c))
        .collect();
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    match words.chars().count() > NAME_CHARS {
        true => {
            let cut: String = words.chars().take(NAME_CHARS - 1).collect();
            format!("{}…", cut.trim_end())
        }
        false => words,
    }
}

/// Invisible marks that change how text around them reads: direction overrides and
/// isolates, zero-width characters and the like (Unicode's "Cf" ones people meet).
fn is_format_mark(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2069}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
    )
}

/// What the person chose.
pub enum OfferEvent {
    Dismiss,
    /// Signed out: fill in the form for this invite (sign-up, or sign-in for a link that
    /// makes no accounts).
    Fill {
        invite: AppInvite,
        creates_accounts: bool,
    },
    /// Signed in: joined.
    Joined(JoinedWorkspace),
}

/// The card. Signed in, `client` joins; either way `config` (pointed at the link's
/// server) asks what the invite is for.
pub struct InviteOffer {
    offer: Offer,
    rt: tokio::runtime::Handle,
    config: ClientConfig,
    client: Option<ClientHandle>,
    theme: Theme,
    focus: FocusHandle,
}

impl EventEmitter<OfferEvent> for InviteOffer {}

impl Focusable for InviteOffer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl InviteOffer {
    pub fn new(
        offer: Offer,
        rt: tokio::runtime::Handle,
        config: ClientConfig,
        client: Option<ClientHandle>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> InviteOffer {
        let mut this = InviteOffer {
            offer,
            rt,
            config,
            client,
            theme,
            focus: cx.focus_handle(),
        };
        this.preview_if_due(cx);
        this
    }

    pub(crate) fn invite(&self) -> &AppInvite {
        &self.offer.invite
    }

    fn preview_if_due(&mut self, cx: &mut Context<Self>) {
        if !self.offer.needs_preview() {
            return;
        }
        let Ok(origin) = url::Url::parse(&self.offer.invite.origin) else {
            self.offer
                .failed("That link names no server this app can reach.".into());
            return;
        };
        let config = ClientConfig {
            server_origin: origin,
            ..self.config.clone()
        };
        let code = self.offer.invite.code.clone();
        let job = self
            .rt
            .spawn(async move { ClientHandle::preview_invite(config, &code).await });
        cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update(cx, |this, cx| {
                this.offer.previewed(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn trust(&mut self, cx: &mut Context<Self>) {
        self.offer.trust();
        self.preview_if_due(cx);
        cx.notify();
    }

    fn act(&mut self, cx: &mut Context<Self>) {
        let Stage::Ask { creates_accounts } = self.offer.stage else {
            return;
        };
        if !self.offer.act() {
            return;
        }
        let Some(client) = self.client.clone() else {
            cx.emit(OfferEvent::Fill {
                invite: self.offer.invite.clone(),
                creates_accounts,
            });
            return;
        };
        let link = yapp_protocol::invite::link(&self.offer.invite.origin, &self.offer.invite.code);
        let job = self
            .rt
            .spawn(async move { client.join_workspace(&link).await });
        let host = self.offer.invite.host.clone();
        cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(joined) => cx.emit(OfferEvent::Joined(joined)),
                    Err(e) => this.offer.failed(errors::user_message(&e, &host)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for InviteOffer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let offer = &self.offer;
        let host = offer.invite.host.clone();
        let buttons: AnyElement = match &offer.stage {
            Stage::Unknown => div()
                .flex()
                .gap(Theme::space(2))
                .child(
                    button::primary_button(
                        "invite-offer-trust",
                        format!("Continue to {host}"),
                        true,
                        &t,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.trust(cx))),
                )
                .child(cancel(&t, cx))
                .into_any_element(),
            Stage::Ask { .. } | Stage::Acting => div()
                .flex()
                .gap(Theme::space(2))
                .child(
                    button::primary_button("invite-offer-act", offer.action(), offer.may_act(), &t)
                        .on_click(cx.listener(|this, _, _, cx| this.act(cx))),
                )
                .child(cancel(&t, cx))
                .into_any_element(),
            Stage::Checking | Stage::Failed(_) | Stage::Elsewhere { .. } => {
                div().flex().child(cancel(&t, cx)).into_any_element()
            }
        };
        div()
            .id("invite-offer")
            .track_focus(&self.focus)
            .role(Role::Dialog)
            .aria_label(offer.question())
            .w(px(420.0))
            .p(Theme::space(5))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            // The host first and largest: it's the part the link can't fake.
            .child(
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child("Invite link for the server"),
            )
            .child(
                div()
                    .id("invite-offer-host")
                    .aria_label(host.clone())
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::BOLD)
                    .font_family(crate::rich_text::MONO)
                    .child(host),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(offer.question()),
            )
            .child(div().text_color(c.muted).child(offer.detail()))
            .child(buttons)
    }
}

fn cancel(t: &Theme, cx: &mut Context<InviteOffer>) -> impl IntoElement + use<> {
    button::secondary_button("invite-offer-cancel", "Cancel", t)
        .on_click(cx.listener(|_, _, _, cx| cx.emit(OfferEvent::Dismiss)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_protocol::invite::parse_app_link;

    fn invite() -> AppInvite {
        parse_app_link("yapp://invite/chat.example.org/yapp_i_abc").unwrap()
    }

    fn said(
        workspace: &str,
        creates_accounts: bool,
    ) -> Result<Option<InvitePreviewResponse>, ClientError> {
        Ok(Some(InvitePreviewResponse {
            workspace_name: Some(workspace.into()),
            creates_accounts,
        }))
    }

    #[test]
    fn a_link_to_a_server_this_app_doesnt_use_asks_before_contacting_it() {
        let mut offer = Offer::new(invite(), Here::Out { known: false });
        assert_eq!(offer.stage, Stage::Unknown);
        assert!(!offer.needs_preview(), "the server isn't asked yet");
        assert!(!offer.act(), "and nothing acts");
        assert!(offer.question().contains("chat.example.org"));
        // A preview that somehow arrives early changes nothing.
        offer.previewed(said("Lobby", true));
        assert_eq!(offer.stage, Stage::Unknown);

        offer.trust();
        assert!(offer.needs_preview());
        offer.previewed(said("Lobby", true));
        assert!(offer.may_act());
        assert_eq!(offer.question(), "Join “Lobby” on chat.example.org?");
        assert_eq!(offer.action(), "Create an account");
    }

    #[test]
    fn a_link_to_this_server_is_checked_then_asked_once() {
        let mut offer = Offer::new(invite(), Here::OnItsServer);
        assert!(offer.needs_preview());
        assert!(!offer.may_act(), "not before the server said what it is");
        offer.previewed(said("Lobby", false));
        assert_eq!(offer.action(), "Join");
        assert!(offer.act());
        assert_eq!(offer.stage, Stage::Acting);
        assert!(!offer.act(), "one click joins once");
        assert_eq!(offer.action(), "Joining…");
    }

    #[test]
    fn a_join_only_link_while_signed_out_signs_in() {
        let mut offer = Offer::new(invite(), Here::Out { known: true });
        offer.previewed(said("Lobby", false));
        assert_eq!(offer.action(), "Sign in to join");
    }

    #[test]
    fn signed_in_elsewhere_it_only_says_so() {
        let here = Here::OnAnotherServer {
            host: "home.example.net".into(),
        };
        let mut offer = Offer::new(invite(), here);
        assert!(!offer.needs_preview());
        offer.trust();
        assert!(!offer.needs_preview());
        assert!(!offer.act());
        assert!(offer.detail().contains("home.example.net"));
        assert!(offer.detail().contains("chat.example.org"));
    }

    #[test]
    fn an_unusable_link_says_so_and_offers_nothing() {
        let mut offer = Offer::new(invite(), Here::OnItsServer);
        offer.previewed(Err(ClientError::InvalidInvite));
        assert!(matches!(offer.stage, Stage::Failed(_)));
        assert!(!offer.act());
        assert!(offer.detail().contains("doesn’t work"));
    }

    #[test]
    fn an_older_server_is_asked_without_a_name() {
        let mut offer = Offer::new(invite(), Here::OnItsServer);
        offer.previewed(Ok(None));
        assert!(offer.may_act());
        assert_eq!(offer.question(), "Join a workspace on chat.example.org?");
    }

    #[test]
    fn the_workspace_name_cant_pass_for_something_else() {
        // A right-to-left override could make a name read as a host; newlines could
        // push the real host off the card.
        assert_eq!(
            shown_name("Lobby\u{202e} on real.example\n\nreally\u{200b}"),
            "Lobby on real.example really"
        );
        let long = shown_name(&"a".repeat(500));
        assert_eq!(long.chars().count(), NAME_CHARS);
        assert!(long.ends_with('…'));
        let mut offer = Offer::new(invite(), Here::OnItsServer);
        offer.previewed(said("Team\u{202e}gro.live", true));
        assert_eq!(offer.question(), "Join “Teamgro.live” on chat.example.org?");
    }
}
