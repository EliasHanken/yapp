use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    BorrowAppContext as _, Entity, FollowMode, Global, ListAlignment, ListOffset, Modifiers,
    ParentElement as _, Render, ScrollDelta, ScrollEvent, Styled as _, TestAppContext,
    UniformListScrollHandle, VisualTestContext, div, list, uniform_list,
};

use super::*;

/// Every bar's handle, where it was last drawn.
#[derive(Default)]
struct Bars(HashMap<String, Bounds<Pixels>>);

impl Global for Bars {}

pub(super) fn seen(id: &ElementId, handle: Bounds<Pixels>, cx: &mut App) {
    cx.update_default_global(|bars: &mut Bars, _| bars.0.insert(id.to_string(), handle));
}

pub(super) fn gone(id: &ElementId, cx: &mut App) {
    cx.update_default_global(|bars: &mut Bars, _| bars.0.remove(&id.to_string()));
}

const TALL: f32 = 400.0;

/// What a page may scroll: a tall thing in an area, equal rows, or rows of these heights.
enum Page {
    Area(f32),
    Equal(usize, UniformListScrollHandle),
    Rows(ListState, Rc<RefCell<Vec<f32>>>),
}

struct Shows {
    page: Page,
    /// Rows known of and not loaded yet.
    unloaded: f32,
    moved: usize,
    pressed_under: Rc<Cell<bool>>,
}

impl Render for Shows {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = crate::appearance::theme(window, cx);
        let page = match &self.page {
            Page::Area(high) => {
                let under = self.pressed_under.clone();
                let thing = div().flex_none().h(px(*high)).w_full();
                let thing = thing.on_mouse_down(MouseButton::Left, move |_, _, _| under.set(true));
                div().id("page").size_full().child(thing).scrolls(&t)
            }
            Page::Equal(count, place) => uniform_list("equal", *count, |range, _, _| {
                range
                    .map(|_| div().h(px(20.0)).w_full())
                    .collect::<Vec<_>>()
            })
            .track_scroll(place)
            .size_full()
            .scrollbar("bar", place, &t),
            Page::Rows(rows, heights) => {
                let heights = heights.clone();
                list(rows.clone(), move |ix, _, _| {
                    div()
                        .h(px(heights.borrow()[ix]))
                        .w_full()
                        .into_any_element()
                })
                .size_full()
                .scrollbar("bar", with_unloaded(rows, self.unloaded), &t)
                .on_moved(cx, |view, _| view.moved += 1)
            }
        };
        div().size_full().child(page)
    }
}

struct Screen<'a> {
    cx: &'a mut VisualTestContext,
    view: Entity<Shows>,
}

fn show(page: Page, cx: &mut TestAppContext) -> Screen<'_> {
    let (view, cx) = cx.add_window_view(|_, _| Shows {
        page,
        unloaded: 0.0,
        moved: 0,
        pressed_under: Rc::default(),
    });
    cx.simulate_resize(size(px(200.0), px(TALL)));
    cx.run_until_parked();
    let mut screen = Screen { cx, view };
    // What's guessed is known from the second frame on.
    screen.draw();
    screen
}

fn rows(heights: Vec<f32>, cx: &mut TestAppContext) -> (Screen<'_>, ListState) {
    let state = ListState::new(heights.len(), ListAlignment::Bottom, px(200.0));
    state.set_follow_mode(FollowMode::Tail);
    let page = Page::Rows(state.clone(), Rc::new(RefCell::new(heights)));
    (show(page, cx), state)
}

impl Screen<'_> {
    fn draw(&mut self) {
        self.view.update(self.cx, |_, cx| cx.notify());
        self.cx.run_until_parked();
    }

    fn handle(&mut self) -> Option<Bounds<Pixels>> {
        self.cx.update(|_, cx| {
            let bars = cx.try_global::<Bars>()?;
            bars.0.values().next().copied()
        })
    }

    fn top(&mut self) -> f32 {
        self.handle().expect("a bar").top().into()
    }

    fn press(&mut self, y: f32) {
        let at = point(px(195.0), px(y));
        self.cx.simulate_mouse_move(at, None, Modifiers::default());
        let left = MouseButton::Left;
        self.cx.simulate_mouse_down(at, left, Modifiers::default());
        self.cx.run_until_parked();
    }

    fn drag(&mut self, x: f32, y: f32) {
        let left = Some(MouseButton::Left);
        let at = point(px(x), px(y));
        self.cx.simulate_mouse_move(at, left, Modifiers::default());
        self.cx.run_until_parked();
    }

    fn let_go(&mut self, y: f32) {
        let at = point(px(195.0), px(y));
        let left = MouseButton::Left;
        self.cx.simulate_mouse_up(at, left, Modifiers::default());
        self.cx.run_until_parked();
    }

    fn wheel(&mut self, by: f32) {
        self.cx.simulate_event(ScrollEvent {
            position: point(px(50.0), px(50.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(by))),
            ..Default::default()
        });
        self.cx.run_until_parked();
    }

    /// `heights` came above the first row, and `unloaded` are still to come.
    fn load(&mut self, new: Vec<f32>, unloaded: f32) {
        self.view.update(self.cx, |view, cx| {
            let Page::Rows(state, heights) = &view.page else {
                return;
            };
            state.splice(0..0, new.len());
            heights.borrow_mut().splice(0..0, new);
            view.unloaded = unloaded;
            cx.notify();
        });
        self.cx.run_until_parked();
    }
}

