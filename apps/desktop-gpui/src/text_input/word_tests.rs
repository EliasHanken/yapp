//! A double-click takes the word, or whatever character, under the pointer; in a box with
//! several lines, and in a message.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    Context, Entity, EntityInputHandler as _, Focusable as _, IntoElement, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, ParentElement as _, Pixels, Point, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, div, point, px,
};

use super::tests::{colors, rich, show};
use super::{Submit, TextInput};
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

/// The box with `text`, the keys in it, and what `Submit` does where it's the message box.
fn written<'a>(
    cx: &'a mut TestAppContext,
    text: &'static str,
) -> (Entity<TextInput>, &'a mut VisualTestContext) {
    cx.update(crate::keys::bind_keys);
    let (input, cx) = show(cx, move |cx| {
        TextInput::new("Message", colors(), cx)
            .multiline(8)
            .with_text(text)
    });
    cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));
    let sent = cx.update(|window, cx| {
        window.subscribe(&input, cx, |input, _: &Submit, window, cx| {
            input.update(cx, |input, cx| input.clear(window, cx))
        })
    });
    sent.detach();
    cx.run_until_parked();
    (input, cx)
}

/// What's selected is in the text, and between two characters of it.
fn assert_sound(input: &Entity<TextInput>, cx: &mut VisualTestContext, when: &str) {
    input.read_with(cx, |i, _| {
        let selected = i.selection();
        assert!(
            i.text().get(selected.clone()).is_some(),
            "{when}: {selected:?} in {:?}",
            i.text()
        );
    });
}

