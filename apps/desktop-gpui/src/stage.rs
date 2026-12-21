//! The call stage (M2a slice 8, Workbench look #169): an open conversation's call, at
//! the top of the main area above its messages. A quiet tile per person (their face with
//! the speaking ring, their name, a line of status), then a faded tile for each person
//! in the conversation who isn't in the call yet (`ringing`), and the call's controls
//! under them (`call_controls.rs`); before you join, who's in it and Join. It folds down
//! to a strip of faces. In your call, others' screen shares come first as tiles of their
//! own (`watching.rs`). In your call, each tile carries a quiet figure for that person's
//! delay (`call_delay.rs`). The voice bar by your card stays as the small marker for when
//! you're looking elsewhere.

use gpui::{
    AnyElement, AppContext as _, Context, CursorStyle, DragMoveEvent, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, relative,
};
use std::time::Instant;

use yapp_domain::{ChannelId, ChannelMedium, UserId};
use yapp_protocol::http::{UserDto, VoiceStateDto};

use crate::call_delay::{Figure, StageFigures, render_figure};
use crate::calls::declined_line;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::voice::{describe, speaking_ring};
use crate::watching::ShareTile;

mod ringing;

use ringing::Ghost;
pub(crate) use ringing::{RING_FOR, RingClock};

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

/// One tile's content.
struct Tile {
    person: UserDto,
    /// How loud they are while speaking.
    level: Option<f32>,
    caption: Option<&'static str>,
    /// What a screen reader says for it.
    label: String,
    /// Not in the call: faded.
    ghost: bool,
    /// Their delay, or your round trip on your tile, and the call's path for its hover
    /// (`call_delay.rs`).
    delay: Option<(Figure, Option<yapp_client_core::call::CallPath>)>,
    /// Keep a line for the delay even without one, so a figure that arrives doesn't
    /// move the tiles.
    delay_line: bool,
}

/// The status line under a name in the call: deafened, else muted, else sharing,
/// else speaking; nothing when they're simply there.
pub(crate) fn tile_caption(state: &VoiceStateDto, speaking: bool) -> Option<&'static str> {
    match (
        state.self_deaf,
        state.self_mute,
        state.sharing.is_some(),
        speaking,
    ) {
        (true, ..) => Some("Deafened"),
        (_, true, ..) => Some("Muted"),
        (_, _, true, _) => Some("Sharing"),
        (_, _, _, true) => Some("Speaking"),
        _ => None,
    }
}

