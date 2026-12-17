//! How the Apps page looks: Install, the review of what an app may do, the token to
//! copy, and a card per installed app with its status, scopes, last delivery and
//! actions. Built from the kit (`crate::ui`) in the Workbench look.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_protocol::apps::InstallationDto;

use super::AppsPage;
use super::review::{Review, Target};
use super::status::{State, delivery_line};
use crate::app_scopes::scope_meaning;
use crate::icons::Icon;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::button::{danger_button, ghost_button, primary_button, secondary_button};
use crate::ui::empty_state::empty_state;
use crate::ui::pill;
use crate::ui::property_row::{property_list, property_row};
use crate::ui::section_label::section_label;

impl Render for AppsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let notice = self.notice.clone().map(|n| match n {
            Ok(said) => div().text_color(c.muted).child(said),
            Err(why) => div()
                .text_color(c.danger)
                .font_weight(FontWeight::MEDIUM)
                .child(why),
        });
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(5))
            .text_size(px(t.size.small))
            .child(div().text_color(c.muted).child(format!(
                "Apps add commands, buttons and widgets to {}. Each runs as a bot that may \
                 only do what you approve here.",
                self.workspace_name
            )))
            .child(match &self.review {
                Some(review) => self.render_review(review, cx).into_any_element(),
                None => self.render_install(cx).into_any_element(),
            })
            .children(notice)
            .children(self.render_handover(cx))
            .child(self.render_installed(cx))
    }
}

