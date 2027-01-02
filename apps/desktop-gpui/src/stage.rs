//! The call stage (M2a slice 8, Workbench look #169): an open conversation's call, at
//! the top of the main area above its messages. One tile for everything in it, all of one
//! shape and as large as the room allows (`stage/tile_size.rs`), or twice that where you made
//! it bigger: a person's face with the speaking ring, or their camera in its place
//! (`camera_view.rs`); others' screen shares and your own (`watching.rs`); shared terminals;
//! and, faded, whoever in the conversation isn't in the call yet (`ringing`). The tiles of
//! your own call keep their order, so whoever comes stands last (`stage/order.rs`), and you
//! can arrange them yourself (`stage/moving.rs`). The call's controls are under them
//! (`call_controls.rs`); before you join, who's in it and Join. It folds down to a strip of
//! faces. After the name, a tile has small signs of what isn't as usual (`stage/signs.rs`),
//! such as a weak connection (`call_delay.rs`). The voice bar by your card stays as the small
//! marker for when you're looking elsewhere.

use gpui::{
    AnyElement, App, AppContext as _, Context, CursorStyle, Div, DragMoveEvent, FocusHandle,
    FontWeight, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels,
    Render, Role, ScrollHandle, SharedString, Size, Stateful, StatefulInteractiveElement as _,
    Styled as _, Task, Window, container_query, div, prelude::FluentBuilder as _, px,
};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use yapp_client_core::ConnectionState;
use yapp_client_core::call::{ArrangedRooms, CallState, ChatPlace, ShareId};
use yapp_domain::{ChannelId, ChannelMedium, UserId};
use yapp_protocol::http::{UserDto, VoiceStateDto};

use crate::call_controls::BarPlace;
use crate::call_delay::{self, Connection, StageFigures};
use crate::calls::declined_line;
use crate::icons::{Icon, icon};
use crate::person_menu::MenuPlace;
use crate::share_video::Fit;
use crate::shell::Shell;
use crate::small_moves;
use crate::small_moves::glide::Gliding;
use crate::theme::Theme;
use crate::ui::in_view::{follow, in_view};
use crate::ui::scrollbar::Scrolls as _;
use crate::voice::speaking_ring;

mod arrange;
mod kinds;
mod large;
mod moving;
mod opening;
mod order;
mod ring_again;
mod ringing;
mod shared_tile;
#[cfg(test)]
pub(crate) mod shell_tests;
mod shown_size;
mod signs;
mod tile_menu;
mod tile_size;

use arrange::LaidOut;
pub(crate) use kinds::{Brings, InGame, Kind, Shown, StaysIn, TileAction, TileId};
use moving::Arranging;
pub(crate) use opening::InStrip;
use opening::{Opening, shown_in_strip, shown_on_stage};
use order::Order;
pub(crate) use ring_again::Again;
use ring_again::RingingAgain;
use ringing::Ghost;
pub(crate) use ringing::{RING_FOR, RingClock};
pub(crate) use shared_tile::{pop_out_button, said_over};
use shown_size::{Next, ShownSize};
use signs::Sign;
pub(crate) use tile_menu::{MenuOf, TileMenu, item, named, under_the_bar};
#[cfg(test)]
pub(crate) use tile_size::SMALLEST_TERMINAL;
pub(crate) use tile_size::{Detail, Grid, TileSize, chat_floor};
use tile_size::{STAGE_MIN, STAGE_SHARE, stage_height, stage_share};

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
    /// Where you want the chat of your call, once you've chosen (`chat_place.rs`); kept on
    /// this computer too.
    pub(crate) chat: Option<ChatPlace>,
    /// Something in the chat is wanted though a call has its room: it's there for now.
    pub(crate) chat_asked_for: bool,
    /// The others' tiles are drawn along something large (`stage/large.rs`), and these
    /// people's aren't scrolled out of sight there.
    strip: Option<Vec<UserId>>,
    /// How far that strip is scrolled.
    strip_scroll: ScrollHandle,
    /// And the tiles, where a crowd doesn't fit.
    crowd_scroll: ScrollHandle,
    /// How many columns the tiles stood in last, which stay at a border.
    columns: Option<usize>,
    /// The order of your call's tiles.
    order: Order,
    /// And how you arrange them.
    arranging: Arranging,
    /// Whom you rang again.
    ringing_again: RingingAgain,
    /// What the keys are on when they're on a tile. Kept, as the tiles aren't drawn while
    /// one is large, and the keys go back to it.
    keys: HashMap<TileId, FocusHandle>,
    /// How big a tile of your call is, as told to what sends its picture.
    pub(crate) shown: ShownSize,
    /// Looks at the size again once it has rested.
    looking_again: Option<Task<()>>,
    /// The strip's way into the stage, and back.
    opening: Opening,
}

