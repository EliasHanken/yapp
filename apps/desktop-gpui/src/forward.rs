//! Forward (beta slice 9): More › Forward… on a message opens a list of the channels
//! and conversations you can post in, filtered as you type. Picking one sends a copy
//! there (`ClientHandle::forward`), marked as forwarded; a toast says where it went.

use gpui::{
    App, AppContext as _, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::MessageView;
use yapp_domain::{ChannelId, ChannelMedium, MessageId};

use crate::form;
use crate::icons::icon;
use crate::search::{ChannelEntry, SelectNext, SelectPrev};
use crate::shell::{ModalKind, Shell};
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::note::note;
use crate::ui::row::Row;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::section_label::section_label;

pub(crate) const KEY_CONTEXT: &str = "Forward";

/// The entries among `targets` whose name or place has every word of `query` in it,
/// case ignored, in their order.
pub(crate) fn matching(targets: &[ChannelEntry], query: &str) -> Vec<usize> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    (targets.iter().enumerate())
        .filter(|(_, t)| {
            let haystack = format!("{} {}", t.label, t.context).to_lowercase();
            words.iter().all(|w| haystack.contains(w.as_str()))
        })
        .map(|(i, _)| i)
        .collect()
}

/// What the picker asks its owner to do.
pub(crate) enum ForwardEvent {
    To(ChannelEntry),
    Dismiss,
}

pub(crate) struct ForwardPicker {
    input: gpui::Entity<TextInput>,
    targets: Vec<ChannelEntry>,
    shown: Vec<usize>,
    selected: usize,
    /// The list, which follows the choice.
    scroll: ScrollHandle,
    /// Around all of it: Tab stays inside.
    focus: FocusHandle,
    theme: Theme,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ForwardEvent> for ForwardPicker {}

impl Focusable for ForwardPicker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl ForwardPicker {
    fn new(
        targets: Vec<ChannelEntry>,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(
                "Find a channel or conversation",
                crate::shell::input_colors(&theme),
                cx,
            )
        });
        let subs = vec![
            cx.subscribe_in(&input, window, |this, _, _: &Changed, _, cx| {
                this.update_query(cx)
            }),
            cx.subscribe_in(&input, window, |this, _, _: &Submit, _, cx| {
                this.choose(this.selected, cx)
            }),
            cx.subscribe_in(&input, window, |_, _, _: &Cancel, _, cx| {
                cx.emit(ForwardEvent::Dismiss)
            }),
        ];
        let shown = (0..targets.len()).collect();
        ForwardPicker {
            input,
            targets,
            shown,
            selected: 0,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            theme,
            _subs: subs,
        }
    }

    fn update_query(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).text().to_string();
        self.shown = matching(&self.targets, &query);
        self.select(0, cx);
    }

    /// The choice is row `ix`, in view.
    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = ix;
        self.scroll.scroll_to_item(ix);
        cx.notify();
    }

    fn choose(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(target) = self.shown.get(ix).and_then(|&i| self.targets.get(i)) {
            cx.emit(ForwardEvent::To(target.clone()));
        }
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        if !self.shown.is_empty() {
            self.select((self.selected + 1) % self.shown.len(), cx);
        }
    }

    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        if !self.shown.is_empty() {
            let last = self.shown.len() - 1;
            self.select((self.selected + last) % self.shown.len(), cx);
        }
    }
}

impl Render for ForwardPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let rows = self.shown.iter().enumerate().map(|(ix, &i)| {
            let target = &self.targets[i];
            let aria: SharedString = format!("{}, {}", target.label, target.context).into();
            Row::new(("forward-to", ix), target.label.clone())
                .lead(icon(target.icon(), 16.0, c.muted).flex_none())
                .end(
                    div()
                        .flex_none()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(target.context.clone()),
                )
                .selected(ix == self.selected)
                .build(&t)
                // The field keeps the focus; ↑ and ↓ move the choice.
                .tab_stop(false)
                .role(Role::ListItem)
                .aria_selected(ix == self.selected)
                .aria_label(aria)
                .on_click(cx.listener(move |this, _, _, cx| this.choose(ix, cx)))
        });
        let empty = self.shown.is_empty();
        form::trap_focus(div().id("forward"), &self.focus)
            .key_context(format!("{} {KEY_CONTEXT}", form::KEY_CONTEXT).as_str())
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            .role(Role::Dialog)
            .aria_label("Forward to")
            .w(px(440.0))
            .max_h(px(440.0))
            .flex()
            .flex_col()
            .bg(c.panel)
            .border_1()
            .border_color(c.line)
            .rounded(px(t.radius.md))
            .shadow_lg()
            .overflow_hidden()
            .child(
                div()
                    .px(Theme::space(4))
                    .pt(Theme::space(3))
                    .child(section_label("Forward to", &t)),
            )
            .child(
                div()
                    .px(Theme::space(4))
                    .py(Theme::space(2))
                    .border_b_1()
                    .border_color(c.line)
                    .text_size(px(t.size.body))
                    .child(self.input.clone()),
            )
            .child(
                div()
                    .id("forward-targets")
                    .role(Role::List)
                    .aria_label("Channels and conversations")
                    .flex()
                    .flex_col()
                    .p(Theme::space(2))
                    .children(rows)
                    .when(empty, |d| {
                        d.child(
                            note("No channel or conversation matches", &t)
                                .px(Theme::space(3))
                                .py(Theme::space(2))
                                .text_size(px(t.size.small)),
                        )
                    })
                    .scrolls_with(&self.scroll, &t),
            )
    }
}

