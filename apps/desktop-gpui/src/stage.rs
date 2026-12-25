//! The call stage (M2a slice 8, Workbench look #169): an open conversation's call, at
//! the top of the main area above its messages. A quiet tile per person (their face with
//! the speaking ring, their name, a line of status), then a faded tile for each person
//! in the conversation who isn't in the call yet (`ringing`), and the call's controls
//! under them (`call_controls.rs`); before you join, who's in it and Join. It folds down
//! to a strip of faces. In your call, others' screen shares come first as tiles of their
//! own (`watching.rs`), and a person with their camera on has it in their tile in place
//! of their face (`camera_view.rs`). Where there's room, a tile says how long that person's
//! voice takes to reach you (`call_delay.rs`). The voice bar by your card stays as the small marker for when
//! you're looking elsewhere.

use gpui::{
    AnyElement, AppContext as _, Context, CursorStyle, Div, DragMoveEvent, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Render, Role,
    SharedString, Size, StatefulInteractiveElement as _, Styled as _, Window, container_query, div,
    prelude::FluentBuilder as _, px, relative,
};
use std::time::Instant;

use yapp_client_core::ConnectionState;
use yapp_client_core::call::CallState;
use yapp_domain::{ChannelId, ChannelMedium, UserId};
use yapp_protocol::http::{UserDto, VoiceStateDto};

use crate::call_controls::BarPlace;
use crate::call_delay::{Drawn, render_figure};
use crate::calls::declined_line;
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::small_moves;
use crate::theme::Theme;
use crate::voice::speaking_ring;
use crate::watching::ShareTile;

mod ringing;
#[cfg(test)]
mod shell_tests;
mod tile_size;

use ringing::Ghost;
pub(crate) use ringing::{RING_FOR, RingClock};
use tile_size::Holds;
#[cfg(test)]
pub(crate) use tile_size::SMALLEST_TERMINAL;
pub(crate) use tile_size::TileSize;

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

/// Who's in a call isn't known: the server is away, or (`online`) only just back. `call`
/// is how the call itself is doing, if you're in it.
fn unknown_line(online: bool, call: Option<CallState>) -> &'static str {
    match (online, call) {
        (true, _) => "Seeing who's here…",
        (false, Some(CallState::Connected)) => "The server is away. Your call goes on.",
        (false, Some(_)) => "Reconnecting…",
        (false, None) => "Can't see who's here right now",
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
    /// It's you, and you aren't heard: the line says so in red, with this mark.
    cut_off: Option<Icon>,
    /// How long their voice takes, or your round trip (`call_delay.rs`), if it's measured.
    delay: Option<Drawn>,
}