fn row_at_top(state: &ListState) -> f32 {
    let top = state.logical_scroll_top();
    let height = state.bounds_for_item(top.item_ix);
    let height = height.map_or(1.0, |b| f32::from(b.size.height));
    top.item_ix as f32 + f32::from(top.offset_in_item) / height
}

#[gpui::test]
fn theres_no_bar_when_everything_fits(cx: &mut TestAppContext) {
    let mut screen = show(Page::Area(TALL), cx);
    assert_eq!(screen.handle(), None);
    screen
        .view
        .update(screen.cx, |view, _| view.page = Page::Area(TALL * 2.0));
    screen.draw();
    assert!(screen.handle().is_some(), "it comes when there's more");
    screen
        .view
        .update(screen.cx, |view, _| view.page = Page::Area(50.0));
    screen.draw();
    assert_eq!(screen.handle(), None, "and goes again");
}

#[gpui::test]
fn few_rows_have_no_bar(cx: &mut TestAppContext) {
    let (mut screen, _) = rows(vec![20.0; 5], cx);
    assert_eq!(screen.handle(), None);
}

#[gpui::test]
fn the_handle_says_how_much_there_is_and_where_you_are(cx: &mut TestAppContext) {
    let mut screen = show(Page::Area(TALL * 4.0), cx);
    let handle = screen.handle().unwrap();
    let track = TALL - 2.0 * INSET;
    assert_eq!(handle.top(), px(INSET));
    assert_eq!(handle.size.height, px(track / 4.0));
    screen.wheel(-TALL * 1.5);
    let middle = f32::from(screen.handle().unwrap().center().y);
    assert!((middle - TALL / 2.0).abs() < 1.0, "half way: {middle}");
    screen.wheel(-1e5);
    assert_eq!(screen.handle().unwrap().bottom(), px(TALL - INSET));
}

#[gpui::test]
fn the_handle_goes_with_the_pointer_and_what_scrolls_with_it(cx: &mut TestAppContext) {
    let mut screen = show(Page::Area(TALL * 4.0), cx);
    screen.press(50.0);
    screen.drag(195.0, 150.0);
    assert!((screen.top() - (INSET + 100.0)).abs() < 0.01);
    // Out of the bar and past the window's end it goes on.
    screen.drag(20.0, 5_000.0);
    assert_eq!(screen.handle().unwrap().bottom(), px(TALL - INSET));
    screen.drag(195.0, 50.0);
    assert!(
        (screen.top() - INSET).abs() < 0.01,
        "back where it was taken"
    );
    screen.let_go(50.0);
    screen
        .cx
        .simulate_mouse_move(point(px(195.0), px(300.0)), None, Modifiers::default());
    assert!((screen.top() - INSET).abs() < 0.01, "let go, it stays");
    let under = screen
        .view
        .read_with(screen.cx, |view, _| view.pressed_under.get());
    assert!(!under, "what's under the bar isn't pressed");
}

#[gpui::test]
fn a_press_beside_the_handle_moves_by_a_page(cx: &mut TestAppContext) {
    let mut screen = show(Page::Area(TALL * 4.0), cx);
    let page = (TALL - 2.0 * INSET - 99.0) * 0.9 / 3.0;
    screen.press(390.0);
    screen.let_go(390.0);
    assert!(
        (screen.top() - INSET - page).abs() < 0.5,
        "{}",
        screen.top()
    );
    screen.press(5.0);
    screen.let_go(5.0);
    assert!((screen.top() - INSET).abs() < 0.01);
}

