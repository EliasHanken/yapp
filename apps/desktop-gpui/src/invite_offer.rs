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

use std::sync::Arc;

use gpui::{
    AnyElement, App, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, RenderImage,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{IconEmoji, IconLetters, WorkspaceId};
use yapp_protocol::http::InvitePreviewResponse;
use yapp_protocol::invite::AppInvite;
use yapp_protocol::look::{BannerDto, IconDto, LookDto};

use crate::appearance;
use crate::avatar;
use crate::errors;
use crate::form;
use crate::servers::Servers;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::note::note;
use crate::ui::problem::outcome;
use crate::ui::say;
use crate::workspace_icon::{WorkspaceIcon, picture_of};

/// The most of a workspace's name the card shows.
const NAME_CHARS: usize = 60;

/// The workspace's icon on the card.
pub(crate) const ICON: f32 = 52.0;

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
    /// It's only for people with an account on a server this app doesn't use: there's another
    /// link to ask for, and words to ask for it with.
    NeedsAccount,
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
    /// Its icon, if the server said ([`shown_look`]).
    look: Option<LookDto>,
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
            look: None,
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
                Stage::NeedsAccount
            }
            Ok(Some(p)) => {
                self.workspace = p.workspace_name.as_deref().map(shown_name);
                self.look = p.look.map(shown_look);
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
            (Stage::NeedsAccount, _) => "You need another link to join",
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

    /// Its icon, beside that; `picture` is the one on it, once that's here.
    pub(crate) fn icon(&self, picture: Option<Arc<RenderImage>>) -> Option<WorkspaceIcon> {
        let (name, look) = (self.workspace()?, self.look.as_ref()?);
        // Which workspace isn't said: the server says the colour and the shape instead.
        let nobody = WorkspaceId::from_uuid(uuid::Uuid::nil());
        Some(WorkspaceIcon::of(nobody, name, look, picture))
    }

    /// Whether there's a picture on it to ask for.
    fn has_picture(&self) -> bool {
        self.may_act() && self.look.as_ref().and_then(picture_of).is_some()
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
                let comes = match self.look.is_some() {
                    true => "name and icon come",
                    false => "name comes",
                };
                format!(
                    "The workspace’s {comes} from that server. Make sure the server above is \
                     the one you expect."
                )
            }
            Stage::Failed(why) => why.clone(),
            Stage::NeedsAccount => format!(
                "{FOR_ACCOUNTS} Have an account there? Sign in first, then open the link again."
            ),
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

/// A server-chosen icon: letters and an emoji only if they are what they say, so no words
/// get there.
fn shown_look(look: LookDto) -> LookDto {
    let fine = match &look.icon {
        IconDto::Letters { letters } => {
            IconLetters::parse(letters).is_ok() && plain_line(letters) == *letters
        }
        IconDto::Emoji { emoji } => IconEmoji::parse(emoji).is_ok(),
        IconDto::Picture { .. } | IconDto::Name | IconDto::Unknown => true,
    };
    LookDto {
        icon: if fine { look.icon } else { IconDto::Name },
        banner: BannerDto::None,
        ..look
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

/// Why there's nothing to do with such a link on a server this app doesn't use.
pub(crate) const FOR_ACCOUNTS: &str =
    "This one is for people who already have an account on that server.";

/// What someone without an account asks for, in the words of the page that makes the links
/// (`running/invite_who.rs`).
pub(crate) const ASK: &str = "Ask whoever sent it for a link for someone new to YAPP.";

/// And what they can send back.
const MESSAGE: &str = "I don’t have an account yet, so your link doesn’t work for me. Can you \
                       send me one for someone new to YAPP? It’s under Invite people.";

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
        None if register_with.is_none() => format!(
            "This invite is for people who already have an account on {host}. No account yet? \
             {ASK}"
        ),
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
    rt: crate::job::Jobs,
    servers: Servers,
    /// The picture on the workspace's icon, once it's here.
    picture: Option<Arc<RenderImage>>,
    /// The words to send back are on the clipboard.
    copied: bool,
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
        rt: crate::job::Jobs,
        servers: Servers,
        cx: &mut Context<Self>,
    ) -> InviteOffer {
        let mut this = InviteOffer {
            offer,
            rt,
            servers,
            picture: None,
            copied: false,
            focus: cx.focus_handle(),
        };
        cx.on_release(|this, cx| {
            // Given back to GPUI, or the GPU keeps its copy.
            if let Some(picture) = this.picture.take() {
                cx.drop_image(picture, None);
            }
        })
        .detach();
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
    pub(crate) fn join_failed(
        &mut self,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The button that had the keys goes.
        if self.focus.contains_focused(window, cx) {
            window.focus(&self.focus, cx);
        }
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
        let config = self.servers.config(origin.clone());
        let code = self.offer.invite.code.clone();
        let job = self
            .rt
            .spawn(async move { ClientHandle::preview_invite(config, &code).await });
        cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update(cx, |this, cx| {
                this.offer.previewed(result);
                if this.offer.has_picture() {
                    this.fetch_picture(origin, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Get the picture on the workspace's icon. Without it the icon has letters.
    fn fetch_picture(&mut self, origin: url::Url, cx: &mut Context<Self>) {
        let config = self.servers.config(origin);
        let code = self.offer.invite.code.clone();
        // Sharp on any screen: there's one, and it's small.
        let side = yapp_rendition::side_px(ICON, 2.0);
        let job = self.rt.spawn(async move {
            let file = ClientHandle::invite_picture(config, &code).await;
            avatar::still(file.map_err(|e| e.to_string())?, side).await
        });
        cx.spawn(
            async move |this, cx| match job.await.unwrap_or_else(|e| Err(e.to_string())) {
                Ok(picture) => {
                    let _ = this.update(cx, |this, cx| {
                        this.picture = Some(Arc::new(picture));
                        cx.notify();
                    });
                }
                Err(e) => log::warn!("an invite's icon has letters: {e}"),
            },
        )
        .detach();
    }

    fn trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The button that had them goes.
        window.focus(&self.focus, cx);
        self.offer.trust();
        self.preview_if_due(cx);
        cx.notify();
    }

    fn copy_message(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(MESSAGE.to_owned()));
        self.copied = true;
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Not kept: light and dark may change while the card is open.
        let t = appearance::theme(window, cx);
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
                    .on_click(cx.listener(|this, _, window, cx| this.trust(window, cx))),
                )
                .child(leave("Cancel", &t, cx))
                .into_any_element(),
            Stage::Ask { .. } | Stage::Acting => div()
                .flex()
                .gap(Theme::space(2))
                .child(
                    button::primary_button("invite-offer-act", offer.action(), offer.may_act(), &t)
                        .on_click(cx.listener(|this, _, _, cx| this.act(cx))),
                )
                .child(leave("Cancel", &t, cx))
                .into_any_element(),
            Stage::NeedsAccount => div()
                .flex()
                .gap(Theme::space(2))
                .child(
                    button::primary_button("invite-offer-copy", "Copy this message", true, &t)
                        .on_click(cx.listener(|this, _, _, cx| this.copy_message(cx))),
                )
                .child(leave("Close", &t, cx))
                .into_any_element(),
            Stage::Checking | Stage::Failed(_) | Stage::Elsewhere { .. } => div()
                .flex()
                .child(leave("Cancel", &t, cx))
                .into_any_element(),
        };
        let label = |text: &'static str| {
            div()
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(text)
        };
        // Said as the card opens too: who can't see it may answer before reading on.
        let server = SharedString::from(format!("{SERVER} {host}"));
        form::trap_focus(div().id("invite-offer"), &self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                // Not while it's joining: the answer comes to this card.
                if e.keystroke.key == "escape" && this.replaceable() {
                    cx.emit(OfferEvent::Dismiss);
                }
            }))
            .role(Role::Dialog)
            .aria_label(offer.question())
            .aria_description(server.clone())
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
            .child(label(SERVER))
            .child(
                div()
                    .id("invite-offer-host")
                    .role(Role::Label)
                    .aria_value(server)
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::BOLD)
                    .font_family(crate::rich_text::MONO)
                    .child(host),
            )
            // The server's own words for its workspace, on a line of their own.
            .when_some(offer.workspace().map(str::to_owned), |d, name| {
                let icon = offer.icon(self.picture.clone());
                d.child(label(WORKSPACE)).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(3))
                        .children(icon.map(|icon| icon.render(ICON)))
                        .child(
                            div()
                                .id("invite-offer-workspace")
                                .flex_1()
                                .min_w_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .role(Role::Label)
                                .aria_value(SharedString::from(format!("{WORKSPACE}: {name}")))
                                .child(name),
                        ),
                )
            })
            .child({
                let question = div()
                    .id("invite-offer-question")
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(offer.question());
                // As the card opens it's the card's name. The server's answer comes later.
                match offer.stage {
                    Stage::Ask { .. } | Stage::Failed(_) | Stage::NeedsAccount => {
                        say::politely(question.role(Role::Status), offer.question())
                    }
                    _ => question,
                }
            })
            .child(note(offer.detail(), &t))
            .when(offer.stage == Stage::NeedsAccount, |d| {
                d.child(note(format!("No account yet? {ASK}"), &t)).child(
                    note(MESSAGE, &t)
                        .px(Theme::space(3))
                        .py(Theme::space(2))
                        .rounded(px(t.radius.md))
                        .bg(c.hover)
                        .text_color(c.text),
                )
            })
            .child(buttons)
            .when(self.copied, |d| {
                d.child(outcome::<SharedString>(
                    Ok("Copied. Send it to whoever sent you the link.".into()),
                    &t,
                ))
            })
    }
}

