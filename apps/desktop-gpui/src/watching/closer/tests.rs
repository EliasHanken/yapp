//! Closer to a share: the wheel, a drag, the keys and the buttons, and when it's whole again.

use std::sync::Arc;

use gpui::{Modifiers, ScrollDelta, TestAppContext, TouchPhase, VisualTestContext};
use yapp_client_core::call::{Picture, ShareFrame};
use yapp_domain::UserId;

use super::*;
use crate::a11y_tree;
use crate::shell_fixture::Opened;
use crate::watch_and_talk::tests::watching;

const WIDE: (u32, u32) = (192, 108);

/// A picture of Ada's large share comes.
fn comes(o: &mut Opened<'_>, (width, height): (u32, u32)) {
    o.shell(|s, _, cx| {
        let ada = s.enlarged_share.expect("large");
        let picture = Picture::Bgra(Arc::new(vec![9; (width * height * 4) as usize]));
        let frame = ShareFrame {
            width,
            height,
            picture,
        };
        s.client.pretend_share_frame(ada, frame);
        s.share_frame_came(ada, cx);
    });
    o.cx.run_until_parked();
}

/// Ada's screen large in a window this wide, with its first picture.
fn large(cx: &mut TestAppContext, width: f32) -> Opened<'_> {
    let mut o = watching(cx, width);
    comes(&mut o, WIDE);
    o
}

fn room(o: &mut Opened<'_>) -> Bounds<Pixels> {
    o.shell(|s, _, _| s.closer.room)
}

fn says(o: &mut Opened<'_>) -> String {
    o.shell(|s, _, _| s.closer.says())
        .expect("a picture is there")
}

fn turn(cx: &mut VisualTestContext, at: Point<Pixels>, by: f32) {
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.0), px(by))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
    });
    cx.run_until_parked();
}

/// Where the picture is, all of it, seen or not.
fn picture(o: &mut Opened<'_>) -> Bounds<Pixels> {
    (o.cx.debug_bounds("closer-picture")).unwrap_or_else(|| room(o))
}

fn near(a: Pixels, b: Pixels) -> bool {
    (a - b).abs() < px(1.0)
}

#[gpui::test]
fn the_wheel_goes_closer_to_what_is_under_the_pointer(cx: &mut TestAppContext) {
    let mut o = large(cx, 1200.0);
    let place = room(&mut o);
    assert_eq!(says(&mut o), "100%");
    let at = place.center() + point(px(90.0), px(40.0));
    turn(o.cx, at, 240.0);
    assert_eq!(says(&mut o), "200%");
    let now = picture(&mut o);
    assert!(near(now.size.width, place.size.width * 2.0), "{now:?}");
    let part = |of: Bounds<Pixels>| (at.x - of.left()) / of.size.width;
    assert!((part(place) - part(now)).abs() < 0.002, "{now:?}");
    turn(o.cx, at, -2400.0);
    assert_eq!(says(&mut o), "100%");
    assert!(o.cx.debug_bounds("closer-picture").is_none(), "as it was");
}

#[gpui::test]
fn a_drag_moves_it_to_its_edge_and_two_quick_presses_dont_leave(cx: &mut TestAppContext) {
    let mut o = large(cx, 1200.0);
    let place = room(&mut o);
    let middle = place.center();
    turn(o.cx, middle, 240.0);
    let left = MouseButton::Left;
    let none = Modifiers::default();
    o.cx.simulate_mouse_down(middle, left, none);
    o.cx.simulate_mouse_move(middle + point(px(30.0), px(0.0)), left, none);
    let now = picture(&mut o);
    assert!(near(now.center().x, middle.x + px(30.0)), "{now:?}");
    o.cx.simulate_mouse_up(middle, left, none);
    o.cx.simulate_mouse_move(middle - point(px(90.0), px(0.0)), None, none);
    assert_eq!(picture(&mut o), now, "let go of");

    let (from, to) = (px(-200.0), px(200.0));
    for _ in 0..5 {
        o.cx.simulate_mouse_down(middle + point(from, px(0.0)), left, none);
        o.cx.simulate_mouse_move(middle + point(to, px(0.0)), left, none);
        o.cx.simulate_mouse_up(middle + point(to, px(0.0)), left, none);
    }
    let edge = o.shell(|s, _, _| {
        let frame = s.closer.frame().expect("a picture is there");
        frame.placed(s.closer.zoom).0
    });
    assert!(edge.abs() < 1.0, "its edge stops at its place's: {edge}");

    for count in [1, 2] {
        o.cx.simulate_event(gpui::MouseDownEvent {
            position: middle,
            modifiers: none,
            button: left,
            click_count: count,
            first_mouse: false,
        });
        o.cx.simulate_mouse_up(middle, left, none);
    }
    assert!(o.shell(|s, _, _| s.watching_large()), "still large");
    o.press("escape");
    assert!(
        !o.shell(|s, _, _| s.watching_large()),
        "Escape leaves at once"
    );
}

