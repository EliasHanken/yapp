//! Moving the tiles of your call where you want them, and making one bigger: by dragging,
//! with the keys, and from a tile's menu. Two tiles change places and nobody else moves; it
//! snaps, and what's kept is the order and the sizes, on this device, for each room
//! (`order.rs`). Where a move goes is worked out in `arrange.rs`.
//!
//! All of it is on what's round a tile ([`Shell::movable`]), so every kind of tile has it.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, CursorStyle, Div, DragMoveEvent,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Point, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_client_core::call::{ArrangedRooms, ArrangedTile, ShareId, TileKind};
use yapp_domain::ChannelId;
use yapp_protocol::share::ShareSlot;

use super::arrange::{LaidOut, Placed, Way};
use super::kinds::{Brings, Moves, Shown, TileAction, TileId};
use super::order::{Arrangement, Order};
use super::shared_tile::HIDDEN_FOR_YOU;
use super::tile_menu::MenuOf;
use super::{Detail, Standing};
use crate::keys;
use crate::pop_out::Target;
use crate::shell::Shell;
use crate::voice_host::{Carried, far};

/// A corner dragged past this many cells makes a tile bigger: halfway to two.
const HALFWAY: f32 = 1.5;
/// How big the corner to drag is.
const CORNER: f32 = 18.0;

/// What's kept of arranging between draws.
#[derive(Default)]
pub(super) struct Arranging {
    /// How the tiles were laid out when they were drawn last; none while they aren't.
    laid_out: Option<LaidOut>,
    /// Those tiles in their order, each with whether it's bigger, and where they stand. While
    /// one is dragged, as they were before.
    tiles: Vec<(TileId, bool)>,
    placed: Placed,
    /// The tile Tab goes to: the stage is one stop.
    at: Option<TileId>,
    /// Where a tile or its corner was pressed last.
    pressed: Point<Pixels>,
    drag: Option<Dragging>,
    /// Whose share you stopped watching last, and since when that one is on.
    left: Option<(ShareId, OffsetDateTime)>,
    /// What a screen reader says of the last change.
    said: SharedString,
    /// How you arranged each room.
    rooms: ArrangedRooms,
    /// The toast that offers to undo Tidy.
    untidy: Option<u64>,
}

impl Arranging {
    pub(super) fn new(rooms: ArrangedRooms) -> Self {
        Arranging {
            rooms,
            ..Default::default()
        }
    }
}

/// A tile, or its corner, as what's dragged.
#[derive(Clone, Copy)]
struct TileDrag {
    id: TileId,
    corner: bool,
}

/// The drag going on.
struct Dragging {
    what: TileDrag,
    start: Point<Pixels>,
    far: bool,
    to: Option<To>,
    /// What's drawn under the pointer: gone once it's let go, wherever that was.
    carried: WeakEntity<Carried>,
}

/// What letting go would do.
#[derive(Clone, Copy, PartialEq)]
enum To {
    PlaceOf(TileId),
    Bigger(bool),
}

impl From<ArrangedTile> for TileId {
    fn from(tile: ArrangedTile) -> TileId {
        match tile.kind {
            TileKind::Share => TileId::Share(tile.user.into()),
            TileKind::SecondShare => TileId::Share(ShareId::new(tile.user, ShareSlot::Second)),
            TileKind::Terminal => TileId::Terminal(tile.user),
            TileKind::Person => TileId::Person(tile.user),
        }
    }
}

fn arrangement(tiles: &[ArrangedTile]) -> Arrangement {
    let mut away: Vec<&ArrangedTile> = tiles.iter().filter(|tile| tile.away > 0).collect();
    away.sort_by_key(|tile| std::cmp::Reverse(tile.away));
    Arrangement {
        away: away.into_iter().map(|tile| (*tile).into()).collect(),
        tiles: tiles.iter().map(|tile| (*tile).into()).collect(),
        bigger: (tiles.iter().filter(|tile| tile.bigger))
            .map(|tile| (*tile).into())
            .collect(),
    }
}

