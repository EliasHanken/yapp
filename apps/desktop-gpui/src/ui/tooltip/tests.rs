mod by_keys;

use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, size};

use super::*;
use crate::icons::Icon;
use crate::motion::frames::{frame, until_still};
use crate::ui::icon_button::icon_button;

const NAMES: [&str; 4] = ["Pins", "Search", "People", "More"];

/// Four buttons in a row, as over a channel.
struct Row {
    draws: usize,
}

impl Render for Row {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.draws += 1;
        let t = Theme::load(false);
        let buttons = NAMES.map(|name| icon_button(name, Icon::Add, name, &t));
        div()
            .size_full()
            .child(div().flex().gap(px(2.0)).p(px(100.0)).children(buttons))
    }
}

fn row(cx: &mut TestAppContext) -> (gpui::Entity<Row>, &mut VisualTestContext) {
    let (row, cx) = cx.add_window_view(|_, _| Row { draws: 0 });
    cx.simulate_resize(size(px(600.0), px(400.0)));
    (row, cx)
}

fn to(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_move(at, None, Modifiers::none());
}

fn over(cx: &mut VisualTestContext, name: &'static str) {
    let at = cx.debug_bounds(name).expect("drawn").center();
    to(cx, at);
}

fn off(cx: &mut VisualTestContext) {
    to(cx, point(px(400.0), px(300.0)));
}

fn after(cx: &mut VisualTestContext, wait: Duration) {
    cx.executor().advance_clock(wait);
    cx.run_until_parked();
}

/// The one that's drawn.
fn up(cx: &mut VisualTestContext) -> Option<&'static str> {
    let drawn = ["Pins", "Search", "People", "More"].into_iter().zip([
        "tooltip: Pins",
        "tooltip: Search",
        "tooltip: People",
        "tooltip: More",
    ]);
    let up: Vec<_> = (drawn.filter(|(_, hint)| cx.debug_bounds(hint).is_some()))
        .map(|(name, _)| name)
        .collect();
    assert!(up.len() < 2, "one at a time: {up:?}");
    up.first().copied()
}

const A_MOMENT: Duration = Duration::from_millis(10);

#[gpui::test]
fn the_first_waits_for_a_rest(cx: &mut TestAppContext) {
    let (_, cx) = row(cx);
    for name in NAMES {
        over(cx, name);
        after(cx, FIRST_AFTER / 3);
        assert_eq!(up(cx), None, "on the way past {name}");
    }
    after(cx, FIRST_AFTER - FIRST_AFTER / 3 - A_MOMENT);
    assert_eq!(up(cx), None);
    after(cx, A_MOMENT);
    assert_eq!(up(cx), Some("More"));
    assert_eq!(until_still(cx), 0, "it's in its place from the first");
}

#[gpui::test]
fn the_next_is_there_at_once_and_none_is_ever_missing_between(cx: &mut TestAppContext) {
    let (_, cx) = row(cx);
    over(cx, "Pins");
    after(cx, FIRST_AFTER);
    assert_eq!(up(cx), Some("Pins"));
    for name in ["Search", "People", "More", "People", "Search"] {
        over(cx, name);
        assert_eq!(up(cx), Some(name), "no time has passed");
    }
}

#[gpui::test]
fn across_a_gap_the_next_is_at_once_and_later_it_waits_again(cx: &mut TestAppContext) {
    let (row, cx) = row(cx);
    over(cx, "Pins");
    after(cx, FIRST_AFTER);
    off(cx);
    assert_eq!(up(cx), None, "it went at once");
    after(cx, NEXT_WITHIN - A_MOMENT);
    over(cx, "Search");
    assert_eq!(up(cx), Some("Search"));
    off(cx);
    after(cx, NEXT_WITHIN + A_MOMENT);
    let draws = row.read_with(cx, |row, _| row.draws);
    after(cx, Duration::from_secs(5));
    assert!(!frame(cx));
    let later = row.read_with(cx, |row, _| row.draws);
    assert_eq!(later, draws, "nothing is drawn at rest");
    over(cx, "People");
    after(cx, FIRST_AFTER - A_MOMENT);
    assert_eq!(up(cx), None, "as the first");
    after(cx, A_MOMENT);
    assert_eq!(up(cx), Some("People"));
}

#[gpui::test]
fn a_press_takes_it_away_and_it_isnt_back_at_once(cx: &mut TestAppContext) {
    let (_, cx) = row(cx);
    over(cx, "Pins");
    after(cx, FIRST_AFTER);
    let at = cx.debug_bounds("Pins").unwrap().center();
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    assert_eq!(up(cx), None);
    to(cx, at + point(px(1.0), px(0.0)));
    after(cx, A_MOMENT);
    assert_eq!(up(cx), None, "the hand only shook");
    over(cx, "Search");
    after(cx, A_MOMENT);
    assert_eq!(up(cx), None, "nor is the next: you're done reading");
}

#[gpui::test]
fn it_lies_over_none_of_the_row(cx: &mut TestAppContext) {
    let (_, cx) = row(cx);
    for name in NAMES {
        over(cx, name);
        after(cx, FIRST_AFTER);
        let hint = cx.debug_bounds("tooltip").expect("up");
        for other in NAMES {
            let button = cx.debug_bounds(other).unwrap();
            assert!(!hint.intersects(&button), "{name}'s over {other}");
        }
    }
}

const WINDOW: Size<Pixels> = size(px(800.0), px(600.0));
const HINT: Size<Pixels> = size(px(100.0), px(26.0));

fn by(side: Side, [x, y, w, h]: [f32; 4], pointer: f32) -> Point<Pixels> {
    let by = By {
        control: Rc::new(Cell::new(Bounds::new(
            point(px(x), px(y)),
            size(px(w), px(h)),
        ))),
        side,
        pointer: Some(px(pointer)),
    };
    by.place(HINT, WINDOW)
}

#[test]
fn it_stands_under_its_control_or_over_it_at_the_windows_foot() {
    let small = |x, y| by(Side::Under, [x, y, 30.0, 30.0], x);
    assert_eq!(small(300.0, 100.0), point(px(265.0), px(136.0)));
    assert_eq!(small(300.0, 560.0), point(px(265.0), px(528.0)));
    assert_eq!(small(765.0, 100.0).x, px(692.0), "within the window");
}

#[test]
fn of_something_wide_its_at_the_pointer() {
    let wide = |pointer| by(Side::Under, [100.0, 100.0, 600.0, 30.0], pointer).x;
    assert_eq!(wide(300.0), px(250.0));
    assert_eq!(wide(110.0), px(100.0), "within what it's of");
    assert_eq!(wide(690.0), px(600.0));
}

#[test]
fn in_a_list_and_in_the_rail_its_beside() {
    let row = |x, w| by(Side::Beside, [x, 100.0, w, 30.0], x);
    assert_eq!(row(64.0, 200.0), point(px(270.0), px(102.0)));
    assert_eq!(
        row(600.0, 200.0),
        point(px(494.0), px(102.0)),
        "the other side"
    );
    assert_eq!(row(64.0, 700.0).y, px(136.0), "no room on either");
    let in_rail = by(Side::Under, [12.0, 100.0, 40.0, 40.0], 20.0);
    assert_eq!(in_rail, point(px(58.0), px(107.0)));
}
