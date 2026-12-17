//! The "Edit channel" dialog: a workspace channel's name and its topic (one line under
//! the name, '' for none), changed by its owners and admins. Everyone in the channel
//! sees the change live.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, ChannelName};

use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::icon_button;

/// The longest topic, in characters (the server's limit).
pub const MAX_TOPIC_CHARS: usize = 250;

/// Under the topic: how much room is left, once it gets short, or why it's too long.
pub fn topic_hint(text: &str) -> Option<(String, bool)> {
    let used = text.trim().chars().count();
    match MAX_TOPIC_CHARS.checked_sub(used) {
        None => Some((
            format!("{} characters too long", used - MAX_TOPIC_CHARS),
            true,
        )),
        Some(left) if left <= 40 => Some((format!("{left} characters left"), false)),
        Some(_) => None,
    }
}

/// What saving does with the name field: nothing if it comes out as the `current`
/// name, a rename to the name as it will be saved, or why it can't.
pub fn name_change(text: &str, current: &str) -> Result<Option<String>, String> {
    let name = ChannelName::parse(text).map_err(|e| errors::sentence(&e.to_string()))?;
    Ok((name.as_str() != current).then(|| name.as_str().to_owned()))
}

/// The channel being edited.
pub struct ChannelTarget {
    pub channel: ChannelId,
    pub name: String,
    pub topic: String,
    /// Start in the topic field (opened from the topic) rather than the name.
    pub focus_topic: bool,
}

pub enum ChannelEditorEvent {
    Dismiss,
    Saved,
}

pub struct ChannelEditor {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    channel: ChannelId,
    current_name: String,
    current_topic: String,
    name: Entity<TextInput>,
    topic: Entity<TextInput>,
    error: Option<String>,
    busy: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

impl EventEmitter<ChannelEditorEvent> for ChannelEditor {}

impl ChannelEditor {
    pub fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        target: ChannelTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ChannelTarget {
            channel,
            name: current_name,
            topic: current_topic,
            focus_topic,
        } = target;
        let colors = input_colors(&theme);
        let name =
            cx.new(|cx| TextInput::new("channel-name", colors, cx).with_text(current_name.clone()));
        let topic = cx.new(|cx| {
            TextInput::new("What this channel is for", colors, cx).with_text(current_topic.clone())
        });
        let mut subs = Vec::new();
        for input in [&name, &topic] {
            subs.push(
                cx.subscribe_in(input, window, |this, _, _: &Submit, window, cx| {
                    this.submit(window, cx)
                }),
            );
            subs.push(cx.subscribe(input, |_, _, _: &Cancel, cx| {
                cx.emit(ChannelEditorEvent::Dismiss)
            }));
            subs.push(cx.subscribe(input, |this, _, _: &Changed, cx| {
                this.error = None;
                cx.notify();
            }));
        }
        let first = if focus_topic { &topic } else { &name };
        window.focus(&first.focus_handle(cx), cx);
        ChannelEditor {
            theme,
            rt,
            client,
            channel,
            current_name,
            current_topic,
            name,
            topic,
            error: None,
            busy: false,
            focus: cx.focus_handle(),
            _subs: subs,
            _task: None,
        }
    }

