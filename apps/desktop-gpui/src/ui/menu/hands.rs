//! What an open menu and its submenus do with the pointer and the keys.
//!
//! The keys belong to the last that opened. The pointer lights the row it's on; resting on
//! one with a submenu opens it, and from then on another row of that menu has to wait before
//! it gets its way, so the submenu can be reached over it (`aim`).

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, ClickEvent, MouseButton, MouseDownEvent, MouseMoveEvent, NavigationDirection, Pixels,
    Point, Window,
};

use super::aim::{self, Side};
use super::lit::{Lit, Rows};
use super::model::MenuModel;
use super::owner::{Owner, Reach};
use super::slider::Move;
use super::state::{Level, MenuState, Wait, Why};
use super::{BACK_ENTRIES, MenuEvent};
use crate::popover::may_click;

impl Why {
    /// How long a row waits.
    pub(super) fn lasts(self) -> Duration {
        Duration::from_millis(match self {
            // Long enough that running the pointer down a menu opens nothing on the way,
            // short enough to feel like it opens by itself.
            Why::Rest => 150,
            // Lifting a finger from the trackpad halfway takes about this long.
            Why::Stopped => 300,
            // A diagonal comes in small steps, some straight down: those don't count yet.
            Why::Turned => 100,
        })
    }
}

/// The menu as it was drawn last, for what the pointer and the keys do to it.
pub(super) struct Hands {
    /// The view that owns it.
    pub(super) reach: Reach,
    /// The rows of each open menu, the first one's first.
    pub(super) levels: Vec<Rows>,
    /// Which of them are on screen: not those with a submenu in their place.
    pub(super) drawn: Vec<usize>,
    /// The one the keys are in.
    pub(super) keyed: usize,
    /// [`MenuState::turn`] as it was drawn.
    pub(super) turn: u64,
}

impl Hands {
    /// Something happened to the menu: `does` it to the owner.
    pub(super) fn act(
        self: &Rc<Self>,
        mut does: impl FnMut(&Rc<Self>, &mut dyn Owner, &mut Window),
        window: &mut Window,
        cx: &mut App,
    ) {
        (self.reach)(&mut |owner, window| does(self, owner, window), window, cx)
    }