impl AppsPage {
    fn render_install(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(section_label("Install an app", &t))
            .child(
                div()
                    .flex()
                    .gap(Theme::space(2))
                    .child(
                        secondary_button("apps-choose", "Choose a manifest…", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.pick_manifest(cx))),
                    )
                    .child(
                        secondary_button("apps-paste", "Paste a manifest", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.paste_manifest(cx))),
                    ),
            )
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(t.colors.muted)
                    .child(if self.busy {
                        "Looking it up…"
                    } else {
                        "Its yapp-app.toml, from whoever made it. You'll see what it may do \
                         before anything is installed."
                    }),
            )
    }

    fn render_review(&self, review: &Review, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let title = match review.target {
            Target::Upgrade(_) => format!("Upgrade {} to {}?", review.name, review.version),
            _ => format!("Install {} {}?", review.name, review.version),
        };
        let scopes = review.scopes.iter().map(|scope| {
            let new = review.new_scopes.contains(scope);
            div()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .child(div().text_color(c.muted).child("•"))
                .child(div().child(scope_meaning(scope).to_owned()))
                .when(new, |d| d.child(pill::tag("New", &t)))
        });
        let label = if self.busy {
            "Working…"
        } else {
            review.action()
        };
        card(&t)
            .id("apps-review")
            .role(Role::Group)
            .aria_label(SharedString::from(title.clone()))
            .child(
                div()
                    .text_size(px(t.size.body))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(div().text_color(c.muted).child(match &review.description {
                Some(d) => format!("{} · {d}", review.manifest_id),
                None => review.manifest_id.clone(),
            }))
            .child(section_label("It will be able to", &t))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(1))
                    .when(review.scopes.is_empty(), |d| {
                        d.child(
                            div()
                                .text_color(c.muted)
                                .child("Nothing beyond being a member."),
                        )
                    })
                    .children(scopes),
            )
            .children(
                review
                    .note
                    .clone()
                    .map(|n| div().text_color(c.muted).child(n)),
            )
            .child(
                div()
                    .flex()
                    .gap(Theme::space(2))
                    .child(
                        primary_button("apps-approve", label, !self.busy, &t)
                            .on_click(cx.listener(|this, _, _, cx| this.approve(cx))),
                    )
                    .child(
                        secondary_button("apps-cancel", "Cancel", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_review(cx))),
                    ),
            )
    }

    fn render_handover(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let h = self.handover.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let secret = h.webhook_secret().is_some();
        let token = h.token().is_some();
        let title = match token {
            true => format!("Token for {}", h.bot),
            false => format!("Webhook secret for {}", h.bot),
        };
        Some(
            card(&t)
                .id("apps-handover")
                .role(Role::Group)
                .aria_label(SharedString::from(title.clone()))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_color(c.muted).child(if !token {
                    "Give it to whoever runs the bot, for checking webhooks. It's shown only \
                     now."
                } else if secret {
                    "Give these to whoever runs the bot: the token as YAPP_BOT_TOKEN, and the \
                     webhook secret if it takes events by webhook. They're shown only now."
                } else {
                    "Give it to whoever runs the bot, as YAPP_BOT_TOKEN. It's shown only now; \
                     New token makes another."
                }))
                .child(
                    div()
                        .flex()
                        .gap(Theme::space(2))
                        .when(token, |d| {
                            d.child(
                                primary_button("apps-copy-token", "Copy token", true, &t)
                                    .on_click(cx.listener(|this, _, _, cx| this.copy_token(cx))),
                            )
                        })
                        .when(secret, |d| {
                            d.child(
                                secondary_button("apps-copy-secret", "Copy webhook secret", &t)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.copy_webhook_secret(cx)),
                                    ),
                            )
                        })
                        .child(
                            ghost_button("apps-handover-done", "Done", &t)
                                .on_click(cx.listener(|this, _, _, cx| this.forget_handover(cx))),
                        ),
                ),
        )
    }

    fn render_installed(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let body: AnyElement = match &self.installations {
            Remote::Loading => div()
                .text_color(c.muted)
                .child("Loading…")
                .into_any_element(),
            Remote::Failed(why) => div()
                .text_color(c.danger)
                .child(why.clone())
                .into_any_element(),
            Remote::Loaded(list) if list.is_empty() => empty_state(
                Icon::Apps,
                "No apps yet",
                Some("Install one from its manifest above.".into()),
                &t,
            )
            .into_any_element(),
            Remote::Loaded(list) => div()
                .id("apps-installed")
                .role(Role::List)
                .aria_label("Installed apps")
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .children(
                    list.iter()
                        .enumerate()
                        .map(|(ix, i)| self.render_installation(ix, i, cx)),
                )
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(section_label("Installed", &t))
            .child(body)
            .into_any_element()
    }

    fn render_installation(
        &self,
        ix: usize,
        i: &InstallationDto,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let state = State::of(i);
        let (delivery, failed) = delivery_line(i.last_delivery.as_ref(), |s| self.local_time(s));
        let scopes = if i.scopes.is_empty() {
            "Nothing beyond being a member".to_owned()
        } else {
            i.scopes
                .iter()
                .map(|s| scope_meaning(s))
                .collect::<Vec<_>>()
                .join(" · ")
        };
        let (enable_label, enable) = match i.enabled {
            true => ("Disable", false),
            false => ("Enable", true),
        };
        let id = i.id;
        let (upgrade, token, uninstall) = (i.clone(), i.clone(), i.clone());
        // The app an app card asked about stands out.
        let pointed = self.pointed == Some(i.bot.id);
        card(&t)
            .when(pointed, |d| d.border_color(c.accent_text))
            .id(("apps-installation", ix))
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!(
                "{} (bot), version {}, {}",
                i.bot.display_name,
                i.version,
                state.label()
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
                            .child(i.bot.display_name.clone()),
                    )
                    .child(pill::bot_tag(&t))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(c.muted)
                            .child(format!("@{} · {}", i.bot.username, i.version)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(match state {
                                State::Running => c.success,
                                State::Disabled => c.muted,
                                State::SwitchedOff => c.danger,
                                State::NeedsNewerServer => c.warning,
                            })
                            .child(state.label()),
                    ),
            )
            .children(i.pending_upgrade.as_ref().map(|p| {
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .text_color(c.warning)
                    .child(format!(
                        "Version {} is waiting for your approval.",
                        p.version
                    ))
                    .child(
                        crate::form::link(("apps-upgrade", ix), "Review", c.accent_text, &t)
                            .on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.review_upgrade(&upgrade, cx)
                                }),
                            ),
                    )
            }))
            .child(
                property_list(&t)
                    .text_size(px(t.size.small))
                    .child(property_row("May", scopes, &t))
                    .child(property_row(
                        "Events",
                        div()
                            .when(failed, |d| d.text_color(c.danger))
                            .child(delivery),
                        &t,
                    ))
                    .child(property_row(
                        "Installed",
                        self.local_time(i.installed_at.unix_timestamp()),
                        &t,
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(Theme::space(2))
                    .child(
                        secondary_button(("apps-enable", ix), enable_label, &t).on_click(
                            cx.listener(move |this, _, _, cx| this.set_enabled(id, enable, cx)),
                        ),
                    )
                    .child(
                        secondary_button(("apps-token", ix), "New token", &t).on_click(
                            cx.listener(move |this, _, _, cx| this.ask_for_new_token(&token, cx)),
                        ),
                    )
                    .child(div().flex_1())
                    .child(
                        danger_button(("apps-uninstall", ix), "Uninstall", &t).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.ask_to_uninstall(&uninstall, cx)
                            }),
                        ),
                    ),
            )
    }
}

/// A framed block for one thing: an app, a review, a token.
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
