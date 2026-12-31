//! The menu of what's shared in your call, a screen or a terminal, on its tile and where it's
//! large: what its buttons do and the rest, in words. By a right-click, the Menu key or ⇧F10,
//! and the tile's More. It's the shared [`ContextMenu`]; which rows it has is worked out in
//! `kinds.rs`. A face and a camera have their person's menu, with their tile's rows first.

use gpui::{
    AnyElement, ClickEvent, Context, Div, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Stateful, Styled as _, Window, div, px,
};

use super::arrange::Way;
use super::kinds::{Brings, Kind, Moves, Shown, TileAction, TileId};
use crate::icons::Icon;
use crate::keys;
use crate::person_menu::MenuPlace;
use crate::pop_out::Target;
use crate::popover::pressed_at;
use crate::profile_card::Opener;
use crate::share_volume;
use crate::shell::Shell;
use crate::thrown;
use crate::ui::menu::{ContextMenu, Edge, Menu, MenuEvent, MenuItem, ShowMenu};
use crate::watch_and_talk::chat_place;

/// Whose menu is open, and what of the tile it went by: once that changes, what the menu
/// said is no longer so, and it closes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MenuOf {
    id: TileId,
    shown: Shown,
    /// Whose sound it could send. You share something else, and its row would send that.
    sound: Option<String>,
}

impl MenuOf {
    pub(super) fn is_of(&self, id: TileId) -> bool {
        self.id == id
    }

    pub(crate) fn tile(tile: &Brings) -> MenuOf {
        MenuOf {
            id: tile.id,
            shown: tile.shown,
            sound: tile.sound.as_ref().map(|sound| sound.what.clone()),
        }
    }
}

pub(crate) type TileMenu = ContextMenu<MenuOf>;

/// Room for what there is to know, in sentences.
const MENU_WIDE: f32 = 300.0;

/// Under the bar of what fills the main area, where its menu hangs.
const UNDER_THE_BAR: f32 = 40.0;

fn way_named(way: Way) -> (Icon, &'static str) {
    match way {
        Way::Left => (Icon::Previous, "Left"),
        Way::Right => (Icon::Disclose, "Right"),
        Way::Up => (Icon::Fold, "Up"),
        Way::Down => (Icon::Unfold, "Down"),
    }
}

/// What `action` is called, on a button and in a menu alike.
pub(crate) fn named(action: TileAction) -> (Icon, &'static str) {
    match action {
        TileAction::Watch => (Icon::Show, "Watch"),
        TileAction::Show => (Icon::Show, "Show"),
        TileAction::Large => (Icon::Enlarge, "Enlarge"),
        TileAction::Back => (Icon::Shrink, "Back to the call"),
        TileAction::PopOut => (Icon::OpenExternally, "Pop out"),
        TileAction::Bigger(true) => (Icon::ZoomIn, "Bigger"),
        TileAction::Bigger(false) => (Icon::ZoomOut, "As the others"),
        TileAction::Moves(_) => (Icon::Move, "Move the tile"),
        TileAction::Move(way) => way_named(way),
        TileAction::Reactions => (Icon::Emoji, "Throw a reaction"),
        TileAction::Throw(nth) => (
            Icon::Emoji,
            thrown::offered().nth(nth).map_or("", |(_, name)| name),
        ),
        TileAction::Tidy => (Icon::Tidy, "Tidy"),
        TileAction::OnlyThis => (Icon::FullScreen, "Only the picture"),
        TileAction::TheRestToo => (Icon::LeaveFullScreen, "Show everything"),
        TileAction::Hide => (Icon::Hide, "Hide for me"),
        TileAction::Sound(_) => (Icon::Voice, "Send its sound too"),
        TileAction::Volume(_) => (Icon::Voice, "Its sound"),
        TileAction::Quieter(_) => (Icon::Quieter, share_volume::QUIETER),
        TileAction::Message => (Icon::Message, "Message"),
        TileAction::ViewProfile => (Icon::Profile, "View profile"),
        TileAction::StopWatching => (Icon::StopWatching, "Stop watching"),
        TileAction::Switch => (crate::share::SWITCH_ICON, crate::share::SWITCH),
        TileAction::ShareAnother => (Icon::Share, crate::share::ANOTHER),
        TileAction::CallOff => (Icon::Close, "Cancel"),
        TileAction::StopSharing => (Icon::StopSharing, "Stop sharing"),
        TileAction::Chat(place) => (Icon::Message, chat_place::named(place)),
        TileAction::LetKnow => (Icon::Profile, "Let it know me…"),
        TileAction::Forget => (Icon::Delete, crate::games::knowing::FORGET),
        TileAction::Leave => (Icon::SignOut, "Leave"),
        TileAction::Close => (Icon::Close, "Close"),
    }
}

