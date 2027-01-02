//! How the Webhooks page looks: New webhook (a name and a channel), the box with its
//! URL and secret to copy, and a card per webhook with where it posts, who made it,
//! when it was last used, New URL and Delete. Built from the kit (`crate::ui`).
//!
//! The URL and secret are never drawn: they hold the webhook's token, so the page only
//! offers to copy them.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use yapp_protocol::webhooks::WebhookDto;

use super::{Copyable, WebhooksPage, outlived};
use crate::form;
use crate::icons::Icon;
use crate::remote::Remote;
use crate::settings::helper_text;
use crate::theme::Theme;
use crate::ui::button::{
    answering_button, danger_button, ghost_button, primary_button, secondary_button,
};
use crate::ui::empty_state::empty_state;
use crate::ui::note::note;
use crate::ui::pill;
use crate::ui::problem::{outcome, problem};
use crate::ui::property_row::{property_list, property_row};
use crate::ui::section_label::section_label;

impl Render for WebhooksPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        // Said aloud as it changes: a confirmation as a status, a failure as an alert.
        let notice = self.notice.clone().map(|n| outcome(n, &t));
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(5))
            .text_size(px(t.size.small))
            .child(note(
                format!(
                    "A webhook is a secret URL that GitHub, CI or a script posts to. Its messages \
                     appear in a channel of {} from its own bot.",
                    self.workspace_name
                ),
                &t,
            ))
            .child(self.render_new(window, cx))
            .children(notice)
            .children(self.render_shown(cx))
            .child(self.render_list(cx))
    }
}

impl WebhooksPage {
    fn render_new(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let ready = !self.channels.is_empty();
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(section_label("New webhook", &t))
            .child(form::field("Name", &self.name, &t, window, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(1))
                    .child(div().font_weight(FontWeight::MEDIUM).child("Posts in"))
                    .child(self.channel_picker.clone()),
            )
            .children(
                self.channels
                    .is_empty()
                    .then(|| note("There's no text channel here for it to post in yet.", &t)),
            )
            .child(
                div().flex().child(
                    answering_button(
                        "webhook-create",
                        if self.busy {
                            "Working…"
                        } else {
                            "Make webhook"
                        },
                        ready,
                        self.busy,
                        &t,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                ),
            )
    }

    fn render_shown(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let shown = &self.shown.as_ref()?.new;
        let t = self.theme;
        let title = format!("URL for {}", shown.webhook.name);
        let copy = |id: &'static str, label: &'static str, what: Copyable, primary: bool| {
            let b = match primary {
                true => primary_button(id, label, true, &t),
                false => secondary_button(id, label, &t),
            };
            b.on_click(cx.listener(move |this, _, _, cx| this.copy(what, cx)))
        };
        Some(
            card(&t)
                .id("webhook-shown")
                .role(Role::Group)
                .aria_label(SharedString::from(title.clone()))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(
                    div().flex().child(
                        note(
                            format!(
                                "Copy it now: it's shown only once, and anyone who has it can \
                                 post in {}. A script posts JSON like {{\"text\": \"Deployed\"}} \
                                 to the URL. For GitHub, use the GitHub URL as the Payload URL, \
                                 application/json, and the secret as the Secret.",
                                self.channel_name(shown.webhook.channel_id)
                            ),
                            &t,
                        )
                        .flex_1()
                        .min_w_0(),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(Theme::space(2))
                        .child(copy("webhook-copy-url", "Copy URL", Copyable::Url, true))
                        .child(copy(
                            "webhook-copy-github-url",
                            "Copy GitHub URL",
                            Copyable::GithubUrl,
                            false,
                        ))
                        .child(copy(
                            "webhook-copy-secret",
                            "Copy GitHub secret",
                            Copyable::GithubSecret,
                            false,
                        ))
                        .child(
                            ghost_button("webhook-shown-done", "Done", &t)
                                .on_click(cx.listener(|this, _, _, cx| this.forget_shown(cx))),
                        ),
                ),
        )
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let body: AnyElement = match &self.webhooks {
            Remote::Loading => div()
                .text_color(c.muted)
                .child("Loading…")
                .into_any_element(),
            Remote::Failed(why) => problem(why.clone(), &t).into_any_element(),
            Remote::Loaded(list) if list.is_empty() => empty_state(
                Icon::Link,
                "No webhooks yet",
                Some("Make one above for GitHub, CI or a script.".into()),
                &t,
            )
            .id("webhooks-empty")
            .role(Role::Status)
            .aria_label("No webhooks yet")
            .into_any_element(),
            Remote::Loaded(list) => div()
                .id("webhooks-list")
                .role(Role::List)
                .aria_label("Webhooks")
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .children(
                    list.iter()
                        .enumerate()
                        .map(|(ix, w)| self.render_webhook(ix, w, cx)),
                )
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(section_label("Webhooks", &t))
            .child(body)
            .into_any_element()
    }

    fn render_webhook(
        &self,
        ix: usize,
        w: &WebhookDto,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let channel = self.channel_name(w.channel_id);
        let last_used = match w.last_used_at {
            Some(at) => self.local_time(at.unix_timestamp()),
            None => "Never".to_owned(),
        };
        let made = match &w.created_by {
            Some(by) => format!(
                "{} by {}",
                self.local_time(w.created_at.unix_timestamp()),
                by.display_name
            ),
            None => self.local_time(w.created_at.unix_timestamp()),
        };
        let outlived = match (&w.created_by, &self.makers) {
            (Some(by), Some(makers)) => outlived(by.id, makers),
            _ => None,
        };
        let (renew, delete) = (w.clone(), w.clone());
        card(&t)
            .id(("webhook", ix))
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!(
                "{} (bot), posts in {channel}, last used {last_used}{}",
                w.name,
                if w.needs_address {
                    ", needs a new URL"
                } else {
                    ""
                }
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .debug_selector(|| "webhook-name".to_owned())
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.size.body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(w.name.clone()),
                    )
                    .child(pill::bot_tag(false, &t).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(c.muted)
                            .child(format!("@{}", w.bot.username)),
                    ),
            )
            .children(w.needs_address.then(|| {
                div()
                    .text_color(c.warning)
                    .child("Needs a new URL: nothing can post to it until it has one.")
            }))
            .child(
                property_list(&t)
                    .text_size(px(t.size.small))
                    .child(property_row("Posts in", channel, &t))
                    .child(property_row("Last used", last_used, &t))
                    .child(property_row("Made", made, &t)),
            )
            .children(outlived.map(|why| helper_text(why, &t)))
            .child(
                div()
                    .flex()
                    .gap(Theme::space(2))
                    .child(
                        secondary_button(("webhook-renew", ix), "New URL", &t)
                            .aria_label(SharedString::from(format!("New URL for {}", w.name)))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.ask_for_new_url(&renew, cx)),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        danger_button(("webhook-delete", ix), "Delete", &t)
                            .aria_label(SharedString::from(format!("Delete {}", w.name)))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.ask_to_delete(&delete, cx)),
                            ),
                    ),
            )
    }
}

/// A framed block for one thing: a webhook, or its URL to copy.
fn card(t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(Theme::space(3))
        .p(Theme::space(3))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(t.colors.line)
}
