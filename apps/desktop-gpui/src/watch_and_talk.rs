//! Watching and talking at once (idea 11). A share (or camera, or terminal) made large keeps the chat
//! beside it, in the place threads and details use, and a strip under it with who's in
//! the call and its buttons. Where the window is too narrow for both, the chat is its
//! last message on one line, which brings the whole chat back: the picture is always the
//! larger. ⇧⌘F (Ctrl+Shift+F) leaves the picture alone in the window, and gives the rest
//! back; what says you're sharing or on camera, and whether your microphone is on, stays
//! all the while.

use gpui::{
    AnyElement, Context, Div, ExternalPaths, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, actions, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::MessageView;
use yapp_domain::ChannelMedium;

use crate::aside::words::within;
use crate::call_controls::BarPlace;
use crate::composer::ComposeTarget;
use crate::icons::{Icon, icon};
use crate::keys;
use crate::replies;
use crate::shell::Shell;
use crate::stage::StageMode;
use crate::theme::Theme;
use crate::thread_panel::PANEL_WIDTH;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::shortcut;

mod your_microphone;

#[cfg(test)]
mod tests;

actions!(yapp_watching, [ToggleOnlyPicture]);

/// The narrowest the chat beside a picture gets.
const CHAT_MIN: f32 = 300.0;
/// How much of the room beside the sidebar the chat takes, between that and a thread's
/// width.
const CHAT_PART: f32 = 0.36;
/// How many times the chat's width the picture has at least.
const PICTURE_OVER_CHAT: f32 = 1.4;

/// How far back the last message someone wrote is looked for.
const LOOKBACK: usize = 20;

/// Where the chat is while something large is watched.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Chat {
    /// Beside the picture, this wide.
    Beside(f32),
    /// Its last message, under the picture.
    LastMessage,
    /// Nowhere: the picture is alone.
    Away,
}

/// Where the chat goes, with `room` points beside the sidebar.
fn chat(room: f32, only_picture: bool) -> Chat {
    if only_picture {
        return Chat::Away;
    }
    let wide = (room * CHAT_PART).clamp(CHAT_MIN, PANEL_WIDTH);
    match room - wide >= wide * PICTURE_OVER_CHAT {
        true => Chat::Beside(wide),
        false => Chat::LastMessage,
    }
}

/// What `message` says, in one line.
fn in_a_line(message: &MessageView) -> String {
    match (&message.poll, &message.forwarded) {
        (Some(_), _) if message.body.trim().is_empty() => "A poll".to_owned(),
        (_, Some(_)) if message.body.trim().is_empty() => "A forwarded message".to_owned(),
        _ => {
            let (files, gif) = (&message.attachments, message.gif.is_some());
            replies::preview(&message.body, files, gif)
        }
    }
}

impl Shell {
    /// Whether a share, a camera or a terminal fills the main area.
    pub(crate) fn watching_large(&self) -> bool {
        !self.page_open()
            && (self.enlarged_share_here().is_some()
                || self.enlarged_camera_here().is_some()
                || self.opened_terminal_here().is_some())
    }

    /// Before drawing: whether the chat is in sight beside something large and has room
    /// beside a thread, and no picture alone once there is none, so the next one opens
    /// with everything around it. While it isn't known who shares, the picture may be back
    /// in a moment, alone again.
    pub(crate) fn settle_watching(&mut self, window: &Window) {
        self.room_for_both = self.thread_beside_the_chat(window).is_some();
        self.only_picture &= self.watching_large() || !self.client.voice_complete();
        self.chat_beside = match self.chat_while_watching(window) {
            Some(Chat::Beside(_)) => self.thread.is_none(),
            Some(Chat::LastMessage | Chat::Away) | None => false,
        };
    }

    /// Whether only what's watched is shown.
    pub(crate) fn picture_alone(&self) -> bool {
        self.only_picture && self.watching_large()
    }

    /// Where the chat is now, if something large is watched.
    pub(crate) fn chat_while_watching(&self, window: &Window) -> Option<Chat> {
        let room = self.room_beside_the_sidebar(window);
        (self.watching_large()).then(|| chat(room, self.only_picture))
    }

    /// How wide the window is without the workspaces and the sidebar.
    pub(crate) fn room_beside_the_sidebar(&self, window: &Window) -> f32 {
        let layout = self.theme.layout;
        f32::from(window.viewport_size().width) - layout.rail_width - layout.sidebar_width
    }

    /// Leave only the picture, or bring the rest back. Does nothing when nothing is large.
    /// The keys go to the app and back again by themselves (`Shell::keep_the_keys`).
    pub(crate) fn toggle_only_picture(&mut self, cx: &mut Context<Self>) {
        self.only_picture = self.watching_large() && !self.only_picture;
        cx.notify();
    }

    /// Escape on something large: first the rest comes back, then the picture shrinks.
    pub(crate) fn close_large(&mut self, cx: &mut Context<Self>) {
        if self.picture_alone() {
            return self.toggle_only_picture(cx);
        }
        self.back_beside_the_others(cx);
    }

    /// What fills the main area goes back to its tile on the stage.
    pub(crate) fn back_beside_the_others(&mut self, cx: &mut Context<Self>) {
        self.enlarged_share = None;
        self.enlarged_camera = None;
        self.terminals.opened = None;
        cx.notify();
    }