/// The same for popping out `tile`: not watched yet, that opens it.
pub(crate) fn pop_out_named(tile: &Brings) -> (Icon, &'static str) {
    let (glyph, label) = named(TileAction::PopOut);
    match (tile.shown, tile.kind) {
        (Shown::Closed, Kind::Share) => (glyph, "Watch and pop out"),
        _ => (glyph, label),
    }
}

/// `action`'s row in a menu, which then hears what `chosen` makes of it.
pub(crate) fn item<A: Clone + PartialEq + 'static>(
    action: TileAction,
    chosen: fn(TileAction) -> A,
) -> MenuItem<A> {
    let (glyph, label) = named(action);
    let row = MenuItem::new(chosen(action), label).icon(glyph);
    match action {
        TileAction::Bigger(true) => row.shortcut(keys::STAGE_BIGGER.shown()),
        TileAction::Bigger(false) => row.shortcut(keys::STAGE_AS_OTHERS.shown()),
        TileAction::Moves(moves) => row.submenu(where_to(moves, chosen)),
        TileAction::Reactions => row.submenu(reactions(chosen)),
        TileAction::Move(way) => row.shortcut(keys::STAGE_MOVE.nth(way as usize)),
        TileAction::Tidy => row.shortcut(keys::STAGE_TIDY.shown()),
        TileAction::Switch => row.shortcut(keys::SWITCH_SHARE.shown()),
        TileAction::Back => row.shortcut(keys::CLOSE.shown()),
        TileAction::OnlyThis | TileAction::TheRestToo => row.shortcut(keys::ONLY_PICTURE.shown()),
        TileAction::StopSharing | TileAction::Forget => row.danger(),
        _ => row,
    }
}

/// The reactions to throw at a tile.
fn reactions<A: Clone + PartialEq + 'static>(chosen: fn(TileAction) -> A) -> Menu<A> {
    let menu = Menu::new("throw-reaction", "Throw a reaction");
    let offered = thrown::offered().enumerate();
    offered.fold(menu, |menu, (nth, (emoji, name))| {
        menu.item(MenuItem::new(chosen(TileAction::Throw(nth)), name).lead(emoji))
    })
}

/// Where a tile can go, and all of them back.
fn where_to<A: Clone + PartialEq + 'static>(moves: Moves, chosen: fn(TileAction) -> A) -> Menu<A> {
    let ways = Way::ALL.into_iter().zip(moves.ways);
    let ways = ways.filter(|(_, there)| *there).map(|(way, _)| way);
    let menu = ways.fold(Menu::new("move-tile", "Move"), |menu, way| {
        menu.item(item(TileAction::Move(way), chosen))
    });
    match moves.tidy {
        true => menu.separator().item(item(TileAction::Tidy, chosen)),
        false => menu,
    }
}