fn to_keep(arranged: &Arrangement) -> Vec<ArrangedTile> {
    // The last of them went last.
    let away = |id: &TileId| arranged.away.iter().rev().position(|tile| tile == id);
    let tile = |id: &TileId| {
        Some(ArrangedTile {
            kind: match id {
                TileId::Share(share) if share.slot.is_second() => TileKind::SecondShare,
                TileId::Share(_) => TileKind::Share,
                TileId::Terminal(_) => TileKind::Terminal,
                TileId::Person(_) => TileKind::Person,
                // It ends with the app, and an older YAPP couldn't read the rest with it.
                TileId::Game(_) => return None,
            },
            user: id.whose(),
            bigger: arranged.bigger.contains(id),
            away: away(id).map_or(0, |nth| nth as u32 + 1),
        })
    };
    arranged.tiles.iter().filter_map(tile).collect()
}

impl Standing {
    /// The tiles of `call`, which lists them as `now`, in the order they're drawn: yours,
    /// with what's dragged where it would go.
    pub(super) fn in_order(&mut self, call: ChannelId, now: &[TileId]) -> Vec<TileId> {
        if self.order.call() != Some(call) {
            let kept = self.arranging.rooms.of(call).map(arrangement);
            self.order.begin(call, kept);
        }
        let mut tiles = self.order.follow(call, now);
        if let Some((what, To::PlaceOf(other))) = self.arranging.dragged() {
            let at = |id| tiles.iter().position(|tile| *tile == id);
            if let (Some(one), Some(other)) = (at(what.id), at(other)) {
                tiles.swap(one, other);
            }
        }
        tiles
    }

    /// Whether `id` is drawn bigger than the others.
    pub(super) fn is_bigger(&self, id: TileId) -> bool {
        match self.arranging.dragged() {
            Some((what, To::Bigger(bigger))) if what.id == id => bigger,
            _ => self.order.is_bigger(id),
        }
    }

    /// Whether you arranged the tiles of your call.
    pub(crate) fn is_arranged(&self) -> bool {
        self.order.is_arranged()
    }

    /// Have a screen reader say `words`, once; nothing to say if there are none.
    pub(super) fn say(&mut self, words: String) {
        self.arranging.said = words.into();
    }

    /// Whether a tile is being dragged, for Escape to call off.
    pub(crate) fn carries_tile(&self) -> bool {
        self.arranging.carried().is_some()
    }

    pub(crate) fn put_tile_back(&mut self) {
        self.arranging.drag = None;
    }

    /// Nothing of your call is drawn, as far as is known yet.
    pub(super) fn not_laid_out(&mut self) {
        self.arranging.laid_out = None;
        self.arranging.tiles.clear();
        self.arranging.placed = Placed::default();
    }

    /// `tiles` are drawn as `laid_out`, in the order of [`Self::in_order`].
    pub(super) fn is_laid_out(&mut self, laid_out: LaidOut, tiles: &[TileId]) {
        let mut tiles: Vec<(TileId, bool)> = (tiles.iter())
            .map(|id| (*id, self.order.is_bigger(*id)))
            .collect();
        // Before the drag: what's under the pointer mustn't change with what it does.
        if let Some((what, To::PlaceOf(other))) = self.arranging.dragged() {
            let at = |id| tiles.iter().position(|(tile, _)| *tile == id);
            if let (Some(one), Some(other)) = (at(what.id), at(other)) {
                tiles.swap(one, other);
            }
        }
        let on = &mut self.arranging;
        on.placed = laid_out.place(&tiles);
        on.laid_out = Some(laid_out);
        on.tiles = tiles;
    }

    /// The keys are on a tile: that's where Tab goes from now on.
    pub(super) fn follow_keys(&mut self, window: &Window, cx: &App) {
        let on = window.focused(cx).and_then(|keys| self.tile_with(&keys));
        if on.is_some() {
            self.arranging.at = on;
        }
    }