    /// The new topic, if it changed.
    fn topic_change(&self, cx: &App) -> Option<String> {
        let topic = self.topic.read(cx).text().trim();
        (topic != self.current_topic).then(|| topic.to_owned())
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let rename = match name_change(self.name.read(cx).text(), &self.current_name) {
            Ok(rename) => rename,
            Err(why) => {
                self.error = Some(why);
                return cx.notify();
            }
        };
        let topic = self.topic_change(cx);
        if rename.is_none() && topic.is_none() {
            return cx.emit(ChannelEditorEvent::Dismiss);
        }
        let (client, channel) = (self.client.clone(), self.channel);
        let job = self.rt.spawn(async move {
            if let Some(name) = rename {
                client.rename_channel(channel, &name).await?;
            }
            if let Some(topic) = topic {
                client.set_topic(channel, &topic).await?;
            }
            Ok::<_, yapp_client_core::ClientError>(())
        });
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
                    Ok(()) => cx.emit(ChannelEditorEvent::Saved),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Focusable for ChannelEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl Render for ChannelEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let title: SharedString = format!("Edit #{}", self.current_name).into();
        let name_problem = name_change(self.name.read(cx).text(), &self.current_name).err();
        let hint = topic_hint(self.topic.read(cx).text());
        let too_long = hint.as_ref().is_some_and(|(_, over)| *over);
        let button: SharedString = if self.busy { "Saving…" } else { "Save" }.into();
        let can_save = !self.busy && !too_long && name_problem.is_none();
        form::trap_focus(div().id("channel-editor"), &self.focus)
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
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(form::dialog_header(
                title,
                Some("Everyone in the channel sees the change.".into()),
                icon_button("channel-editor-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ChannelEditorEvent::Dismiss))),
                &t,
            ))
            .child(form::field("Name", &self.name, &t, window, cx))
            .when_some(name_problem, |d, why| {
                d.child(div().text_color(c.danger).child(why))
            })
            .child(form::field("Topic", &self.topic, &t, window, cx))
            .when_some(hint, |d, (text, over)| {
                d.child(
                    div()
                        .text_color(if over { c.danger } else { c.muted })
                        .child(text),
                )
            })
            .when_some(self.error.clone(), |d, e| {
                d.child(
                    div()
                        .id("channel-editor-error")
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
                        button::secondary_button("channel-editor-cancel", "Cancel", &t).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(ChannelEditorEvent::Dismiss)),
                        ),
                    )
                    .child(
                        button::primary_button("channel-editor-save", button, can_save, &t)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::form::testing::{distinct, offline_client, tab_stops};

    #[gpui::test]
    fn tab_walks_both_fields_and_the_buttons_and_wraps_inside_the_dialog(cx: &mut TestAppContext) {
        cx.update(|cx| {
            form::bind_keys(cx);
            crate::text_input::bind_keys(cx);
        });
        let (rt, client, _dir) = offline_client();
        let target = ChannelTarget {
            channel: ChannelId::new(),
            name: "general".into(),
            topic: String::new(),
            focus_topic: false,
        };
        let handle = rt.handle().clone();
        let (view, cx) = cx.add_window_view(|window, cx| {
            ChannelEditor::new(handle, client, Theme::load(true), target, window, cx)
        });
        cx.run_until_parked();
        let (dialog, name, topic) = view.read_with(cx, |d, cx| {
            (
                d.focus.clone(),
                d.name.focus_handle(cx),
                d.topic.focus_handle(cx),
            )
        });
        // Topic, Cancel, Save, Close, then the name again.
        let stops = tab_stops(cx, &dialog, 5);
        assert_eq!(stops[0], topic, "Tab goes from the name to the topic");
        assert_eq!(stops[4], name, "and wraps back to the name");
        assert_eq!(distinct(&stops), 5);
    }

    #[test]
    fn the_topic_hint_shows_once_room_is_short_and_counts_characters() {
        assert_eq!(topic_hint("short"), None);
        assert_eq!(
            topic_hint(&"é".repeat(220)),
            Some(("30 characters left".into(), false))
        );
        assert_eq!(
            topic_hint(&"x".repeat(252)),
            Some(("2 characters too long".into(), true))
        );
        assert_eq!(
            topic_hint(&format!("  {}  ", "x".repeat(250))),
            Some(("0 characters left".into(), false)),
            "trimmed"
        );
    }

    #[test]
    fn a_rename_only_when_the_saved_name_differs() {
        assert_eq!(name_change("general", "general"), Ok(None));
        assert_eq!(
            name_change(" #General ", "general"),
            Ok(None),
            "same once saved"
        );
        assert_eq!(
            name_change("Town Square", "general"),
            Ok(Some("town-square".into()))
        );
        assert!(name_change("", "general").is_err());
        assert!(name_change("no!", "general").is_err());
    }
}