/// The same in the menu of `tile`, which has better words for some.
fn item_of(tile: &Brings, action: TileAction) -> MenuItem<TileAction> {
    let (glyph, _) = named(action);
    match (action, &tile.sound) {
        (TileAction::PopOut, _) => {
            let (glyph, label) = pop_out_named(tile);
            (MenuItem::new(action, label).icon(glyph)).enabled(tile.pops_out)
        }
        (TileAction::ShareAnother, _) => match tile.another {
            Some(another) => another.row(action),
            None => item(action, |action| action),
        },
        // Whose sound it is: it can be more than you think.
        (TileAction::Sound(on), Some(sound)) => MenuItem::new(action, sound.in_menu())
            .icon(glyph)
            .checked(!on),
        (TileAction::OnlyThis, _) if tile.kind == Kind::Terminal => {
            MenuItem::new(action, "Only the terminal")
                .icon(glyph)
                .shortcut(keys::ONLY_PICTURE.shown())
        }
        // Not into a call: it may be in a channel without one.
        (TileAction::Back, _) if tile.kind == Kind::Game => {
            let row = MenuItem::new(action, "Put away").icon(glyph);
            match tile.alone {
                true => row,
                false => row.shortcut(keys::CLOSE.shown()),
            }
        }
        (TileAction::Chat(place), _) => {
            let now = tile.game.and_then(|game| game.chat);
            item(action, |action| action).checked(now == Some(place))
        }
        // Escape brings the rest back first.
        (TileAction::Back, _) if tile.alone => {
            let (glyph, label) = named(action);
            MenuItem::new(action, label).icon(glyph)
        }
        _ => item(action, |action| action),
    }
}

/// The menu of `tile`.
fn menu(tile: &Brings, notes: Vec<String>, muted: gpui::Hsla) -> Menu<TileAction> {
    let mut menu = Menu::new("tile-menu", tile.name.clone());
    if !notes.is_empty() || tile.stays_in.is_some() {
        menu = menu.width(MENU_WIDE);
    }
    for (i, group) in tile.rows().into_iter().enumerate() {
        if i > 0 {
            menu = menu.separator();
        }
        // All there is to know of yours, over what ends it.
        if group.contains(&TileAction::StopSharing) {
            let notes = notes.iter();
            menu = notes.fold(menu, |menu, note| menu.note(note.clone(), muted));
        }
        for action in group {
            // What a tile has no room for: before you watch, that your name will show; and
            // everyone by name.
            let says = match action {
                TileAction::Watch => tile.described(),
                TileAction::StopWatching => tile.watched_by.as_ref().map(|by| by.words(None)),
                TileAction::PopOut => tile.stays_in.map(|stays| stays.why.to_owned()),
                _ => None,
            };
            if let Some(words) = says {
                menu = menu.note(words, muted);
            }
            menu = match action {
                TileAction::Volume(volume) => {
                    menu.slider(share_volume::slider(volume, TileAction::Volume))
                }
                TileAction::Quieter(on) => menu.item(share_volume::quieter_item(on, action)),
                _ => menu.item(item_of(tile, action)),
            };
        }
    }
    menu
}

impl Shell {
    /// `drawn`, the tile that brings `tile`, with its menu.
    pub(super) fn with_tile_menu(
        &self,
        drawn: Stateful<Div>,
        tile: &Brings,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if tile.rows().is_empty() {
            return drawn;
        }
        // Its More button draws the one it opens (`shared_tile.rs`).
        let menu = match self.tile_menu.opener() {
            Some(crate::ui::menu::Opener::Button) => None,
            _ => self.render_tile_menu(tile, cx),
        };
        self.opens_tile_menu(drawn, tile, cx).children(menu)
    }

    /// `view`, what fills the main area with `tile`, with its menu.
    pub(crate) fn large_with_menu(
        &self,
        view: Stateful<Div>,
        tile: &Brings,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // A button that opens it draws it itself.
        let menu = match self.tile_menu.opener() {
            Some(crate::ui::menu::Opener::Button) => None,
            _ => self.render_tile_menu(tile, cx),
        };
        self.opens_tile_menu(view, tile, cx)
            .relative()
            .children(menu.map(under_the_bar))
    }

