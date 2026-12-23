//! The picker's keys (the table is in [`crate::keys`]). The search box has them first; ↓
//! goes into the grid under it, ↑ from the first row comes back, and a letter pressed in the
//! grid goes on searching. With GIFs up, the grid and the box are the GIFs' own
//! (`gif_shelf.rs`); stickers have their own grid too, under the emoji while searching both.

use gpui::{Context, Entity, Focusable as _, KeyDownEvent, Window, actions};

use super::{EmojiEvent, EmojiPicker, Kind};
use crate::text_input::TextInput;
use crate::ui::grid::{self, GridKey, Went};

actions!(yapp_picker, [IntoGrid, ClosePicker]);

/// Show one kind: 1 is all, then emoji, stickers and GIFs, as the tabs are.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = yapp_picker, no_json)]
pub struct PickKind {
    pub digit: u8,
}

pub const PICKER_CONTEXT: &str = "Picker";

impl PickKind {
    fn kind(&self) -> Option<Kind> {
        match self.digit {
            1 => Some(Kind::All),
            2 => Some(Kind::Emoji),
            3 => Some(Kind::Stickers),
            4 => Some(Kind::Gifs),
            _ => None,
        }
    }
}

impl EmojiPicker {
    /// The search box in use: GIFs have their own.
    fn search_box(&self, cx: &Context<Self>) -> Entity<TextInput> {
        match (&self.gifs, self.kind) {
            (Some(gifs), Kind::Gifs) => gifs.read(cx).search_box(),
            _ => self.input.clone(),
        }
    }

    pub(super) fn to_search_box(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle(cx), cx);
        cx.notify();
    }

    /// Show `kind`, if there's something of it here, with the keys in its search box.
    pub(super) fn show_kind(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if self.offers(kind) {
            self.turn_to(kind, cx);
            self.to_search_box(window, cx);
        }
    }

    /// The same with the keys left where they are: on the kinds.
    pub(super) fn turn_to(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.kind = kind;
        self.grid.begin();
        cx.notify();
    }

    pub(super) fn pick_kind(
        &mut self,
        pressed: &PickKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(kind) = pressed.kind() {
            self.show_kind(kind, window, cx);
        }
    }

    pub(super) fn close(&mut self, _: &ClosePicker, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EmojiEvent::Dismiss);
    }

    pub(super) fn enter_grid(&mut self, _: &IntoGrid, window: &mut Window, cx: &mut Context<Self>) {
        match (&self.gifs, self.kind) {
            (Some(gifs), Kind::Gifs) => gifs.update(cx, |g, cx| g.enter(window, cx)),
            _ => self.grid.enter(window, cx) || self.enter_stickers(window, cx),
        };
        cx.notify();
    }

    fn enter_stickers(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let shown = self.stickers_shown(cx);
        shown.is_some_and(|s| s.update(cx, |s, cx| s.enter(window, cx)))
    }

    /// Up from the first stickers.
    pub(super) fn left_stickers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.grid.enter(window, cx) {
            self.to_search_box(window, cx);
        }
        cx.notify();
    }

    /// A key on the emoji.
    pub(super) fn grid_key(&mut self, key: &GridKey, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            GridKey::Pick => {
                let lit = self.grid.lit();
                if let Some(cell) = lit.and_then(|i| self.shown(cx).into_iter().nth(i)) {
                    self.pick(cell, cx);
                }
            }
            GridKey::Go(step) => match self.grid.step(*step) {
                Went::Above => self.to_search_box(window, cx),
                Went::Below => {
                    self.enter_stickers(window, cx);
                }
                Went::To(_) | Went::Nowhere => {}
            },
        }
        cx.notify();
    }

    /// A letter while a grid has the keys: on with the search.
    pub(super) fn key_down(
        &mut self,
        pressed: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gifs = self.gifs.as_ref().map(|g| g.read(cx).has_keys(window));
        let stickers = self.stickers.as_ref().map(|s| s.read(cx).has_keys(window));
        let in_a_grid = self.grid.has_keys(window) || gifs == Some(true) || stickers == Some(true);
        if let Some(letter) = grid::typed(pressed).filter(|_| in_a_grid) {
            let search_box = self.search_box(cx);
            search_box.update(cx, |input, cx| input.insert(letter, cx));
            self.to_search_box(window, cx);
            cx.stop_propagation();
        }
    }
}
