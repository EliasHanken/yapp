//! A grid of things to pick from, by keyboard: emoji, stickers, GIFs, sounds. Arrows go to
//! what is next to it on screen, Home and End to the first and last, PgUp and PgDn a page;
//! Enter or Space picks. The grid is one Tab stop: it has the focus, and tells screen
//! readers which of its cells is lit.
//!
//! The owner keeps a [`Grid`], says how many cells it [holds](Grid::holds) before drawing
//! them, and draws each through [`Grid::cell`], in whatever columns or rows it likes: the
//! grid learns where they are from where they were drawn. What goes past the first or last
//! row is the owner's to answer ([`Went`]), such as going back to a search box. The share picker's list and a
//! panel's rows are ones too, with a role of their own.
//!
//! Its keys are in [`crate::keys`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    Action, AnyElement, App, Bounds, Div, FocusHandle, InteractiveElement as _, IntoElement as _,
    KeyDownEvent, ParentElement as _, Pixels, Role, ScrollHandle, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, actions, canvas, div, point,
    prelude::FluentBuilder as _, px,
};

use crate::theme::Theme;
use crate::ui::focus::keeps_focus;

actions!(
    yapp_grid,
    [Up, Down, Left, Right, First, Last, PageUp, PageDown, Pick]
);

pub const KEY_CONTEXT: &str = "Grid";

/// Cells this close count as touching: they're drawn on fractions of a pixel.
const TOUCHING: Pixels = px(1.0);

/// Kept between the lit cell and the edge of what scrolls.
const ROOM: Pixels = px(8.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
    Left,
    Right,
    First,
    Last,
    PageUp,
    PageDown,
}

/// What a key asked of the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridKey {
    /// For [`Grid::step`].
    Go(Step),
    /// Pick the [lit](Grid::lit) cell.
    Pick,
}

/// How many cells may be in view before it's known where they are.
const FIRST: usize = 60;

/// Where a step went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Went {
    To(usize),
    /// Up from the first row.
    Above,
    /// Down from the last.
    Below,
    Nowhere,
}

/// What a grid keeps between draws.
pub struct Grid {
    focus: FocusHandle,
    scroll: ScrollHandle,
    count: usize,
    lit: usize,
    /// Where each cell was drawn last, as if nothing was scrolled.
    places: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    /// It had the keys when drawn last.
    had_keys: Cell<bool>,
}

impl Grid {
    /// `scroll` is what the cells scroll in; it may hold more than the grid.
    pub fn new(scroll: ScrollHandle, cx: &mut App) -> Self {
        Grid {
            focus: cx.focus_handle(),
            scroll,
            count: 0,
            lit: 0,
            places: Rc::default(),
            had_keys: Cell::new(false),
        }
    }

    /// The cells scroll in `scroll` from now on.
    pub fn scrolls_in(&mut self, scroll: ScrollHandle) {
        self.scroll = scroll;
    }

    /// It has `count` cells now. The keys stay on the lit one, or on the last if that went.
    pub fn holds(&mut self, count: usize) {
        self.count = count;
        self.lit = self.lit.min(count.saturating_sub(1));
        self.places.borrow_mut().resize(count, Bounds::default());
    }

    /// Its cells came or went around the lit one, which is cell `now` of `count`. The keys
    /// stay on it if they're in the grid; else it still begins where it would.
    pub fn moved(&mut self, now: Option<usize>, count: usize) {
        self.holds(count);
        if let Some(now) = now.filter(|_| self.had_keys.get()) {
            self.light(now);
        }
    }

    /// Other things are in it: begin at the first.
    pub fn begin(&mut self) {
        self.lit = 0;
    }

    /// The keys are on cell `i`, or would be: it was chosen some other way.
    pub fn light(&mut self, i: usize) {
        self.lit = i.min(self.count.saturating_sub(1));
    }

    /// The cell the keys are on, or would be.
    pub fn lit(&self) -> Option<usize> {
        (self.count > 0).then_some(self.lit)
    }