/// What a screen reader says for someone in the call: who they are and how they're
/// heard (`described`), speaking, then their delay.
pub(crate) fn tile_label(described: &str, speaking: bool, delay: Option<Figure>) -> String {
    let mut label = described.to_owned();
    if speaking {
        label.push_str(", speaking");
    }
    if let Some(delay) = delay {
        label.push_str(", ");
        label.push_str(&delay.words());
    }
    label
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
        // Others' shares are watched, and figures shown, from inside the call only (the
        // figures were worked out for this draw, `call_delay.rs`).
        let (shares, figures) = match mode {
            StageMode::Live => (
                self.share_tiles_in(&people),
                self.call_figures.stage.clone(),
            ),
            StageMode::Preview => (Vec::new(), None),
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
        // A conversation's call shows who isn't in it yet, to those in it; a voice room
        // rings nobody.
        let ghosts = match (mode, self.current_direct()) {
            (StageMode::Live, Some(direct)) if !voice_room => {
                let others: Vec<UserId> = direct.others.iter().map(|u| u.id).collect();
                let in_call: Vec<UserId> = people.iter().map(|p| p.user_id).collect();
                let rung_for = self.ring_clock.rung_for(channel, Instant::now());
                ringing::ghosts(
                    &others,
                    &in_call,
                    &self.client.declined_in(channel),
                    rung_for,
                )
            }
            _ => Vec::new(),
        };
        // An empty room has nothing to show large: it's a strip with Join.
        let folded = self.stage_folded == Some(channel) || people.is_empty();
        // Who declined, in words, where their tiles don't say it.
        let declined = match mode {
            StageMode::Live if !voice_room && (folded || ghosts.is_empty()) => {
                self.render_declined(channel)
            }
            _ => None,
        };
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
                .child(self.render_call_controls(mode, channel, voice_room, people.is_empty(), cx)),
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
                .child(self.render_stage_tiles(&people, shares, &ghosts, figures.as_ref(), cx))
                .children(declined.map(|line| div().flex().justify_center().child(line)))
                .child(div().flex().justify_center().child(
                    self.render_call_controls(mode, channel, voice_room, people.is_empty(), cx),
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
            bot: false,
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

    /// The tiles, centred and wrapping: shares first, then who's in the call, then who
    /// isn't yet (`ghosts`). An empty room says so. In your call, `figures` puts each
    /// person's figure on their tile.
    ///
    /// A row taller than the stage starts at the top and scrolls: the tiles sit in a list
    /// at least as tall as the stage that centres them, so only spare room is shared out
    /// (centring the overflowing row itself would push its top out of reach).
    fn render_stage_tiles(
        &mut self,
        people: &[VoiceStateDto],
        shares: Vec<ShareTile>,
        ghosts: &[(UserId, Ghost)],
        figures: Option<&StageFigures>,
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
        let face = tile_face(people.len() + ghosts.len());
        let mut tiles: Vec<AnyElement> = shares
            .into_iter()
            .map(|tile| self.render_share_tile(tile, cx))
            .collect();
        for state in people {
            let person = self.stage_person(state);
            let level = self.speaking_level(state.user_id);
            let caption = tile_caption(state, level.is_some());
            let delay = figures.and_then(|f| Some((f.of(state.user_id)?, f.path)));
            let label = tile_label(
                &describe(&person.display_name, state),
                level.is_some(),
                delay.map(|(f, _)| f),
            );
            let tile = Tile {
                person,
                level,
                caption,
                label,
                ghost: false,
                delay,
                delay_line: figures.is_some(),
            };
            tiles.push(self.render_stage_tile(tile, face, cx));
        }
        for (user, ghost) in ghosts {
            let person = self.ghost_person(*user);
            let label = format!("{}, {}", person.display_name, ghost.line());
            let tile = Tile {
                person,
                level: None,
                caption: Some(ghost.line()),
                label,
                ghost: true,
                delay: None,
                delay_line: figures.is_some(),
            };
            tiles.push(self.render_stage_tile(tile, face, cx));
        }
        div()
            .id("stage-tiles")
            .debug_selector(|| "stage-tiles".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .id("stage-tile-list")
                    .debug_selector(|| "stage-tile-list".into())
                    .role(Role::List)
                    .aria_label("In the call")
                    .min_h(relative(1.0))
                    .flex()
                    .flex_wrap()
                    .content_center()
                    .justify_center()
                    .gap(Theme::space(3))
                    .children(tiles),
            )
            .into_any_element()
    }

    /// Someone in the open conversation who isn't in its call.
    fn ghost_person(&self, user: UserId) -> UserDto {
        let known = self
            .current_direct()
            .and_then(|d| d.others.iter().find(|u| u.id == user).cloned());
        known.unwrap_or(UserDto {
            id: user,
            username: String::new(),
            display_name: crate::calls::person_name(None),
            avatar: None,
            bot: false,
        })
    }

    /// A quiet tile: their face (ringed while they speak), their name, a line of status,
    /// and in your call their delay; faded for someone who isn't in the call. A
    /// right-click opens their menu (#144).
    fn render_stage_tile(&mut self, tile: Tile, face: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let picture = self.render_avatar(&tile.person, face, cx);
        let ring = self.voice_ring(tile.person.id);
        let frame = match tile.level.is_some() {
            true => ring,
            false => c.line,
        };
        let menu_for = tile.person.clone();
        let delay = (tile.delay).map(|(f, path)| render_figure(tile.person.id, f, path, &t));
        div()
            .id(SharedString::from(format!("stage-{}", tile.person.id)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    cx.stop_propagation();
                    this.open_person_menu(menu_for.clone(), press, window, cx)
                }),
            )
            .role(Role::ListItem)
            .aria_label(SharedString::from(tile.label))
            .w(px(face + 96.0))
            .px(Theme::space(2))
            .py(Theme::space(4))
            .flex()
            .flex_col()
            .items_center()
            .gap(Theme::space(2))
            .rounded(px(t.radius.md))
            .bg(c.panel)
            .border_1()
            .border_color(frame)
            .when(tile.ghost, |d| d.opacity(0.55))
            .child(speaking_ring(picture, face, tile.level, ring))
            .child(
                div()
                    .max_w_full()
                    .min_w_0()
                    .truncate()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tile.person.display_name),
            )
            .child(
                div()
                    .h(px(t.size.caption * 1.4))
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .children(tile.caption),
            )
            .when(tile.delay_line, |d| {
                d.child(div().h(px(t.size.caption * 1.4)).children(delay))
            })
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
                let ring = self.voice_ring(state.user_id);
                let picture = self.render_avatar(&person, 28.0, cx);
                div()
                    .id(SharedString::from(format!("strip-{}", person.id)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, press, window, cx| {
                            cx.stop_propagation();
                            this.open_person_menu(person.clone(), press, window, cx)
                        }),
                    )
                    .m(px(3.0))
                    .child(speaking_ring(picture, 28.0, level, ring))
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_voice(mute: bool, deaf: bool, sharing: bool) -> VoiceStateDto {
        VoiceStateDto {
            user_id: UserId::new(),
            channel_id: ChannelId::new(),
            self_mute: mute,
            self_deaf: deaf,
            sharing: sharing.then_some(yapp_protocol::share::ShareDto {
                kind: None,
                since: time::OffsetDateTime::UNIX_EPOCH,
            }),
        }
    }

    #[test]
    fn a_tile_says_the_one_thing_that_matters_most() {
        assert_eq!(tile_caption(&in_voice(false, false, false), false), None);
        assert_eq!(
            tile_caption(&in_voice(false, false, false), true),
            Some("Speaking")
        );
        assert_eq!(
            tile_caption(&in_voice(false, false, true), true),
            Some("Sharing")
        );
        assert_eq!(
            tile_caption(&in_voice(true, false, true), false),
            Some("Muted")
        );
        assert_eq!(
            tile_caption(&in_voice(true, true, true), false),
            Some("Deafened"),
            "deafened says the most: they hear nothing either"
        );
        assert_eq!(
            tile_caption(&in_voice(false, true, false), false),
            Some("Deafened")
        );
    }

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
    fn a_tile_says_speaking_then_its_delay() {
        use crate::call_delay::FigureKind;
        use yapp_client_core::call::CallQuality;
        let figure = Figure {
            kind: FigureKind::TheirDelay,
            shown: std::time::Duration::from_millis(70),
            quality: CallQuality::Good,
        };
        assert_eq!(
            tile_label("Mira, muted", true, Some(figure)),
            "Mira, muted, speaking, delay about 70 milliseconds, good"
        );
        assert_eq!(tile_label("Mira", true, None), "Mira, speaking");
        assert_eq!(tile_label("Mira", false, None), "Mira");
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