#[gpui::test]
fn the_keys_are_its_own_only_when_nothing_is_written(cx: &mut TestAppContext) {
    let mut o = large(cx, 1200.0);
    o.bring_to_front();
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    o.cx.simulate_input("+-0");
    assert_eq!(says(&mut o), "100%");
    let typed = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(typed, "+-0");
    o.shell(|s, window, cx| window.focus(&s.focus, cx));
    for (key, now) in [
        ("+", "125%"),
        ("=", "156%"),
        ("-", "125%"),
        ("0", "100%"),
        ("-", "100%"),
    ] {
        o.press(key);
        assert_eq!(says(&mut o), now, "after {key}");
    }
}

#[gpui::test]
fn its_buttons_are_reached_with_tab_and_say_how_close_you_are(cx: &mut TestAppContext) {
    let mut o = large(cx, 1200.0);
    o.bring_to_front();
    o.tab_to("Zoom in");
    o.press("enter");
    o.press("enter");
    assert!(a11y_tree::tree(o.cx).has("Status", "Zoomed to 156%"));
    o.press("-");
    assert_eq!(says(&mut o), "125%", "the keys are on it");
    o.tab_to("Fit to window");
    o.press("enter");
    assert_eq!(says(&mut o), "100%");
}

#[gpui::test]
fn it_stays_with_the_picture_alone_and_while_it_gets_sharper(cx: &mut TestAppContext) {
    let mut o = large(cx, 1200.0);
    o.bring_to_front();
    let place = room(&mut o);
    turn(o.cx, place.center() + point(px(150.0), px(60.0)), 240.0);
    // Which part of the picture is in the middle of its place.
    let middle = |o: &mut Opened<'_>| {
        let (place, all) = (room(o).center(), picture(o));
        (place.x - all.left()) / all.size.width
    };
    let before = middle(&mut o);
    o.shell(|s, _, cx| s.toggle_only_picture(cx));
    o.cx.run_until_parked();
    assert!(room(&mut o).size.width > place.size.width, "larger");
    assert_eq!(says(&mut o), "200%");
    let alone = middle(&mut o);
    assert!((alone - before).abs() < 0.01, "{alone} was {before}");
    assert!(a11y_tree::tree(o.cx).has("Button", "Fit to window"));
    o.shell(|s, _, cx| s.toggle_only_picture(cx));
    o.cx.run_until_parked();
    assert_eq!(says(&mut o), "200%");

    comes(&mut o, (256, 144));
    assert_eq!(says(&mut o), "200%", "the same, sharper");
    comes(&mut o, (100, 144));
    assert_eq!(says(&mut o), "100%", "another window");
}

#[gpui::test]
fn it_starts_whole_again_on_another_look(cx: &mut TestAppContext) {
    let mut o = large(cx, 1200.0);
    let middle = room(&mut o).center();
    turn(o.cx, middle, 240.0);
    o.shell(|s, _, cx| {
        let ada = s.enlarged_share;
        s.enlarge_share(None, cx);
        s.enlarge_share(ada, cx);
    });
    o.cx.run_until_parked();
    assert_eq!(says(&mut o), "100%");
}

/// The buttons stay on the picture in the smallest window it has them in.
#[gpui::test]
fn its_buttons_have_room(cx: &mut TestAppContext) {
    for width in [1200.0, 900.0, 720.0, 560.0] {
        let mut o = large(cx, width);
        let (place, row) = (room(&mut o), o.cx.debug_bounds("large-buttons"));
        let row = row.expect("drawn");
        assert!(row.left() >= place.left(), "{width}: {row:?} in {place:?}");
    }
}

/// What is noted of it, for a reaction thrown at a spot, is where it's drawn.
#[test]
fn it_says_where_it_is_drawn() {
    let room = Bounds::new(point(px(10.0), px(20.0)), size(px(400.0), px(300.0)));
    let mut closer = Closer {
        share: Some(UserId::new().into()),
        picture: Some((1600, 900)),
        room,
        ..Closer::default()
    };
    let share = closer.share.expect("set");
    assert_eq!(closer.enlarged(share), None);
    let corner = Some(room.origin + point(px(0.0), px(37.5)));
    assert!(closer.zoom(corner, |zoom, at, frame| zoom.zoom_by(2.0, at, frame)));
    let to = closer.enlarged(share).expect("closer").of(room);
    assert!(near(to.left(), room.left()), "{to:?}");
    assert!(near(to.size.width, px(800.0)) && near(to.size.height, px(600.0)));
}
