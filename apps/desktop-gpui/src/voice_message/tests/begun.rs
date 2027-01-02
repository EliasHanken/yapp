//! How a recording begins with the mouse, and what isn't meant to begin one.

use gpui::{Modifiers, MouseButton};

use super::*;
use crate::shell_fixture::{message, person};

fn mic(o: &mut Opened<'_>) -> gpui::Point<gpui::Pixels> {
    let at = o.cx.debug_bounds("composer-voice").expect("the button");
    at.center()
}

/// A channel with something in its list: where there's nothing, the keys can't go there, and come
/// back to the field.
fn with_a_list(cx: &mut TestAppContext) -> Opened<'_> {
    open_with(cx, true, |channel| {
        vec![message(channel, 1, &person("Ann"), "Lunch, anyone?")]
    })
}

/// Nobody writes, and then there's a double click `at` a place in the field.
fn double_click_at_rest(o: &mut Opened<'_>, at: gpui::Point<gpui::Pixels>) {
    o.update(|s, window, cx| {
        window.focus(&s.list_focus, cx);
        s.let_boxes_rest();
        cx.notify();
    });
    assert!(o.cx.debug_bounds("composer-voice").is_none(), "it rests");
    for click_count in [1, 2] {
        o.cx.simulate_event(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count,
            first_mouse: false,
        });
        o.cx.simulate_event(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count,
        });
        o.cx.run_until_parked();
    }
}

/// Begun with the mouse, Enter stops it as when it's begun with the keys.
#[gpui::test]
fn begun_with_the_mouse_its_stop_has_the_keys(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let at = mic(&mut o);
    o.cx.simulate_click(at, Modifiers::none());
    assert_eq!(o.now(), Now::Recording);
    o.wait_until("some sound", |o| !o.length().is_zero());
    let focused = o.focused();
    o.cx.simulate_keystrokes("enter");
    let keystroke = gpui::Keystroke::parse("enter").expect("a key");
    o.cx.simulate_event(gpui::KeyUpEvent { keystroke });
    assert!(o.is_ending(), "the keys are on {focused:?}");
}

/// A double click into the resting field is for writing, and records nothing.
#[gpui::test]
fn a_double_click_into_the_resting_field_records_nothing(cx: &mut TestAppContext) {
    let mut o = with_a_list(cx);
    let at = mic(&mut o);
    double_click_at_rest(&mut o, at);
    assert_eq!(o.now(), Now::Nothing);
}

/// A double click into the resting field where emoji comes opens nothing either.
#[gpui::test]
fn a_double_click_into_the_resting_field_opens_no_emoji(cx: &mut TestAppContext) {
    let mut o = with_a_list(cx);
    let at =
        o.cx.debug_bounds("composer-emoji")
            .expect("the button")
            .center();
    double_click_at_rest(&mut o, at);
    assert!(!o.update(|s, _, _| s.has_modal()));
}

/// The button is held and another channel opens: nothing records on, and letting go is nothing.
#[gpui::test]
fn held_as_the_field_goes_it_ends(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let at = mic(&mut o);
    o.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    o.wait_until("some sound", |o| !o.length().is_zero());
    let elsewhere = o.elsewhere;
    o.update(|s, _, cx| s.select_channel(elsewhere, cx));
    o.wait_until("it ends", |o| o.is_ending() || o.now() != Now::Recording);
    o.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    o.wait_until("it's closed", |o| o.now() != Now::Recording);
}
