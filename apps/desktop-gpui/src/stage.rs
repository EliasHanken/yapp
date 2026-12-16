//! The call stage (M2a slice 8): an open conversation's call, at the top of the main
//! area above its messages. A tile per person (their face with the speaking ring, their
//! name, muted or deafened), and the call's controls under them; before you join, who's
//! in it and Join. It folds down to a strip of faces. In your call, others' screen
//! shares come first as tiles of their own (`watching.rs`), and the controls have Share
//! (`share.rs`). The voice bar by your card stays as the small marker for when you're
//! looking elsewhere.

use gpui::{
    AnyElement, AppContext as _, Context, CursorStyle, Div, DragMoveEvent, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
    relative,
};
use yapp_client_core::call::CallState;
use yapp_domain::{ChannelId, ChannelMedium};
use yapp_protocol::http::{UserDto, VoiceStateDto};

use crate::calls::declined_line;
use crate::icons::{Icon, icon};
use crate::share::share_button;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::focus::reachable;
use crate::ui::tooltip::Tooltip;
use crate::voice::{describe, speaking_ring};
use crate::watching::ShareTile;

/// What the stage shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StageMode {
    /// You're in the call: its people and its controls.
    Live,
    /// You aren't: who's in it, and Join.
    Preview,
}

/// Whether the open conversation shows a stage: a voice room always does (you can always
/// join it); a direct or group conversation does while its call is going (`going`) or
/// you're in it (`here`).
pub(crate) fn stage_mode(voice_room: bool, here: bool, going: bool) -> Option<StageMode> {
    match (here, voice_room || going) {
        (true, _) => Some(StageMode::Live),
        (false, true) => Some(StageMode::Preview),
        (false, false) => None,
    }
}

/// The stage's Join, from where your seat is (`mine`): here on another device, in
/// another call (joining moves you out of it), or nowhere.
pub(crate) fn join_label(
    channel: ChannelId,
    mine: Option<ChannelId>,
    voice_room: bool,
) -> &'static str {
    match (mine, voice_room) {
        (Some(seat), _) if seat == channel => "Join here",
        (Some(_), _) => "Switch to this call",
        (None, true) => "Join voice",
        (None, false) => "Join call",
    }
}

/// The shortest the stage gets: a row of tiles and its controls.
pub(crate) const STAGE_MIN: f32 = 180.0;

/// The stage's height when dragged to `wanted` in a window `window` tall: at least
/// [`STAGE_MIN`], and leaving the messages at least a third of the window.
pub(crate) fn stage_height(wanted: f32, window: f32) -> f32 {
    wanted.min(window * 0.65).max(STAGE_MIN)
}

/// What's being dragged while the stage's bottom edge is: nothing to carry.
struct StageDrag;

/// The (invisible) thing under the pointer while dragging the stage's edge.
struct NoPreview;

impl Render for NoPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// How big a face is on a stage of `count` people: large for a call between two, smaller
/// as more join, so a busy room still fits.
pub(crate) fn tile_face(count: usize) -> f32 {
    match count {
        0..=2 => 88.0,
        3..=4 => 72.0,
        5..=9 => 56.0,
        _ => 44.0,
    }
}

/// How a stage control looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    Plain,
    /// Something of yours is on (your share).
    On,
    /// It ends something (leave).
    Danger,
}

