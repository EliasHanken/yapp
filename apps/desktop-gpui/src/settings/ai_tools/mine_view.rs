//! How Settings › You › AI tools looks: a few calm words on what an AI tool can read,
//! Make a token and its form, the box that hands a new token over, and a card per token
//! with what it reads, when it ends and was last used, and Revoke. Built from the kit
//! (`crate::ui`).
//!
//! The token is never drawn: the box only offers to copy it, or a config holding it.
//! The box is local for now; the Developer page (#335) has a `handover_box` that the two
//! should share once both are merged.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use yapp_protocol::ai_tokens::{AiTokenDto, EXPIRY_DAYS};

use super::mine::{AiToolsPage, Copyable, Flip};
use super::{card, day, last_used, loading, notice_line, what_it_reads, when};
use crate::form;
use crate::icons::Icon;
use crate::remote::Remote;
use crate::segmented::{segment, segmented};
use crate::settings::helper_text;
use crate::theme::Theme;
use crate::ui::button::{danger_button, ghost_button, primary_button, secondary_button};
use crate::ui::check_box::check_row;
use crate::ui::empty_state::empty_state;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::property_row::{property_list, property_row};
use crate::ui::section_label::section_label;

/// What the page says first.
pub const INTRO: &str = "An AI tool you use, such as an assistant on your computer, can read \
    what you can read in a workspace that allows it: its channels, messages and members, as \
    you choose. It can't post or change anything, and your direct messages are never shared.";

/// What the page says when no workspace of yours allows AI tools.
pub const NONE_ALLOWED: &str = "None of your workspaces lets AI tools read right now. A \
    workspace's owner or admins can turn them on, on its AI tools page.";

/// What the page says on a server whose operator hasn't switched AI tools on.
pub const NO_MAKING: &str = "Making a token needs this server's AI tools, which whoever runs \
    it hasn't switched on. Your tokens below can still be revoked.";

impl Render for AiToolsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let body: AnyElement = match &self.tokens {
            Remote::Loading => loading("ai-tokens-loading", "Loading your tokens…", &t),
            Remote::Failed(why) => load_failed(
                why.clone(),
                retry_button("ai-tokens-retry", &t).on_click(cx.listener(|this, _, _, cx| {
                    if this.tokens.retry() {
                        this.reload(cx);
                    }
                })),
                &t,
            )
            .into_any_element(),
            Remote::Loaded(r) => {
                let allowed = !r.workspaces.is_empty();
                let tokens = r.tokens.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(5))
                    .child(match (self.can_make, allowed) {
                        (true, true) => self.render_make(window, cx),
                        (true, false) => note("ai-tools-none-allowed", NONE_ALLOWED, &t),
                        (false, _) => note("ai-tools-no-making", NO_MAKING, &t),
                    })
                    .children(notice_line("ai-tokens-notice", self.notice.clone(), &t))
                    .children(self.render_shown(cx))
                    .child(self.render_list(&tokens, cx))
                    .into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(5))
            .text_size(px(t.size.small))
            .child(
                div()
                    .id("ai-tools-intro")
                    .role(Role::Note)
                    .aria_label(INTRO)
                    .text_color(c.muted)
                    .child(INTRO),
            )
            .child(body)
    }
}

