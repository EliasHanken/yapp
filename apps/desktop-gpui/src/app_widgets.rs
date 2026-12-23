//! Apps' widgets in the channel's Details panel (M3 slice 6): each drawn by us, in our
//! style, from the plain tree its bot set (`app_nodes.rs`, which message cards share).
//! Its buttons send the bot interactions, and show while it answers or that it didn't,
//! as on messages.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::interactions::{InteractionState, InteractionTarget};
use yapp_domain::ChannelId;
use yapp_protocol::interactions::ButtonStyle;
use yapp_protocol::widgets::WidgetDto;

use crate::app_components::chip;
use crate::app_nodes::Place;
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
    pub(crate) fn render_widgets(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(channel) = self.channel else {
            return Vec::new();
        };
        let Some(widgets) = self.channel_widgets.get(&channel).cloned() else {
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
        &mut self,
        channel: ChannelId,
        n: usize,
        widget: &WidgetDto,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let place = Place::Widget { n, widget };
        let nodes = self.render_nodes(channel, place, &mut 0, &widget.content, cx);
        let said = self.node_reader(channel).spoken(&widget.content);
        div()
            .id(SharedString::from(place.key()))
            .role(Role::Group)
            .aria_label(SharedString::from(format!(
                "{} from {}: {said}",
                widget.title, widget.bot.display_name
            )))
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
                            .text_color(c.muted)
                            .child(widget.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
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
                    .bg(c.bg)
                    .children(nodes),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_widget_button(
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
        let target = InteractionTarget::WidgetButton {
            channel,
            installation: widget.installation_id,
            widget: widget.widget_id.clone(),
            custom_id: custom_id.to_owned(),
        };
        let state = self.client.interaction(&target).map(|p| p.state);
        let (pressed, custom_id, said) = (widget.clone(), custom_id.to_owned(), label.to_owned());
        div()
            .flex()
            .child(
                chip(id, label, style, state, &widget.bot.display_name, &t).when(
                    state != Some(InteractionState::Waiting),
                    |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            let client = this.client.clone();
                            let (widget, custom_id, said) =
                                (pressed.clone(), custom_id.clone(), said.clone());
                            let job = this.rt.spawn(async move {
                                client
                                    .press_widget(channel, &widget, &custom_id, &said)
                                    .await
                            });
                            this.sent_to_app(job, cx);
                        }))
                    },
                ),
            )
            .into_any_element()
    }
}