/// A round control under the stage: mute, deafen, share, leave, fold.
fn stage_button(
    id: &'static str,
    glyph: Icon,
    label: &'static str,
    look: Look,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let (fill, ink) = match look {
        Look::Danger => (c.danger_strong, c.on_strong),
        Look::On => (c.accent_strong, c.on_strong),
        Look::Plain => (c.hover, c.text),
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .map(reachable)
        .size(px(40.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(fill)
        .border_1()
        .border_color(gpui::transparent_black())
        .hover(|s| s.border_color(c.line))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .cursor_pointer()
        .tooltip(Tooltip::builder(label, *t))
        .child(icon(glyph, 18.0, ink))
}

impl Shell {
    /// The open conversation's stage, if it has one (see [`stage_mode`]).
    pub(crate) fn render_stage(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.fixture {
            return None;
        }
        let channel = self.channel?;
        let voice_room = self
            .current_channel()
            .is_some_and(|ch| ch.medium == ChannelMedium::Voice);
        if !voice_room && self.current_direct().is_none() {
            return None;
        }
        let here = self.client.voice_here() == Some(channel);
        let people = self.client.voice_in(channel);
        let mode = stage_mode(voice_room, here, !people.is_empty())?;
        // Others' shares are watched from inside the call only.
        let shares = match mode {
            StageMode::Live => self.share_tiles_in(&people),
            StageMode::Preview => Vec::new(),
        };
        let t = self.theme;
        let c = t.colors;
        let place = match voice_room {
            true => "Voice room",
            false => "Call",
        };
        let stage = div()
            .id("stage")
            .role(Role::Region)
            .aria_label(SharedString::from(format!(
                "{place}, {} in it",
                people.len()
            )))
            .flex_none()
            .flex()
            .flex_col()
            .bg(c.sidebar)
            .border_b_1()
            .border_color(c.line);
        // Only those in a call hear who declined it, and a voice room rings nobody.
        let declined = match mode {
            StageMode::Live if !voice_room => self.render_declined(channel),
            _ => None,
        };
        // An empty room has nothing to show large: it's a strip with Join.
        let folded = self.stage_folded == Some(channel) || people.is_empty();
        let element = match folded {
            true => stage
                .px(Theme::space(4))
                .py(Theme::space(2))
                .flex_row()
                .items_center()
                .gap(Theme::space(3))
                .child(self.render_stage_strip(&people, cx))
                .children(declined)
                .child(div().flex_1())
                .child(self.render_stage_actions(mode, channel, voice_room, people.is_empty(), cx)),
            false => {
                match self.stage_height {
                    // Kept within bounds as the window changes size, not only while
                    // dragging.
                    Some(h) => stage.h(px(stage_height(
                        h,
                        f32::from(window.viewport_size().height),
                    ))),
                    // A share of the window, so short windows keep room for the messages.
                    None => stage.h(relative(0.38)).min_h(px(STAGE_MIN)),
                }
                .relative()
                // Drag its bottom edge to resize it; the height is kept for the next call.
                .on_drag_move(
                    cx.listener(|this, e: &DragMoveEvent<StageDrag>, window, cx| {
                        let wanted = f32::from(e.event.position.y - e.bounds.top());
                        let tall = f32::from(window.viewport_size().height);
                        this.stage_height = Some(stage_height(wanted, tall));
                        cx.notify();
                    }),
                )
                .child(
                    // The grab handle: a small bar at the bottom edge that shows it can be
                    // dragged, and lights up under the pointer. The band is wider than the
                    // bar, so it's easy to catch.
                    div()
                        .id("stage-edge")
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(-5.0))
                        .h(px(10.0))
                        .flex()
                        .justify_center()
                        .items_center()
                        .cursor(CursorStyle::ResizeUpDown)
                        .group("stage-edge")
                        .on_drag(StageDrag, |_, _, _, cx| cx.new(|_| NoPreview))
                        .child(
                            div()
                                .w(px(36.0))
                                .h(px(4.0))
                                .rounded_full()
                                .bg(c.line)
                                .group_hover("stage-edge", |s| s.bg(c.accent)),
                        ),
                )
                .p(Theme::space(4))
                .gap(Theme::space(3))
                .child(self.render_stage_tiles(&people, shares, cx))
                .children(declined.map(|line| div().flex().justify_center().child(line)))
                .child(div().flex().justify_center().child(
                    self.render_stage_actions(mode, channel, voice_room, people.is_empty(), cx),
                ))
            }
        };
        Some(element.into_any_element())
    }

    /// Someone on the stage, or a stand-in until their profile arrives.
    fn stage_person(&self, state: &VoiceStateDto) -> UserDto {
        self.client.known_user(state.user_id).unwrap_or(UserDto {
            id: state.user_id,
            username: String::new(),
            display_name: crate::calls::person_name(None),
            avatar: None,
        })
    }

    /// Who declined the call in `channel`, as a quiet line (see [`declined_line`]).
    fn render_declined(&self, channel: ChannelId) -> Option<AnyElement> {
        let names: Vec<String> = self
            .client
            .declined_in(channel)
            .into_iter()
            .map(|user| crate::calls::person_name(self.client.known_user(user).as_ref()))
            .collect();
        let line = declined_line(&names)?;
        let t = self.theme;
        let element = div()
            .text_size(px(t.size.small))
            .text_color(t.colors.muted)
            .child(line);
        Some(element.into_any_element())
    }

    /// The tiles, centred and wrapping, shares first; an empty room says so.
    fn render_stage_tiles(
        &mut self,
        people: &[VoiceStateDto],
        shares: Vec<ShareTile>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        if people.is_empty() {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(c.muted)
                .child("Nobody's here yet")
                .into_any_element();
        }
        let face = tile_face(people.len());
        let mut tiles: Vec<AnyElement> = shares
            .into_iter()
            .map(|tile| self.render_share_tile(tile, cx))
            .collect();
        for state in people {
            tiles.push(self.render_stage_tile(state, face, cx));
        }
        div()
            .id("stage-tiles")
            .role(Role::List)
            .aria_label("In the call")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_wrap()
            .content_center()
            .justify_center()
            .gap(Theme::space(3))
            .children(tiles)
            .into_any_element()
    }

    fn render_stage_tile(
        &mut self,
        state: &VoiceStateDto,
        face: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let person = self.stage_person(state);
        let level = self.speaking_level(state.user_id);
        let picture = self.render_avatar(&person, face, cx);
        let label = match level.is_some() {
            true => format!("{}, speaking", describe(&person.display_name, state)),
            false => describe(&person.display_name, state),
        };
        let marker = match (state.self_deaf, state.self_mute) {
            (true, _) => Some(Icon::Deafen),
            (false, true) => Some(Icon::Muted),
            (false, false) => None,
        };
        div()
            .id(SharedString::from(format!("stage-{}", state.user_id)))
            .role(Role::ListItem)
            .aria_label(SharedString::from(label))
            .w(px(face + 96.0))
            .px(Theme::space(2))
            .py(Theme::space(4))
            .flex()
            .flex_col()
            .items_center()
            .gap(Theme::space(3))
            .rounded(px(t.radius.md))
            .bg(c.bg)
            .child(speaking_ring(picture, face, level, &t))
            .child(
                div()
                    .max_w_full()
                    .flex()
                    .items_center()
                    .gap(Theme::space(1))
                    .text_size(px(t.size.small))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(person.display_name),
                    )
                    .children(marker.map(|m| icon(m, 13.0, c.muted))),
            )
            .into_any_element()
    }

    /// The folded stage: a row of small faces, each ringed while they speak.
    fn render_stage_strip(
        &mut self,
        people: &[VoiceStateDto],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let faces: Vec<AnyElement> = people
            .iter()
            .map(|state| {
                let person = self.stage_person(state);
                let level = self.speaking_level(state.user_id);
                let picture = self.render_avatar(&person, 28.0, cx);
                div()
                    .m(px(3.0))
                    .child(speaking_ring(picture, 28.0, level, &t))
                    .into_any_element()
            })
            .collect();
        let count = match people.len() {
            0 => "Nobody's here yet".to_owned(),
            1 => "1 in the call".to_owned(),
            n => format!("{n} in the call"),
        };
        div()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .children(faces)
            .child(
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(count),
            )
            .into_any_element()
    }

    /// In the call: mute, deafen, leave. Not in it: Join (or Join here, when you're in it
    /// on another device). Either way, fold or unfold, unless nobody's there.
    fn render_stage_actions(
        &self,
        mode: StageMode,
        channel: ChannelId,
        voice_room: bool,
        empty: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let folded = self.stage_folded == Some(channel);
        let (fold, fold_label) = match folded {
            true => (Icon::Unfold, "Show the call"),
            false => (Icon::Fold, "Fold the call away"),
        };
        let fold = stage_button("stage-fold", fold, fold_label, Look::Plain, &t).on_click(
            cx.listener(move |this, _, _, cx| {
                this.stage_folded = (!folded).then_some(channel);
                cx.notify();
            }),
        );
        let row = div().flex().items_center().gap(Theme::space(2));
        let row = match mode {
            StageMode::Live => {
                let choice = self.client.voice_choice();
                let (mic, mic_label) = match choice.self_mute {
                    true => (Icon::Muted, "Unmute"),
                    false => (Icon::Mic, "Mute"),
                };
                let (ears, ears_label) = match choice.self_deaf {
                    true => (Icon::Deafen, "Undeafen"),
                    false => (Icon::Listening, "Deafen"),
                };
                let share =
                    share_button(
                        self.client.call_state() == CallState::Connected,
                        &self.client.screen_share(),
                        &self.client.share_support().picking,
                    )
                    .map(|(action, label)| {
                        let (glyph, look) = match action {
                            crate::share::ShareAction::Stop => (Icon::StopSharing, Look::On),
                            _ => (Icon::Share, Look::Plain),
                        };
                        stage_button("stage-share", glyph, label, look, &t).on_click(cx.listener(
                            move |this, _, window, cx| this.press_share(action, window, cx),
                        ))
                    });
                row.child(
                    stage_button("stage-mute", mic, mic_label, Look::Plain, &t).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let client = this.client.clone();
                            let mute = !choice.self_mute;
                            this.voice_job(async move { client.set_self_mute(mute).await }, cx)
                        }),
                    ),
                )
                .child(
                    stage_button("stage-deafen", ears, ears_label, Look::Plain, &t).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let client = this.client.clone();
                            let deaf = !choice.self_deaf;
                            this.voice_job(async move { client.set_self_deaf(deaf).await }, cx)
                        }),
                    ),
                )
                .children(share)
                .child(
                    stage_button("stage-leave", Icon::LeaveVoice, "Leave", Look::Danger, &t)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let client = this.client.clone();
                            this.voice_job(async move { client.leave_voice().await }, cx)
                        })),
                )
            }
            StageMode::Preview => {
                let mine = self.client.my_voice_channel();
                let label = join_label(channel, mine, voice_room);
                // In it on another device: say so, so "Join here" makes sense.
                let elsewhere = (mine == Some(channel)).then(|| {
                    div()
                        .text_size(px(t.size.small))
                        .text_color(t.colors.muted)
                        .child("You're in this call on another device")
                });
                row.children(elsewhere).child(
                    button::primary_button("stage-join", label, true, &t)
                        .on_click(cx.listener(move |this, _, _, cx| this.join_voice(channel, cx))),
                )
            }
        };
        // An empty room is always a strip: nothing to unfold.
        row.when(!empty, |row| row.child(fold)).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stage_shows_your_call_or_one_you_could_join() {
        assert_eq!(
            stage_mode(true, true, true),
            Some(StageMode::Live),
            "your call"
        );
        assert_eq!(stage_mode(false, true, true), Some(StageMode::Live));
        assert_eq!(
            stage_mode(false, false, true),
            Some(StageMode::Preview),
            "a call going without you"
        );
        assert_eq!(
            stage_mode(true, false, false),
            Some(StageMode::Preview),
            "a voice room is always one you can join"
        );
        assert_eq!(
            stage_mode(false, false, false),
            None,
            "a quiet conversation"
        );
    }

    #[test]
    fn joining_says_when_it_moves_you_out_of_another_call() {
        let other = Some(ChannelId::new());
        let this = ChannelId::new();
        assert_eq!(join_label(this, None, true), "Join voice");
        assert_eq!(join_label(this, None, false), "Join call");
        assert_eq!(
            join_label(this, Some(this), false),
            "Join here",
            "in it on another device"
        );
        assert_eq!(join_label(this, other, true), "Switch to this call");
        assert_eq!(join_label(this, other, false), "Switch to this call");
    }

    #[test]
    fn the_stage_resizes_within_bounds() {
        assert_eq!(stage_height(300.0, 1000.0), 300.0);
        assert_eq!(
            stage_height(40.0, 1000.0),
            STAGE_MIN,
            "never shorter than a row of tiles"
        );
        assert_eq!(
            stage_height(900.0, 1000.0),
            650.0,
            "the messages keep a third of the window"
        );
        assert_eq!(
            stage_height(500.0, 200.0),
            STAGE_MIN,
            "a tiny window: the minimum wins"
        );
    }

    #[test]
    fn faces_shrink_as_more_people_join() {
        assert_eq!(tile_face(1), 88.0);
        assert_eq!(tile_face(2), 88.0);
        assert_eq!(tile_face(4), 72.0);
        assert_eq!(tile_face(9), 56.0);
        assert_eq!(tile_face(25), 44.0);
        assert!(tile_face(0) > 0.0);
    }
}
