//! The call stage (M2a slice 8, Workbench look #169): an open conversation's call, at
//! the top of the main area above its messages. One tile for everything in it, all of one
//! shape and as large as the room allows (`stage/tile_size.rs`): a person's face with the
//! speaking ring, or their camera in its place (`camera_view.rs`); others' screen shares
//! and your own (`watching.rs`); shared terminals; and, faded, whoever in the conversation
//! isn't in the call yet (`ringing`). The tiles of your own call keep their order, so
//! whoever comes stands last (`stage/order.rs`). The call's controls are under them
//! (`call_controls.rs`); before you join, who's in it and Join. It folds down to a strip of
//! faces. Where there's room, a tile says how long that person's voice takes to reach you
//! (`call_delay.rs`). The voice bar by your card stays as the small marker for when you're
//! looking elsewhere.

use gpui::{
    AnyElement, AppContext as _, Context, CursorStyle, Div, DragMoveEvent, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Render, Role,
    SharedString, Size, StatefulInteractiveElement as _, Styled as _, Task, Window,
    container_query, div, prelude::FluentBuilder as _, px,
};
use std::time::Instant;

use yapp_client_core::ConnectionState;
use yapp_client_core::call::CallState;
use yapp_domain::{ChannelId, ChannelMedium, UserId};
use yapp_protocol::http::{UserDto, VoiceStateDto};

use crate::call_controls::BarPlace;
use crate::call_delay::{Drawn, StageFigures, name_and_delay};
use crate::calls::declined_line;
use crate::icons::icon;
use crate::shell::Shell;
use crate::small_moves;
use crate::small_moves::glide::Gliding;
use crate::theme::Theme;
use crate::voice::speaking_ring;
use crate::watching::ShareTile;

mod order;
mod ringing;
#[cfg(test)]
mod shell_tests;
mod shown_size;
mod tile_size;

use order::{Order, Stands};
use ringing::Ghost;
pub(crate) use ringing::{RING_FOR, RingClock};
use shown_size::{Next, ShownSize};
#[cfg(test)]
pub(crate) use tile_size::SMALLEST_TERMINAL;
pub(crate) use tile_size::{Detail, TileSize, chat_floor};
use tile_size::{Grid, STAGE_MIN, STAGE_SHARE, stage_height, stage_share};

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

/// How readily the stage gives way when the window is too low for it and the chat: before
/// anything else does.
const GIVES_WAY: f32 = 1000.0;

/// What the stage keeps between draws.
pub(crate) struct Standing {
    /// How much of the window's height it takes once you've dragged its edge (`None`: the
    /// usual share), kept on this computer.
    share: Option<f32>,
    /// How many columns the tiles stood in last, which stay at a border.
    columns: Option<usize>,
    /// The order of your call's tiles.
    order: Order,
    /// How big a tile of your call is, as told to what sends its picture.
    pub(crate) shown: ShownSize,
    /// Looks at the size again once it has rested.
    looking_again: Option<Task<()>>,
}

impl Standing {
    /// `share` is what was kept of the stage's height.
    pub(crate) fn new(share: Option<f32>) -> Self {
        Standing {
            share,
            columns: None,
            order: Order::default(),
            shown: ShownSize::default(),
            looking_again: None,
        }
    }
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

/// A face's tile.
struct Tile {
    person: UserDto,
    /// How loud they are while speaking.
    level: Option<f32>,
    /// What a screen reader says for it.
    label: String,
    /// Not in the call, and why: faded.
    ghost: Option<Ghost>,
    /// Muted or deafened, and whether it's you: yours is red.
    mark: Option<(crate::icons::Icon, bool)>,
    /// How long their voice takes, or your round trip (`call_delay.rs`), if it's measured.
    delay: Option<Drawn>,
}

/// What has a tile.
#[derive(Debug, Clone)]
enum OnStage {
    Share(ShareTile),
    Terminal(UserId),
    Person(VoiceStateDto),
    /// Someone in the conversation who isn't in its call.
    Ghost(UserId, Ghost),
}

impl OnStage {
    /// What it's known by, wherever it stands.
    fn stands(&self) -> Stands {
        match self {
            OnStage::Share(tile) => Stands::Share(tile.user),
            OnStage::Terminal(user) => Stands::Terminal(*user),
            OnStage::Person(state) => Stands::Person(state.user_id),
            OnStage::Ghost(user, _) => Stands::Person(*user),
        }
    }