    /// The chat beside a large picture: who plays there, the messages and the message box.
    pub(crate) fn render_chat_beside(
        &self,
        width: f32,
        chat: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("chat-beside")
            .role(Role::Region)
            .aria_label("Chat")
            .debug_selector(|| "chat-beside".to_owned())
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_files(ComposeTarget::Channel, paths.paths().iter().cloned(), cx)
            }))
            .flex_none()
            .w(px(width))
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(self.theme.colors.line)
            .children(chat)
            .into_any_element()
    }

    /// The button that does it, beside a large picture's Shrink.
    pub(crate) fn render_only_picture_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let keys = shortcut::label(keys::ONLY_PICTURE.shown());
        let label = format!("Only the picture ({keys})");
        IconButton::new("only-picture", Icon::Enlarge, label)
            .build(&self.theme)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_only_picture(cx)))
    }

    /// What's under a large picture: who's in the call and its buttons, and the last
    /// message where the chat has no room; over a picture alone, the way back and who
    /// talks aside.
    pub(crate) fn render_under_picture(
        &mut self,
        chat: Chat,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        match chat {
            Chat::Away => (self.render_asides_over_picture().into_iter())
                .chain([self.render_way_back(cx)])
                .collect(),
            Chat::Beside(_) => self.render_call_strip(cx).into_iter().collect(),
            Chat::LastMessage => (self.render_call_strip(cx).into_iter())
                .chain(self.render_last_message(cx))
                .collect(),
        }
    }

    fn render_call_strip(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let channel = self.channel?;
        let c = self.theme.colors;
        let voice_room =
            (self.current_channel()).is_some_and(|ch| ch.medium == ChannelMedium::Voice);
        let people = self.client.voice_in(channel);
        let faces = self.render_stage_strip(channel, &people, cx);
        // Folding the call away means nothing here, as in an empty room.
        let buttons =
            self.render_call_controls(StageMode::Live, BarPlace::Beside, voice_room, true, cx);
        Some(
            div()
                .id("call-strip")
                .role(Role::Region)
                .aria_label("The call")
                .debug_selector(|| "call-strip".to_owned())
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(Theme::space(2))
                .px(Theme::space(4))
                .py(Theme::space(2))
                .bg(c.sidebar)
                .border_t_1()
                .border_color(c.line)
                .child(faces)
                .child(buttons)
                .into_any_element(),
        )
    }

    /// The chat as its last message: a press brings the whole of it back.
    fn render_last_message(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let list = self.list.as_mut()?;
        let latest = (0..list.len()).rev().take(LOOKBACK);
        let latest: Vec<MessageView> = latest.filter_map(|i| list.row(i)).collect();
        let last = (latest.into_iter())
            .find(|m| !m.deleted && m.call.is_none() && !self.is_collapsed(m))?;
        let t = self.theme;
        let c = t.colors;
        let who = last.author.display_name.clone();
        let what = in_a_line(&last);
        Some(
            div()
                .id("last-message")
                .role(Role::Button)
                .aria_label(SharedString::from(format!(
                    "Last message, {who}: {what}. Back to the chat"
                )))
                .map(reachable)
                .debug_selector(|| "last-message".to_owned())
                .flex_none()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(Theme::space(4))
                .py(Theme::space(2))
                .bg(c.panel)
                .border_t_1()
                .border_color(c.line)
                .text_size(px(t.size.small))
                .cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .focus_visible(|s| s.bg(c.hover))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_large(cx);
                    this.focus_composer(window, cx);
                }))
                .child(icon(Icon::Message, 14.0, c.muted))
                .child(
                    div()
                        .flex_none()
                        .max_w(px(140.0))
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(who),
                )
                .child(div().min_w_0().truncate().text_color(c.soft).child(what))
                .into_any_element(),
        )
    }

    /// Over a picture alone: a small button in its corner, and what key does the same.
    /// Who in this call talks aside, and to whom: nothing else says so while the picture is
    /// alone.
    fn render_asides_over_picture(&self) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let people = self.client.voice_in(self.channel?);
        let said = people.iter().filter_map(|state| {
            let sign = self.aside_sign("picture", state, 14.0)?;
            let name = self.person_in_call(state.user_id).display_name;
            let said = format!("{name}, {}", within(self.aside_mark(state)?));
            let line = div()
                .id(SharedString::from(format!("picture-{}", state.user_id)))
                .role(Role::Status)
                .aria_label(SharedString::from(said.clone()))
                .flex()
                .items_center()
                .gap(Theme::space(1))
                .child(sign)
                .child(div().min_w_0().truncate().child(said));
            Some(line.into_any_element())
        });
        let said: Vec<AnyElement> = said.collect();
        (!said.is_empty()).then(|| {
            div()
                .absolute()
                .top(Theme::space(3))
                .left(Theme::space(3))
                .max_w(px(320.0))
                .px(Theme::space(2))
                .py(Theme::space(1))
                .rounded(px(t.radius.sm))
                .bg(c.bg.opacity(0.85))
                .text_size(px(t.size.small))
                .children(said)
                .into_any_element()
        })
    }

    fn render_way_back(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let back = IconButton::new("everything-back", Icon::Shrink, "Show everything (Esc)")
            .build(&t)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_only_picture(cx)));
        div()
            .absolute()
            .top(Theme::space(3))
            .right(Theme::space(3))
            .rounded(px(t.radius.sm))
            .bg(c.bg.opacity(0.85))
            .flex()
            .items_center()
            .children(your_microphone::render(&self.client, &t))
            .child(back)
            .into_any_element()
    }
}