#[gpui::test]
fn rows_of_one_height_have_it_too(cx: &mut TestAppContext) {
    let place = UniformListScrollHandle::new();
    let mut screen = show(Page::Equal(200, place.clone()), cx);
    screen.press(10.0);
    screen.drag(195.0, 2_000.0);
    screen.let_go(2_000.0);
    assert_eq!(place.is_scrolled_to_end(), Some(true));
    assert_eq!(screen.handle().unwrap().bottom(), px(TALL - INSET));
}

/// Rows of 20 pixels, and every seventh a picture's 300.
fn uneven(count: usize) -> Vec<f32> {
    let height = |ix| if ix % 7 == 3 { 300.0 } else { 20.0 };
    (0..count).map(height).collect()
}

#[gpui::test]
fn scrolling_up_past_rows_higher_than_guessed_never_moves_the_handle_down(cx: &mut TestAppContext) {
    let (mut screen, _) = rows(uneven(200), cx);
    assert_eq!(screen.handle().unwrap().bottom(), px(TALL - INSET));
    let mut last = screen.top();
    for step in 0..400 {
        screen.wheel(37.0);
        let top = screen.top();
        // Less than a pixel is the handle's length, which goes by what's been drawn.
        assert!(top <= last + 1.0, "step {step}: from {last} to {top}");
        assert!(last - top < 12.0, "step {step}: from {last} to {top}");
        last = top;
    }
    assert!(last < 40.0, "{last}: near the top");
}

#[gpui::test]
fn dragging_a_list_reaches_both_ends_and_never_turns_round(cx: &mut TestAppContext) {
    let (mut screen, state) = rows(uneven(200), cx);
    let start = screen.top() + 5.0;
    screen.press(start);
    let mut last = f32::MAX;
    let mut y = start;
    while y > 7.0 {
        y -= 3.0;
        screen.drag(195.0, y);
        let row = row_at_top(&state);
        assert!(row <= last, "at {y}: from row {last} to {row}");
        let off = screen.top() - (y - 5.0);
        assert!(off.abs() < 1.5, "at {y}, {off} from the pointer");
        last = row;
    }
    screen.drag(195.0, 0.0);
    assert_eq!(row_at_top(&state), 0.0);
    screen.drag(195.0, 1_000.0);
    screen.let_go(1_000.0);
    assert!(
        state.is_following_tail(),
        "and it follows its newest row again"
    );
}

#[gpui::test]
fn letting_go_leaves_the_handle_where_it_was_held(cx: &mut TestAppContext) {
    let (mut screen, _) = rows(uneven(200), cx);
    let start = screen.top() + 5.0;
    screen.press(start);
    for y in [300.0, 210.0, 150.0] {
        screen.drag(195.0, y);
    }
    let held = screen.top();
    screen.let_go(150.0);
    assert!(
        (screen.top() - held).abs() < 6.0,
        "{held}, {}",
        screen.top()
    );
}

#[gpui::test]
fn older_rows_that_were_counted_leave_the_handle_where_it_is(cx: &mut TestAppContext) {
    let (mut screen, _) = rows(uneven(50), cx);
    screen
        .view
        .update(screen.cx, |view, _| view.unloaded = 150.0);
    screen.draw();
    for _ in 0..30 {
        screen.wheel(100.0);
    }
    let before = screen.handle().unwrap();
    assert!(
        before.top() > px(200.0),
        "three quarters are to come: {before:?}"
    );
    screen.load(uneven(50), 100.0);
    let after = screen.handle().unwrap();
    assert!(
        (after.top() - before.top()).abs() < px(2.0),
        "{before:?} {after:?}"
    );
    assert!((after.size.height - before.size.height).abs() < px(6.0));
}

#[gpui::test]
fn older_rows_that_come_during_a_drag_dont_move_whats_read(cx: &mut TestAppContext) {
    let (mut screen, state) = rows(uneven(100), cx);
    let start = screen.top() + 5.0;
    screen.press(start);
    screen.drag(195.0, 200.0);
    screen.drag(195.0, 100.0);
    let (row, top) = (row_at_top(&state), screen.top());
    assert!(row > 5.0);
    // Nobody knew of these, so there's no telling where the handle ought to be. It stays
    // under the pointer and what was above it is longer now.
    screen.load(uneven(50), 0.0);
    assert!((screen.top() - top).abs() < 0.01, "the pointer has it");
    let mut last = row_at_top(&state);
    for y in (5..100).rev().step_by(5) {
        screen.drag(195.0, y as f32);
        let row = row_at_top(&state);
        assert!(row <= last, "up is up: from {last} to {row}");
        last = row;
    }
    screen.drag(195.0, 0.0);
    assert_eq!(row_at_top(&state), 0.0);
}

