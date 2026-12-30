//! The camera among the call box's buttons, and the way from it to the camera's menu.

use gpui::{Bounds, Modifiers, MouseButton, Pixels, TestAppContext, px, size};
use yapp_client_core::call::{BlurStrength, CameraEffect, YourCamera};

use super::ARROW;
use crate::a11y_tree::tree;
use crate::call_controls::shell_tests::{focused, in_call};
use crate::call_menu::shell_tests::{ticked, with_a_camera};
use crate::shell_fixture::Opened;

const ARROW_BESIDE: &str = "voice-bar-camera-choices";

fn at(o: &mut Opened<'_>, what: &'static str) -> Bounds<Pixels> {
    o.cx.debug_bounds(what)
        .unwrap_or_else(|| panic!("{what} isn't drawn"))
}

fn click(o: &mut Opened<'_>, what: &'static str) {
    let there = at(o, what).center();
    o.cx.simulate_click(there, Modifiers::none());
    o.cx.run_until_parked();
}

fn right_click(o: &mut Opened<'_>, what: &'static str) {
    let there = at(o, what).center();
    (o.cx).simulate_mouse_down(there, MouseButton::Right, Modifiers::none());
    o.cx.simulate_mouse_up(there, MouseButton::Right, Modifiers::none());
    o.cx.run_until_parked();
}

/// How many of the camera's menus are open.
fn menus(o: &mut Opened<'_>) -> usize {
    let tree = tree(o.cx);
    let menus = tree.with_role("Menu").into_iter();
    menus
        .filter(|menu| menu.label.as_deref() == Some("Camera"))
        .count()
}

#[gpui::test]
fn the_four_buttons_are_equally_wide_and_the_arrow_is_part_of_the_cameras(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (_call, _offered) = with_a_camera(&mut o);
    let row = at(&mut o, "voice-bar-buttons");
    let places = [
        "voice-bar-0", // the microphone
        "voice-bar-1", // the headphones
        "voice-bar-camera-place",
        "voice-bar-share",
    ]
    .map(|button| at(&mut o, button));
    for place in places {
        let off = (place.size.width - places[0].size.width).abs();
        assert!(off < px(0.5), "{places:?}");
        assert_eq!(place.top(), places[0].top());
        assert!(place.left() >= row.left() && place.right() <= row.right());
    }
    let (camera, arrow) = (at(&mut o, "voice-bar-camera"), at(&mut o, ARROW_BESIDE));
    assert!(camera.size.width >= px(28.0), "{camera:?}");
    assert_eq!(arrow.size.width, px(ARROW));
    assert!(camera.right() <= arrow.left() && arrow.right() <= places[2].right());
}

#[gpui::test]
fn the_arrow_opens_the_cameras_menu_over_the_box_and_closes_it(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (mut call, _offered) = with_a_camera(&mut o);
    click(&mut o, ARROW_BESIDE);
    assert_eq!(menus(&mut o), 1, "the bar's own stays closed");
    let line = at(&mut o, "slider: Blur strength");
    assert!(line.bottom() < at(&mut o, ARROW_BESIDE).top());
    assert!(!call.catch_up(), "it turns nothing on");
    click(&mut o, ARROW_BESIDE);
    assert_eq!(menus(&mut o), 0);
}

#[gpui::test]
fn a_right_click_on_the_camera_opens_the_same(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (mut call, _offered) = with_a_camera(&mut o);
    right_click(&mut o, "voice-bar-camera");
    assert_eq!(menus(&mut o), 1);
    assert_eq!(ticked(&mut o, "Blur"), Some(true));
    assert!(!call.catch_up(), "it isn't pressed");
}

#[gpui::test]
fn by_keyboard_the_blur_is_set_from_the_arrow_and_the_keys_go_back_to_it(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (_call, _offered) = with_a_camera(&mut o);
    let client = o.shell(|s, _, _| s.client.clone());
    o.tab_to("Camera and blur");
    o.press("enter");
    o.press("end");
    o.press("up");
    o.press("right");
    let stronger = CameraEffect::Blur(BlurStrength::new(55));
    assert_eq!(client.camera_effect(), stronger);
    assert_eq!(menus(&mut o), 1, "still open");
    o.press("escape");
    assert_eq!(menus(&mut o), 0);
    assert_eq!(focused(&mut o), "Camera and blur");
    // The camera itself is before it, with the same menu.
    o.press("shift-tab");
    assert_eq!(focused(&mut o), "Camera");
    o.press("shift-f10");
    assert_eq!(menus(&mut o), 1);
    o.press("escape");
    assert_eq!(focused(&mut o), "Camera");
}

#[gpui::test]
fn away_from_the_call_its_there_too_and_goes_with_the_sidebar(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::On);
    let (_call, _offered) = with_a_camera(&mut o);
    o.shell(|s, window, cx| s.toggle_settings(window, cx));
    o.cx.run_until_parked();
    click(&mut o, ARROW_BESIDE);
    assert_eq!(menus(&mut o), 1, "under the settings' list");
    // In a small window the call is in the rail, where a right-click opens it.
    o.cx.simulate_resize(size(px(700.0), px(700.0)));
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds(ARROW_BESIDE).is_none());
    o.press("escape");
    right_click(&mut o, "voice-bar-camera");
    assert_eq!(menus(&mut o), 1);
}

#[gpui::test]
fn hiding_the_sidebar_closes_the_menu(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (_call, _offered) = with_a_camera(&mut o);
    click(&mut o, ARROW_BESIDE);
    o.shell(|s, window, cx| s.toggle_sidebar(window, cx));
    o.cx.run_until_parked();
    assert_eq!(menus(&mut o), 0);
}