    /// The state, without submenus whose item has gone.
    fn state<'a>(&self, owner: &'a mut dyn Owner) -> &'a mut MenuState {
        let state = owner.state();
        if state.turn == self.turn {
            // Not drawn, though none opened since.
            state.levels.truncate(self.levels.len());
        }
        state
    }

    /// Whether menu `depth` is still open: the pointer can be faster than the next draw.
    fn has(&self, owner: &mut dyn Owner, depth: usize) -> bool {
        depth < self.state(owner).levels.len()
    }

    /// The same for the keys: the pointer waits for nothing any more.
    fn by_keys<'a>(&self, owner: &'a mut dyn Owner) -> &'a mut MenuState {
        let state = self.state(owner);
        state.pointer.wait = None;
        state
    }

    /// The rows the keys are among.
    fn rows(&self) -> &Rows {
        self.levels.last().expect("never empty")
    }

    fn lit(&self, owner: &mut dyn Owner) -> Option<usize> {
        self.by_keys(owner).last().lit_among(self.rows())
    }

    /// ↓ (`1`) or ↑ (`-1`).
    pub(super) fn step(&self, owner: &mut dyn Owner, by: isize) {
        let rows = self.rows();
        let level = self.by_keys(owner).last();
        level.move_to(rows, |model| match model.highlighted() {
            None if by > 0 && rows.inside => model.first_from(BACK_ENTRIES, &rows.choosable),
            _ => model.step(by, &rows.choosable),
        });
        owner.notify();
    }

    /// Home, or End (`last`): of a slider, if one is lit.
    pub(super) fn end(&self, owner: &mut dyn Owner, last: bool, window: &mut Window) {
        let to = if last { Move::Most } else { Move::Least };
        if self.slide(owner, to, window) {
            return;
        }
        let rows = self.rows();
        let level = self.by_keys(owner).last();
        level.move_to(rows, |model| match last {
            true => model.last(&rows.choosable),
            false => model.first(&rows.choosable),
        });
        owner.notify();
    }

    /// Whether the keys are on a slider, which then goes to `to`.
    fn slide(&self, owner: &mut dyn Owner, to: Move, window: &mut Window) -> bool {
        let lit = self.lit(owner);
        let slider = lit.and_then(|i| self.rows().sliders.get(i)?.clone());
        if let Some(moved) = &slider {
            owner.tell(MenuEvent::Chose(moved(to)), window);
        }
        slider.is_some()
    }

    /// Enter: what's lit, or a submenu's first choice if the pointer opened it.
    pub(super) fn choose(&self, owner: &mut dyn Owner, window: &mut Window) {
        let lit = self.lit(owner);
        if lit.is_none() && self.levels.len() > 1 {
            return self.step(owner, 1);
        }
        let rows = self.rows();
        if let Some(i) = MenuModel::on(lit).choose(&rows.choosable) {
            match rows.opens[i].is_some() {
                true => self.open_by_keys(owner, i, window),
                false => self.press(owner, self.levels.len() - 1, i, window),
            }
        }
    }

    /// →: a slider's next step, or into the submenu.
    pub(super) fn more(&self, owner: &mut dyn Owner, window: &mut Window) {
        if self.slide(owner, Move::More, window) {
            return;
        }
        match self.lit(owner) {
            None if self.levels.len() > 1 => self.step(owner, 1),
            Some(i) if self.rows().opens[i].is_some() => self.open_by_keys(owner, i, window),
            _ => {}
        }
    }

    /// ←: a slider's step back, or out of the submenu.
    pub(super) fn less(&self, owner: &mut dyn Owner, window: &mut Window) {
        if !self.slide(owner, Move::Less, window) {
            self.step_back(owner);
        }
    }

    /// Out of the submenu; whether it was in one.
    fn step_back(&self, owner: &mut dyn Owner) -> bool {
        owner.notify();
        self.by_keys(owner).step_back()
    }

    /// Escape, or the back key: out of the submenu, or of the menu.
    pub(super) fn leave(&self, owner: &mut dyn Owner, window: &mut Window) {
        if !self.step_back(owner) {
            owner.tell(MenuEvent::Dismissed, window);
        }
    }

    /// Row `i` of menu `depth` was clicked.
    fn press(&self, owner: &mut dyn Owner, depth: usize, i: usize, window: &mut Window) {
        let rows = &self.levels[depth];
        let Some(action) = rows.actions[i].clone() else {
            self.step_back(owner);
            return;
        };
        match rows.opens[i].is_some() {
            true if self.open_row(depth) == Some(i) => self.state(owner).pointer.wait = None,
            true => self.open(owner, depth, i, window),
            false => owner.tell(MenuEvent::Chose(action), window),
        }
    }

    /// The row of menu `depth` whose submenu is open.
    pub(super) fn open_row(&self, depth: usize) -> Option<usize> {
        self.levels.get(depth + 1)?.opener
    }

    fn open_by_keys(&self, owner: &mut dyn Owner, i: usize, window: &mut Window) {
        let depth = self.levels.len() - 1;
        self.open(owner, depth, i, window);
        let first = self.levels[depth].opens[i].as_ref();
        let first = first.and_then(|submenu| submenu.first.clone());
        let state = owner.state();
        if state.levels.len() > depth + 1 {
            state.last().set_lit(first);
        }
    }

    /// The side of menu `depth` with room for row `i`'s submenu.
    fn side(&self, owner: &mut dyn Owner, depth: usize, i: usize, window: &Window) -> Option<Side> {
        let width = self.levels[depth].opens[i].as_ref()?.width;
        let menu = self.state(owner).levels.get(depth)?;
        let room = window.viewport_size().width;
        aim::side_with_room(menu.scroll.bounds(), width, room, menu.side.get())
    }

    /// Open row `i`'s submenu, beside menu `depth` or else in its place.
    fn open(&self, owner: &mut dyn Owner, depth: usize, i: usize, window: &mut Window) {
        if !self.has(owner, depth) {
            return;
        }
        let rows = &self.levels[depth];
        let side = self.side(owner, depth, i, window);
        let state = self.state(owner);
        state.keep(depth + 1);
        state.pointer.wait = None;
        state.pointer.from = state.pointer.at;
        let menu = &mut state.levels[depth];
        menu.light(rows, |model| model.hover(i, &rows.choosable));
        let mut submenu = Level::opened_from(Lit::new(i, rows));
        if side.is_none() {
            submenu.at_least = menu.scroll.bounds().size.height;
            submenu.in_place.set(true);
        }
        submenu.side.set(side.or(menu.side.get()));
        state.push(submenu);
        if let Some(action) = rows.actions[i].clone() {
            owner.tell(MenuEvent::Opened(action), window);
        }
        owner.notify();
    }

    /// The pointer moved over row `i` of menu `depth`.
    pub(super) fn moved(
        self: &Rc<Self>,
        owner: &mut dyn Owner,
        (depth, i): (usize, usize),
        e: &MouseMoveEvent,
        window: &mut Window,
    ) {
        // Dragging a slider past its row isn't being on another.
        if e.pressed_button.is_some() || self.state(owner).turn != self.turn {
            return;
        }
        let now = e.position;
        let pointer = &mut self.state(owner).pointer;
        let last = pointer.at.replace(now);
        if last == Some(now) {
            return;
        }
        let waits = pointer.wait.as_ref();
        let waits = waits
            .filter(|w| (w.depth, w.row) == (depth, i))
            .map(|w| w.why);
        let why = match self.open_row(depth) {
            Some(open) if open == i => {
                pointer.from = Some(now);
                pointer.wait = None;
                return;
            }
            Some(_) => match self.heads_on(owner, depth, last.unwrap_or(now), now) {
                true => Why::Stopped,
                false if waits == Some(Why::Turned) => return,
                false => Why::Turned,
            },
            None => {
                self.light(owner, depth, i);
                let opens = self.side(owner, depth, i, window).is_some();
                match opens {
                    true if waits.is_some() => return,
                    true => Why::Rest,
                    false => return self.state(owner).pointer.wait = None,
                }
            }
        };
        self.wait(owner, (depth, i), why, window);
    }

    /// Whether the pointer, going from `last` to `now` over menu `depth`, is on its way to
    /// the submenu open beside it.
    fn heads_on(
        &self,
        owner: &mut dyn Owner,
        depth: usize,
        last: Point<Pixels>,
        now: Point<Pixels>,
    ) -> bool {
        let shown = self.drawn.iter().find(|&&d| d > depth);
        let state = self.state(owner);
        let submenu = shown.and_then(|&i| state.levels.get(i));
        let side = state.levels.get(depth + 1).and_then(|s| s.side.get());
        let (Some(submenu), Some(side), Some(from)) = (submenu, side, state.pointer.from) else {
            return false;
        };
        aim::heads_for(from, last, now, side, submenu.scroll.bounds())
    }

    /// Light row `i` of menu `depth`, which has no submenu open.
    fn light(&self, owner: &mut dyn Owner, depth: usize, i: usize) {
        let rows = &self.levels[depth];
        let level = &mut self.state(owner).levels[depth];
        if level.lit_among(rows) != Some(i) {
            level.light(rows, |model| model.hover(i, &rows.choosable));
            owner.notify();
        }
    }

    /// Row `i` of menu `depth` gets its way, unless the pointer does something else first.
    fn wait(
        self: &Rc<Self>,
        owner: &mut dyn Owner,
        (depth, row): (usize, usize),
        why: Why,
        window: &mut Window,
    ) {
        let hands = self.clone();
        let ends = window.spawn(owner.app(), async move |cx| {
            cx.background_executor().timer(why.lasts()).await;
            let _ = cx.update(|window, cx| {
                let rested = |hands: &Rc<Self>, owner: &mut dyn Owner, window: &mut Window| {
                    hands.rested(owner, depth, row, window)
                };
                hands.act(rested, window, cx)
            });
        });
        self.state(owner).pointer.wait = Some(Wait {
            depth,
            row,
            why,
            _ends: ends,
        });
    }

    /// The pointer stayed on row `i` of menu `depth`: another row's submenu closes, and its
    /// own opens.
    fn rested(&self, owner: &mut dyn Owner, depth: usize, i: usize, window: &mut Window) {
        if !self.has(owner, depth) {
            return;
        }
        let state = self.state(owner);
        state.pointer.wait = None;
        if state.levels.len() > depth + 1 {
            state.keep(depth + 1);
            state.last().set_lit(None);
        }
        self.light(owner, depth, i);
        // One that has to take the menu's place waits for a click: nothing turns the page
        // under a pointer that only passes.
        if self.side(owner, depth, i, window).is_some() {
            self.open(owner, depth, i, window);
        }
        owner.notify();
    }

    /// The pointer left row `i` of menu `depth`.
    pub(super) fn left(&self, owner: &mut dyn Owner, depth: usize, i: usize) {
        let wait = &mut self.state(owner).pointer.wait;
        if wait
            .as_ref()
            .is_some_and(|w| (w.depth, w.row) == (depth, i))
        {
            *wait = None;
        }
    }

    /// The mouse went down on row `i` of menu `depth`.
    pub(super) fn pressed(&self, owner: &mut dyn Owner, depth: usize, i: usize, at: Point<Pixels>) {
        let pointer = &mut self.state(owner).pointer;
        pointer.at = Some(at);
        pointer.pressed = Some((depth, Lit::new(i, &self.levels[depth])));
    }

    /// A click ended on row `i` of menu `depth`. It's for what it began on, which rows that
    /// came or went meanwhile may have moved.
    pub(super) fn clicked(
        &self,
        owner: &mut dyn Owner,
        (depth, i): (usize, usize),
        click: &ClickEvent,
        window: &mut Window,
    ) {
        if !self.has(owner, depth) {
            return;
        }
        let rows = &self.levels[depth];
        let i = match (click, self.state(owner).pointer.pressed.take()) {
            // The second of a double click on the row that opened this in the menu's place.
            (ClickEvent::Mouse(_), _) if rows.inside && click.click_count() > 1 => return,
            (ClickEvent::Mouse(_), Some((at, item))) if at == depth => {
                item.itself(rows).filter(|&i| rows.choosable[i])
            }
            _ => Some(i),
        };
        if let Some(i) = i {
            self.press(owner, depth, i, window);
        }
    }

    /// The mouse went down on one of the menus.
    pub(super) fn pressed_inside(
        &self,
        owner: &mut dyn Owner,
        press: &MouseDownEvent,
        window: &mut Window,
    ) {
        match press.button {
            MouseButton::Navigate(NavigationDirection::Back) => self.leave(owner, window),
            // On an item it does nothing, nor on what's under the menu.
            MouseButton::Right => {}
            _ => return,
        }
        owner.app().stop_propagation();
    }

    /// The mouse went down outside the first menu: maybe on one of the others. A mouse's back
    /// button is the menu's while it's open, wherever the pointer is.
    pub(super) fn pressed_outside(
        &self,
        owner: &mut dyn Owner,
        press: &MouseDownEvent,
        window: &mut Window,
    ) {
        let state = self.state(owner);
        let shown = self.drawn.iter().filter_map(|&i| state.levels.get(i));
        let mut shown = shown.map(|menu| menu.scroll.bounds());
        if shown.any(|menu| menu.contains(&press.position)) {
            return;
        }
        match press.button {
            MouseButton::Navigate(NavigationDirection::Back) => {
                self.leave(owner, window);
                owner.app().stop_propagation();
            }
            _ => owner.tell(MenuEvent::PressedOutside(may_click(press)), window),
        }
    }
}
