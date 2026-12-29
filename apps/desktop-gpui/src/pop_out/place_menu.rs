//! The menu on the place of a popped-out share in the call view: what can be done to it, in
//! words. A person's place has their own menu (`person_menu.rs`), with the same two in it.

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Stateful, Window,
};

use super::Target;
use crate::icons::Icon;
use crate::shell::Shell;
use crate::stage::{TileAction, TileId, item as tile_item};
use crate::ui::menu::{Menu, MenuEvent, MenuItem, ShowMenu};

/// What a popped-out tile's menus call its way back, and the way to it.
pub(crate) const PUT_BACK: (Icon, &str) = (Icon::PutBack, "Put back in the call");
pub(crate) const GO_TO: (Icon, &str) = (Icon::OpenExternally, "Go to its window");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    PutBack,
    GoTo,
    /// Its place is a tile as the others.
    Tile(TileAction),
}

impl Shell {
    /// `place`, where the share `target` was, with its menu: by a right-click, or the Menu
    /// key on what's in it. `title`: whose share it is.
    pub(crate) fn with_place_menu(
        &self,
        place: Stateful<Div>,
        target: Target,
        title: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        place
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    cx.stop_propagation();
                    (this.pop_outs.place_menu).right_clicked(target, press, window, cx);
                    cx.notify();
                }),
            )
            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                this.pop_outs.place_menu.keyed(target, window, cx);
                cx.notify();
            }))
            .children(self.render_place_menu(target, title, cx))
            .into_any_element()
    }

    fn render_place_menu(
        &self,
        target: Target,
        title: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = &self.pop_outs.place_menu;
        menu.target().filter(|on| **on == target)?;
        let item =
            |action, (glyph, label): (Icon, &'static str)| MenuItem::new(action, label).icon(glyph);
        let id = match target {
            Target::Person(user) => TileId::Person(user),
            Target::Share(share) => TileId::Share(share),
        };
        let rows = Menu::new("popped-out-menu", title.to_owned())
            .item(item(Action::PutBack, PUT_BACK))
            .item(item(Action::GoTo, GO_TO));
        let tile = self.arranges(id).into_iter();
        menu.render(
            tile.fold(rows, |rows, action| {
                rows.item(tile_item(action, Action::Tile))
            }),
            |this: &mut Self| &mut this.pop_outs.place_menu,
            move |this, event, window, cx| {
                cx.notify();
                // Where it can go opened beside it, or was only passed.
                if let MenuEvent::Opened(_) | MenuEvent::Chose(Action::Tile(TileAction::Moves(_))) =
                    event
                {
                    return;
                }
                this.pop_outs.place_menu.close(window, cx);
                match event {
                    MenuEvent::Chose(Action::PutBack) => this.put_tile_back(target, cx),
                    MenuEvent::Chose(Action::GoTo) => this.go_to_tile(target, cx),
                    MenuEvent::Chose(Action::Tile(action)) => {
                        this.tile_does(id, action, window, cx)
                    }
                    _ => {}
                }
            },
            &self.theme,
            cx,
        )
    }

    /// Before each draw: the menu closes once its tile is back, or the stage out of view.
    pub(crate) fn settle_place_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on = self.pop_outs.place_menu.target().copied();
        if on.is_some_and(|target| !self.popped_out(target) || !self.call_tiles_in_view()) {
            self.pop_outs.place_menu.dismiss();
        }
        self.pop_outs.place_menu.settle(window, cx);
    }
}