impl Shell {
    /// Where a message can be forwarded: every channel with a running chat, and every
    /// conversation. Forums take posts with titles instead, and voice rooms have no chat.
    fn forward_targets(&self) -> Vec<ChannelEntry> {
        let texts: Vec<ChannelId> = (self.workspaces.iter())
            .flat_map(|w| w.channels.iter())
            .filter(|ch| ch.medium == ChannelMedium::Text)
            .map(|ch| ch.id)
            .collect();
        let directs: Vec<ChannelId> = self.directs.iter().map(|d| d.id).collect();
        (self.channel_entries().into_iter())
            .filter(|e| texts.contains(&e.id) || directs.contains(&e.id))
            .collect()
    }

    /// More › Forward… on `row`: pick where it goes.
    pub(crate) fn open_forward(
        &mut self,
        row: &MessageView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A row in the open thread is in the open channel too.
        let (Some(from), Some(message)) = (self.channel, row.id) else {
            return;
        };
        let targets = self.forward_targets();
        let theme = self.theme;
        let picker = cx.new(|cx| ForwardPicker::new(targets, theme, window, cx));
        let sub = cx.subscribe_in(
            &picker,
            window,
            move |this, _, ev: &ForwardEvent, window, cx| {
                this.close_modal(window, cx);
                if let ForwardEvent::To(target) = ev {
                    this.forward(from, message, target.clone(), cx);
                }
            },
        );
        self.open_modal(ModalKind::Forward, picker, sub, window, cx);
    }

    fn forward(
        &mut self,
        from: ChannelId,
        message: MessageId,
        to: ChannelEntry,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.forward(from, message, to.id).await });
        let place = to.label.clone();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let said = match result {
                    Ok(Ok(())) => format!("Forwarded to {place}"),
                    Ok(Err(e)) => {
                        let why = crate::errors::user_message(&e, &this.client.server_address());
                        format!("Not forwarded: {why}")
                    }
                    Err(e) => format!("Not forwarded: {e}"),
                };
                this.show_toast(said, None, cx);
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icons::Icon;
    use crate::search::EntryKind;

    fn entry(label: &str, context: &str) -> ChannelEntry {
        ChannelEntry {
            id: ChannelId::new(),
            label: label.into(),
            context: context.into(),
            kind: EntryKind::Channel(Icon::Channel),
        }
    }

    #[gpui::test]
    fn a_name_nobody_has_is_said_to_match_nothing(cx: &mut gpui::TestAppContext) {
        let targets = vec![entry("# general", "Team")];
        let (picker, cx) = cx.add_window_view(|window, cx| {
            ForwardPicker::new(targets, Theme::load(true), window, cx)
        });
        picker.update(cx, |p, cx| {
            p.input.update(cx, |i, cx| i.set_text("nowhere", cx));
            p.update_query(cx);
        });
        crate::a11y_tree::tree(cx).explains(&["No channel or conversation matches"]);
    }

    #[test]
    fn every_word_typed_narrows_by_name_or_place() {
        let targets = [
            entry("# general", "Team"),
            entry("# design", "Team"),
            entry("# general", "Friends"),
        ];
        assert_eq!(matching(&targets, ""), [0, 1, 2]);
        assert_eq!(matching(&targets, "GEN"), [0, 2]);
        assert_eq!(matching(&targets, "gen friends"), [2]);
        assert!(matching(&targets, "nowhere").is_empty());
    }
}
