//! The GIFs' keys: the arrows walk them by where they are, and the next page loads on the
//! way. Enter puts the one they're on in the message, ⌘Enter sends it at once, ⌘S keeps it
//! as a favorite.

use gpui::{Context, Entity, Focusable as _, Window, actions};
use yapp_protocol::http::GifDto;

use super::GifShelf;
use crate::remote::Remote;
use crate::text_input::TextInput;
use crate::ui::grid::{GridKey, Went};

actions!(yapp_gifs, [SendGif, StarGif]);

impl GifShelf {
    pub(crate) fn search_box(&self) -> Entity<TextInput> {
        self.input.clone()
    }

    pub(crate) fn has_keys(&self, window: &Window) -> bool {
        self.grid.has_keys(window)
    }

    /// Give the GIFs the keys, if there are any. Whether they took them.
    pub(crate) fn enter(&self, window: &mut Window, cx: &mut gpui::App) -> bool {
        self.grid.enter(window, cx)
    }

    /// Enter in the search box: search for what's in it without waiting, or go to what it
    /// found.
    pub(super) fn search_or_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.wait = None;
        let found = matches!(self.fetched, Remote::Loaded(_));
        if found && self.input.read(cx).text().trim() == self.query {
            self.enter(window, cx);
        } else {
            self.load_first(cx);
        }
        cx.notify();
    }

    /// The GIF the keys are on, or would be.
    fn lit(&self, cx: &gpui::App) -> Option<GifDto> {
        let lit = self.grid.lit()?;
        self.shown(cx).ok()?.into_iter().nth(lit)
    }

    pub(super) fn grid_key(&mut self, key: &GridKey, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            GridKey::Pick => self.pick_lit(false, cx),
            GridKey::Go(step) => {
                if self.grid.step(*step) == Went::Above {
                    window.focus(&self.input.focus_handle(cx), cx);
                }
                self.load_more_if_near_end(cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn send_lit(&mut self, _: &SendGif, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_keys(window) {
            self.pick_lit(true, cx);
        }
    }

    fn pick_lit(&mut self, send: bool, cx: &mut Context<Self>) {
        if let Some(gif) = self.lit(cx) {
            self.pick(gif, send, cx);
        }
    }

    pub(super) fn star_lit(&mut self, _: &StarGif, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(gif) = self.lit(cx).filter(|_| self.has_keys(window)) {
            self.library.update(cx, |l, cx| l.toggle(&gif, cx));
        }
    }
}