#[gpui::test]
fn a_drag_above_whats_loaded_waits_and_goes_on_as_it_comes(cx: &mut TestAppContext) {
    let (mut screen, state) = rows(uneven(50), cx);
    screen
        .view
        .update(screen.cx, |view, _| view.unloaded = 150.0);
    screen.draw();
    let start = screen.top() + 5.0;
    screen.press(start);
    screen.drag(195.0, 0.0);
    assert_eq!(row_at_top(&state), 0.0, "as far as there is");
    let waits = screen.top();
    assert!(waits > 200.0, "it stays where that is: {waits}");
    let asked = screen.view.read_with(screen.cx, |view, _| view.moved);
    assert!(asked > 0, "whoever loads them hears of it");
    screen.load(uneven(50), 100.0);
    assert_eq!(row_at_top(&state), 0.0, "on to the new first one");
    assert!(screen.top() < waits - 50.0);
    screen.load(uneven(100), 0.0);
    assert_eq!(row_at_top(&state), 0.0);
    assert!(screen.top() < 3.0, "all the way: {}", screen.top());
}

/// Without a guess at their heights, a list is as long as what's been drawn of it.
#[gpui::test]
fn a_hard_push_of_the_wheel_doesnt_end_at_the_newest_row(cx: &mut TestAppContext) {
    let (mut screen, state) = rows(vec![40.0; 500], cx);
    state.scroll_to(ListOffset {
        item_ix: 100,
        offset_in_item: px(0.0),
    });
    screen.draw();
    screen.wheel(-2_000.0);
    let row = row_at_top(&state);
    assert!((row - 150.0).abs() < 10.0, "fifty rows on, not at {row}");
}

impl Screen<'_> {
    /// Several notches before the next frame.
    fn notches(&mut self, lines: &[f32]) {
        let view = self.view.clone();
        let lines = lines.to_vec();
        self.cx.update(|window, cx| {
            let _ = &view;
            for by in lines {
                let notch = ScrollEvent {
                    position: point(px(50.0), px(50.0)),
                    delta: ScrollDelta::Lines(point(0.0, by)),
                    ..Default::default()
                };
                window.dispatch_event(gpui::PlatformInput::Scroll(notch), cx);
            }
        });
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn a_notch_of_the_wheel_goes_as_far_in_a_list_as_in_an_area(cx: &mut TestAppContext) {
    let (mut screen, state) = rows(vec![10.0; 500], cx);
    state.scroll_to(ListOffset {
        item_ix: 200,
        offset_in_item: px(0.0),
    });
    screen.draw();
    let gone = |row: f32| (row * 10.0).round();
    screen.notches(&[-3.0]);
    assert_eq!(
        gone(row_at_top(&state) - 200.0),
        (3.0 * notch::LINE).round()
    );
    screen.notches(&[3.0, 3.0]);
    assert_eq!(
        gone(row_at_top(&state) - 200.0),
        (-3.0 * notch::LINE).round()
    );
}

#[gpui::test]
fn a_notch_in_an_area_goes_as_far_and_no_further_than_it_ends(cx: &mut TestAppContext) {
    let mut screen = show(Page::Area(TALL * 4.0), cx);
    let room = TALL - 2.0 * INSET - 99.0;
    let gone = |top: f32| (top - INSET) / room * TALL * 3.0;
    screen.notches(&[-3.0]);
    assert!((gone(screen.top()) - 3.0 * notch::LINE).abs() < 1.0);
    screen.notches(&[3.0]);
    assert!(gone(screen.top()).abs() < 1.0);
    screen.notches(&[3.0]);
    assert!(gone(screen.top()).abs() < 1.0);
}

/// Something that scrolls without its bar doesn't say how much there is.
#[test]
fn everything_that_scrolls_up_and_down_has_its_bar() {
    fn look_in(folder: &std::path::Path, without: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                look_in(&path, without);
                continue;
            }
            let name = path.to_string_lossy().replace('\\', "/");
            let is_ours = name.contains("/ui/scrollbar") || name.contains("tests");
            if is_ours || !name.ends_with(".rs") {
                continue;
            }
            let code = std::fs::read_to_string(&path).unwrap();
            let code = code.split("#[cfg(test)]\nmod ").next().unwrap();
            let lists = code.matches("uniform_list(\"").count() + code.matches(" list(\n").count();
            if code.contains("overflow_y_scroll") || code.matches(".scrollbar(").count() < lists {
                without.push(name);
            }
        }
    }
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut without = Vec::new();
    look_in(&src, &mut without);
    assert!(
        without.is_empty(),
        "use scrolls, scrolls_with or scrollbar (ui/scrollbar.rs): {without:?}"
    );
}
