//! The card a `yapp://invite/…` link opens (beta slice 4). A link comes from anywhere,
//! so it never acts by itself:
//! - the host is the largest line on the card and the only one naming a server. The
//!   workspace's name, which the inviting server chose, sits on its own labelled line as
//!   plain words: no quote marks, invisible fillers, control or direction marks, cut short;
//! - a host this app doesn't use is named against the one it does, and nothing is asked
//!   of it until "Continue to <host>";
//! - then that server says what the invite is for (nothing is used), and only then comes
//!   the one button that acts: Join, or filling in the sign-up form. A server the app
//!   doesn't use is never offered "sign in": a link must not lead anyone to type the
//!   password they use elsewhere;
//! - signed in to another server, it only says so (one server per app for now).
//!
//! `Offer` is the decision and `form_fill` what the sign-in form gets, apart from the
//! view so they're tested on their own. Joining is the root view's, which keeps a card
//! that's joining until the answer comes.

use gpui::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientError, ClientHandle};
use yapp_protocol::http::InvitePreviewResponse;
use yapp_protocol::invite::AppInvite;

use crate::errors;
use crate::form;
use crate::servers::Servers;
use crate::theme::Theme;
use crate::ui::button;

/// The most of a workspace's name the card shows.
const NAME_CHARS: usize = 60;

/// Where the app is when a link arrives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Here {
    /// Signed out; `current` is the host this app uses (none before the first sign-in),
    /// and `known` whether it's the link's.
    Out {
        current: Option<String>,
        known: bool,
    },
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
    /// The link can't be used here, or something went wrong; nothing to do.
    Failed(String),
    /// Signed in to another server: nothing to do here.
    Elsewhere { host: String },
}

pub(crate) struct Offer {
    pub(crate) invite: AppInvite,
    signed_in: bool,
    /// The link's server is the one this app uses.
    known: bool,
    /// Signed out: the host this app uses.
    current: Option<String>,
    pub(crate) stage: Stage,
    /// The workspace's name as the server said it, made plain ([`shown_name`]).
    workspace: Option<String>,
}

