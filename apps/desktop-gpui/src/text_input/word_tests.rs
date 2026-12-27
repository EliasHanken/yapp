//! A double-click takes the word, or whatever character, under the pointer; in a box with
//! several lines, and in a message.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    Context, Entity, IntoElement, Modifiers, MouseButton, MouseDownEvent, ParentElement as _,
    Pixels, Point, Render, Styled as _, TestAppContext, VisualTestContext, Window, div, point, px,
};

use super::TextInput;
use super::tests::{colors, show};
use crate::selectable_text::{SelectEvent, SelectableText};
use crate::text_layout::Layout;

/// What's pressed twice in it, and what that selects.
const TEXT: &str = "Hi!\n\nso \u{1f44d} ok\nend";
const PRESSED: [(&str, Range<usize>, Range<usize>); 7] = [
    ("the last letter of a word", 1..2, 0..2),
    ("right of a line", 3..3, 2..3),
    ("an empty line", 4..4, 4..4),
    ("a word before an emoji", 6..7, 5..7),
    ("an emoji", 8..12, 8..12),
    ("the space after it", 12..13, 12..13),
    ("right of the last line", 19..19, 16..19),
];

/// On the far half of the character at `on` in `layout`, or right of it if there's none.
fn far_half(layout: &Layout, on: &Range<usize>) -> Point<Pixels> {
    let (left, right) = (layout.position_for(on.start), layout.position_for(on.end));
    let x = match on.is_empty() {
        true => left.x + px(60.),
        false => left.x + (right.x - left.x) * 0.8,
    };
    point(x, left.y + layout.line_height / 2.)
}

fn press(cx: &mut VisualTestContext, position: Point<Pixels>, click_count: usize) {
    cx.simulate_event(MouseDownEvent {
        position,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count,
        first_mouse: false,
    });
    cx.run_until_parked();
}

fn up(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

fn lines(cx: &mut TestAppContext) -> (Entity<TextInput>, &mut VisualTestContext) {
    let (input, cx) = show(cx, |cx| {
        TextInput::new("Message", colors(), cx)
            .multiline(8)
            .with_text(TEXT)
    });
    cx.run_until_parked();
    (input, cx)
}

/// Where `on` is in the window.
fn place(
    input: &Entity<TextInput>,
    cx: &mut VisualTestContext,
    on: &Range<usize>,
) -> Point<Pixels> {
    input.read_with(cx, |i, _| {
        let layout = i.last_layout.as_ref().expect("drawn");
        i.last_bounds.expect("drawn").origin + far_half(layout, on)
    })
}

#[gpui::test]
fn a_double_click_in_several_lines_takes_whats_under_it(cx: &mut TestAppContext) {
    let (input, cx) = lines(cx);
    for (what, on, selected) in PRESSED {
        let at = place(&input, cx, &on);
        for nth in [1, 2] {
            press(cx, at, nth);
            up(cx, at);
        }
        assert_eq!(
            input.read_with(cx, |i, _| i.selection()),
            selected,
            "{what}"
        );
    }
}

#[gpui::test]
fn a_drag_after_a_double_click_goes_over_lines(cx: &mut TestAppContext) {
    let (input, cx) = lines(cx);
    let from = place(&input, cx, &(5..6));
    let below = place(&input, cx, &(17..18));
    let above = place(&input, cx, &(0..1));
    press(cx, from, 1);
    up(cx, from);
    press(cx, from, 2);
    for (to, selected) in [(below, 5..19), (above, 0..7)] {
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        assert_eq!(input.read_with(cx, |i, _| i.selection()), selected);
    }
}

type Picked = Rc<RefCell<Option<Range<usize>>>>;

struct Message(Picked);

impl Render for Message {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let picked = self.0.clone();
        let text = SelectableText::new(TEXT, gpui::black(), move |event, _, _| {
            if let SelectEvent::Select(range) = event {
                *picked.borrow_mut() = Some(range);
            }
        });
        div().size_full().flex().flex_col().child(text)
    }
}

/// The same text in the same letters as the box, so everything is in the same place.
#[gpui::test]
fn a_double_click_in_a_message_takes_whats_under_it(cx: &mut TestAppContext) {
    let places: Vec<_> = {
        let (input, cx) = lines(cx);
        let origin = input.read_with(cx, |i, _| i.last_bounds.expect("drawn").origin);
        let places = PRESSED.map(|(_, on, _)| place(&input, cx, &on) - origin);
        places.into_iter().collect()
    };
    let picked = Picked::default();
    let shows = picked.clone();
    let (_, cx) = cx.add_window_view(|_, _| Message(shows));
    cx.run_until_parked();
    for ((what, _, selected), at) in PRESSED.into_iter().zip(places) {
        for nth in [1, 2] {
            press(cx, at, nth);
            up(cx, at);
        }
        assert_eq!(picked.take(), Some(selected), "{what}");
    }
}