    pub fn has_keys(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    /// Give it the keys, where they were in it last. Whether it took them: not while empty.
    pub fn enter(&self, window: &mut Window, cx: &mut App) -> bool {
        if self.count > 0 {
            window.focus(&self.focus, cx);
        }
        self.count > 0
    }

    /// Move the keys, and scroll to where they went.
    pub fn step(&mut self, step: Step) -> Went {
        let went = match self.lit() {
            Some(from) => went(
                &self.places.borrow(),
                from,
                step,
                self.scroll.bounds().size.height,
            ),
            None if step == Step::Up => Went::Above,
            None if step == Step::Down => Went::Below,
            None => Went::Nowhere,
        };
        if let Went::To(i) = went {
            self.lit = i;
            self.show_lit();
        }
        went
    }

    /// Scroll as little as it takes to have the lit cell in view.
    fn show_lit(&self) {
        let Some(cell) = self.places.borrow().get(self.lit).copied() else {
            return;
        };
        let (view, at) = (self.scroll.bounds(), self.scroll.offset());
        let over = view.top() + ROOM - (cell.top() + at.y);
        let under = cell.bottom() + at.y - (view.bottom() - ROOM);
        let y = match (over > px(0.0), under > px(0.0)) {
            (true, _) => at.y + over,
            (false, true) => at.y - under,
            (false, false) => return,
        };
        self.scroll.set_offset(point(at.x, y.min(px(0.0))));
    }

    /// `el` as the grid: what holds the cells. `on` hears its keys.
    pub fn frame(
        &self,
        el: Stateful<Div>,
        window: &Window,
        on: impl Fn(&GridKey, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let focus = self.focus.clone().tab_stop(self.count > 0);
        let el = keeps_focus(el).role(Role::Grid).track_focus(&focus);
        let has_keys = self.has_keys(window);
        if !self.had_keys.replace(has_keys) && has_keys {
            self.show_lit();
        }
        // Not while the keys are on something in it: Enter is that button's then.
        if !has_keys {
            return el;
        }
        let on = Rc::new(on);
        el.key_context(KEY_CONTEXT)
            .on_action(hears::<Up, _>(&on, GridKey::Go(Step::Up)))
            .on_action(hears::<Down, _>(&on, GridKey::Go(Step::Down)))
            .on_action(hears::<Left, _>(&on, GridKey::Go(Step::Left)))
            .on_action(hears::<Right, _>(&on, GridKey::Go(Step::Right)))
            .on_action(hears::<First, _>(&on, GridKey::Go(Step::First)))
            .on_action(hears::<Last, _>(&on, GridKey::Go(Step::Last)))
            .on_action(hears::<PageUp, _>(&on, GridKey::Go(Step::PageUp)))
            .on_action(hears::<PageDown, _>(&on, GridKey::Go(Step::PageDown)))
            .on_action(hears::<Pick, _>(&on, GridKey::Pick))
    }

    /// `el` as cell `i`: with a ring while the keys are on it. A click on it leaves the
    /// keys where they were.
    pub fn cell(&self, i: usize, el: Stateful<Div>, window: &Window, t: &Theme) -> Stateful<Div> {
        let lit = self.has_keys(window) && self.lit() == Some(i);
        (self.placed(i, el, window)).when(lit, |d| d.child(ring(t)))
    }

    /// The same without the ring, for an owner that draws it somewhere in `el` itself.
    pub fn placed(&self, i: usize, el: Stateful<Div>, window: &Window) -> Stateful<Div> {
        let (places, scroll) = (self.places.clone(), self.scroll.clone());
        let lit = self.has_keys(window) && self.lit() == Some(i);
        keeps_focus(el)
            .aria_position_in_set(i + 1)
            .aria_size_of_set(self.count)
            .when(lit, |d| d.aria_active_descendant())
            .child(
                canvas(
                    move |mut at, _, _| {
                        at.origin -= scroll.offset();
                        if let Some(place) = places.borrow_mut().get_mut(i) {
                            *place = at;
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
    }

    /// Whether cell `i` was in view when drawn last, or less than a view away from it. One that
    /// wasn't drawn yet is if it's among the first.
    pub fn near(&self, i: usize) -> bool {
        let places = self.places.borrow();
        let Some(cell) = places.get(i).filter(|cell| cell.size.height > px(0.0)) else {
            return i < FIRST;
        };
        let (view, down) = (self.scroll.bounds(), self.scroll.offset().y);
        let high = view.size.height;
        cell.bottom() + down > view.top() - high && cell.top() + down < view.bottom() + high
    }

    /// Something for a cell drawn without its content because it wasn't [`Self::near`]: calls
    /// `then` if it's in view after all, once what was above it is gone or it's another width.
    pub fn wakes(&self, then: impl Fn(&mut App) + 'static) -> AnyElement {
        let scroll = self.scroll.clone();
        canvas(
            move |at, window, _| {
                if at.intersects(&scroll.bounds()) {
                    window.on_next_frame(move |_, cx| then(cx));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    /// Whether the lit cell is outside what scrolls.
    #[cfg(test)]
    pub fn hidden(&self) -> bool {
        let cell = self.places.borrow()[self.lit] + self.scroll.offset();
        let view = self.scroll.bounds();
        cell.top() < view.top() || cell.bottom() > view.bottom()
    }
}

/// The ring round the cell the keys are on, as a child of it.
pub fn ring(t: &Theme) -> Div {
    let ring = div().absolute().inset_0().rounded(px(t.radius.sm));
    ring.border_2().border_color(t.colors.focus_ring)
}

/// What a letter pressed on a grid would write, for an owner whose search box takes it.
pub fn typed(pressed: &KeyDownEvent) -> Option<&str> {
    let held = pressed.keystroke.modifiers;
    let text = pressed.keystroke.key_char.as_deref()?;
    let writes = !held.control && !held.platform && !held.function;
    (writes && !text.trim().is_empty() && !text.contains(char::is_control)).then_some(text)
}

fn hears<A: Action, F: Fn(&GridKey, &mut Window, &mut App) + 'static>(
    on: &Rc<F>,
    key: GridKey,
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    let on = on.clone();
    move |_, window, cx| on(&key, window, cx)
}

/// Where `step` goes from cell `from`; `page` is how much shows at once.
fn went(places: &[Bounds<Pixels>], from: usize, step: Step, page: Pixels) -> Went {
    let or = |to: Option<usize>, end| to.map_or(end, Went::To);
    match step {
        Step::First => Went::To(0),
        Step::Last => Went::To(places.len() - 1),
        Step::Up => or(above(places, from), Went::Above),
        Step::Down => or(below(places, from), Went::Below),
        Step::Left => or(beside(places, from, false), Went::Nowhere),
        Step::Right => or(beside(places, from, true), Went::Nowhere),
        Step::PageUp => or(a_page(places, from, page, above), Went::Nowhere),
        Step::PageDown => or(a_page(places, from, page, below), Went::Nowhere),
    }
}

/// `next` until `page` is passed, at least once.
fn a_page(
    places: &[Bounds<Pixels>],
    from: usize,
    page: Pixels,
    next: fn(&[Bounds<Pixels>], usize) -> Option<usize>,
) -> Option<usize> {
    let gone = |to: usize| (places[to].top() - places[from].top()).abs();
    let steps = std::iter::successors(next(places, from), |&at| next(places, at));
    let mut to = None;
    for at in steps {
        if to.is_some() && gone(at) >= page {
            break;
        }
        to = Some(at);
    }
    to
}

fn below(places: &[Bounds<Pixels>], from: usize) -> Option<usize> {
    over_or_under(places, from, |b| (b.top(), b.bottom()))
}

fn above(places: &[Bounds<Pixels>], from: usize) -> Option<usize> {
    over_or_under(places, from, |b| (-b.bottom(), -b.top()))
}

/// The next one ahead in the same column, unless a whole row comes before it that doesn't
/// reach this column: then the nearest of that row. `span` is where a cell begins and ends,
/// going ahead.
fn over_or_under(
    places: &[Bounds<Pixels>],
    from: usize,
    span: fn(&Bounds<Pixels>) -> (Pixels, Pixels),
) -> Option<usize> {
    let here = places[from];
    let ahead = |i: &usize| span(&places[*i]).0 >= span(&here).1 - TOUCHING;
    let same_column = |i: &usize| {
        let b = places[*i];
        b.left() < here.right() - TOUCHING && b.right() > here.left() + TOUCHING
    };
    let near = |i: &usize| {
        let aside = (places[*i].center().x - here.center().x).abs();
        (span(&places[*i]).0, aside)
    };
    let (column, others): (Vec<_>, Vec<_>) = (0..places.len()).filter(ahead).partition(same_column);
    let column = column.into_iter().min_by_key(near);
    let first =
        |i: &usize| column.is_none_or(|c| span(&places[*i]).1 <= span(&places[c]).0 + TOUCHING);
    (others.into_iter().filter(first).min_by_key(near)).or(column)
}

/// The nearest to the right, or the left, of those that are level with it.
fn beside(places: &[Bounds<Pixels>], from: usize, right: bool) -> Option<usize> {
    let here = places[from];
    let gap = |b: &Bounds<Pixels>| match right {
        true => b.left() - here.right(),
        false => here.left() - b.right(),
    };
    (0..places.len())
        .filter(|i| {
            let b = places[*i];
            let level = b.top() < here.bottom() - TOUCHING && b.bottom() > here.top() + TOUCHING;
            level && gap(&b) >= -TOUCHING
        })
        .min_by_key(|i| {
            let b = places[*i];
            (gap(&b), (b.center().y - here.center().y).abs())
        })
}

#[cfg(test)]
mod tests {
    use gpui::size;

    use super::*;

    fn cell(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    /// `count` squares of 10, `row` to a row, with `gap` between.
    fn rows(count: usize, row: usize, gap: f32) -> Vec<Bounds<Pixels>> {
        let at = |i: usize| i as f32 * (10.0 + gap);
        (0..count)
            .map(|i| cell(at(i % row), at(i / row), 10.0, 10.0))
            .collect()
    }

    const PAGE: Pixels = px(35.0);

    #[test]
    fn arrows_go_to_what_is_next_to_it() {
        for gap in [0.0, 2.0] {
            let places = rows(12, 5, gap);
            let go = |from, step| went(&places, from, step, PAGE);
            assert_eq!(go(6, Step::Up), Went::To(1));
            assert_eq!(go(6, Step::Down), Went::To(11));
            assert_eq!(go(6, Step::Left), Went::To(5));
            assert_eq!(go(6, Step::Right), Went::To(7));
        }
    }

    #[test]
    fn they_stop_at_the_sides_and_say_when_they_leave_by_the_top_or_bottom() {
        let places = rows(12, 5, 2.0);
        let go = |from, step| went(&places, from, step, PAGE);
        assert_eq!(go(5, Step::Left), Went::Nowhere);
        assert_eq!(go(4, Step::Right), Went::Nowhere);
        assert_eq!(go(11, Step::Right), Went::Nowhere, "the last row is short");
        assert_eq!(go(3, Step::Up), Went::Above);
        assert_eq!(go(10, Step::Down), Went::Below);
        assert_eq!(
            (go(7, Step::First), go(7, Step::Last)),
            (Went::To(0), Went::To(11))
        );
    }

    #[test]
    fn a_short_last_row_is_reached_from_every_column() {
        let places = rows(12, 5, 2.0);
        assert_eq!(went(&places, 9, Step::Down, PAGE), Went::To(11));
        assert_eq!(went(&places, 7, Step::Down, PAGE), Went::To(11));
    }

    #[test]
    fn a_short_row_in_the_middle_isnt_skipped() {
        // Two shelves: one of a single sticker, then a full row.
        let mut places = rows(3, 3, 2.0);
        places.push(cell(0.0, 30.0, 10.0, 10.0));
        places.extend((0..3).map(|i| cell(12.0 * i as f32, 60.0, 10.0, 10.0)));
        assert_eq!(went(&places, 2, Step::Down, PAGE), Went::To(3));
        assert_eq!(went(&places, 6, Step::Up, PAGE), Went::To(3));
    }

    #[test]
    fn columns_of_uneven_things_are_walked_as_columns() {
        // Left: 0 (tall), 2. Right: 1, 3, 4.
        let places = [
            cell(0.0, 0.0, 50.0, 100.0),
            cell(56.0, 0.0, 50.0, 40.0),
            cell(0.0, 106.0, 50.0, 60.0),
            cell(56.0, 46.0, 50.0, 40.0),
            cell(56.0, 92.0, 50.0, 80.0),
        ];
        let go = |from, step| went(&places, from, step, PAGE);
        assert_eq!(go(0, Step::Down), Went::To(2));
        assert_eq!(go(1, Step::Down), Went::To(3));
        assert_eq!(
            go(0, Step::Right),
            Went::To(3),
            "the one level with its middle"
        );
        assert_eq!(go(4, Step::Left), Went::To(2));
        assert_eq!(go(2, Step::Up), Went::To(0));
    }

    #[test]
    fn a_page_is_as_much_as_shows_and_ends_at_the_end() {
        let places = rows(50, 5, 2.0);
        let go = |from, step| went(&places, from, step, PAGE);
        assert_eq!(go(1, Step::PageDown), Went::To(11));
        assert_eq!(go(46, Step::PageDown), Went::Nowhere);
        assert_eq!(go(41, Step::PageDown), Went::To(46));
        assert_eq!(go(11, Step::PageUp), Went::To(1));
        assert_eq!(go(3, Step::PageUp), Went::Nowhere);
    }

    #[test]
    fn a_letter_writes_and_a_shortcut_doesnt() {
        let press = |keys: &'static str, char: Option<&str>| {
            let mut keystroke = gpui::Keystroke::parse(keys).expect("keys");
            keystroke.key_char = char.map(str::to_owned);
            let event = KeyDownEvent {
                keystroke,
                is_held: false,
                prefer_character_input: false,
            };
            typed(&event).map(str::to_owned)
        };
        assert_eq!(press("a", Some("a")).as_deref(), Some("a"));
        assert_eq!(press("shift-å", Some("Å")).as_deref(), Some("Å"));
        assert_eq!(press("cmd-a", Some("a")), None);
        assert_eq!(press("ctrl-a", Some("a")), None);
        assert_eq!(press("space", Some(" ")), None);
        assert_eq!(press("f5", None), None);
    }
}