impl Offer {
    pub(crate) fn new(invite: AppInvite, here: Here) -> Offer {
        let (signed_in, known, current, stage) = match here {
            Here::Out {
                current,
                known: true,
            } => (false, true, current, Stage::Checking),
            Here::Out {
                current,
                known: false,
            } => (false, false, current, Stage::Unknown),
            Here::OnItsServer => (true, true, None, Stage::Checking),
            Here::OnAnotherServer { host } => (true, false, None, Stage::Elsewhere { host }),
        };
        Offer {
            invite,
            signed_in,
            known,
            current,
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
        let host = &self.invite.host;
        self.stage = match result {
            // Only for people with an account there, on a server this app doesn't use:
            // signing in is never offered from a link.
            Ok(Some(p)) if !p.creates_accounts && !self.signed_in && !self.known => {
                Stage::Failed(format!(
                    "This invite is only for people who already have an account on {host}. \
                     YAPP doesn’t offer signing in to a server from a link."
                ))
            }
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
            Err(e) => Stage::Failed(errors::user_message(&e, host)),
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

    /// Whether another link may take this card's place: not while it's joining, so the
    /// join's answer isn't lost.
    pub(crate) fn replaceable(&self) -> bool {
        self.stage != Stage::Acting
    }

    /// Joining didn't work.
    pub(crate) fn failed(&mut self, message: String) {
        self.stage = Stage::Failed(message);
    }

    /// The question. It never holds the workspace's name, which has its own line, and
    /// names no server: the host line does.
    pub(crate) fn question(&self) -> &'static str {
        match (&self.stage, &self.workspace) {
            // At the very first start every server is another one.
            (Stage::Unknown, _) if self.current.is_none() => "Open this invite?",
            (Stage::Unknown, _) => "Open an invite for another server?",
            (Stage::Elsewhere { .. }, _) => "This invite is for another server",
            (Stage::Failed(_), _) => "This invite can’t be used",
            (_, Some(_)) => "Join this workspace?",
            (_, None) => "Join a workspace on this server?",
        }
    }

    /// The workspace's name, for its own line, once the server said it.
    pub(crate) fn workspace(&self) -> Option<&str> {
        match self.stage {
            Stage::Ask { .. } | Stage::Acting => self.workspace.as_deref(),
            _ => None,
        }
    }

    /// The acting button's words.
    pub(crate) fn action(&self) -> String {
        match (&self.stage, self.signed_in) {
            (Stage::Acting, _) => "Joining…".into(),
            (_, true) => "Join".into(),
            (
                Stage::Ask {
                    creates_accounts: false,
                },
                false,
            ) => "Sign in to join".into(),
            _ if self.known => "Create an account".into(),
            _ => format!("Create an account on {}", self.invite.host),
        }
    }

    /// What the card says under the question.
    pub(crate) fn detail(&self) -> String {
        let host = &self.invite.host;
        match &self.stage {
            Stage::Unknown => {
                let not = match &self.current {
                    Some(current) => format!("This invite is for {host}, not {current}. "),
                    None => format!("This invite is for {host}. "),
                };
                format!(
                    "{not}Only go on if you trust whoever sent you this link: that server \
                     will see that you opened it."
                )
            }
            Stage::Checking => "Asking that server about this invite…".into(),
            Stage::Ask { .. } | Stage::Acting => {
                "The workspace’s name comes from that server. Make sure the server above is \
                 the one you expect."
                    .into()
            }
            Stage::Failed(why) => why.clone(),
            Stage::Elsewhere { host: current } => format!(
                "You’re signed in to {current}. This app uses one server at a time for now."
            ),
        }
    }
}

/// A server-chosen name as plain words: no quote marks (which could close a sentence
/// around it), no control, formatting, direction or blank-looking filler characters
/// (which could hide or reorder text), spaces collapsed, and cut short.
pub(crate) fn shown_name(name: &str) -> String {
    let words = plain_line(&name.replace(is_quote, ""));
    match words.chars().count() > NAME_CHARS {
        true => {
            let cut: String = words.chars().take(NAME_CHARS - 1).collect();
            format!("{}…", cut.trim_end())
        }
        false => words,
    }
}

/// `text` on one line, spaces collapsed, without characters that could hide or reorder it.
pub(crate) fn plain_line(text: &str) -> String {
    let line: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control() && !is_hidden(*c))
        .collect();
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Characters that show nothing, or change how text around them reads: direction
/// overrides and isolates, zero-width characters, variation selectors, tag characters,
/// and letters that draw as blanks (Hangul fillers, the braille blank).
fn is_hidden(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E007F}'
            | '\u{E0100}'..='\u{E01EF}'
    )
}

/// Quotation marks, ASCII and typographic, in every script people meet.
fn is_quote(c: char) -> bool {
    matches!(
        c,
        '"' | '\''
            | '`'
            | '\u{00AB}'
            | '\u{00B4}'
            | '\u{00BB}'
            | '\u{2018}'..='\u{201F}'
            | '\u{2032}'..='\u{2037}'
            | '\u{2039}'
            | '\u{203A}'
            | '\u{275B}'..='\u{2760}'
            | '\u{2E42}'
            | '\u{300C}'..='\u{300F}'
            | '\u{301D}'..='\u{301F}'
            | '\u{FE41}'..='\u{FE44}'
            | '\u{FF02}'
            | '\u{FF07}'
            | '\u{FF62}'
            | '\u{FF63}'
    )
}

/// What the sign-in form gets for an invite the person chose to use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FormFill {
    pub(crate) server: String,
    /// The sign-up form with this invite link; else signing in.
    pub(crate) register_with: Option<String>,
    /// The workspace's name, as its server said it ([`shown_name`]).
    pub(crate) workspace: Option<String>,
    /// A server the app doesn't use: the username typed for the usual one goes.
    pub(crate) clear_username: bool,
    /// Signing in to join: the invite to ask about again once signed in.
    pub(crate) then_ask: Option<AppInvite>,
    pub(crate) notice: String,
}

/// The form for `invite`, or `None` when there's nothing to fill: signing in is offered
/// only for the server this app uses (`known`), never one a link brought.
pub(crate) fn form_fill(
    invite: &AppInvite,
    creates_accounts: bool,
    known: bool,
    current: Option<&str>,
) -> Option<FormFill> {
    let host = &invite.host;
    let register_with =
        creates_accounts.then(|| yapp_protocol::invite::link(&invite.origin, &invite.code));
    if register_with.is_none() && !known {
        return None;
    }
    let notice = match current.filter(|_| !known) {
        None => format!("This invite is for {host}."),
        Some(current) => format!("This invite is for {host}, not {current}: a new account there."),
    };
    Some(FormFill {
        server: invite.origin.clone(),
        then_ask: register_with.is_none().then(|| invite.clone()),
        register_with,
        workspace: None,
        clear_username: !known,
        notice,
    })
}