/// Before the server's name and the workspace's, drawn and said.
const SERVER: &str = "Invite link for the server";
const WORKSPACE: &str = "Workspace, as that server names it";

/// The button that closes the card. It's the same one whatever it's called, so who is on it
/// as the server answers still has the keys.
fn leave(
    label: &'static str,
    t: &Theme,
    cx: &mut Context<InviteOffer>,
) -> impl IntoElement + use<> {
    button::secondary_button("invite-offer-leave", label, t)
        .on_click(cx.listener(|_, _, _, cx| cx.emit(OfferEvent::Dismiss)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_icon::Mark;
    use yapp_domain::{IconShape, LookPictureId, ProfileColour};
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
            look: None,
        }))
    }

    fn looking(icon: IconDto) -> Result<Option<InvitePreviewResponse>, ClientError> {
        said("Night Owls", false).map(|said| {
            said.map(|said| InvitePreviewResponse {
                look: Some(LookDto {
                    colour: Some(ProfileColour::Teal),
                    shape: Some(IconShape::Moon),
                    icon,
                    banner: BannerDto::Drawn,
                }),
                ..said
            })
        })
    }

    #[test]
    fn the_icon_comes_with_the_name_and_says_no_words() {
        let shown = |icon| {
            let mut offer = Offer::new(invite(), Here::OnItsServer);
            assert_eq!(offer.icon(None), None, "nothing is known yet");
            offer.previewed(looking(icon));
            let has_picture = offer.has_picture();
            let icon = offer.icon(None).expect("an icon");
            assert_eq!(icon.colour, ProfileColour::Teal);
            assert_eq!(icon.shape, IconShape::Moon);
            (icon.mark, has_picture)
        };
        let letters = |text: &str| IconDto::Letters {
            letters: text.into(),
        };
        let names = Mark::Letters("NO".into());
        assert_eq!(shown(IconDto::Name), (names.clone(), false));
        assert_eq!(shown(letters("GG")), (Mark::Letters("GG".into()), false));
        for not_letters in ["chat.trusted.org", "a\u{202e}b", "a\u{3164}"] {
            assert_eq!(shown(letters(not_letters)).0, names, "{not_letters}");
        }
        let emoji = |text: &str| IconDto::Emoji { emoji: text.into() };
        assert_eq!(shown(emoji("🦉")).0, Mark::Emoji("🦉".into()));
        assert_eq!(shown(emoji("trusted")).0, names);
        let picture = LookPictureId::new();
        let waiting = (names, true);
        assert_eq!(shown(IconDto::Picture { picture }), waiting);

        let mut unusable = Offer::new(invite(), Here::OnItsServer);
        unusable.previewed(looking(IconDto::Name));
        unusable.failed("It was taken back.".into());
        assert_eq!(unusable.icon(None), None);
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
        assert_eq!(offer.stage, Stage::NeedsAccount);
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
        assert!(
            fill.notice.contains("already have an account"),
            "{}",
            fill.notice
        );
        assert!(fill.notice.ends_with(ASK), "{}", fill.notice);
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

    /// The card of an invite to a server on this computer, after Continue, whose answer says
    /// the icon is a picture and whose picture is `file`. Whether the picture came onto it.
    fn picture_shows(cx: &mut gpui::TestAppContext, file: Vec<u8>) -> bool {
        use crate::form::testing::{Asked, offline_client, run_jobs, run_jobs_until, serve};
        let (rt, _client, dir) = offline_client();
        let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0"));
        let listener = listener.expect("a port");
        let host = listener.local_addr().expect("its address");
        let picture = LookPictureId::new();
        // One that makes an account: the app doesn't know that server.
        let said = InvitePreviewResponse {
            creates_accounts: true,
            ..looking(IconDto::Picture { picture }).unwrap().unwrap()
        };
        let said = serde_json::to_vec(&said).unwrap();
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let heard = asked.clone();
        rt.spawn(serve(listener, move |a: Asked| {
            let body = match a.path.as_str() {
                "/v1/invites/picture" => file.clone(),
                _ => said.clone(),
            };
            heard.lock().unwrap().push(format!("{} {}", a.path, a.body));
            std::future::ready((200, body))
        }));
        let link = format!("yapp://invite/{host}/yapp_i_abc");
        let offer = Offer::new(parse_app_link(&link).unwrap(), out(false));
        let servers = Servers::new(None, dir.path().into());
        let handle = crate::job::Jobs::on(rt.handle());
        let (card, cx) = cx.add_window_view(|_, cx| InviteOffer::new(offer, handle, servers, cx));
        run_jobs(&rt, cx);
        assert!(asked.lock().unwrap().is_empty(), "nothing before Continue");
        cx.update(|window, cx| card.update(cx, |card, cx| card.trust(window, cx)));
        let both = run_jobs_until(&rt, cx, |_| asked.lock().unwrap().len() == 2);
        assert!(both, "{:?}", asked.lock().unwrap());
        run_jobs(&rt, cx);
        let code = r#"{"code":"yapp_i_abc"}"#;
        assert_eq!(
            *asked.lock().unwrap(),
            ["preview", "picture"].map(|what| format!("/v1/invites/{what} {code}"))
        );
        card.read_with(cx, |card, _| {
            assert_eq!(card.offer.workspace(), Some("Night Owls"));
            card.picture.is_some()
        })
    }

    #[gpui::test]
    fn a_screen_reader_is_told_whose_invite_it_is(cx: &mut gpui::TestAppContext) {
        let (rt, _client, dir) = crate::form::testing::offline_client();
        let servers = Servers::new(None, dir.path().into());
        let handle = crate::job::Jobs::on(rt.handle());
        let offer = Offer::new(invite(), out(false));
        let (card, cx) = cx.add_window_view(|_, cx| InviteOffer::new(offer, handle, servers, cx));
        let server = "Invite link for the server chat.example.org";
        let says = |cx: &mut gpui::VisualTestContext| {
            let tree = crate::a11y_tree::tree(cx);
            let card = tree.one("Dialog");
            assert_eq!(card.description.as_deref(), Some(server), "as it opens");
            assert!(tree.has("Label", server));
            tree
        };
        let detail = card.read_with(cx, |card, _| card.offer.detail());
        assert!(says(cx).has("Note", &detail), "why to be careful");

        card.update(cx, |card, cx| {
            card.offer.trust();
            card.offer.previewed(said("Lobby", true));
            cx.notify();
        });
        let named = "Workspace, as that server names it: Lobby";
        assert!(says(cx).has("Label", named));
    }

    /// A friend without an account reads what's missing, and has the words to ask for it.
    #[gpui::test]
    fn a_link_for_people_with_an_account_says_what_to_ask_for(cx: &mut gpui::TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let (rt, _client, dir) = crate::form::testing::offline_client();
        let servers = Servers::new(None, dir.path().into());
        let handle = crate::job::Jobs::on(rt.handle());
        let mut offer = Offer::new(invite(), out(false));
        offer.trust();
        offer.previewed(said("Lobby", false));
        let (card, cx) = cx.add_window_view(|window, cx| {
            let card = InviteOffer::new(offer, handle, servers, cx);
            window.focus(&card.focus, cx);
            card
        });
        let tree = crate::a11y_tree::tree(cx);
        let dialog = tree.one("Dialog");
        assert_eq!(
            dialog.label.as_deref(),
            Some("You need another link to join")
        );
        let why = "This one is for people who already have an account on that server. Have an \
                   account there? Sign in first, then open the link again.";
        assert!(tree.has("Note", why));
        let ask = "No account yet? Ask whoever sent it for a link for someone new to YAPP.";
        assert!(tree.has("Note", ask));
        assert!(tree.has("Note", MESSAGE));
        // The words the page for links has, but for its first letter.
        let choice = crate::running::SOMEONE_NEW.replacen('S', "s", 1);
        assert!(MESSAGE.contains(&choice) && ask.contains(&choice));
        // Signing in there isn't offered, and the workspace isn't named.
        let says = |n: &crate::a11y_tree::A11yNode, what| {
            n.label.as_deref().is_some_and(|l| l.contains(what))
        };
        assert!(
            !tree
                .with_role("Button")
                .into_iter()
                .any(|n| says(n, "Sign in"))
        );
        assert!(!tree.nodes.iter().any(|n| says(n, "Lobby")));

        cx.simulate_keystrokes("tab");
        crate::reach_tests::press(cx, "enter");
        let copied = cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(copied.as_deref(), Some(MESSAGE));
        assert!(card.read_with(cx, |card, _| card.copied));
        let tree = crate::a11y_tree::tree(cx);
        assert!(tree.has("Status", "Copied. Send it to whoever sent you the link."));
        assert!(tree.has("Button", "Close"));
    }

    /// Continue goes with its press, and the keys with it: they come back to the card, or Tab
    /// would reach nothing on it any more. And the answer is said.
    #[gpui::test]
    fn after_continue_the_keys_are_on_the_card_and_the_answer_is_said(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::form::testing::{Asked, offline_client, run_jobs_until, serve};
        cx.update(crate::keys::bind_keys);
        let (rt, _client, dir) = offline_client();
        let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0"));
        let listener = listener.expect("a port");
        let host = listener.local_addr().expect("its address");
        let answer = serde_json::to_vec(&said("Lobby", false).unwrap().unwrap()).unwrap();
        rt.spawn(serve(listener, move |_: Asked| {
            std::future::ready((200, answer.clone()))
        }));
        let link = format!("yapp://invite/{host}/yapp_i_abc");
        let offer = Offer::new(parse_app_link(&link).unwrap(), out(false));
        let servers = Servers::new(None, dir.path().into());
        let handle = crate::job::Jobs::on(rt.handle());
        let (card, cx) = cx.add_window_view(|window, cx| {
            let card = InviteOffer::new(offer, handle, servers, cx);
            window.focus(&card.focus, cx);
            card
        });
        cx.simulate_keystrokes("tab");
        crate::reach_tests::press(cx, "enter");
        let answered = run_jobs_until(&rt, cx, |cx| {
            card.read_with(cx, |card, _| card.offer.stage == Stage::NeedsAccount)
        });
        assert!(answered);
        let question = "You need another link to join";
        assert!(crate::a11y_tree::tree(cx).has("Status", question));

        cx.simulate_keystrokes("tab");
        crate::reach_tests::press(cx, "enter");
        assert!(card.read_with(cx, |card, _| card.copied), "Tab gets there");
    }

    /// On Cancel as the answer comes: Close is there then, and has the keys.
    #[gpui::test]
    fn the_keys_on_cancel_are_on_close_after_the_answer(cx: &mut gpui::TestAppContext) {
        use std::cell::Cell;
        use std::rc::Rc;
        cx.update(crate::keys::bind_keys);
        let mut closed = Vec::new();
        for key in ["enter", "escape"] {
            let (rt, _client, dir) = crate::form::testing::offline_client();
            let servers = Servers::new(None, dir.path().into());
            let handle = crate::job::Jobs::on(rt.handle());
            let offer = Offer::new(invite(), out(false));
            let (card, cx) = cx.add_window_view(|window, cx| {
                let card = InviteOffer::new(offer, handle, servers, cx);
                window.focus(&card.focus, cx);
                card
            });
            let times = Rc::new(Cell::new(0));
            let heard = times.clone();
            cx.update(|_, cx| {
                let count = move |_, e: &OfferEvent, _: &mut App| {
                    if matches!(e, OfferEvent::Dismiss) {
                        heard.set(heard.get() + 1);
                    }
                };
                cx.subscribe(&card, count).detach();
            });
            let has_the_keys = |cx: &mut gpui::VisualTestContext| {
                let tree = crate::a11y_tree::tree(cx);
                let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
                on.and_then(|n| n.label.clone())
            };
            card.update(cx, |card, cx| {
                card.offer.trust();
                cx.notify();
            });
            cx.simulate_keystrokes("tab");
            assert_eq!(has_the_keys(cx).as_deref(), Some("Cancel"));
            card.update(cx, |card, cx| {
                card.offer.previewed(said("Lobby", false));
                cx.notify();
            });
            cx.run_until_parked();
            let on = has_the_keys(cx);
            crate::reach_tests::press(cx, key);
            closed.push((key, on, times.get()));
        }
        let close = || Some("Close".to_owned());
        assert_eq!(closed, [("enter", close(), 1), ("escape", close(), 1)]);
    }

    #[gpui::test]
    fn the_picture_comes_onto_the_card_after_continue(cx: &mut gpui::TestAppContext) {
        let picture = image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 40, 40, 255]));
        assert!(picture_shows(cx, yapp_rendition::samples::png(&picture)));
    }

    /// The card is whole without it: letters stand in.
    #[gpui::test]
    fn a_picture_too_large_or_broken_leaves_the_letters(cx: &mut gpui::TestAppContext) {
        let most = usize::try_from(yapp_domain::MAX_ICON_BYTES).unwrap();
        let picture = image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 40, 40, 255]));
        // A picture with more after it would be read, but for its size.
        let mut large = yapp_rendition::samples::png(&picture);
        large.resize(most + 1, 0);
        assert!(!picture_shows(cx, large));
        assert!(!picture_shows(cx, b"not a picture".to_vec()));
    }
}
