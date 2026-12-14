//! The "Channel topic" dialog: one line under a channel's name, set by its owners and
//! admins ('' clears it). Everyone in the channel sees the change live.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::ChannelId;

use crate::errors;
use crate::form;
use crate::icons::{Icon, icon_button};
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;

/// The longest topic, in characters (the server's limit).
pub const MAX_CHARS: usize = 250;

/// Under the field: how much room is left, once it gets short, or why it's too long.
pub fn length_hint(text: &str) -> Option<(String, bool)> {
    let used = text.trim().chars().count();
    match MAX_CHARS.checked_sub(used) {
        None => Some((format!("{} characters too long", used - MAX_CHARS), true)),
        Some(left) if left <= 40 => Some((format!("{left} characters left"), false)),
        Some(_) => None,
    }
}

/// The channel whose topic is edited.
pub struct TopicTarget {
    pub channel: ChannelId,
    /// "#general", for the title.
    pub label: String,
    pub current: String,
}

pub enum TopicEvent {
    Dismiss,
    Saved,
}

pub struct TopicEditor {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    channel: ChannelId,
    /// "#general", for the title.
    label: String,
    topic: Entity<TextInput>,
    error: Option<String>,
    busy: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

impl EventEmitter<TopicEvent> for TopicEditor {}

impl TopicEditor {
    pub fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        target: TopicTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = input_colors(&theme);
        let TopicTarget {
            channel,
            label,
            current,
        } = target;
        let topic =
            cx.new(|cx| TextInput::new("What this channel is for", colors, cx).with_text(current));
        let subs = vec![
            cx.subscribe_in(&topic, window, |this, _, _: &Submit, window, cx| {
                this.submit(window, cx)
            }),
            cx.subscribe(&topic, |_, _, _: &Cancel, cx| cx.emit(TopicEvent::Dismiss)),
            cx.subscribe(&topic, |this, _, _: &Changed, cx| {
                this.error = None;
                cx.notify();
            }),
        ];
        window.focus(&topic.focus_handle(cx), cx);
        TopicEditor {
            theme,
            rt,
            client,
            channel,
            label,
            topic,
            error: None,
            busy: false,
            focus: cx.focus_handle(),
            _subs: subs,
            _task: None,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let text = self.topic.read(cx).text().to_owned();
        let (client, channel) = (self.client.clone(), self.channel);
        let job = self
            .rt
            .spawn(async move { client.set_topic(channel, &text).await });
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match job.await {
                Ok(r) => r.map_err(|e| errors::user_message(&e, "the server")),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => cx.emit(TopicEvent::Saved),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Focusable for TopicEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.topic.focus_handle(cx)
    }
}

impl Render for TopicEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let title: SharedString = format!("Topic of {}", self.label).into();
        let hint = length_hint(self.topic.read(cx).text());
        let too_long = hint.as_ref().is_some_and(|(_, over)| *over);
        let button: SharedString = if self.busy { "Saving…" } else { "Save" }.into();
        div()
            .id("topic-editor")
            .track_focus(&self.focus)
            .role(Role::Dialog)
            .aria_label(title.clone())
            .w(px(440.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.surface_base)
            .text_color(c.ink)
            .text_size(px(t.size.small))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(t.size.title))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_color(c.ink_muted)
                                    .child("One line everyone in the channel sees under its name."),
                            ),
                    )
                    .child(
                        icon_button("topic-close", Icon::Close, "Close (Esc)", &t)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(TopicEvent::Dismiss))),
                    ),
            )
            .child(form::field("Topic", &self.topic, &t, window, cx))
            .when_some(hint, |d, (text, over)| {
                d.child(
                    div()
                        .text_color(if over { c.danger } else { c.ink_muted })
                        .child(text),
                )
            })
            .when_some(self.error.clone(), |d, e| {
                d.child(
                    div()
                        .id("topic-error")
                        .role(Role::Alert)
                        .text_color(c.danger)
                        .font_weight(FontWeight::MEDIUM)
                        .child(e),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        form::secondary_button("topic-cancel", "Cancel", &t)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(TopicEvent::Dismiss))),
                    )
                    .child(
                        form::primary_button("topic-save", button, !self.busy && !too_long, &t)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hint_shows_once_room_is_short_and_counts_characters() {
        assert_eq!(length_hint("short"), None);
        assert_eq!(
            length_hint(&"é".repeat(220)),
            Some(("30 characters left".into(), false))
        );
        assert_eq!(
            length_hint(&"x".repeat(252)),
            Some(("2 characters too long".into(), true))
        );
        assert_eq!(
            length_hint(&format!("  {}  ", "x".repeat(250))),
            Some(("0 characters left".into(), false)),
            "trimmed"
        );
    }
}