/// `on` in `text` is clicked `clicks` times, the last one held while `key` is pressed and the
/// pointer moves: the hold is over, so an x typed then makes it `after`.
fn held(
    cx: &mut TestAppContext,
    (text, on): (&'static str, Range<usize>),
    clicks: usize,
    key: &str,
    after: &str,
) {
    let what = format!("{key} with click {clicks} held in {text:?}");
    let (input, cx) = written(cx, text);
    let at = place(&input, cx, &on);
    for nth in 1..clicks {
        press(cx, at, nth);
        up(cx, at);
    }
    press(cx, at, clicks);
    cx.simulate_keystrokes(key);
    for by in [1., 2., -30.] {
        let to = at + point(px(by), px(0.));
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        assert_sound(&input, cx, &what);
    }
    cx.simulate_input("x");
    let written = input.read_with(cx, |i, _| i.text().to_owned());
    assert_eq!(written, after, "{what}");
    up(cx, at);
    assert_sound(&input, cx, &what);
}

#[gpui::test]
fn a_key_with_a_word_held_ends_the_hold(cx: &mut TestAppContext) {
    held(cx, ("foo bar", 5..6), 2, "backspace", "foo x");
    held(cx, ("foo bar", 5..6), 2, "a", "foo ax");
}

#[gpui::test]
fn cutting_a_held_word_ends_the_hold(cx: &mut TestAppContext) {
    held(cx, ("foo bar", 5..6), 2, "cmd-x", "foo x");
}

#[gpui::test]
fn sending_with_a_word_held_ends_the_hold(cx: &mut TestAppContext) {
    held(cx, ("foo bar", 5..6), 2, "enter", "x");
}

#[gpui::test]
fn a_held_third_click_ends_with_the_text(cx: &mut TestAppContext) {
    held(cx, ("foo bar", 5..6), 3, "backspace", "x");
    held(cx, ("foo bar", 5..6), 3, "cmd-x", "x");
}

/// Where the word ended is inside a character of what's left.
#[gpui::test]
fn a_held_word_before_emoji_ends_with_the_text(cx: &mut TestAppContext) {
    let thumbs = "abc \u{1f44d}\u{1f44d}";
    held(cx, (thumbs, 1..2), 2, "backspace", "x \u{1f44d}\u{1f44d}");
    let around = "\u{1f44d} \u{1f44d}";
    held(cx, (around, 5..9), 2, "backspace", "\u{1f44d} x");
}

/// Every other way the text changes, with one click held or more.
#[gpui::test]
fn a_held_click_is_over_however_the_text_changes(cx: &mut TestAppContext) {
    type Change = fn(&mut TextInput, &mut Window, &mut Context<TextInput>);
    let changes: [(&str, Change); 7] = [
        ("set", |i, _, cx| i.set_text("\u{1f44d}", cx)),
        ("cleared", |i, window, cx| i.clear(window, cx)),
        ("a completion", |i, _, cx| i.replace(0..11, "\u{1f44d}", cx)),
        ("wrapped", |i, _, cx| i.insert_pair("\u{1f44d}", "", cx)),
        ("formatted", |i, _, cx| i.code_block(cx)),
        ("typed", |i, window, cx| {
            i.replace_text_in_range(Some(0..11), "\u{1f44d}", window, cx)
        }),
        ("composed", |i, window, cx| {
            i.replace_and_mark_text_in_range(Some(0..11), "\u{1f44d}", None, window, cx)
        }),
    ];
    for (how, change) in changes {
        for clicks in 1..=3 {
            let what = format!("{how}, click {clicks} held");
            let (input, cx) = written(cx, "foo bar baz");
            input.update(cx, |i, _| i.formatting = Some(rich()));
            let at = place(&input, cx, &(9..10));
            for nth in 1..clicks {
                press(cx, at, nth);
                up(cx, at);
            }
            press(cx, at, clicks);
            let (kept, changed) = cx.update(|window, cx| {
                input.update(cx, |i, cx| {
                    change(i, window, cx);
                    // Before it's drawn again, places are those of the text there was.
                    let kept = i.selection();
                    let moved = MouseMoveEvent {
                        position: at + point(px(9.), px(0.)),
                        pressed_button: Some(MouseButton::Left),
                        modifiers: Modifiers::none(),
                    };
                    i.on_mouse_move(&moved, window, cx);
                    (kept, i.selection())
                })
            });
            assert_eq!(changed, kept, "{what}");
            assert_sound(&input, cx, &what);
            let to = at + point(px(-20.), px(0.));
            cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
            assert_eq!(input.read_with(cx, |i, _| i.selection()), kept, "{what}");
        }
    }
}

/// A press before a changed text is drawn finds its place in the text there was.
#[gpui::test]
fn a_press_before_the_text_is_drawn_stays_in_it(cx: &mut TestAppContext) {
    for clicks in 1..=3 {
        for shift in [false, true] {
            let what = format!("click {clicks}, shift {shift}");
            let (input, cx) = written(cx, "foo bar baz");
            let at = place(&input, cx, &(1..2));
            let far = place(&input, cx, &(9..10));
            for position in [at, far] {
                input.update(cx, |i, cx| i.set_text("foo bar baz", cx));
                cx.run_until_parked();
                cx.update(|window, cx| {
                    input.update(cx, |i, cx| {
                        i.set_text("\u{1f44d}", cx);
                        let down = MouseDownEvent {
                            position,
                            modifiers: Modifiers {
                                shift,
                                ..Modifiers::none()
                            },
                            button: MouseButton::Left,
                            click_count: clicks,
                            first_mouse: false,
                        };
                        i.on_mouse_down(&down, window, cx);
                        let moved = MouseMoveEvent {
                            position: position + point(px(9.), px(0.)),
                            pressed_button: Some(MouseButton::Left),
                            modifiers: Modifiers::none(),
                        };
                        let held = i.selection();
                        assert!(i.text().get(held.clone()).is_some(), "{what}: {held:?}");
                        i.on_mouse_move(&moved, window, cx);
                        let on = i.selection();
                        assert!(i.text().get(on.clone()).is_some(), "{what}: {on:?}");
                        i.drag_ends();
                    })
                });
            }
        }
    }
}

/// Typed before a mark that joins it, a letter keeps the caret behind it.
#[gpui::test]
fn the_caret_stays_behind_what_joins_the_text_after_it(cx: &mut TestAppContext) {
    let (input, cx) = written(cx, "\u{301}");
    cx.simulate_keystrokes("home");
    cx.simulate_input("ab");
    assert_eq!(input.read_with(cx, |i, _| i.text().to_owned()), "ab\u{301}");
}

/// A family is one character: a press on it or beside it is never in the middle.
#[gpui::test]
fn a_press_never_lands_inside_an_emoji_of_several_parts(cx: &mut TestAppContext) {
    const FAMILY: &str = "\u{1f469}\u{200d}\u{1f469}\u{200d}\u{1f466}";
    let (input, cx) = written(cx, FAMILY);
    let start = input.read_with(cx, |i, _| i.last_bounds.expect("drawn").origin);
    for x in 0..120 {
        press(cx, start + point(px(x as f32), px(5.)), 1);
        let at = input.read_with(cx, |i, _| i.selection().start);
        assert!([0, FAMILY.len()].contains(&at), "{at} at {x}");
    }
}