/// The status line under a name in the call: deafened, else muted, else sharing,
/// else speaking; nothing when they're simply there.
pub(crate) fn tile_caption(state: &VoiceStateDto, speaking: bool) -> Option<&'static str> {
    match (
        state.self_deaf,
        state.self_mute,
        state.sharing.is_some() || state.terminal.is_some(),
        speaking,
    ) {
        (true, ..) => Some("Deafened"),
        _ if state.muted_by_staff => Some("Muted by a moderator"),
        (_, true, ..) => Some("Muted"),
        (_, _, true, _) => Some("Sharing"),
        (_, _, _, true) => Some("Speaking"),
        _ => None,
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

/// Who and what has a tile, in the order they stand.
struct StageTiles {
    shares: Vec<ShareTile>,
    terminals: Vec<UserId>,
    people: Vec<VoiceStateDto>,
    ghosts: Vec<(UserId, Ghost)>,
    /// All of them, by what's in their tile.
    holds: Vec<Holds>,
}

/// `tiles` in rows, as many in each as its width has room for.
fn tile_rows<T: IntoElement>(tiles: impl IntoIterator<Item = T>) -> Div {
    div()
        .w_full()
        .flex()
        .flex_wrap()
        // A camera's tile is lower than a face's.
        .items_center()
        .justify_center()
        .gap(px(tile_size::GAP))
        .children(tiles)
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
        let terminals = match mode {
            StageMode::Live => self.terminal_tiles_in(&people),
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
                "{place}, {}",
                match people.len() {
                    0 => self.nobody_shown(channel).to_owned(),
                    n => format!("{n} in it"),
                }
            )))
            .flex_none()
            .flex()
            .flex_col()
            .bg(c.sidebar)
            .border_b_1()
            .border_color(c.line);
        let ghosts = self.ghosts_in(channel, &people);
        // An empty room has nothing to show large: it's a strip with Join.
        let folded = self.stage_folded == Some(channel) || people.is_empty();
        let bar_place = match folded {
            true => BarPlace::Beside,
            false => BarPlace::Under,
        };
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
                .child(self.render_stage_strip(channel, &people, cx))
                .children(declined)
                .flex_wrap()
                .when(mode == StageMode::Preview, |d| d.child(div().flex_1()))
                .child(self.render_call_controls(
                    mode,
                    bar_place,
                    voice_room,
                    people.is_empty(),
                    cx,
                )),
            false => {
                match self.stage_height {
                    // Kept within bounds as the window changes size, not only while
                    // dragging.
                    Some(h) => stage.h(px(stage_height(
                        h,
                        f32::from(window.viewport_size().height),
                    ))),
                    // A share of the window, so short windows keep room for the messages.
                    None if terminals.is_empty() => stage.h(relative(0.38)).min_h(px(STAGE_MIN)),
                    // More where the tiles take it (`render_stage_tiles`), as far as it
                    // could be dragged.
                    None => {
                        let most = stage_height(f32::MAX, f32::from(window.viewport_size().height));
                        stage.min_h(relative(0.38)).max_h(px(most))
                    }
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
                .child(self.render_stage_tiles(
                    channel,
                    people.clone(),
                    shares,
                    terminals,
                    ghosts,
                    cx,
                ))
                .children(declined.map(|line| div().flex().justify_center().child(line)))
                .child(div().flex().justify_center().child(
                    self.render_call_controls(mode, bar_place, voice_room, people.is_empty(), cx),
                ))
            }
        };
        Some(element.into_any_element())
    }

    /// Who isn't in the call in `channel` yet, beside `people` who are: a conversation's
    /// shows them to those in it; a voice room rings nobody.
    fn ghosts_in(&self, channel: ChannelId, people: &[VoiceStateDto]) -> Vec<(UserId, Ghost)> {
        let Some(direct) = self.current_direct() else {
            return Vec::new();
        };
        if self.client.voice_here() != Some(channel) {
            return Vec::new();
        }
        let others: Vec<UserId> = direct.others.iter().map(|u| u.id).collect();
        let in_call: Vec<UserId> = people.iter().map(|p| p.user_id).collect();
        let rung_for = self.ring_clock.rung_for(channel, Instant::now());
        let declined = self.client.declined_in(channel);
        ringing::ghosts(&others, &in_call, &declined, rung_for)
    }

    /// Whether `user` has a face on the open channel's stage.
    pub(crate) fn is_on_stage(&self, user: UserId) -> bool {
        let Some(channel) = self.channel else {
            return false;
        };
        let people = self.client.voice_in(channel);
        // The folded one has only those in the call.
        let unfolded = !people.is_empty() && self.stage_folded != Some(channel);
        people.iter().any(|p| p.user_id == user)
            || unfolded && (self.ghosts_in(channel, &people).iter()).any(|(who, _)| *who == user)
    }

    /// Someone on the stage, or a stand-in until their profile arrives.
    pub(crate) fn person_in_call(&self, user: UserId) -> UserDto {
        self.client.known_user(user).unwrap_or(UserDto {
            id: user,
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

    /// The tiles, centred and wrapping, as large as they all fit: shares first, then
    /// terminals, then who's in the call, then who isn't yet (`ghosts`). An empty room says so.
    fn render_stage_tiles(
        &mut self,
        channel: ChannelId,
        people: Vec<VoiceStateDto>,
        shares: Vec<ShareTile>,
        terminals: Vec<UserId>,
        ghosts: Vec<(UserId, Ghost)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if people.is_empty() {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(self.theme.colors.muted)
                .child(self.nobody_shown(channel))
                .into_any_element();
        }
        let cameras = self.drawn_cameras();
        let holds: Vec<Holds> = (shares.iter().map(|_| Holds::Picture))
            .chain(terminals.iter().map(|_| Holds::Terminal))
            .chain(people.iter().map(|p| match cameras.contains(&p.user_id) {
                true => Holds::Picture,
                false => Holds::Face,
            }))
            .chain(ghosts.iter().map(|_| Holds::Face))
            .collect();
        // Words don't get smaller as well as a picture does. With a terminal, the stage
        // takes the height at which every tile is as large as it gets, up to its limit.
        let taking_room = (!terminals.is_empty()).then(|| {
            let size = TileSize::largest(tile_face(people.len() + ghosts.len()));
            tile_rows(holds.iter().map(|holds| {
                let (width, height) = size.around(*holds);
                div().flex_none().w(px(width)).h(px(height))
            }))
        });
        let tiles = StageTiles {
            shares,
            terminals,
            people,
            ghosts,
            holds,
        };
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .children(taking_room)
            .child(
                container_query(cx.processor(move |this, room, window, cx| {
                    this.stage_tiles_in(room, &tiles, window, cx)
                }))
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }

    fn stage_tiles_in(
        &mut self,
        room: Size<Pixels>,
        on: &StageTiles,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cameras = self.drawn_cameras();
        let face = tile_face(on.people.len() + on.ghosts.len());
        let fitting = TileSize::fitting(room, &on.holds, face);
        let size = fitting.unwrap_or(TileSize::smallest(face));
        // In your call, where the server passes round trips. The line is there before a
        // figure is, so that none moves the tiles as it comes.
        let figures = self.call_figures.stage.clone();
        let size = match figures.is_some() {
            true => size.with_delay_line(room, &on.holds),
            false => size,
        };
        let has_place = |user: &UserId| match cameras.contains(user) {
            true => size.camera_says_delay(),
            false => size.has_delay_line(),
        };
        // A screen reader says each one's, also where none is drawn.
        let said = window.is_a11y_active();
        self.figures_on_screen = (on.people.iter())
            .map(|state| state.user_id)
            .filter(|user| said || has_place(user))
            .collect();
        let shares = on.shares.iter();
        let mut tiles: Vec<AnyElement> = shares
            .map(|tile| self.render_share_tile(*tile, size, cx))
            .collect();
        for user in &on.terminals {
            tiles.push(self.render_terminal_tile(*user, size, cx));
        }
        for state in &on.people {
            let person = self.person_in_call(state.user_id);
            let level = self.speaking_level(state.user_id, cx);
            let caption = tile_caption(state, level.is_some());
            let mut label = self.describe_in_voice(&person.display_name, state, level.is_some());
            let delay = figures.as_ref().and_then(|f| f.of(state.user_id));
            if let Some(delay) = delay {
                label.push_str(&format!(", {}", delay.figure.words()));
            }
            let out = crate::pop_out::Target::Person(state.user_id);
            if self.popped_out(out) {
                let place = match cameras.contains(&state.user_id) {
                    true => size.picture(),
                    false => size.around_face(),
                };
                tiles.push(self.render_popped_out(out, &person.display_name, place, cx));
                continue;
            }
            if cameras.contains(&state.user_id) {
                tiles.push(self.render_camera_tile(person, state, level, label, delay, size, cx));
                continue;
            }
            let tile = Tile {
                person,
                level,
                caption,
                label,
                ghost: false,
                // Only yours: a big call would be full of red.
                cut_off: (state.user_id == self.client.user_id())
                    .then(|| self.mark_in_call(state))
                    .flatten(),
                delay,
            };
            let who = tile.person.id;
            let tile = self.render_stage_tile(tile, size, cx);
            tiles.push(match self.stepped_in.has(who) {
                true => small_moves::stepping_in(tile, who),
                false => tile,
            });
        }
        for (user, ghost) in &on.ghosts {
            let person = self.ghost_person(*user);
            let label = format!("{}, {}", person.display_name, ghost.line());
            let tile = Tile {
                person,
                level: None,
                caption: Some(ghost.line()),
                label,
                ghost: true,
                cut_off: None,
                delay: None,
            };
            tiles.push(self.render_stage_tile(tile, size, cx));
        }
        div()
            .id("stage-tiles")
            .debug_selector(|| "stage-tiles".into())
            .role(Role::List)
            .aria_label("In the call")
            .size_full()
            // A crowd that doesn't fit scrolls, from the top: centred, its first row would
            // be out of reach.
            .map(|d| match fitting {
                Some(_) => d.flex().flex_col().justify_center(),
                None => d.overflow_y_scroll(),
            })
            .child(tile_rows(tiles))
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

    /// A quiet tile: their face (ringed while they speak), their name, and a line of
    /// status; faded for someone who isn't in the call. A right-click opens their menu
    /// (#144).
    fn render_stage_tile(
        &mut self,
        tile: Tile,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let face = size.face();
        let (width, height) = size.around_face();
        let t = self.theme;
        let c = t.colors;
        let picture = self.render_avatar(&tile.person, face, cx);
        let ring = self.voice_ring(tile.person.id);
        let frame = match tile.level.is_some() {
            true => ring,
            false => c.line,
        };
        // Only while they're in the call: until then there's nothing to hear.
        let sign = (!tile.ghost)
            .then(|| self.volume_sign("tile", tile.person.id, 13.0))
            .flatten();
        let [menu_for, tile_person] = [tile.person.clone(), tile.person.clone()];
        let who = tile.person.id;
        let delay_line = size.has_delay_line().then(|| {
            div()
                .max_w_full()
                .min_w_0()
                .h(px(tile_size::CAPTION_LINE))
                .line_height(px(tile_size::CAPTION_LINE))
                .children((tile.delay).map(|drawn| render_figure(who, drawn, &t)))
        });
        let element = div()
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
            .debug_selector(move || format!("tile-{who}"))
            .flex_none()
            .w(px(width))
            .h(px(height))
            .px(px(size.between_lines()))
            .py(px(size.above_face()))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(size.between_lines()))
            .rounded(px(t.radius.md))
            .bg(c.panel)
            .border_1()
            .border_color(frame)
            .focus_visible(|s| s.border_color(c.focus_ring))
            .when(tile.ghost, |d| d.opacity(0.55))
            .child(speaking_ring(picture, face, tile.level, ring))
            .child(
                div()
                    .max_w_full()
                    .min_w_0()
                    .h(px(tile_size::NAME_LINE))
                    .line_height(px(tile_size::NAME_LINE))
                    .flex()
                    .items_center()
                    .gap(Theme::space(1))
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().min_w_0().truncate().child(tile.person.display_name))
                    .children(sign),
            )
            .child(
                div()
                    .max_w_full()
                    .min_w_0()
                    .h(px(tile_size::CAPTION_LINE))
                    .line_height(px(tile_size::CAPTION_LINE))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(px(t.size.caption))
                    .text_color(if tile.cut_off.is_some() {
                        c.danger
                    } else {
                        c.muted
                    })
                    .children(tile.cut_off.map(|mark| icon(mark, 12.0, c.danger)))
                    // What they just played stands in for the caption, for a moment.
                    .map(|d| match self.played_sign("tile", who) {
                        Some(played) => d.child(played),
                        None => d.children(
                            (tile.caption).map(|says| div().min_w_0().truncate().child(says)),
                        ),
                    }),
            )
            .children(delay_line);
        self.face_with_menu(element, &tile_person, cx)
            .into_any_element()
    }

    /// Why no one is shown in `channel`.
    pub(crate) fn nobody_shown(&self, channel: ChannelId) -> &'static str {
        let client = &self.client;
        if client.voice_known() {
            return "Nobody's here yet";
        }
        let online = client.connection() == ConnectionState::Online;
        let here = client.voice_here() == Some(channel);
        unknown_line(online, here.then(|| client.call_state()))
    }

    /// The folded stage: a row of small faces, each ringed while they speak.
    pub(crate) fn render_stage_strip(
        &mut self,
        channel: ChannelId,
        people: &[VoiceStateDto],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let faces: Vec<AnyElement> = people
            .iter()
            .map(|state| {
                let person = self.person_in_call(state.user_id);
                let level = self.speaking_level(state.user_id, cx);
                let ring = self.voice_ring(state.user_id);
                let picture = self.render_avatar(&person, 28.0, cx);
                let label = self.describe_in_voice(&person.display_name, state, level.is_some());
                let sign = self.volume_sign("strip", person.id, 12.0);
                let menu_for = person.clone();
                let element = div()
                    .id(SharedString::from(format!("strip-{}", person.id)))
                    .role(Role::Button)
                    .aria_label(SharedString::from(label))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, press, window, cx| {
                            cx.stop_propagation();
                            this.open_person_menu(menu_for.clone(), press, window, cx)
                        }),
                    )
                    .m(px(1.0))
                    .border_2()
                    .rounded_full()
                    .border_color(gpui::transparent_black())
                    .focus_visible(|s| s.border_color(c.focus_ring))
                    .flex()
                    .items_center()
                    .gap(Theme::space(1))
                    .child(speaking_ring(picture, 28.0, level, ring))
                    .children(sign)
                    .children(self.played_sign("strip", state.user_id));
                self.face_with_menu(element, &person, cx).into_any_element()
            })
            .collect();
        let count = match people.len() {
            0 => self.nobody_shown(channel).to_owned(),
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

    /// "Nobody's here yet" is only for a call known to be empty.
    #[test]
    fn a_call_you_cant_see_into_says_so() {
        let away = |call| unknown_line(false, call);
        let on = "The server is away. Your call goes on.";
        assert_eq!(away(Some(CallState::Connected)), on);
        assert_eq!(away(Some(CallState::Reconnecting)), "Reconnecting…");
        assert_eq!(away(None), "Can't see who's here right now");
        let back = unknown_line(true, Some(CallState::Connected));
        assert_eq!(back, "Seeing who's here…");
    }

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
            camera: false,
            muted_by_staff: false,
            terminal: None,
            aside: None,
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
        let by_a_moderator = VoiceStateDto {
            muted_by_staff: true,
            ..in_voice(true, false, false)
        };
        assert_eq!(
            tile_caption(&by_a_moderator, false),
            Some("Muted by a moderator")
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
    fn faces_shrink_as_more_people_join() {
        assert_eq!(tile_face(1), 88.0);
        assert_eq!(tile_face(2), 88.0);
        assert_eq!(tile_face(4), 72.0);
        assert_eq!(tile_face(9), 56.0);
        assert_eq!(tile_face(25), 44.0);
        assert!(tile_face(0) > 0.0);
    }
}