    /// The name its place is kept under, for the glide to it.
    fn place_id(&self) -> SharedString {
        let (kind, user) = match self.stands() {
            Stands::Share(user) => ("share", user),
            Stands::Terminal(user) => ("terminal", user),
            Stands::Person(user) => ("person", user),
        };
        SharedString::from(format!("stage-place-{kind}-{user}"))
    }
}

/// How far a tile's label is from its edges.
const LABEL_INSET: f32 = 6.0;
/// The room a label takes at the bottom of a tile, which a face stands clear of.
const LABEL_ROOM: f32 = 22.0;

/// The one sign of a tile too small for a label, in its corner: small, and smaller still on
/// the smallest tiles, so the face or the picture under it still shows.
pub(crate) fn tile_sign(
    sign: crate::icons::Icon,
    ink: gpui::Hsla,
    size: TileSize,
    t: &Theme,
) -> Div {
    let (glyph, around) = match size.height < 40.0 {
        true => (8.0, 1.0),
        false => (10.0, 2.0),
    };
    div()
        .absolute()
        .left(px(around))
        .bottom(px(around))
        .p(px(around))
        .rounded(px(t.radius.sm))
        .bg(t.colors.bg.opacity(0.9))
        .child(icon(sign, glyph, ink))
}

/// The label at a tile's bottom left, the same on every kind of tile: on a backing of its
/// own, so it reads on any picture. `size` is its tile's.
pub(crate) fn tile_label(size: TileSize, t: &Theme) -> Div {
    div()
        .absolute()
        .left(px(LABEL_INSET))
        .bottom(px(LABEL_INSET))
        .max_w(px(size.width - 2.0 * LABEL_INSET))
        .flex()
        .items_center()
        .gap(Theme::space(1))
        .px(Theme::space(2))
        .py(px(2.0))
        .rounded(px(t.radius.sm))
        .bg(t.colors.bg.opacity(0.9))
        .text_size(px(t.size.caption))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.colors.text)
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
        let yours = self.client.voice_here();
        self.stage_look.order.keep_for(yours);
        if yours.is_none() {
            // The next call's tiles say their size anew.
            self.stage_look.shown = ShownSize::default();
        }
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
            .debug_selector(|| "stage".into())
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
                let tall = f32::from(window.viewport_size().height);
                let share = self.stage_look.share.unwrap_or(STAGE_SHARE);
                // What it asks for: it gives way to the chat's floor (`shell.rs`), which
                // gives way in turn once this is as short as it gets.
                stage
                    .h(px(stage_height(share, tall)))
                    .min_h(px(STAGE_MIN))
                    .flex_shrink(GIVES_WAY)
                    .relative()
                    // Drag its bottom edge to resize it; its share of the window is kept on
                    // this computer.
                    .on_drag_move(
                        cx.listener(|this, e: &DragMoveEvent<StageDrag>, window, cx| {
                            let wanted = f32::from(e.event.position.y - e.bounds.top());
                            let tall = f32::from(window.viewport_size().height);
                            this.drag_stage_to(stage_share(wanted, tall), cx);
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
                        mode,
                        people.clone(),
                        shares,
                        terminals,
                        ghosts,
                        cx,
                    ))
                    .children(declined.map(|line| div().flex().justify_center().child(line)))
                    .child(
                        div()
                            .flex()
                            .justify_center()
                            .child(self.render_call_controls(
                                mode,
                                bar_place,
                                voice_room,
                                people.is_empty(),
                                cx,
                            )),
                    )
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

    /// The stage's edge was dragged to `share` of the window: kept on this computer, a
    /// whole percent at a time.
    fn drag_stage_to(&mut self, share: f32, cx: &mut Context<Self>) {
        let share = (share * 100.0).round() / 100.0;
        if self.stage_look.share != Some(share) {
            self.stage_look.share = Some(share);
            self.client.keep_stage_share(share);
            cx.notify();
        }
    }

    /// The tiles, as large as they all fit: shares first, then terminals, then who's in the
    /// call, then who isn't yet (`ghosts`); in your own call, whoever came later stands
    /// last. An empty room says so.
    #[allow(clippy::too_many_arguments)]
    fn render_stage_tiles(
        &mut self,
        channel: ChannelId,
        mode: StageMode,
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
        let listed = (shares.into_iter().map(OnStage::Share))
            .chain(terminals.into_iter().map(OnStage::Terminal))
            .chain(people.into_iter().map(OnStage::Person))
            .chain(
                ghosts
                    .into_iter()
                    .map(|(user, ghost)| OnStage::Ghost(user, ghost)),
            );
        let mut tiles: Vec<OnStage> = listed.collect();
        let live = mode == StageMode::Live;
        if live {
            let stands: Vec<Stands> = tiles.iter().map(OnStage::stands).collect();
            let order = self.stage_look.order.follow(channel, &stands);
            tiles.sort_by_key(|tile| order.iter().position(|at| *at == tile.stands()));
        }
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                container_query(cx.processor(move |this, room, window, cx| {
                    this.stage_tiles_in(room, &tiles, live, window, cx)
                }))
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }

    /// `tiles` in `room`, each in its place. `live` says it's your own call's stage, whose
    /// pictures are sent and received at the size they're shown here.
    fn stage_tiles_in(
        &mut self,
        room: Size<Pixels>,
        tiles: &[OnStage],
        live: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let grid = Grid::fitting(room, tiles.len(), self.stage_look.columns);
        self.stage_look.columns = Some(grid.columns());
        let size = grid.cell();
        if live {
            self.tiles_are(size, window, cx);
        }
        let cameras = self.drawn_cameras();
        // In your call, where the server passes round trips.
        let figures = self.call_figures.stage.clone();
        // A screen reader says each one's, also where none is drawn.
        let said = window.is_a11y_active() || size.roomy();
        self.figures_on_screen = (tiles.iter())
            .filter_map(|tile| match tile {
                OnStage::Person(state) if said => Some(state.user_id),
                _ => None,
            })
            .collect();
        let gliding = Gliding::default();
        let placed = tiles.iter().enumerate().map(|(nth, tile)| {
            let drawn = match tile {
                OnStage::Share(share) => self.render_share_tile(*share, size, cx),
                OnStage::Terminal(user) => self.render_terminal_tile(*user, size, cx),
                OnStage::Person(state) => {
                    self.render_person_tile(state, &cameras, figures.as_ref(), size, cx)
                }
                OnStage::Ghost(user, ghost) => self.render_ghost_tile(*user, *ghost, size, cx),
            };
            let (left, top) = grid.place(nth);
            let placed = div().absolute().left(px(left)).top(px(top)).child(drawn);
            gliding.row(tile.place_id().into(), nth, placed)
        });
        let placed: Vec<_> = placed.collect();
        let list = div()
            .id("stage-tiles")
            .debug_selector(|| "stage-tiles".into())
            .role(Role::List)
            .aria_label("In the call")
            .size_full();
        match grid.fits() {
            true => list
                .relative()
                .child(gliding.top_mark())
                .children(placed)
                .into_any_element(),
            // A crowd that doesn't fit scrolls, from the top.
            false => list
                .overflow_y_scroll()
                .child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(grid.height()))
                        .child(gliding.top_mark())
                        .children(placed),
                )
                .into_any_element(),
        }
    }

    /// The tiles of your call's stage are `size` now. What's sent and received for them
    /// follows: at once the first time, then once the size has rested, so that dragging the
    /// window's edge doesn't ask for another picture with every frame.
    fn tiles_are(&mut self, size: TileSize, window: &Window, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        match self.stage_look.shown.see(size, now) {
            Next::Same => {}
            Next::Tell => {
                self.follow_cameras(window);
                self.follow_your_preview(window);
            }
            Next::Wait(rest) if self.stage_look.looking_again.is_none() => {
                let timer = cx.background_executor().timer(rest);
                self.stage_look.looking_again = Some(cx.spawn(async move |this, cx| {
                    timer.await;
                    let _ = this.update(cx, |this, cx| {
                        this.stage_look.looking_again = None;
                        cx.notify();
                    });
                }));
            }
            Next::Wait(_) => {}
        }
    }

    /// Someone in the call: their camera where it's drawn, else their face.
    fn render_person_tile(
        &mut self,
        state: &VoiceStateDto,
        cameras: &std::collections::HashSet<UserId>,
        figures: Option<&StageFigures>,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let person = self.person_in_call(state.user_id);
        let level = self.speaking_level(state.user_id, cx);
        let mut label = self.describe_in_voice(&person.display_name, state, level.is_some());
        let delay = figures.and_then(|f| f.of(state.user_id));
        if let Some(delay) = delay {
            label.push_str(&format!(", {}", delay.figure.words()));
        }
        if cameras.contains(&state.user_id) {
            return self.render_camera_tile(person, state, level, label, delay, size, cx);
        }
        let yours = state.user_id == self.client.user_id();
        let tile = Tile {
            person,
            level,
            label,
            ghost: None,
            mark: self.mark_in_call(state).map(|mark| (mark, yours)),
            delay,
        };
        let who = tile.person.id;
        let tile = self.render_face_tile(tile, size, cx);
        match self.stepped_in.has(who) {
            true => small_moves::stepping_in(tile, who),
            false => tile,
        }
    }

    /// Someone in the open conversation who isn't in its call: their face, faded, and why.
    fn render_ghost_tile(
        &mut self,
        user: UserId,
        ghost: Ghost,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let person = self.ghost_person(user);
        let label = format!("{}, {}", person.display_name, ghost.line());
        let tile = Tile {
            person,
            level: None,
            label,
            ghost: Some(ghost),
            mark: None,
            delay: None,
        };
        self.render_face_tile(tile, size, cx)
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

    /// A quiet tile: their face (ringed while they speak) and, where there's room, the
    /// label with their name; faded for someone who isn't in the call, with why. A
    /// right-click opens their menu (#144).
    fn render_face_tile(
        &mut self,
        tile: Tile,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let face = size.face();
        let detail = size.detail();
        let t = self.theme;
        let c = t.colors;
        let picture = self.render_avatar(&tile.person, face, cx);
        let ring = self.voice_ring(tile.person.id);
        let frame = match tile.level.is_some() {
            true => ring,
            false => c.line,
        };
        let who = tile.person.id;
        let mark = tile.mark.map(|(mark, yours)| {
            let ink = match yours {
                true => c.danger,
                false => c.muted,
            };
            (mark, ink)
        });
        let label = match detail {
            // Too small for a name: the one thing that matters most.
            Detail::Sign => mark.map(|(mark, ink)| tile_sign(mark, ink, size, &t)),
            Detail::Label | Detail::All => {
                // Only while they're in the call: until then there's nothing to hear.
                let volume = (tile.ghost.is_none())
                    .then(|| self.volume_sign("tile", who, 12.0))
                    .flatten();
                let why = tile.ghost.filter(|_| size.roomy()).map(|ghost| {
                    div()
                        .flex_none()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(c.muted)
                        .child(ghost.line())
                });
                let delay = tile.delay.filter(|_| size.roomy());
                Some(
                    tile_label(size, &t)
                        .children(mark.map(|(mark, ink)| icon(mark, 12.0, ink)))
                        .children(volume)
                        .child(name_and_delay(&tile.person, delay, &t))
                        .children(why)
                        .children(self.played_sign("tile", who)),
                )
            }
        };
        let [menu_for, tile_person] = [tile.person.clone(), tile.person.clone()];
        let element = div()
            .id(SharedString::from(format!("stage-{who}")))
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
            .relative()
            .w(px(size.width))
            .h(px(size.height))
            .flex()
            .items_center()
            .justify_center()
            // The face stands clear of the label.
            .when(detail != Detail::Sign, |d| d.pb(px(LABEL_ROOM)))
            .overflow_hidden()
            .rounded(px(t.radius.md))
            .bg(c.panel)
            .border_1()
            .border_color(frame)
            .focus_visible(|s| s.border_color(c.focus_ring))
            .when(tile.ghost.is_some(), |d| d.opacity(0.55))
            .child(speaking_ring(picture, face, tile.level, ring))
            .children(label);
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
}