impl Standing {
    /// `share` is what was kept of the stage's height, `chat` of where the chat
    /// goes, and `rooms` of how their tiles stood.
    pub(crate) fn new(share: Option<f32>, chat: Option<ChatPlace>, rooms: ArrangedRooms) -> Self {
        Standing {
            share,
            chat,
            chat_asked_for: false,
            strip: None,
            strip_scroll: ScrollHandle::new(),
            crowd_scroll: ScrollHandle::new(),
            columns: None,
            order: Order::default(),
            arranging: Arranging::new(rooms),
            ringing_again: RingingAgain::default(),
            keys: HashMap::new(),
            shown: ShownSize::default(),
            looking_again: None,
            opening: Opening::new(Instant::now()),
        }
    }

    /// Whether the tiles that are drawn only go back into the strip.
    pub(crate) fn goes_back(&self) -> bool {
        self.opening.goes_back()
    }

    /// Finds out where `what` is in the strip: a child of it.
    pub(crate) fn place_in_strip(&self, what: InStrip) -> impl IntoElement + use<> {
        self.opening.place_of(what)
    }

    /// Whether the others' tiles are drawn along something large.
    pub(crate) fn has_strip(&self) -> bool {
        self.strip.is_some()
    }

    /// Whose tiles are in sight there; `None` where there are none.
    pub(crate) fn seen_along(&self) -> Option<&[UserId]> {
        self.strip.as_deref()
    }

    /// You watch the share `id` from now on: its tile is bigger by itself.
    fn watched(&mut self, id: TileId) {
        self.order.watch(id);
    }

    /// Only `shares` are still watched.
    pub(crate) fn only_watched(&mut self, shares: &HashSet<ShareId>) {
        (self.order).only_watched(|id| matches!(id, TileId::Share(one) if shares.contains(&one)));
    }

    /// The tiles are these now.
    fn keep_keys(&mut self, ids: &[TileId], cx: &App) {
        self.keys.retain(|id, _| ids.contains(id));
        for id in ids {
            self.keys.entry(*id).or_insert_with(|| cx.focus_handle());
        }
    }

    /// The tile that has `keys`.
    pub(crate) fn tile_with(&self, keys: &FocusHandle) -> Option<TileId> {
        let mut tiles = self.keys.iter();
        tiles.find(|(_, tile)| *tile == keys).map(|(id, _)| *id)
    }

    /// What has the keys while they're on the tile `id`.
    pub(crate) fn keys_of(&self, id: TileId) -> Option<FocusHandle> {
        self.keys.get(&id).cloned()
    }