    fn opens_tile_menu(
        &self,
        what: Stateful<Div>,
        tile: &Brings,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let of = MenuOf::tile(tile);
        let by_keys = of.clone();
        what.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, press, window, cx| {
                cx.stop_propagation();
                this.tile_menu.right_clicked(of.clone(), press, window, cx);
                cx.notify();
            }),
        )
        .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
            if this.game_inside.hears() {
                // That key is the game's.
                return cx.propagate();
            }
            this.tile_menu.keyed(by_keys.clone(), window, cx);
            cx.notify();
        }))
    }

    /// The menu of `tile`, while it's open.
    pub(super) fn render_tile_menu(
        &self,
        tile: &Brings,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.render_tile_menu_along(Edge::Right, tile, cx)
    }

    /// [`Self::render_tile_menu`], hanging from `edge` of the button that opened it.
    pub(crate) fn render_tile_menu_along(
        &self,
        edge: Edge,
        tile: &Brings,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = tile.id;
        self.tile_menu.target().filter(|open| open.id == id)?;
        self.tile_menu.render_along(
            edge,
            menu(tile, self.notes_on(tile, cx), self.theme.colors.muted),
            |this: &mut Self| &mut this.tile_menu,
            move |this, event, window, cx| {
                cx.notify();
                // Where it can go opened beside it, or was only passed.
                if let MenuEvent::Opened(_)
                | MenuEvent::Chose(TileAction::Moves(_) | TileAction::Reactions) = event
                {
                    return;
                }
                // Set in place: the menu stays, to go on until it sounds right, or to throw
                // some more.
                if let MenuEvent::Chose(action @ (TileAction::Volume(_) | TileAction::Throw(_))) =
                    event
                {
                    return this.tile_does(id, action, window, cx);
                }
                let at = this.tile_menu.point();
                this.tile_menu.close(window, cx);
                match event {
                    MenuEvent::Chose(TileAction::ViewProfile) => {
                        let person = this.person_in_call(id.whose());
                        let at = at.unwrap_or_default();
                        this.open_profile_card(person, Opener::Author, at, window, cx)
                    }
                    MenuEvent::Chose(action) => this.tile_does(id, action, window, cx),
                    _ => {}
                }
            },
            &self.theme,
            cx,
        )
    }

    /// A press on a tile that opens its menu: at the pointer, or under the tile by the keys.
    pub(super) fn tile_menu_pressed(
        &mut self,
        of: MenuOf,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match pressed_at(click) {
            None => self.tile_menu.keyed(of, window, cx),
            pressed => {
                let at = click.position();
                (self.tile_menu).button_clicked_at(of, at, pressed, window, cx)
            }
        }
        cx.notify();
    }

    /// Does `action` with the tile `id`: a press on it, one of its buttons, or a row of its
    /// menu.
    pub(crate) fn tile_does(
        &mut self,
        id: TileId,
        action: TileAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let user = id.whose();
        match (action, id) {
            (TileAction::Bigger(bigger), _) => self.make_tile_bigger(id, bigger, cx),
            (TileAction::Move(way), _) => self.move_tile(id, way, cx),
            (TileAction::Tidy, _) => self.tidy_tiles(cx),
            (TileAction::Throw(nth), _) => self.throw_from_menu(id, nth, cx),
            (TileAction::Watch, TileId::Share(share)) => {
                self.open_share(share, cx);
                self.stage_look.watched(id);
            }
            (TileAction::Watch | TileAction::Large, TileId::Terminal(_)) => {
                self.open_terminal(user, window, cx)
            }
            (TileAction::Large, TileId::Share(share)) => self.enlarge_share(Some(share), cx),
            (TileAction::Large, TileId::Person(_)) => self.enlarge_camera(Some(user), cx),
            (TileAction::Large | TileAction::Show, TileId::Game(_)) => {
                self.show_your_game(window, cx)
            }
            (TileAction::PopOut, TileId::Game(_)) => self.pop_game_out(window, cx),
            (TileAction::Leave | TileAction::Close, _) => self.leave_your_game(window, cx),
            (TileAction::LetKnow | TileAction::Forget, _) => {
                self.be_known_to_your_game(action == TileAction::LetKnow, window, cx)
            }
            (TileAction::Chat(place), _) => self.place_chat(place, window, cx),
            (TileAction::Back, TileId::Game(_)) => {
                self.back_beside_the_others(cx);
                self.keys_after_you_closed(window, cx);
            }
            (TileAction::Back, _) => self.back_beside_the_others(cx),
            (TileAction::PopOut, TileId::Share(share)) => {
                self.pop_out(Target::Share(share), cx);
                if self.popped_out(Target::Share(share)) {
                    self.stage_look.watched(id);
                }
            }
            (TileAction::PopOut, TileId::Person(_)) => self.pop_out(Target::Person(user), cx),
            (TileAction::OnlyThis | TileAction::TheRestToo, _) => self.toggle_only_picture(cx),
            (TileAction::Show, TileId::Share(share)) => self.hide_your_share(share.slot, false, cx),
            (TileAction::Show, TileId::Terminal(_)) => self.hide_your_terminal(false, cx),
            (TileAction::Hide, TileId::Share(share)) => self.hide_your_share(share.slot, true, cx),
            (TileAction::Hide, TileId::Terminal(_)) => self.hide_your_terminal(true, cx),
            (TileAction::Sound(on), _) => self.turn_share_sound(on, cx),
            (TileAction::Volume(volume), _) => {
                self.client.set_share_volume(user, volume);
                cx.notify();
            }
            (TileAction::Quieter(on), _) => {
                self.client.set_quieter_shares(on);
                cx.notify();
            }
            (TileAction::Message, _) => self.open_conversation_with(user, cx),
            (TileAction::StopWatching, TileId::Share(share)) => self.close_share(share, cx),
            (TileAction::StopWatching, TileId::Terminal(_)) => self.close_terminal(user, cx),
            (TileAction::Switch, TileId::Share(share)) => self.switch_share(share.slot, window, cx),
            (TileAction::ShareAnother, _) => self.share_another(window, cx),
            (TileAction::StopSharing | TileAction::CallOff, TileId::Share(share)) => {
                self.stop_share(share.slot, cx)
            }
            (TileAction::StopSharing, TileId::Terminal(_)) => {
                self.client.stop_terminal();
                cx.notify();
            }
            // The menu opens the card where it was, and a person's tile has their menu.
            (TileAction::ViewProfile | TileAction::Moves(_) | TileAction::Reactions, _)
            | (_, TileId::Person(_) | TileId::Game(_))
            | (
                TileAction::PopOut | TileAction::Switch | TileAction::CallOff,
                TileId::Terminal(_),
            ) => {}
        }
    }

    /// The Menu key or ⇧F10 while something is large and the keys are on nothing in the
    /// window: its menu. Whether there is one.
    pub(crate) fn large_menu_keyed(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // A game that has your keys has this one too.
        let on_nothing =
            !self.game_inside.hears() && (self.picture_alone() || self.focus.is_focused(window));
        let large = self.large_tile().filter(|_| on_nothing);
        match large {
            None => return false,
            Some(TileId::Person(user)) => self.person_keyed(
                self.person_in_call(user),
                MenuPlace::Stage(user),
                window,
                cx,
            ),
            Some(id) => match self.brings(id) {
                Some(tile) => self.tile_menu.keyed(MenuOf::tile(&tile), window, cx),
                None => return false,
            },
        }
        cx.notify();
        true
    }

    /// Before each draw: the menu closes once its tile is gone or shown another way, or the
    /// stage is out of view.
    pub(crate) fn settle_tile_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = self.tile_menu.target() {
            let now = self.brings(open.id).map(|tile| MenuOf::tile(&tile));
            let as_it_was = now.as_ref() == Some(open);
            let in_view = open.shown == Shown::Large || self.call_tiles_in_view();
            if !(as_it_was && in_view) {
                self.tile_menu.dismiss();
            }
        }
        self.tile_menu.settle(window, cx);
    }
}

/// `menu`, hanging where the bar of what fills the main area ends.
pub(crate) fn under_the_bar(menu: AnyElement) -> AnyElement {
    div()
        .absolute()
        .top(px(UNDER_THE_BAR))
        .right(px(12.0))
        .child(menu)
        .into_any_element()
}
