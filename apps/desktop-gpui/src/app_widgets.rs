//! Apps' widgets in the channel's Details panel (M3 slice 6): each drawn by us, in our
//! style, from the plain tree its bot set (headings, text, lists, key–value rows,
//! progress bars, buttons, dividers). Nothing is fetched from the bot and nothing it
//! sends is markup: text is text. Its buttons send the bot interactions, and show while
//! it answers or that it didn't, as on messages.

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px, relative,
};
use yapp_client_core::interactions::{InteractionState, InteractionTarget};
use yapp_domain::ChannelId;
use yapp_protocol::interactions::ButtonStyle;
use yapp_protocol::widgets::{WidgetDto, WidgetNode};

use crate::app_components::chip;
use crate::shell::Shell;
use crate::theme::Theme;

impl Shell {
    /// Fetch what apps' widgets show in `channel`. Kept from the last fetch meanwhile.
    pub(crate) fn load_channel_widgets(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if self.fixture {
            return;
        }
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.widgets(channel).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(widgets)) => {
                    this.channel_widgets.insert(channel, widgets);
                    cx.notify();
                }
                Ok(Err(e)) => log::warn!("loading a channel's widgets: {e}"),
                Err(e) => log::warn!("loading a channel's widgets: {e}"),
            });
        })
        .detach();
    }

    /// A widget in `channel` changed: fetch them again if it's the open one; otherwise
    /// forget them, so opening it fetches them.
    pub(crate) fn widgets_changed(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if self.channel == Some(channel) {
            self.load_channel_widgets(channel, cx);
        } else {
            self.channel_widgets.remove(&channel);
        }
    }

    /// The open channel's widgets, each a section of the Details panel.
    pub(crate) fn render_widgets(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(channel) = self.channel else {
            return Vec::new();
        };
        let Some(widgets) = self.channel_widgets.get(&channel) else {
            return Vec::new();
        };
        widgets
            .iter()
            .filter(|w| !w.content.is_empty())
            .enumerate()
            .map(|(i, w)| self.render_widget(channel, i, w, cx))
            .collect()
    }

    fn render_widget(
        &self,
        channel: ChannelId,
        i: usize,
        widget: &WidgetDto,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let mut keys = 0;
        let nodes = self.render_nodes(channel, (i, &mut keys), widget, &widget.content, cx);
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.ink_muted)
                            .child(widget.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.ink_muted)
                            .child(format!("from {}", widget.bot.display_name)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .p(Theme::space(3))
                    .rounded(px(t.radius.md))
                    .border_1()
                    .border_color(c.line)
                    .bg(c.surface_base)
                    .children(nodes),
            )
            .into_any_element()
    }

    /// `nodes` of `widget`; `keys` numbers its buttons for their element ids.
    fn render_nodes(
        &self,
        channel: ChannelId,
        keys: (usize, &mut usize),
        widget: &WidgetDto,
        nodes: &[WidgetNode],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (i, count) = keys;
        let t = self.theme;
        let c = t.colors;
        let mut out = Vec::with_capacity(nodes.len());
        for node in nodes {
            let element = match node {
                WidgetNode::Heading { text } => div()
                    .text_size(px(t.size.body))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(text.clone())
                    .into_any_element(),
                WidgetNode::Text { text } => div()
                    .flex()
                    .flex_col()
                    .children(text.split('\n').map(|line| div().child(line.to_owned())))
                    .into_any_element(),
                WidgetNode::List { items } => {
                    let items = self.render_nodes(channel, (i, &mut *count), widget, items, cx);
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .children(items.into_iter().map(|item| {
                            div()
                                .flex()
                                .gap(Theme::space(1))
                                .child(div().text_color(c.ink_muted).child("•"))
                                .child(div().flex_1().min_w_0().child(item))
                        }))
                        .into_any_element()
                }
                WidgetNode::KeyValue { rows } => div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(rows.iter().map(|row| {
                        div()
                            .flex()
                            .justify_between()
                            .gap(Theme::space(2))
                            .child(div().text_color(c.ink_muted).child(row.key.clone()))
                            .child(div().min_w_0().child(row.value.clone()))
                    }))
                    .into_any_element(),
                WidgetNode::Progress { label, value, max } => {
                    let share = if *max == 0 {
                        0.0
                    } else {
                        (*value as f32 / *max as f32).clamp(0.0, 1.0)
                    };
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .text_color(c.ink_muted)
                                .child(label.clone().unwrap_or_default())
                                .child(format!("{value} / {max}")),
                        )
                        .child(
                            div()
                                .h(px(6.0))
                                .w_full()
                                .rounded(px(3.0))
                                .bg(c.surface_hover)
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(share))
                                        .rounded(px(3.0))
                                        .bg(c.accent),
                                ),
                        )
                        .into_any_element()
                }
                WidgetNode::Button {
                    custom_id,
                    label,
                    style,
                } => {
                    *count += 1;
                    let id = SharedString::from(format!("widget-{i}-button-{count}"));
                    self.render_widget_button(channel, id, widget, custom_id, label, *style, cx)
                }
                WidgetNode::Divider => div().h(px(1.0)).w_full().bg(c.line).into_any_element(),
                // Kinds this build doesn't know: left out.
                WidgetNode::Unknown => continue,
            };
            out.push(element);
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn render_widget_button(
        &self,
        channel: ChannelId,
        id: SharedString,
        widget: &WidgetDto,
        custom_id: &str,
        label: &str,
        style: ButtonStyle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let target = InteractionTarget::WidgetButton {
            channel,
            installation: widget.installation_id,
            widget: widget.widget_id.clone(),
            custom_id: custom_id.to_owned(),
        };
        let state = self.client.interaction(&target).map(|p| p.state);
        let tone = match style {
            ButtonStyle::Primary => c.accent,
            ButtonStyle::Danger => c.danger,
            ButtonStyle::Secondary | ButtonStyle::Unknown => c.ink,
        };
        let (pressed, custom_id) = (widget.clone(), custom_id.to_owned());
        div()
            .flex()
            .child(
                chip(id, label, tone, state, &widget.bot.display_name, &t).when(
                    state != Some(InteractionState::Waiting),
                    |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            let client = this.client.clone();
                            let (widget, custom_id) = (pressed.clone(), custom_id.clone());
                            let job = this.rt.spawn(async move {
                                client.press_widget(channel, &widget, &custom_id).await
                            });
                            this.sent_to_app(job, cx);
                        }))
                    },
                ),
            )
            .into_any_element()
    }
}
