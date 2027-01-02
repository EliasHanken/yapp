//! Apps' widgets in the channel's Details panel (M3 slice 6): each drawn by us, in our
//! style, from the plain tree its bot set (`app_nodes.rs`, which message cards share).
//! Its buttons send the bot interactions, and show while it answers or that it didn't,
//! as on messages.

use gpui::{
    AnyElement, ClickEvent, Context, FocusHandle, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::cards;
use yapp_client_core::interactions::{InteractionState, InteractionTarget, WidgetButton};
use yapp_domain::ChannelId;
use yapp_protocol::http::UserDto;
use yapp_protocol::interactions::ButtonStyle;
use yapp_protocol::widgets::WidgetDto;

use crate::app_components::{chip, spoken};
use crate::app_nodes::Place;
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::says_disabled;

/// A button in a widget or on a panel, to draw.
pub(crate) struct BotButton<'a> {
    pub id: SharedString,
    /// What a press is on.
    pub at: WidgetButton,
    pub bot: &'a UserDto,
    pub label: &'a str,
    /// The name of the row it's on, for who can't see that: a list may have three "Restart".
    pub row: Option<&'a str>,
    pub style: ButtonStyle,
    /// It's on for you ("I'm in"): drawn as pressed in.
    pub on: bool,
    /// You're offline: it can't be pressed.
    pub off: bool,
    pub reach: Reach,
}

/// A press on a bot's button.
#[derive(Clone)]
pub(crate) struct BotPress {
    pub at: WidgetButton,
    /// The bot's name, and what the button says.
    pub bot: String,
    pub said: String,
}

/// How the keys get to a button.
pub(crate) enum Reach {
    Tab,
    /// From the row it's on, which is a stop itself; through this while they're on that row.
    ByItsRow(Option<FocusHandle>),
}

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

    pub(crate) fn render_bot_button(
        &self,
        button: BotButton<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let BotButton {
            id,
            at,
            bot,
            label,
            row,
            style,
            on,
            off,
            reach,
        } = button;
        let row = row.filter(|row| !label.contains(row));
        let whole = row.map_or_else(|| label.to_owned(), |row| format!("{label}, {row}"));
        let bot = cards::name(bot).to_owned();
        let target = InteractionTarget::WidgetButton(at.clone());
        let state = self.client.interaction(&target).map(|p| p.state);
        let style = if on { ButtonStyle::Secondary } else { style };
        let said = label.to_owned();
        let works = !off && state != Some(InteractionState::Waiting);
        let mark = self.mark_button(&at);
        let chip = chip(id, label, style, state, &bot, &t)
            .aria_label(SharedString::from(spoken(&whole, state, &bot)))
            .when_some(mark, |d, mark| d.relative().child(mark))
            .when(on, |d| {
                d.aria_toggled(true.into())
                    // Its ground lets a shadow through.
                    .shadow_none()
                    .bg(c.accent_pill)
                    .border_color(c.accent)
                    .child(icon(Icon::Check, 12.0, c.accent_text))
            })
            .when(off, |d| {
                says_disabled(d)
                    .aria_label(SharedString::from(format!(
                        "{whole}, not while you're offline"
                    )))
                    .opacity(0.5)
                    .cursor_default()
            })
            .map(|d| match reach {
                Reach::Tab => d,
                Reach::ByItsRow(keys) => match keys {
                    Some(keys) => d.track_focus(&keys.tab_stop(false)),
                    None => d.tab_stop(false),
                },
            })
            .when(works, |d| {
                let pressed = BotPress { at, bot, said };
                let begins = pressed.clone();
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, down: &MouseDownEvent, _, cx| {
                        this.press_begins(&begins, down.position, cx);
                    }),
                )
                .on_click(cx.listener(move |this, click: &ClickEvent, _, cx| {
                    let with_keys = matches!(click, ClickEvent::Keyboard(_));
                    this.press_clicked(&pressed, with_keys, cx);
                }))
            });
        div().flex().child(chip).into_any_element()
    }
}