    /// Whether Tab goes to `id`, and from there to its buttons: the tile the keys were on
    /// last, or else the first.
    pub(crate) fn is_stop(&self, id: TileId) -> bool {
        let on = &self.arranging;
        let is_there = |at: &TileId| on.tiles.iter().any(|(tile, _)| tile == at);
        let first = || on.placed.ends().map(|(first, _)| first);
        match on.at.filter(is_there).or_else(first) {
            Some(at) => at == id,
            // Not your call: each is a stop of its own.
            None => true,
        }
    }

    /// Whether `id` has a tile now.
    pub(super) fn has_tile(&self, id: TileId) -> bool {
        self.arranging.tiles.iter().any(|(tile, _)| *tile == id)
    }

    /// Whether `id` is bigger, where it could be the other: on the stage, beside others.
    pub(super) fn size_to_change(&self, id: TileId) -> Option<bool> {
        let on = &self.arranging;
        let stage = matches!(on.laid_out, Some(LaidOut::Stage { .. }));
        (stage && on.tiles.len() > 1 && self.has_tile(id)).then(|| self.order.is_bigger(id))
    }

    /// Where `id` can go, if anywhere. Trying each way is only for an `open` menu, not for
    /// every tile that's drawn: until then it's where others stand.
    pub(super) fn moves(&self, id: TileId, open: bool) -> Option<Moves> {
        let on = &self.arranging;
        let goes = |way| match on.laid_out {
            Some(laid_out) if open => laid_out.step(&on.tiles, id, way).is_some(),
            _ => on.placed.next(id, way).is_some(),
        };
        let moves = Moves {
            ways: Way::ALL.map(goes),
            tidy: self.is_arranged() && self.has_tile(id),
        };
        (moves.tidy || moves.ways.contains(&true)).then_some(moves)
    }
}

impl Arranging {
    fn carried(&self) -> Option<&Dragging> {
        let drag = self.drag.as_ref()?;
        drag.carried.upgrade().is_some().then_some(drag)
    }

    /// What's dragged, and what letting go would do.
    fn dragged(&self) -> Option<(TileDrag, To)> {
        let drag = self.carried()?;
        Some((drag.what, drag.to?))
    }

    /// What `what` does with the pointer at `at`, from the left and top of the tiles.
    fn to(&self, what: TileDrag, at: (f32, f32)) -> Option<To> {
        if !what.corner {
            let other = self.placed.under(at).filter(|other| *other != what.id);
            return other.map(To::PlaceOf);
        }
        let spot = self.placed.spot(what.id)?;
        let is_bigger = self.tiles.contains(&(what.id, true));
        let cells = if is_bigger { 2.0 } else { 1.0 };
        let wide = (at.0 - spot.left) / spot.size.width * cells;
        let high = (at.1 - spot.top) / spot.size.height * cells;
        Some(To::Bigger((wide + high) / 2.0 > HALFWAY))
    }
}

impl Shell {
    /// What can be done with where the tile `id` stands, for a menu that's open on it.
    pub(crate) fn arranges(&self, id: TileId) -> Vec<TileAction> {
        let bigger = self.stage_look.size_to_change(id);
        let bigger = bigger.map(|bigger| TileAction::Bigger(!bigger));
        let moves = self.stage_look.moves(id, true).map(TileAction::Moves);
        bigger.into_iter().chain(moves).collect()
    }

