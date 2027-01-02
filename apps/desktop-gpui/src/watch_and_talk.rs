//! Watching and talking at once (idea 11). A share (or camera, or terminal) made large keeps
//! the others in a strip along it (`stage/large.rs`) and the chat beside it, in the place
//! threads and details use, or where you want it (`chat_place.rs`). Where the window is too
//! narrow for that, the chat is its last message on one line, which brings the whole chat
//! back: the picture is always the larger. ⇧⌘F (Ctrl+Shift+F) leaves the picture alone in
//! the window, and gives the rest back; what says you're sharing or on camera, and whether
//! your microphone is on, stays all the while (`over_picture.rs`).

use gpui::{
    AnyElement, Context, Div, ExternalPaths, FontWeight, InteractiveElement as _, IntoElement,
    MouseDownEvent, ParentElement as _, Pixels, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, actions, canvas, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::MessageView;
use yapp_domain::ChannelMedium;

use crate::aside::words::within;
use crate::call_controls::BarPlace;
use crate::composer::ComposeTarget;
use crate::icons::{Icon, icon};
use crate::replies;
use crate::sections::Part;
use crate::shell::Shell;
use crate::sidebar::Sits;
use crate::stage::stage_mode;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::sheet;

pub(crate) mod chat_place;
pub(crate) mod over_picture;
mod your_microphone;

pub(crate) use chat_place::Chat;

#[cfg(test)]
pub(crate) mod tests;

actions!(yapp_watching, [ToggleOnlyPicture]);

/// How far back the last message someone wrote is looked for.
const LOOKBACK: usize = 20;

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

/// The presses on what's large, to tell a double-click on it from one that began on its
/// tile: the first of that made it large.
#[derive(Debug, Default)]
pub(crate) struct Presses {
    once: bool,
}

impl Presses {
    /// It was pressed for the `count`th time in a row; whether that's a double-click on it.
    fn twice(&mut self, count: usize) -> bool {
        let before = std::mem::replace(&mut self.once, count == 1);
        count == 2 && before
    }
}

impl Shell {
    /// A press on what's large, a picture or a terminal: a double-click goes back, as Escape
    /// does.
    pub(crate) fn large_pressed(
        &mut self,
        press: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Closer to a share, a press takes hold of it: two quick ones don't send you back.
        if self.closer.take_hold(press.position) {
            self.large_press = Default::default();
            return cx.notify();
        }
        self.large_pressed_in_a_row(press.click_count, cx);
    }

    pub(crate) fn large_pressed_in_a_row(&mut self, count: usize, cx: &mut Context<Self>) {
        if self.large_press.twice(count) {
            self.close_large(cx);
        }
    }

    /// `bars`, what is said at the top of the main area, and where they end: nothing that
    /// floats may lie on them ([`Self::floats_from`]).
    pub(crate) fn render_bars(&self, bars: Vec<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let end = self.bars_end.clone();
        let this = cx.entity().downgrade();
        div()
            .relative()
            .flex_none()
            .flex()
            .flex_col()
            .children(bars)
            .child(
                canvas(
                    move |bounds, window, cx| {
                        if end.replace(bounds.bottom()) == bounds.bottom() {
                            return;
                        }
                        // Afterwards: it is being drawn now.
                        window.defer(cx, move |_, cx| {
                            let _ = this.update(cx, |_, cx| cx.notify());
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }

    /// `floating` near the top of the window, `usual`ly this far down: as much lower as the
    /// bars push down what is there, so that Stop sharing is never under it, nor the channel's
    /// header, nor the way back from a picture alone. In a window too low for that it stays in
    /// sight, at the bottom.
    pub(crate) fn floats_under_bars(&self, usual: f32, floating: impl IntoElement) -> Div {
        let above = div().h(px(usual) + self.bars_end.get());
        div()
            .absolute()
            .top_0()
            .bottom(Theme::space(2))
            .flex()
            .flex_col()
            .child(above.min_h_0())
            .child(div().flex_none().child(floating))
    }

    /// `large`, what fills the main area, with `over` lying on it and on nothing else.
    pub(crate) fn render_picture_alone(
        &self,
        large: AnyElement,
        over: Vec<AnyElement>,
    ) -> AnyElement {
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(large)
            .children(over)
            .into_any_element()
    }

    /// Whether a share, a camera, a terminal or a game fills the main area.
    pub(crate) fn watching_large(&self) -> bool {
        !self.page_open()
            && (self.enlarged_share_here().is_some()
                || self.enlarged_camera_here().is_some()
                || self.opened_terminal_here().is_some()
                || self.large_game_here().is_some())
    }

    /// Before drawing: how big the window is, and no picture alone once there is none, so the
    /// next one opens with everything around it. While it isn't known who shares, the picture
    /// may be back in a moment, alone again. A thread that's in sight again is read, whatever
    /// was over it, and ⇧⌘J's list goes with the message box it's over.
    pub(crate) fn settle_watching(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.window_is = window.viewport_size().map(f32::from);
        self.settle_closer(cx);
        self.only_picture &= self.watching_large() || !self.client.voice_complete();
        let seen = self.thread_in_sight();
        let was_seen = std::mem::replace(&mut self.thread_was_seen, seen);
        if seen && !was_seen {
            self.read_thread_if_watching(cx);
        }
        self.settle_actions();
    }

    /// Whether only what's watched is shown.
    pub(crate) fn picture_alone(&self) -> bool {
        // An error in the window's place has the line that says you share over it.
        self.only_picture && self.watching_large() && self.load_error.is_none()
    }

    /// How wide the open channel is with all that's beside it: the page, or what For you
    /// leaves of it. As of the last draw.
    pub(crate) fn room_of_the_channel(&self) -> f32 {
        let page = self.room_of_the_page();
        self.beside_for_you(page).unwrap_or(page)
    }

    /// How wide the page is: the window without the workspaces, and without the sidebar where
    /// that has a place of its own. As of the last draw.
    pub(crate) fn room_of_the_page(&self) -> f32 {
        let layout = self.theme.layout;
        let sidebar = match self.sidebar_is() {
            Sits::Beside => layout.sidebar_width,
            Sits::Away | Sits::Over => 0.0,
        };
        self.window_is.width - layout.rail_width - sidebar - sheet::AROUND
    }

    /// Leave only the picture, or bring the rest back. Does nothing when nothing is large.
    /// The keys go to the app and back again by themselves (`Shell::keep_the_keys`).
    pub(crate) fn toggle_only_picture(&mut self, cx: &mut Context<Self>) {
        self.only_picture = self.watching_large() && !self.only_picture;
        self.large_press = Default::default();
        match self.only_picture {
            true => self.bring_bar(cx),
            false => self.mark_seen_if_watching(cx),
        }
        cx.notify();
    }

    /// The rest is there again too, for something in it.
    pub(crate) fn end_picture_alone(&mut self) {
        self.only_picture = false;
        self.large_press = Default::default();
    }

    /// Escape on something large: first the rest comes back, then the picture shrinks.
    pub(crate) fn close_large(&mut self, cx: &mut Context<Self>) {
        if self.picture_alone() {
            return self.toggle_only_picture(cx);
        }
        self.back_beside_the_others(cx);
    }

    /// What fills the main area goes back to its tile on the stage. A game, which can be large
    /// where there's no call, is put away.
    pub(crate) fn back_beside_the_others(&mut self, cx: &mut Context<Self>) {
        match self.large_game_here() {
            Some(_) => self.put_game_away(cx),
            None => self.none_large_in_the_call(),
        }
        cx.notify();
    }

    /// Nothing that is shared in your call is large: one thing fills the main area at a time.
    pub(crate) fn none_large_in_the_call(&mut self) {
        self.enlarged_share = None;
        self.enlarged_camera = None;
        self.terminals.opened = None;
    }

    /// Something of your call is about to fill the main area.
    pub(crate) fn makes_room_in_the_call(&mut self) {
        self.none_large_in_the_call();
        self.puts_the_game_away();
        self.large_press = Default::default();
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
            .children(chat)
            .into_any_element()
    }

    /// What's under a large picture: the last message where the chat has no room; over a
    /// picture alone, what lies on it.
    pub(crate) fn render_under_picture(
        &mut self,
        chat: Chat,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        match chat {
            Chat::Away if !self.picture_alone() => Vec::new(),
            // Our bar over a game has what the other pictures have lying on them.
            Chat::Away if self.large_game_here().is_some() => {
                let under_it = Theme::space(3) + px(self.theme.layout.header_height);
                (self.render_asides_over_picture(under_it).into_iter()).collect()
            }
            Chat::Away => (self.render_asides_over_picture(Theme::space(3)).into_iter())
                .chain(self.render_on_picture_alone(cx))
                .collect(),
            Chat::Below | Chat::Beside(_) => Vec::new(),
            Chat::LastMessage => self.render_last_message(cx).into_iter().collect(),
        }
    }

    /// The call's buttons under what's large, beside the faces of those in it where they have
    /// no tiles (`faces`). Beside a game in a call you aren't in, its people and Join; nothing
    /// in a channel without a call.
    pub(crate) fn render_call_strip(
        &mut self,
        faces: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let channel = self.channel?;
        let c = self.theme.colors;
        let voice_room =
            (self.current_channel()).is_some_and(|ch| ch.medium == ChannelMedium::Voice);
        let people = self.client.voice_in(channel);
        let here = self.client.voice_here() == Some(channel);
        let has_calls = voice_room || self.current_direct().is_some();
        let mode = stage_mode(voice_room, here, !people.is_empty()).filter(|_| has_calls)?;
        let faces = faces.then(|| self.render_stage_strip(channel, &people, cx));
        let place = match faces {
            Some(_) => BarPlace::Beside,
            None => BarPlace::Under,
        };
        // Folding the call away means nothing here, as in an empty room.
        let buttons = self.render_call_controls(mode, place, voice_room, true, cx);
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
                .children(faces)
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
                .child(self.toast_room.keeps_off(Part::Shell))
                .into_any_element(),
        )
    }

    /// Who in this call talks aside, and to whom: nothing else says so while the picture is
    /// alone.
    fn render_asides_over_picture(&self, top: Pixels) -> Option<AnyElement> {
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
        // Yours, held without a key: who hears you must never be out of sight.
        let yours = self.aside_in_words();
        let yours = yours.filter(|_| self.aside.is_locked()).map(|yours| {
            let line = SharedString::from(yours.says.first().cloned().unwrap_or_default());
            div()
                .id("picture-your-aside")
                .debug_selector(|| "picture-your-aside".into())
                .role(Role::Status)
                .aria_label(line.clone())
                .flex()
                .items_start()
                .gap(Theme::space(1))
                .text_color(match yours.wrong {
                    true => c.warning,
                    false => c.accent_text,
                })
                .child(icon(Icon::TalkAside, 14.0, c.accent_text))
                .child(div().min_w_0().child(line))
                .into_any_element()
        });
        let said: Vec<AnyElement> = yours.into_iter().chain(said).collect();
        (!said.is_empty()).then(|| {
            div()
                .absolute()
                .top(top)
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
}