/// What the person chose.
pub enum OfferEvent {
    Dismiss,
    /// Signed out: fill in the form.
    Fill(FormFill),
    /// Signed in: join with this invite (the root view does, and answers the card).
    Join(AppInvite),
}

/// The card. `servers` say how to reach the link's, to ask what the invite is for.
pub struct InviteOffer {
    offer: Offer,
    rt: tokio::runtime::Handle,
    servers: Servers,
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
        servers: Servers,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> InviteOffer {
        let mut this = InviteOffer {
            offer,
            rt,
            servers,
            theme,
            focus: cx.focus_handle(),
        };
        this.preview_if_due(cx);
        this
    }

    pub(crate) fn invite(&self) -> &AppInvite {
        &self.offer.invite
    }

    pub(crate) fn replaceable(&self) -> bool {
        self.offer.replaceable()
    }

    /// Joining didn't work: say why.
    pub(crate) fn join_failed(&mut self, message: String, cx: &mut Context<Self>) {
        self.offer.failed(message);
        cx.notify();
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
        let config = self.servers.config(origin);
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
        let invite = self.offer.invite.clone();
        if self.offer.signed_in {
            cx.emit(OfferEvent::Join(invite));
        } else {
            let (known, current) = (self.offer.known, self.offer.current.as_deref());
            match form_fill(&invite, creates_accounts, known, current) {
                Some(fill) => cx.emit(OfferEvent::Fill(FormFill {
                    workspace: self.offer.workspace.clone(),
                    ..fill
                })),
                None => cx.emit(OfferEvent::Dismiss),
            }
        }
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
        let label = |text: &'static str| {
            div()
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(text)
        };
        form::trap_focus(div().id("invite-offer"), &self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                // Not while it's joining: the answer comes to this card.
                if e.keystroke.key == "escape" && this.replaceable() {
                    cx.emit(OfferEvent::Dismiss);
                }
            }))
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
            // The host first and largest, and the only line naming a server: it's the
            // part the link can't fake.
            .child(label("Invite link for the server"))
            .child(
                div()
                    .id("invite-offer-host")
                    .aria_label(host.clone())
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::BOLD)
                    .font_family(crate::rich_text::MONO)
                    .child(host),
            )
            // The server's own words for its workspace, on a line of their own.
            .when_some(offer.workspace().map(str::to_owned), |d, name| {
                d.child(label("Workspace, as that server names it")).child(
                    div()
                        .id("invite-offer-workspace")
                        .aria_label(name.clone())
                        .child(name),
                )
            })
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

    fn out(known: bool) -> Here {
        Here::Out {
            current: Some("home.example.net".into()),
            known,
        }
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

    /// Before the first sign-in there's no server of one's own to hold it against, but it's
    /// asked about all the same.
    #[test]
    fn the_first_invite_of_all_names_its_server_and_asks_too() {
        let here = Here::Out {
            current: None,
            known: false,
        };
        let mut offer = Offer::new(invite(), here);
        assert_eq!(offer.stage, Stage::Unknown);
        assert!(!offer.needs_preview());
        assert_eq!(offer.question(), "Open this invite?");
        let detail = offer.detail();
        assert!(
            detail.starts_with("This invite is for chat.example.org. Only go on"),
            "{detail}"
        );
        offer.trust();
        assert!(offer.needs_preview());
        let fill = form_fill(&invite(), true, false, None).expect("a form");
        assert_eq!(fill.notice, "This invite is for chat.example.org.");
        assert!(
            form_fill(&invite(), false, false, None).is_none(),
            "never signing in"
        );
    }

    #[test]
    fn a_link_to_a_server_this_app_doesnt_use_asks_before_contacting_it() {
        let mut offer = Offer::new(invite(), out(false));
        assert_eq!(offer.stage, Stage::Unknown);
        assert!(!offer.needs_preview(), "the server isn't asked yet");
        assert!(!offer.act(), "and nothing acts");
        assert!(
            offer
                .detail()
                .contains("This invite is for chat.example.org, not home.example.net"),
            "{}",
            offer.detail()
        );
        // A preview that somehow arrives early changes nothing.
        offer.previewed(said("Lobby", true));
        assert_eq!(offer.stage, Stage::Unknown);

        offer.trust();
        assert!(offer.needs_preview());
        offer.previewed(said("Lobby", true));
        assert!(offer.may_act());
        assert_eq!(offer.workspace(), Some("Lobby"));
        assert_eq!(offer.question(), "Join this workspace?");
        assert_eq!(offer.action(), "Create an account on chat.example.org");
    }

    #[test]
    fn a_server_this_app_doesnt_use_is_never_offered_sign_in() {
        // A link to evil.example asking you to "sign in to join" would ask for the
        // password you use elsewhere.
        let mut offer = Offer::new(invite(), out(false));
        offer.trust();
        offer.previewed(said("Lobby", false));
        assert!(!offer.may_act());
        assert!(!offer.act());
        assert!(
            offer
                .detail()
                .contains("only for people who already have an account")
        );
        // And the form is never set up for it either.
        assert_eq!(
            form_fill(&invite(), false, false, Some("home.example.net")),
            None
        );
    }

    #[test]
    fn the_form_says_plainly_whose_server_it_is() {
        let fill = form_fill(&invite(), true, false, Some("home.example.net")).unwrap();
        assert_eq!(fill.server, "https://chat.example.org");
        assert_eq!(
            fill.register_with.as_deref(),
            Some("https://chat.example.org/i/yapp_i_abc")
        );
        assert!(
            fill.clear_username,
            "no username meant for the usual server"
        );
        assert!(
            fill.notice
                .contains("This invite is for chat.example.org, not home.example.net"),
            "{}",
            fill.notice
        );
        // The usual server: signing in to join is fine, and the username stays.
        let fill = form_fill(&invite(), false, true, Some("chat.example.org")).unwrap();
        assert_eq!(fill.register_with, None);
        assert!(!fill.clear_username);
        assert_eq!(fill.then_ask, Some(invite()), "asked again once signed in");
    }

    #[test]
    fn a_link_to_this_server_is_checked_then_asked_once() {
        let mut offer = Offer::new(invite(), Here::OnItsServer);
        assert!(offer.needs_preview());
        assert!(!offer.may_act(), "not before the server said what it is");
        offer.previewed(said("Lobby", false));
        assert_eq!(offer.action(), "Join");
        assert!(offer.replaceable());
        assert!(offer.act());
        assert_eq!(offer.stage, Stage::Acting);
        assert!(
            !offer.replaceable(),
            "a join's answer isn't dropped for another link"
        );
        assert!(!offer.act(), "one click joins once");
        assert_eq!(offer.action(), "Joining…");
        assert_eq!(
            offer.workspace(),
            Some("Lobby"),
            "still named while joining"
        );
    }

    #[test]
    fn a_join_only_link_for_the_usual_server_while_signed_out_signs_in() {
        let mut offer = Offer::new(invite(), out(true));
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
        assert_eq!(offer.workspace(), None);
        assert_eq!(offer.question(), "Join a workspace on this server?");
    }

    #[test]
    fn the_workspace_name_cant_pass_for_the_host() {
        // A name that, inside "Join “X” on <host>?", would end the quote and name a
        // server of its own.
        let hostile = "Team” on chat.trusted.org? (";
        let shown = shown_name(hostile);
        assert_eq!(shown, "Team on chat.trusted.org? (");
        let mut offer = Offer::new(invite(), Here::OnItsServer);
        offer.previewed(said(hostile, true));
        assert_eq!(offer.workspace(), Some(shown.as_str()), "on its own line");
        assert!(!offer.question().contains("chat"), "{}", offer.question());
        assert!(!offer.detail().contains("trusted"));
        assert!(!offer.action().contains("trusted"));

        // Quotes of every kind, blank-looking letters and direction marks go.
        assert_eq!(
            shown_name("«A» „B“ 「C」 ＂D＂ ‹E› 'F' `G`"),
            "A B C D E F G"
        );
        assert_eq!(
            shown_name("x\u{3164}\u{115F}\u{1160}\u{FFA0}\u{2800}y"),
            "xy",
            "fillers that draw as blanks"
        );
        assert_eq!(
            shown_name("Lobby\u{202e} on real.example\n\nreally\u{200b}\u{FE0F}\u{E0041}"),
            "Lobby on real.example really"
        );
        let long = shown_name(&"a".repeat(500));
        assert_eq!(long.chars().count(), NAME_CHARS);
        assert!(long.ends_with('…'));
    }
}
