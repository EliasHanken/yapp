//! The call box's buttons, and the way from them to their quick settings.

use gpui::{Bounds, Modifiers, MouseButton, Pixels, TestAppContext, px, size};
use yapp_client_core::call::{BlurStrength, CameraEffect, YourCamera};

use crate::a11y_tree::tree;
use crate::call_controls::shell_tests::{focused, in_call};
use crate::call_menu::shell_tests::{ticked, with_a_camera};
use crate::shell_fixture::Opened;
use crate::theme::Theme;

fn at(o: &mut Opened<'_>, what: &'static str) -> Bounds<Pixels> {
    o.cx.debug_bounds(what)
        .unwrap_or_else(|| panic!("{what} isn't drawn"))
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

const MICROPHONE: &str = "voice-bar-0";
const HEADPHONES: &str = "voice-bar-1";
const CAMERA: &str = "voice-bar-camera";
const SHARE: &str = "voice-bar-share";

#[gpui::test]
fn the_four_buttons_are_equally_wide(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (_call, _offered) = with_a_camera(&mut o);
    let row = at(&mut o, "voice-bar-buttons");
    let places = [MICROPHONE, HEADPHONES, CAMERA, SHARE].map(|button| at(&mut o, button));
    for place in places {
        let off = (place.size.width - places[0].size.width).abs();
        assert!(off <= px(0.5), "{places:?}");
        assert_eq!(place.top(), places[0].top());
        assert!(place.left() >= row.left() && place.right() <= row.right());
    }
}

#[gpui::test]
fn a_right_click_opens_the_cameras_settings_right_over_the_box(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (mut call, _offered) = with_a_camera(&mut o);
    right_click(&mut o, CAMERA);
    assert_eq!(menus(&mut o), 1, "the bar's own stays closed");
    assert_eq!(ticked(&mut o, "Blur"), Some(true));
    let (panel, shown) = (at(&mut o, "call-quick"), at(&mut o, "foot"));
    let top = shown.top() + Theme::space(2);
    assert!(panel.bottom() <= top && panel.bottom() > top - px(8.0));
    assert!(!call.catch_up(), "it isn't pressed");
}

#[gpui::test]
fn by_keyboard_the_blur_is_set_from_the_camera_and_the_keys_go_back_to_it(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (_call, _offered) = with_a_camera(&mut o);
    let client = o.shell(|s, _, _| s.client.clone());
    o.tab_to("Camera");
    o.press("shift-f10");
    o.press("end");
    o.press("up");
    o.press("right");
    let stronger = CameraEffect::Blur(BlurStrength::new(55));
    assert_eq!(client.camera_effect(), stronger);
    assert_eq!(menus(&mut o), 1, "still open");
    o.press("escape");
    assert_eq!(menus(&mut o), 0);
    assert_eq!(focused(&mut o), "Camera");
}

#[gpui::test]
fn in_the_settings_it_has_none_and_in_the_rail_its_beside_the_button(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::On);
    let (_call, _offered) = with_a_camera(&mut o);
    right_click(&mut o, CAMERA);
    assert_eq!(menus(&mut o), 1);
    o.shell(|s, window, cx| s.toggle_settings(window, cx));
    o.cx.run_until_parked();
    assert_eq!(menus(&mut o), 0, "the settings opened over it");
    right_click(&mut o, CAMERA);
    assert_eq!(
        menus(&mut o),
        0,
        "under the settings' list, which has them all"
    );
    // In a small window the call is in the rail.
    o.shell(|s, window, cx| s.toggle_settings(window, cx));
    o.cx.simulate_resize(size(px(700.0), px(700.0)));
    o.cx.run_until_parked();
    right_click(&mut o, "rail-call-camera");
    assert_eq!(menus(&mut o), 1);
    let (panel, button) = (at(&mut o, "call-quick"), at(&mut o, "rail-call-camera"));
    assert!(panel.left() >= button.right() && panel.bottom() <= button.bottom());
}

#[gpui::test]
fn hiding_the_sidebar_closes_the_menu(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (_call, _offered) = with_a_camera(&mut o);
    right_click(&mut o, CAMERA);
    o.shell(|s, window, cx| s.toggle_sidebar(window, cx));
    o.cx.run_until_parked();
    assert_eq!(menus(&mut o), 0);
}