    /// `drawn`, the tile `id` of your call: it's dragged to another place, its corner makes
    /// it bigger, and while it has the keys they move it.
    pub(super) fn movable(
        &self,
        id: TileId,
        drawn: AnyElement,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let c = self.theme.colors;
        let dragged = self.stage_look.arranging.dragged();
        let dragged = dragged.is_some_and(|(what, _)| what.id == id);
        let place = div()
            .id(id.part("movable"))
            .group(id.part("movable"))
            .relative()
            .on_key_down(
                cx.listener(move |this, press, window, cx| this.tile_keyed(id, press, window, cx)),
            )
            .child(drawn)
            // Where it would be: what's under the pointer is its name.
            .when(dragged, |d| {
                d.child(
                    div()
                        .debug_selector(|| "dragged-tile".into())
                        .absolute()
                        .inset_0()
                        .rounded(px(self.theme.radius.md))
                        .border_2()
                        .border_color(c.accent)
                        .bg(c.bg.opacity(0.35)),
                )
            })
            .children(self.render_size_corner(id, cx));
        self.picks_up_tile(place, TileDrag { id, corner: false }, cx)
    }

    fn picks_up_tile(
        &self,
        place: Stateful<Div>,
        what: TileDrag,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let shell = cx.weak_entity();
        let place = place.on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, press: &MouseDownEvent, _, _| {
                this.stage_look.arranging.pressed = press.position;
            }),
        );
        place.on_drag(what, move |what, _, _, cx| {
            let what = *what;
            let carried = shell.update(cx, |this, cx| {
                let name = this.tile_name(what.id);
                let carried = cx.new(|_| Carried::named(name, this.theme));
                this.stage_look.arranging.drag = Some(Dragging {
                    what,
                    // Not where the pointer is by now: a quick one is far already.
                    start: this.stage_look.arranging.pressed,
                    far: false,
                    to: None,
                    carried: carried.downgrade(),
                });
                carried
            });
            carried.unwrap_or_else(|_| cx.new(|_| Carried::nobody()))
        })
    }

    /// The corner that makes a tile bigger, or as the others again: dragged, or pressed. It
    /// shows under the pointer.
    fn render_size_corner(&self, id: TileId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bigger = self.stage_look.size_to_change(id)?;
        let size = self.stage_look.arranging.placed.spot(id)?.size;
        if size.detail() == Detail::Sign {
            return None;
        }
        let c = self.theme.colors;
        let corner = div()
            .id(id.part("corner"))
            .debug_selector(move || id.part("corner").to_string())
            .absolute()
            .right_0()
            .bottom_0()
            .size(px(CORNER))
            .p(px(4.0))
            // A press is for it, not for the tile under it. The tile stays under the pointer
            // all the same, or the corner would go as soon as it's reached.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .cursor(CursorStyle::ResizeUpLeftDownRight)
            .invisible()
            .group_hover(id.part("movable"), |s| s.visible())
            .child(
                div()
                    .size_full()
                    .border_r_2()
                    .border_b_2()
                    .rounded_br(px(3.0))
                    .border_color(c.text),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.make_tile_bigger(id, !bigger, cx)));
        let corner = self.picks_up_tile(corner, TileDrag { id, corner: true }, cx);
        Some(corner.into_any_element())
    }

    /// `tiles`, which holds all of them where they stand: it follows what's dragged, and is
    /// where it's let go.
    pub(super) fn takes_tiles(&self, tiles: Div, cx: &mut Context<Self>) -> Div {
        tiles
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<TileDrag>, _, cx| {
                let at = e.event.position;
                let on = &mut this.stage_look.arranging;
                let Some(drag) = &mut on.drag else { return };
                drag.far |= far(drag.start, at);
                let (what, went_far) = (drag.what, drag.far);
                let from = at - e.bounds.origin;
                let to = on.to(what, (from.x.into(), from.y.into()));
                let to = to.filter(|_| went_far);
                if let Some(drag) = &mut on.drag
                    && drag.to != to
                {
                    drag.to = to;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, _: &TileDrag, window, cx| this.let_tile_go(window, cx)))
    }

    fn let_tile_go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.stage_look.arranging.drag.take() else {
            return;
        };
        cx.notify();
        let went_far = drag.far || far(drag.start, window.mouse_position());
        let id = drag.what.id;
        match drag.to {
            Some(To::PlaceOf(other)) => self.swap_tiles(id, other, cx),
            Some(To::Bigger(bigger)) => self.make_tile_bigger(id, bigger, cx),
            None if went_far => {}
            // A press that slipped a little is still a press.
            None if drag.what.corner => {
                let bigger = self.stage_look.order.is_bigger(id);
                self.make_tile_bigger(id, !bigger, cx)
            }
            None => {
                let out = match id {
                    TileId::Person(user) => Some(Target::Person(user)),
                    TileId::Share(share) => Some(Target::Share(share)),
                    TileId::Terminal(_) | TileId::Game(_) => None,
                };
                if let Some(out) = out.filter(|out| self.popped_out(*out)) {
                    // The place of one that's popped out is its Put back where it's too small
                    // for the button, and else nothing to press.
                    let spot = self.stage_look.arranging.placed.spot(id);
                    if spot.is_some_and(|spot| spot.size.detail() == Detail::Sign) {
                        self.put_tile_back(out, cx)
                    }
                } else if let Some(tile) = self.brings(id) {
                    if self.asks_first(&tile) {
                        let (of, at) = (MenuOf::tile(&tile), window.mouse_position());
                        (self.tile_menu).button_clicked_at(of, at, Some(drag.start), window, cx)
                    } else if let Some((action, _)) = tile.press() {
                        self.tile_does(id, action, window, cx)
                    }
                }
            }
        }
    }

    /// A key while the tile `id` has them, and nothing in it.
    fn tile_keyed(
        &mut self,
        id: TileId,
        press: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on = window
            .focused(cx)
            .and_then(|on| self.stage_look.tile_with(&on));
        let held = press.keystroke.modifiers;
        if on != Some(id) || held.platform || held.control || held.alt || held.function {
            return;
        }
        let key = press.keystroke.key.as_str();
        let way = match key {
            "left" => Some(Way::Left),
            "right" => Some(Way::Right),
            "up" => Some(Way::Up),
            "down" => Some(Way::Down),
            _ => None,
        };
        match (key, way) {
            (_, Some(way)) if held.shift => self.move_tile(id, way, cx),
            (_, Some(way)) => {
                if let Some(next) = self.stage_look.arranging.placed.next(id, way) {
                    self.keys_to_tile(next, window, cx)
                }
            }
            (key, _) if keys::STAGE_BIGGER.is(key) => self.make_tile_bigger(id, true, cx),
            (key, _) if keys::STAGE_AS_OTHERS.is(key) => self.make_tile_bigger(id, false, cx),
            (_, _) if held.shift => return,
            ("home" | "end", _) => {
                let ends = self.stage_look.arranging.placed.ends();
                if let Some((first, last)) = ends {
                    let to = if key == "home" { first } else { last };
                    self.keys_to_tile(to, window, cx)
                }
            }
            (key, _) if keys::STAGE_HIDE.is(key) => self.hide_or_show_tile(id, window, cx),
            (key, _) if keys::STAGE_TIDY.is(key) => self.tidy_tiles(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The keys go to the tile `id`, as the arrows take them there.
    pub(crate) fn keys_to_tile(&mut self, id: TileId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(keys) = self.stage_look.keys.get(&id).cloned() {
            self.stage_look.arranging.at = Some(id);
            self.stage_look.arranging.said = SharedString::default();
            window.focus(&keys, cx);
            cx.notify();
        }
    }

    /// What's shared is put away or not watched, or the other way round.
    fn hide_or_show_tile(&mut self, id: TileId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tile) = self.brings(id) else { return };
        let mut rows = tile.rows().into_iter().flatten();
        let action = match (tile.shown, id) {
            // Its place has a menu of its own.
            (Shown::Out, TileId::Share(_)) => Some(TileAction::StopWatching),
            _ => rows.find(|action| {
                use TileAction::{Hide, Show, StopWatching, Watch};
                matches!(action, Hide | Show | StopWatching | Watch)
            }),
        };
        if let Some(action) = action {
            match (action, id) {
                // Never opened: nothing on the tile may have said that others will see it.
                (TileAction::Watch, TileId::Share(share))
                    if self.asks_first(&tile) && !self.watched_just_now(share) =>
                {
                    self.tile_menu.keyed(MenuOf::tile(&tile), window, cx);
                    cx.notify();
                }
                // Back where it was: on its tile, and the keys stay here.
                (TileAction::Watch, TileId::Terminal(user)) => {
                    self.watch_terminal(user, cx);
                }
                _ => self.tile_does(id, action, window, cx),
            }
            self.stage_look.arranging.said = match action {
                TileAction::Hide => format!("{}. {HIDDEN_FOR_YOU}", tile.name).into(),
                _ => SharedString::default(),
            };
        }
    }

    /// Whether `tile`, as it's drawn, has no room to say that your name will show.
    fn asks_first(&self, tile: &Brings) -> bool {
        let spot = self.stage_look.arranging.placed.spot(tile.id);
        match spot {
            Some(spot) => tile.asks_in_its_menu(spot.size),
            None => tile.asks_for_your_name(),
        }
    }

    /// Since when `share` is on in your call, if it is.
    fn shares_since(&self, share: ShareId) -> Option<OffsetDateTime> {
        let seats = self.client.voice_in(self.client.voice_here()?);
        let seat = seats.into_iter().find(|seat| seat.user_id == share.user)?;
        Some(seat.share(share.slot)?.since)
    }

    /// You stop watching `share`.
    pub(crate) fn leaves_share(&mut self, share: ShareId) {
        let since = self.shares_since(share);
        self.stage_look.arranging.left = since.map(|since| (share, since));
    }

    /// `share`, as it's on now, is the one you stopped watching last.
    fn watched_just_now(&self, share: ShareId) -> bool {
        let left = self.stage_look.arranging.left;
        left.is_some_and(|(of, since)| of == share && self.shares_since(share) == Some(since))
    }

    /// The tile `id` changes places with the one that `way`.
    pub(super) fn move_tile(&mut self, id: TileId, way: Way, cx: &mut Context<Self>) {
        let on = &self.stage_look.arranging;
        let other = (on.laid_out).and_then(|laid_out| laid_out.step(&on.tiles, id, way));
        match other {
            Some(other) => self.swap_tiles(id, other, cx),
            None => {
                self.say_where(id);
                let on = &mut self.stage_look.arranging;
                on.said = format!("{} It can't go further {}.", on.said, way.said()).into();
            }
        }
        cx.notify();
    }

    fn swap_tiles(&mut self, id: TileId, other: TileId, cx: &mut Context<Self>) {
        self.stage_look.order.swap(id, other);
        self.keep_tidy();
        self.tiles_rearranged(Some(id), cx);
    }

    /// The tile `id` takes two by two places from now on, or one as the others.
    pub(super) fn make_tile_bigger(&mut self, id: TileId, bigger: bool, cx: &mut Context<Self>) {
        if self.stage_look.size_to_change(id).is_some() {
            let is_new = self.stage_look.order.is_bigger(id) != bigger;
            self.stage_look.order.make_bigger(id, bigger);
            if is_new {
                self.keep_tidy();
            }
            self.tiles_rearranged(Some(id), cx);
        }
    }

    /// All the tiles as at the start; Undo has them as you did.
    pub(crate) fn tidy_tiles(&mut self, cx: &mut Context<Self>) {
        let Some(had) = self.stage_look.order.tidy() else {
            return;
        };
        self.tiles_rearranged(None, cx);
        let undo = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            this.untidy_tiles(had.clone(), cx)
        };
        self.show_toast("The tiles stand as at the start", Some(Rc::new(undo)), cx);
        self.stage_look.arranging.untidy = self.toasts.id();
    }

    /// You moved something since Tidy, which undoing that would lose: it's not offered any
    /// more.
    fn keep_tidy(&mut self) {
        if let Some(offer) = self.stage_look.arranging.untidy.take() {
            self.toasts.take_back(offer);
        }
    }

    /// The tiles as you `had` them: now, or the next time you're in that room.
    fn untidy_tiles(&mut self, had: Order, cx: &mut Context<Self>) {
        if self.stage_look.order.call() == had.call() {
            self.stage_look.order.put_back(had);
            return self.tiles_rearranged(None, cx);
        }
        let room = had.call().filter(|call| self.keeps_tiles_of(*call));
        match room.zip(had.yours()) {
            Some((room, yours)) => {
                let rooms = &mut self.stage_look.arranging.rooms;
                rooms.keep(room, Some(to_keep(yours)));
                self.client.keep_arranged_rooms(rooms);
            }
            None => self.show_toast("How the tiles stood went with the call", None, cx),
        }
    }

    /// The order or the sizes changed: they're kept, and it's said where `about` is now.
    fn tiles_rearranged(&mut self, about: Option<TileId>, cx: &mut Context<Self>) {
        cx.notify();
        let Some(call) = self.stage_look.order.call() else {
            return;
        };
        if self.keeps_tiles_of(call) {
            let yours = self.stage_look.order.yours().map(to_keep);
            self.stage_look.arranging.rooms.keep(call, yours);
            (self.client).keep_arranged_rooms(&self.stage_look.arranging.rooms);
        }
        self.stage_look.arranging.said = SharedString::default();
        // Tidied, or put back: the next draw knows how the call lists them.
        let Some(id) = about else { return };
        // As they stand from now on, before they're drawn so.
        let now: Vec<TileId> = (self.stage_look.arranging.tiles.iter())
            .map(|(id, _)| *id)
            .collect();
        let now = self.stage_look.order.follow(call, &now);
        if let Some(laid_out) = self.stage_look.arranging.laid_out {
            self.stage_look.is_laid_out(laid_out, &now);
        }
        self.say_where(id);
    }

    /// Whether how `call`'s tiles stand outlasts it: a room that's there tomorrow.
    fn keeps_tiles_of(&self, call: ChannelId) -> bool {
        let mut channels = self.workspaces.iter().flat_map(|w| w.channels.iter());
        channels.any(|channel| channel.id == call) && !self.client.was_room(call)
    }

    /// "Bo's screen, place 2 of 5, bigger, next to Mira and Tove."
    fn say_where(&mut self, id: TileId) {
        let on = &self.stage_look.arranging;
        let Some((nth, count)) = on.placed.number(id) else {
            return;
        };
        let bigger = match self.stage_look.size_to_change(id) {
            Some(true) if on.placed.is_larger(id) => ", bigger",
            Some(true) => ", as big as the others",
            _ => "",
        };
        let sides = [Way::Left, Way::Right].map(|way| on.placed.next(id, way));
        let beside: Vec<String> = (sides.into_iter().flatten())
            .map(|other| self.tile_name(other))
            .collect();
        let beside = match beside.is_empty() {
            true => String::new(),
            false => format!(", next to {}", beside.join(" and ")),
        };
        let name = self.tile_name(id);
        let said = format!("{name}, place {nth} of {count}{bigger}{beside}.");
        self.stage_look.arranging.said = said.into();
    }

    fn tile_name(&self, id: TileId) -> String {
        match self.brings(id) {
            Some(tile) => tile.name,
            None => self.name_in_call(id.whose()),
        }
    }

    /// What a screen reader is told of a change nobody hears otherwise.
    pub(super) fn render_said(&self) -> Option<impl IntoElement + use<>> {
        let said = self.stage_look.arranging.said.clone();
        (!said.is_empty()).then(|| {
            div()
                .id("tile-said")
                .role(Role::Status)
                .aria_label(said)
                .absolute()
                .size(px(1.0))
        })
    }
}

#[cfg(test)]
pub(super) mod shell_tests;
