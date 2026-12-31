//! What an open menu keeps between draws: which of its submenus are open, what's lit in each,
//! where the pointer has been, and focus for its keys.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{App, FocusHandle, Pixels, Point, ScrollHandle, Task, Window};

use super::aim::Side;
use super::lit::{self, Lit, Rows};
use super::model::MenuModel;

/// What an open menu keeps between draws; its owner keeps one and focuses it as it opens.
pub struct MenuState {
    focus: FocusHandle,
    /// The menu, and the submenus open from it, each from the one before. Never empty.
    pub(super) levels: Vec<Level>,
    /// Counts each time a submenu opened or closed.
    pub(super) turn: u64,
    pub(super) pointer: Pointer,
}

/// One menu: the first, or a submenu.
#[derive(Default)]
pub(super) struct Level {
    /// The item it was opened from; none for the first.
    pub(super) opener: Option<Lit>,
    lit: Option<Lit>,
    /// Where it's scrolled to, in a window too low for all of it, and where it was drawn.
    pub(super) scroll: ScrollHandle,
    /// Scroll to what's lit, once it's drawn.
    show_lit: Cell<bool>,
    /// Which side of the menu before it's on, for a submenu beside one.
    pub(super) side: Rc<Cell<Option<Side>>>,
    /// It's in the place of the menu before, as there's no room beside that.
    pub(super) in_place: Rc<Cell<bool>>,
    /// As high as what it took the place of, so the pointer is still on it.
    pub(super) at_least: Pixels,
}

/// What the pointer did over the menu.
#[derive(Default)]
pub(super) struct Pointer {
    /// Where it was last, on a row.
    pub(super) at: Option<Point<Pixels>>,
    /// Its last place on the row whose submenu is open.
    pub(super) from: Option<Point<Pixels>>,
    /// The item a press went down on, and in which of the open menus.
    pub(super) pressed: Option<(usize, Lit)>,
    /// What happens if it stays where it is.
    pub(super) wait: Option<Wait>,
}

/// The pointer is on row `row` of the open menu `depth`, which gets its way after a while.
pub(super) struct Wait {
    pub(super) depth: usize,
    pub(super) row: usize,
    pub(super) why: Why,
    /// Ends the wait; dropped, it never does.
    pub(super) _ends: Task<()>,
}

/// Why a row has to wait, which says how long.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Why {
    /// The pointer came to rest on a row with a submenu.
    Rest,
    /// It stopped on its way to the open submenu.
    Stopped,
    /// It turned away from the open submenu.
    Turned,
}

impl Level {
    /// A submenu, opened from `item`.
    pub(super) fn opened_from(item: Lit) -> Self {
        Level {
            opener: Some(item),
            ..Level::default()
        }
    }

    /// Which of `rows` is lit.
    pub(super) fn lit_among(&self, rows: &Rows) -> Option<usize> {
        self.lit.as_ref()?.among(rows)
    }

    /// `change` what's lit among `rows`.
    pub(super) fn light(&mut self, rows: &Rows, change: impl FnOnce(&mut MenuModel)) {
        lit::change(&mut self.lit, rows, change);
    }

    /// The keys move: what's lit after it is one you can see.
    pub(super) fn move_to(&mut self, rows: &Rows, to: impl FnOnce(&mut MenuModel)) {
        self.light(rows, to);
        self.show_lit.set(true);
    }

    pub(super) fn set_lit(&mut self, lit: Option<Lit>) {
        self.show_lit.set(lit.is_some());
        self.lit = lit;
    }

    /// Scroll to row `lit`, if the keys just went there.
    pub(super) fn show(&self, lit: Option<usize>) {
        if let Some(i) = lit.filter(|_| self.show_lit.take()) {
            self.scroll.scroll_to_item(i);
        }
    }
}

impl MenuState {
    pub fn new(cx: &mut App) -> Self {
        MenuState {
            focus: cx.focus_handle(),
            levels: vec![Level::default()],
            turn: 0,
            pointer: Pointer::default(),
        }
    }

    /// The menu opened: its keys work from now on, starting with nothing highlighted
    /// (and nothing drawn lit: the first Down lights the first entry).
    pub fn opened(&mut self, window: &mut Window, cx: &mut App) {
        self.opened_without_keys();
        self.take_keys(window, cx);
    }

    /// The menu opened by itself: the keys stay where they are.
    pub(super) fn opened_without_keys(&mut self) {
        self.levels = vec![Level::default()];
        self.turn += 1;
        self.pointer = Pointer::default();
    }

    pub(super) fn take_keys(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    /// Close the last submenu; the keys are on the item it was opened from. Whether there
    /// was one. The menu does this for ← and Escape; an owner does when what a submenu was
    /// about has gone.
    pub fn step_back(&mut self) -> bool {
        let inside = self.levels.len() > 1;
        if inside {
            self.keep(self.levels.len() - 1);
            self.last().show_lit.set(true);
        }
        inside
    }

    /// Whether the menu's keys have focus.
    pub fn has_focus(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    pub(super) fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    /// The one with the keys: the last that opened.
    pub(super) fn last(&mut self) -> &mut Level {
        self.levels.last_mut().expect("never empty")
    }

    /// Only the first `n` stay open.
    pub(super) fn keep(&mut self, n: usize) {
        if n < self.levels.len() {
            self.levels.truncate(n);
            self.turn += 1;
            self.pointer.wait = None;
        }
    }

    /// `submenu` opened from the last.
    pub(super) fn push(&mut self, submenu: Level) {
        self.levels.push(submenu);
        self.turn += 1;
    }
}