impl AiToolsPage {
    /// Make a token, or the form once it's pressed.
    fn render_make(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        if !self.form_open {
            return div()
                .flex()
                .child(
                    primary_button("ai-token-open", "Make a token", true, &t)
                        .on_click(cx.listener(|this, _, _, cx| this.open_form(cx))),
                )
                .into_any_element();
        }
        let workspace: AnyElement = match self.choices.as_slice() {
            [(_, name)] => property_row("Reads", name.clone(), &t)
                .text_size(px(t.size.small))
                .into_any_element(),
            _ => div()
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .child(div().font_weight(FontWeight::MEDIUM).child("Reads"))
                .child(self.workspace_picker.clone())
                .into_any_element(),
        };
        // Fields first: they need `cx` mutably, the buttons below share it.
        let name = form::field("Name", &self.name, &t, window, cx);
        let password = form::field("Password", &self.password, &t, window, cx);
        let code = self
            .needs_code
            .then(|| form::field("Two-step code", &self.code, &t, window, cx));
        let flip = |id: &'static str, label: &'static str, on: bool, what: Flip| {
            check_row(id, label, on, &t)
                .on_click(cx.listener(move |this, _, _, cx| this.flip(what, cx)))
        };
        let expiry = EXPIRY_DAYS.iter().fold(
            segmented("ai-token-expiry", "Ends after", &t),
            |strip, &days| {
                strip.child(
                    segment(
                        ("ai-token-expiry", usize::from(days)),
                        format!("{days} days"),
                        self.expires_in_days == days,
                        &t,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.set_expiry(days, cx))),
                )
            },
        );
        div()
            .id("ai-token-form")
            .role(Role::Group)
            .aria_label("New token")
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(section_label("New token", &t))
            .child(workspace)
            .child(name)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(1))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child("What it may read"),
                    )
                    .child(helper_text(
                        "It always sees the names and topics of the channels it can read.",
                        &t,
                    ))
                    .child(flip(
                        "ai-token-messages",
                        "Messages: search and read them",
                        self.messages,
                        Flip::Messages,
                    ))
                    .child(flip(
                        "ai-token-members",
                        "Members: who's in the workspace",
                        self.members,
                        Flip::Members,
                    ))
                    .child(flip(
                        "ai-token-private",
                        "Private channels I'm in",
                        self.private_channels,
                        Flip::PrivateChannels,
                    ))
                    .child(helper_text(
                        "Off, it reads public channels only. The others in a private channel \
                         didn't choose to have it read by your AI tool.",
                        &t,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(1))
                    .child(div().font_weight(FontWeight::MEDIUM).child("Ends after"))
                    .child(expiry),
            )
            .child(password)
            .children(code)
            .child(
                div()
                    .flex()
                    .gap(Theme::space(2))
                    .child(
                        primary_button(
                            "ai-token-create",
                            if self.busy { "Making…" } else { "Make token" },
                            !self.busy,
                            &t,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                    )
                    .child(
                        ghost_button("ai-token-cancel", "Cancel", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_form(cx))),
                    ),
            )
            .into_any_element()
    }

    /// The box with a new token to copy: never drawn.
    fn render_shown(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let shown = self.shown.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let token = &shown.new.token;
        let title = format!("“{}” for {}", token.name, shown.workspace);
        let copy = |id: &'static str, label: &'static str, what: Copyable, primary: bool| {
            let b = match primary {
                true => primary_button(id, label, true, &t),
                false => secondary_button(id, label, &t),
            };
            b.on_click(cx.listener(move |this, _, _, cx| this.copy(what, cx)))
        };
        Some(
            card(&t)
                .id("ai-token-shown")
                .role(Role::Group)
                .aria_label(SharedString::from(title.clone()))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_color(c.muted).child(format!(
                    "Copy it now: it's shown only once. Anyone who has it can read {} in {} \
                     as you, until {} or until you revoke it.",
                    what_it_reads(token).to_lowercase(),
                    shown.workspace,
                    day(&self.tz, token.expires_at),
                )))
                .child(
                    property_list(&t)
                        .text_size(px(t.size.small))
                        .child(property_row("Address", shown.new.endpoint().to_owned(), &t)),
                )
                .child(helper_text(
                    "For an AI tool that connects over HTTP, copy the HTTP config. For one \
                     that starts its servers on this computer, copy the stdio config: it runs \
                     yapp-cli mcp.",
                    &t,
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(Theme::space(2))
                        .child(copy(
                            "ai-token-copy-http",
                            "Copy HTTP config",
                            Copyable::HttpConfig,
                            true,
                        ))
                        .child(copy(
                            "ai-token-copy-stdio",
                            "Copy stdio config",
                            Copyable::StdioConfig,
                            false,
                        ))
                        .child(copy("ai-token-copy", "Copy token", Copyable::Token, false))
                        .child(
                            ghost_button("ai-token-done", "Done", &t)
                                .on_click(cx.listener(|this, _, _, cx| this.forget_shown(cx))),
                        ),
                ),
        )
    }

    fn render_list(&self, tokens: &[AiTokenDto], cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let body: AnyElement = if tokens.is_empty() {
            div()
                .id("ai-tokens-empty")
                .role(Role::Note)
                .aria_label("No AI tokens")
                .flex()
                .child(empty_state(Icon::Actions, "No AI tokens", None, &t))
                .into_any_element()
        } else {
            div()
                .id("ai-tokens-list")
                .role(Role::List)
                .aria_label("Your tokens")
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .children(
                    tokens
                        .iter()
                        .enumerate()
                        .map(|(ix, token)| self.render_token(ix, token, cx)),
                )
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(section_label("Your tokens", &t))
            .child(body)
            .children((!tokens.is_empty()).then(|| {
                div().flex().child(
                    danger_button("ai-tokens-revoke-all", "Revoke all", &t)
                        .on_click(cx.listener(|this, _, _, cx| this.ask_to_revoke_all(cx))),
                )
            }))
    }

    fn render_token(
        &self,
        ix: usize,
        token: &AiTokenDto,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let workspace = self.workspace_name(token.workspace_id);
        let used = last_used(&self.tz, token);
        let revoke = token.clone();
        card(&t)
            .id(("ai-token", ix))
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!(
                "{}, reads {workspace}, last used {used}",
                token.name
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .text_size(px(t.size.body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(token.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(c.muted)
                            .child(workspace),
                    ),
            )
            .child(
                property_list(&t)
                    .text_size(px(t.size.small))
                    .child(property_row("Reads", what_it_reads(token), &t))
                    .child(property_row("Last used", used, &t))
                    .child(property_row("Made", when(&self.tz, token.created_at), &t))
                    .child(property_row("Ends", day(&self.tz, token.expires_at), &t)),
            )
            .child(
                div().flex().justify_end().child(
                    danger_button(("ai-token-revoke", ix), "Revoke", &t)
                        .aria_label(SharedString::from(format!("Revoke {}", token.name)))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.ask_to_revoke(&revoke, cx)),
                        ),
                ),
            )
    }
}

/// A calm line of explanation, read out as a note.
fn note(id: &'static str, said: &'static str, t: &Theme) -> AnyElement {
    div()
        .id(id)
        .role(Role::Note)
        .aria_label(said)
        .child(helper_text(said, t))
        .into_any_element()
}