    /// `drawn`, the tile `id`, has its own; Tab goes to it if it's the stage's stop.
    pub(crate) fn with_keys(&self, drawn: Stateful<Div>, id: TileId) -> Stateful<Div> {
        match self.keys.get(&id) {
            Some(keys) => drawn.track_focus(&keys.clone().tab_stop(self.is_stop(id))),
            None => drawn,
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
    /// What its label says after the name.
    signs: Vec<Sign>,
    /// How their connection is (`call_delay.rs`), if it's measured.
    connection: Option<Connection>,
}

/// What has a tile.
#[derive(Debug, Clone)]
enum OnStage {
    /// A screen, a window or a terminal.
    Shared(TileId),
    Person(VoiceStateDto),
    /// Someone in the conversation who isn't in its call.
    Ghost(UserId, Ghost),
}

impl OnStage {
    fn id(&self) -> TileId {
        match self {
            OnStage::Shared(id) => *id,
            OnStage::Person(state) => TileId::Person(state.user_id),
            OnStage::Ghost(user, _) => TileId::Person(*user),
        }
    }
}

/// How far a tile's label is from its edges.
const LABEL_INSET: f32 = 6.0;
/// The room a label takes at the bottom of a tile, which a face stands clear of.
pub(crate) const LABEL_ROOM: f32 = 22.0;

/// Around the one sign of a tile too small for a label, in its corner: small, and smaller
/// still on the smallest tiles, so the face or the picture under it still shows.
fn sign_corner(size: TileSize, t: &Theme) -> Div {
    let around = match size.height < SMALLEST_SIGNS {
        true => 1.0,
        false => 2.0,
    };
    div()
        .absolute()
        .left(px(around))
        .bottom(px(around))
        .p(px(around))
        .rounded(px(t.radius.sm))
        .bg(t.colors.bg.opacity(0.9))
}

/// Tiles lower than this have the smallest signs.
const SMALLEST_SIGNS: f32 = 40.0;

/// How big a sign is on a tile of `size`.
fn sign_size(size: TileSize) -> f32 {
    match size.detail() {
        Detail::Sign if size.height < SMALLEST_SIGNS => 8.0,
        Detail::Sign => 10.0,
        Detail::Label | Detail::All => 12.0,
    }
}

/// Someone being called, as a sign: three dots, `high` across.
fn coming_in(high: f32, t: &Theme) -> AnyElement {
    let dot = || div().size(px(high / 4.0)).rounded_full().bg(t.colors.muted);
    div()
        .debug_selector(|| "coming-in".into())
        .flex_none()
        .h(px(high))
        .flex()
        .items_center()
        .gap(px(high / 8.0))
        .children([dot(), dot(), dot()])
        .into_any_element()
}

/// Someone who was called and doesn't come, as a sign: `what` came of it, `high` across.
fn came_to_nothing(called: &'static str, what: Icon, high: f32, t: &Theme) -> AnyElement {
    div()
        .debug_selector(|| called.into())
        .flex_none()
        // Their tile is faded: in the text's colour it still stands out.
        .child(icon(what, high, t.colors.text))
        .into_any_element()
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
    /// The open conversation's stage, if it has one (see [`stage_mode`]). `fills` says that
    /// the chat isn't under it: all the room is its.
    pub(crate) fn render_stage(
        &mut self,
        fills: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let drawn = self.draw_stage(fills, window, cx);
        if drawn.is_none() {
            self.stage_look.opening.away();
        }
        drawn
    }

    fn draw_stage(
        &mut self,
        fills: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.fixture {
            return None;
        }
        self.stage_look.strip = None;
        self.stage_look.follow_keys(window, cx);
        self.stage_look.not_laid_out();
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
        let shared = match mode {
            StageMode::Live => self.shared_tiles_in(&people),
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
            .bg(c.bg)
            .border_b_1()
            .border_color(c.line);
        let ghosts = self.ghosts_in(channel, &people);
        self.follow_ghosts(channel, &ghosts, cx);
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
        let (now, less) = (cx.background_executor().now(), cx.reduce_motion());
        let opening = &mut self.stage_look.opening;
        let open = opening.follow(channel, !folded, &people, fills, less, now);
        if open.is_some() {
            window.request_animation_frame();
        }
        // On its way back into the strip, which lies in it until it's as small.
        let (stage, around) = match open.filter(|_| folded) {
            Some(open) => (div().id("stage-strip").flex(), Some((stage, open))),
            None => (stage, None),
        };
        let nobody_yet = self.render_nobody_yet(channel, voice_room);
        let element = match folded {
            true => stage
                .relative()
                .px(Theme::space(4))
                .py(Theme::space(2))
                .flex_row()
                .items_center()
                .gap(Theme::space(3))
                .child(self.stage_look.place_in_strip(InStrip::Strip))
                .flex_wrap()
                .map(|d| match nobody_yet {
                    Some(words) => {
                        self.stage_look.opening.says(None);
                        let place = self.stage_look.place_in_strip(InStrip::Words);
                        d.child(words.relative().child(place))
                    }
                    None => d
                        .child(self.render_stage_strip(channel, &people, cx))
                        .children(declined)
                        .when(mode == StageMode::Preview, |d| d.child(div().flex_1())),
                })
                .child(self.render_call_controls(
                    mode,
                    bar_place,
                    voice_room,
                    people.is_empty(),
                    cx,
                )),
            false => {
                let stage = match mode {
                    StageMode::Live => self.chat_place_by_right_click(stage, cx),
                    StageMode::Preview => stage,
                };
                // A screen reader has heard what's there now.
                let words = open.filter(|_| !window.is_a11y_active());
                let words = words.and_then(|_| self.stage_look.opening.words_go(&t));
                self.over_the_chat(stage, !fills, window, cx)
                    .children(words)
                    .p(Theme::space(4))
                    .gap(Theme::space(3))
                    .child(self.render_stage_tiles(
                        channel,
                        mode,
                        people.clone(),
                        shared,
                        ghosts,
                        cx,
                    ))
                    .children(declined.map(|line| div().flex().justify_center().child(line)))
                    .children(self.render_said())
                    .child(
                        div()
                            .flex()
                            .justify_center()
                            .when_some(open, |d, open| d.opacity(shown_on_stage(open)))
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
        let element = match around {
            Some((stage, open)) => self.closing_over(stage, element, open, channel, window, cx),
            None => element,
        };
        Some(element.into_any_element())
    }

    /// `stage`, `open` so much still, on its way back into `strip`. Whoever was on it goes along,
    /// for the eye only: nothing there can be pressed any more, and the strip can already.
    fn closing_over(
        &mut self,
        stage: Stateful<Div>,
        strip: Stateful<Div>,
        open: f32,
        channel: ChannelId,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // A screen reader has heard that it's closed.
        let tiles = (!window.is_a11y_active()).then(|| {
            let people = self.stage_look.opening.leaving();
            let mode = StageMode::Preview;
            self.render_stage_tiles(channel, mode, people, Vec::new(), Vec::new(), cx)
        });
        let over = div().absolute().top_0().left_0().right_0();
        self.over_the_chat(stage, true, window, cx)
            .p(Theme::space(4))
            .children(tiles)
            .child(div().absolute().inset_0().occlude())
            .child(over.child(strip.w_full().opacity(shown_in_strip(open))))
    }

    /// `stage`, as high as it's to be: all the room there is, or, `over` the chat, its share
    /// of the window, which its bottom edge is dragged to change and which is kept on this
    /// computer.
    fn over_the_chat(
        &mut self,
        stage: Stateful<Div>,
        over: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if !over {
            return stage.flex_1().min_h_0().relative();
        }
        let c = self.theme.colors;
        let tall = f32::from(window.viewport_size().height);
        let share = self.stage_look.share.unwrap_or(STAGE_SHARE);
        // The grab handle: a small bar at the bottom edge that shows it can be dragged, and
        // lights up under the pointer. The band is wider than the bar, so it's easy to catch.
        let edge = div()
            .id("stage-edge")
            .debug_selector(|| "stage-edge".into())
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
                    .group_hover("stage-edge", |s| s.bg(c.text)),
            );
        // What it asks for: it gives way to the chat's floor (`shell.rs`), which gives way in
        // turn once this is as short as it gets.
        let high = stage_height(share, tall);
        let stage = stage.flex_none().h(px(high)).min_h(px(STAGE_MIN));
        (self.stage_look.opening.sized(stage, high, tall))
            .flex_shrink(GIVES_WAY)
            .relative()
            .on_drag_move(
                cx.listener(|this, e: &DragMoveEvent<StageDrag>, window, cx| {
                    let wanted = f32::from(e.event.position.y - e.bounds.top());
                    let tall = f32::from(window.viewport_size().height);
                    this.drag_stage_to(stage_share(wanted, tall), cx);
                }),
            )
            .child(edge)
    }

    /// What's shared in `people`'s call, which is yours: screens and windows, then
    /// terminals, your own of each first, and the game you play there.
    fn shared_tiles_in(&self, people: &[VoiceStateDto]) -> Vec<TileId> {
        let shares = self.share_tiles_in(people).into_iter();
        let terminals = self.terminal_tiles_in(people).into_iter();
        let game = (self.client.voice_here()).and_then(|call| self.game_tile_in(call));
        (shares.map(|share| TileId::Share(share.id)))
            .chain(terminals.map(TileId::Terminal))
            .chain(game)
            .collect()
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
        let now = Instant::now();
        let rung_for = self.ring_clock.rung_for(channel, now);
        let declined = self.client.declined_in(channel);
        let again = self.client.rung_again_in(channel).into_iter();
        let again = again.map(|(user, at)| (user, now.saturating_duration_since(at)));
        let again: Vec<(UserId, Duration)> = again.collect();
        let elsewhere = |user| self.client.elsewhere(user, channel);
        ringing::ghosts(&others, &in_call, &declined, &again, rung_for, elsewhere)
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
        shared: Vec<TileId>,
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
        let live = mode == StageMode::Live;
        let tiles = self.standing(channel, live, people, shared, ghosts, cx);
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

    /// What has a tile, in the order they stand. In your own call (`live`) that's kept.
    fn standing(
        &mut self,
        channel: ChannelId,
        live: bool,
        people: Vec<VoiceStateDto>,
        shared: Vec<TileId>,
        ghosts: Vec<(UserId, Ghost)>,
        cx: &App,
    ) -> Vec<OnStage> {
        let listed = (shared.into_iter().map(OnStage::Shared))
            .chain(people.into_iter().map(OnStage::Person))
            .chain(
                ghosts
                    .into_iter()
                    .map(|(user, ghost)| OnStage::Ghost(user, ghost)),
            );
        let mut tiles: Vec<OnStage> = listed.collect();
        let ids: Vec<TileId> = match live {
            true => tiles.iter().map(OnStage::id).collect(),
            false => Vec::new(),
        };
        self.stage_look.keep_keys(&ids, cx);
        if live {
            let order = self.stage_look.in_order(channel, &ids);
            tiles.sort_by_key(|tile| order.iter().position(|at| *at == tile.id()));
        }
        tiles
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
        let ids: Vec<TileId> = tiles.iter().map(OnStage::id).collect();
        // While the stage opens they already stand as they will in all of it.
        let room = self.stage_look.opening.room(room);
        let bigger = |id: &TileId| live && self.stage_look.is_bigger(*id);
        let bigger: Vec<bool> = ids.iter().map(bigger).collect();
        let grid = Grid::fitting(room, &bigger, self.stage_look.columns);
        if !self.stage_look.carries_tile() {
            self.stage_look.columns = Some(grid.columns());
        }
        let sizes: Vec<TileSize> = (0..tiles.len()).map(|nth| grid.size(nth)).collect();
        if live {
            let columns = self.stage_look.columns;
            (self.stage_look).is_laid_out(LaidOut::Stage { room, columns }, &ids);
            // As they're drawn: with all of them bigger, none is.
            let sized = ids.iter().copied().zip(sizes.iter().copied());
            let larger = sized.filter(|(_, size)| *size != grid.cell()).collect();
            self.tiles_are(grid.cell(), larger, window, cx);
            let columns = self.stage_look.columns;
            // On its way none is whole in sight yet: what your share's tile says counts from then.
            let stands = !self.stage_look.opening.moves();
            let lay = |room| {
                let grid = Grid::fitting(room, &bigger, columns);
                let size = |nth| (stands && grid.fits()).then(|| grid.size(nth));
                (0..bigger.len()).map(size).collect()
            };
            self.tiles_laid_out(&ids, room, lay, window, cx);
        }
        let gliding = Gliding::default();
        let on_the_way = (0..tiles.len()).map(|nth| {
            let opening = &self.stage_look.opening;
            opening.tile(ids[nth], grid.place(nth), sizes[nth])
        });
        let on_the_way: Vec<_> = on_the_way.collect();
        let sizes: Vec<TileSize> = on_the_way.iter().map(|(_, size, _)| *size).collect();
        let drawn = self.render_tiles(tiles, &sizes, live, cx);
        let crowd = !grid.fits();
        let placed = tiles
            .iter()
            .zip(drawn)
            .enumerate()
            .map(|(nth, (tile, drawn))| {
                let ((left, top), _, seen) = on_the_way[nth];
                let drawn = match crowd {
                    true => in_view(tile.id().part("in-crowd"), drawn).into_any_element(),
                    false => drawn,
                };
                let placed = div().absolute().left(px(left)).top(px(top)).child(drawn);
                let placed = placed.when(seen < 1.0, |d| d.opacity(seen));
                gliding.row(tile.id().part("stage-place").into(), nth, placed)
            });
        let placed: Vec<_> = placed.collect();
        let scroll = self.stage_look.crowd_scroll.clone();
        let list = div()
            .when(crowd, |d| d.on_children_prepainted(follow(&scroll)))
            .id("stage-tiles")
            .debug_selector(|| "stage-tiles".into())
            .role(Role::List)
            .aria_label("In the call")
            .size_full();
        match grid.fits() {
            true => list
                .child(
                    self.takes_tiles(div().relative().size_full(), cx)
                        .child(gliding.top_mark())
                        .children(placed),
                )
                .into_any_element(),
            // A crowd that doesn't fit scrolls, from the top.
            false => list
                .child(
                    self.takes_tiles(div().relative().w_full().h(px(grid.height())), cx)
                        .child(gliding.top_mark())
                        .children(placed),
                )
                .scrolls_with(&scroll, &self.theme)
                .into_any_element(),
        }
    }

    /// Each of `tiles`, as big as `sizes` say. Those of your own call (`live`) can be moved.
    fn render_tiles(
        &mut self,
        tiles: &[OnStage],
        sizes: &[TileSize],
        live: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let cameras = self.drawn_cameras();
        // In your call, where the server passes round trips.
        let figures = self.call_figures.stage.clone();
        let drawn = tiles.iter().zip(sizes).map(|(tile, size)| {
            let drawn = match tile {
                OnStage::Shared(id) => self.render_shared_tile(*id, *size, cx),
                OnStage::Person(state) => {
                    self.render_person_tile(state, &cameras, figures.as_ref(), *size, cx)
                }
                OnStage::Ghost(user, ghost) => self.render_ghost_tile(*user, *ghost, *size, cx),
            };
            match live {
                true => self.movable(tile.id(), drawn, cx).into_any_element(),
                false => drawn,
            }
        });
        drawn.collect()
    }

    /// The tiles of your call's stage are `size` now, and some `larger`, each its own. What's
    /// sent and received for them follows: at once the first time, then once the size has
    /// rested, so that dragging the window's edge doesn't ask for another picture with every
    /// frame.
    fn tiles_are(
        &mut self,
        size: TileSize,
        larger: Vec<(TileId, TileSize)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let now = cx.background_executor().now();
        match self.stage_look.shown.see(size, larger, now) {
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
        cameras: &HashSet<UserId>,
        figures: Option<&StageFigures>,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let person = self.person_in_call(state.user_id);
        let level = self.speaking_level(state.user_id, cx);
        let mut label = self.describe_in_voice(&person.display_name, state, level.is_some());
        let connection = figures.and_then(|f| f.of(state.user_id));
        if let Some(sign) = connection.and_then(|connection| connection.sign) {
            label.push_str(&format!(", {}", sign.words()));
        }
        let signs = self.signs_of(state, connection);
        let out = crate::pop_out::Target::Person(state.user_id);
        if self.popped_out(out) {
            let on_it = self.render_person_label("tile", &person, signs, connection, None, size);
            let place = self.render_popped_out(out, &label, size, on_it, cx);
            return self.with_person_menu(place, &person, cx).into_any_element();
        }
        if cameras.contains(&state.user_id) {
            let on_it = self.render_person_label("camera", &person, signs, connection, None, size);
            return self.render_camera_tile(person, level, label, on_it, size, cx);
        }
        let tile = Tile {
            person,
            level,
            label,
            ghost: None,
            signs,
            connection,
        };
        let who = tile.person.id;
        let tile = self.render_face_tile(tile, size, cx);
        match self.stepped_in.has(who) {
            true => small_moves::stepping_in(tile, who),
            false => tile,
        }
    }

    /// `place`, where `person`'s tile was: a right-click or the Menu key opens their menu.
    fn with_person_menu(
        &self,
        place: gpui::Stateful<Div>,
        person: &UserDto,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let menu_for = person.clone();
        let place = place.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, press, window, cx| {
                cx.stop_propagation();
                let place = MenuPlace::Stage(menu_for.id);
                this.person_right_clicked(menu_for.clone(), place, press, window, cx)
            }),
        );
        self.face_with_menu_key(place, person, MenuPlace::Stage(person.id), cx)
    }

    /// What the label of `state`'s tile says after the name, in the order it does.
    fn signs_of(&self, state: &VoiceStateDto, connection: Option<Connection>) -> Vec<Sign> {
        let sharing = match (state.shares_a_screen(), state.terminal) {
            (true, _) => Some(Icon::Share),
            (false, Some(_)) => Some(Icon::Terminal),
            (false, None) => None,
        };
        let sound = self.sound_in_words(state.user_id).is_some();
        let volume = self.volume_in_words(state.user_id).map(|_| Sign::Volume);
        let connection = connection.and_then(|connection| connection.sign);
        (self.mark_in_call(state).map(Sign::Cut).into_iter())
            .chain(volume)
            .chain(self.aside_mark(state).map(|_| Sign::Aside))
            .chain(self.ask_mark(state).map(|_| Sign::Asking))
            .chain(sharing.map(Sign::Sharing))
            .chain(sound.then_some(Sign::Sound))
            .chain(connection.map(Sign::Connection))
            .collect()
    }

    /// The label of `person`'s tile, face or camera: the name, which never moves, then
    /// those of `signs` there's room for, then `why` they aren't in the call. A tile too
    /// small for a name has one sign, if any. `place` tells its parts from another tile's.
    fn render_person_label(
        &self,
        place: &'static str,
        person: &UserDto,
        signs: Vec<Sign>,
        connection: Option<Connection>,
        why: Option<&'static str>,
        size: TileSize,
    ) -> Option<Div> {
        let t = self.theme;
        let c = t.colors;
        let who = person.id;
        let high = sign_size(size);
        let cut_off = match who == self.client.user_id() {
            true => c.danger,
            false => c.muted,
        };
        let signs = signs::fitting(signs, size).into_iter();
        let mut signs = signs.filter_map(|sign| match sign {
            Sign::ComingIn => Some(coming_in(high, &t)),
            Sign::Declined => Some(came_to_nothing("declined", Icon::LeaveVoice, high, &t)),
            Sign::NoAnswer => Some(came_to_nothing("no-answer", Icon::Pending, high, &t)),
            Sign::Cut(mark) => Some(icon(mark, high, cut_off).into_any_element()),
            Sign::Volume => self.volume_sign(place, who, high),
            Sign::Aside => self.render_aside_sign(place, who, size, high),
            Sign::Asking => self.ask_sign_on_tile(place, who, high),
            Sign::Sharing(what) => Some(icon(what, high, c.muted).into_any_element()),
            Sign::Sound => {
                let sign = div().debug_selector(move || format!("{place}-sound-{who}"));
                let sign = sign.child(icon(Icon::Sounds, high, c.muted));
                Some(sign.flex_none().into_any_element())
            }
            Sign::Connection(_) => {
                call_delay::render_sign("connection", who, connection?, high, &t)
            }
        });
        if size.detail() == Detail::Sign {
            return signs.next().map(|sign| sign_corner(size, &t).child(sign));
        }
        let name = div()
            .debug_selector(move || format!("{place}-name-{who}"))
            .min_w_0()
            .truncate()
            .child(person.display_name.clone());
        let why = why.map(|why| {
            div()
                .flex_none()
                .font_weight(FontWeight::NORMAL)
                .text_color(c.muted)
                .child(why)
        });
        let label = tile_label(size, &t)
            .child(name)
            .children(signs)
            .children(why);
        Some(label.children(self.played_sign(place, who)))
    }

    /// The sign of `user`'s connection on what they share, beside its name.
    pub(crate) fn connection_sign(&self, place: &'static str, user: UserId) -> Option<AnyElement> {
        let connection = self.call_figures.stage.as_ref()?.of(user)?;
        call_delay::render_sign(place, user, connection, 12.0, &self.theme)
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
            person: person.clone(),
            level: None,
            label,
            ghost: Some(ghost),
            signs: match size.roomy() {
                // It says so in words.
                true => Vec::new(),
                false => ghost.sign().into_iter().collect(),
            },
            connection: None,
        };
        let tile = self.render_face_tile(tile, size, cx);
        self.with_ring_again(tile, person, ghost, size, cx)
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
        let why = tile.ghost.filter(|_| size.roomy()).map(Ghost::line);
        let label =
            self.render_person_label("tile", &tile.person, tile.signs, tile.connection, why, size);
        let sound = match tile.ghost {
            None => self.render_sound_on_tile(who, size, cx),
            Some(_) => Vec::new(),
        };
        let over =
            (tile.ghost.is_none()).then(|| self.over_picture(TileId::Person(who), Fit::Whole, cx));
        let [menu_for, tile_person] = [tile.person.clone(), tile.person.clone()];
        let element = div()
            .id(SharedString::from(format!("stage-{who}")))
            .map(|d| self.stage_look.with_keys(d, TileId::Person(who)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    cx.stop_propagation();
                    let place = MenuPlace::Stage(menu_for.id);
                    this.person_right_clicked(menu_for.clone(), place, press, window, cx)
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
            // The face stands clear of the label, and of a sound they share.
            .when(detail != Detail::Sign, |d| d.pb(px(LABEL_ROOM)))
            .when(size.roomy() && !sound.is_empty(), |d| {
                d.pt(px(crate::listen_together::strip_room(size)))
            })
            .overflow_hidden()
            .rounded(px(t.radius.md))
            .bg(c.panel)
            .border_1()
            .border_color(frame)
            .focus_visible(|s| s.border_color(c.focus_ring))
            .when(tile.ghost.is_some(), |d| d.opacity(0.55))
            .child(
                div()
                    .debug_selector(move || format!("face-{who}"))
                    .child(speaking_ring(picture, face, tile.level, ring)),
            )
            .children(over)
            .children(label)
            .children(sound);
        self.face_with_menu(element, &tile_person, MenuPlace::Stage(who), cx)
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
                let who = person.id;
                let place = MenuPlace::SmallFace(who);
                let element = div()
                    .id(SharedString::from(format!("strip-{who}")))
                    .debug_selector(move || format!("strip-{who}"))
                    .role(Role::Button)
                    .aria_label(SharedString::from(label))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, press, window, cx| {
                            cx.stop_propagation();
                            this.person_right_clicked(menu_for.clone(), place, press, window, cx)
                        }),
                    )
                    .relative()
                    .child(self.stage_look.place_in_strip(InStrip::Person(who)))
                    .m(px(1.0))
                    .border_2()
                    .rounded_full()
                    .border_color(gpui::transparent_black())
                    .focus_visible(|s| s.border_color(c.focus_ring))
                    .flex()
                    .items_center()
                    .gap(Theme::space(1))
                    .child(speaking_ring(picture, 28.0, level, ring))
                    .children(self.aside_sign("strip", state, 14.0))
                    .children(self.ask_sign("strip", state, 14.0))
                    .children(sign)
                    .children(self.played_sign("strip", state.user_id));
                self.face_with_menu(element, &person, place, cx)
                    .into_any_element()
            })
            .collect();
        let count = match people.len() {
            0 => self.nobody_shown(channel).to_owned(),
            1 => "1 in the call".to_owned(),
            n => format!("{n} in the call"),
        };
        self.stage_look.opening.says(Some(count.clone().into()));
        div()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .children(faces)
            .child(
                div()
                    .relative()
                    .child(self.stage_look.place_in_strip(InStrip::Words))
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
