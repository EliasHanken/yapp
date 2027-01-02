//! The call's menu and the call's keys, in the shell.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{Action as _, Modifiers, MouseButton, TestAppContext};
use yapp_client_core::NoiseSuppression;
#[cfg(unix)]
use yapp_client_core::call::YourTerminal;
use yapp_client_core::call::{
    AudioDevice, AudioDeviceId, AudioDeviceLists, BlurStrength, BuiltinBackground, CallState,
    CameraEffect, DeviceConnection, PlaysOn, PretendCall, ShareStarted, ShareTarget, YourCamera,
};

use crate::a11y_tree::tree;
use crate::call_controls::ToggleShare;
use crate::call_controls::shell_tests::{focused, in_call, to_the_bar};
#[cfg(unix)]
use crate::call_controls::shell_tests::{seated, terminal_is};
use crate::camera::{self, testing::Offered};
use crate::camera_view::shell_tests::OneCamera;
use crate::keys::{CAMERA, Key, SHARE, STOP_EVERYTHING};
use crate::paged::SaveChanges;
use crate::palette::Command;
use crate::running::RunPage;
use crate::shell::{ModalKind, Shell};
use crate::shell_fixture::Opened;

/// A headset beside what the computer has itself.
pub(crate) fn with_devices(o: &mut Opened<'_>) {
    let device = |id: &str, name: &str, is_default| AudioDevice {
        id: AudioDeviceId::new(id),
        name: name.into(),
        is_default,
        connection: DeviceConnection::Other,
        plays_on: PlaysOn::NotKnown,
    };
    let lists = AudioDeviceLists {
        inputs: vec![device("1", "Built-in", true), device("2", "Headset", false)],
        outputs: vec![device("3", "Speakers", true), device("4", "Headset", false)],
    };
    o.shell(move |s, _, cx| {
        s.client.pretend_audio_devices(lists);
        cx.notify();
    });
}

/// A camera that's made up: none of this computer's is looked for or opened.
pub(crate) fn with_a_camera(o: &mut Opened<'_>) -> (PretendCall, Offered) {
    let offered = camera::testing::offered();
    let call = o.shell(|s, _, cx| {
        cx.notify();
        s.client.pretend_engine(Arc::new(OneCamera::that_shares()))
    });
    (call, offered)
}

/// Press `key` as this keyboard has it.
fn press(o: &mut Opened<'_>, key: Key) {
    let keys = o.cx.update(|_, cx| key.here(cx));
    o.cx.simulate_keystrokes(&keys);
    o.cx.run_until_parked();
}

/// Whether the choice `name` is there, and ticked or switched on.
pub(crate) fn ticked(o: &mut Opened<'_>, name: &str) -> Option<bool> {
    let tree = tree(o.cx);
    let of = |role| tree.with_role(role).into_iter();
    let mut rows = of("MenuItemRadio").chain(of("MenuItemCheckBox"));
    rows.find(|row| row.label.as_deref() == Some(name))
        .map(|row| row.toggled.as_deref() == Some("True"))
}

#[gpui::test]
fn down_on_the_microphone_opens_its_choices_and_escape_goes_back(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    with_devices(&mut o);
    to_the_bar(&mut o);
    assert_eq!(focused(&mut o), "Mute");
    o.cx.simulate_keystrokes("down");
    assert!(tree(o.cx).has("Menu", "Microphone"));
    assert_eq!(ticked(&mut o, "System default (Built-in)"), Some(true));
    assert_eq!(ticked(&mut o, "Headset"), Some(false));
    // The headset: ticked, and the menu stays.
    o.cx.simulate_keystrokes("down down down enter");
    assert!(o.until(|s| s.client.audio_devices().input.chosen.is_some()));
    o.cx.run_until_parked();
    assert_eq!(ticked(&mut o, "Headset"), Some(true));
    o.cx.simulate_keystrokes("escape");
    assert!(!tree(o.cx).has("Menu", "Microphone"));
    assert_eq!(focused(&mut o), "Mute");
}

#[gpui::test]
fn a_right_click_opens_the_choices_of_the_button_under_it(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    with_devices(&mut o);
    let bar = o.cx.debug_bounds("call-dock").expect("the dock");
    // The microphone is the first in it.
    let at = bar.origin + gpui::point(gpui::px(15.0), gpui::px(15.0));
    o.cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    o.cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    assert!(tree(o.cx).has("Menu", "Microphone"));
    let client = o.shell(|s, _, _| s.client.clone());
    assert!(!client.voice_choice().self_mute, "it isn't pressed");
}

#[gpui::test]
fn the_arrows_go_into_the_choices_in_more_and_back(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    with_devices(&mut o);
    to_the_bar(&mut o);
    o.cx.simulate_keystrokes("end");
    assert_eq!(focused(&mut o), "More");
    o.press("enter");
    assert!(tree(o.cx).has("Menu", "More"));
    // A sound alone to share, Microphone, then Sound.
    o.cx.simulate_keystrokes("down down down right");
    assert!(tree(o.cx).has("Menu", "Sound"));
    assert_eq!(ticked(&mut o, "System default (Speakers)"), Some(true));
    o.cx.simulate_keystrokes("left");
    assert!(!tree(o.cx).has("Menu", "Sound"));
    assert!(tree(o.cx).has("Menu", "More"));
    o.cx.simulate_keystrokes("escape");
    assert_eq!(focused(&mut o), "More");
}

#[gpui::test]
fn noise_goes_back_to_how_much_you_had(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    with_devices(&mut o);
    let client = o.shell(|s, _, _| s.client.clone());
    client.set_noise_suppression(NoiseSuppression::Standard);
    to_the_bar(&mut o);
    // Up from nothing goes to the last: Voice settings, then the noise.
    o.cx.simulate_keystrokes("down end up enter");
    assert_eq!(client.noise_suppression(), NoiseSuppression::Off);
    o.cx.run_until_parked();
    assert_eq!(ticked(&mut o, "Remove background noise"), Some(false));
    o.cx.simulate_keystrokes("enter");
    assert_eq!(client.noise_suppression(), NoiseSuppression::Standard);
}

#[gpui::test]
fn the_camera_has_its_effects_and_picking_one_turns_nothing_on(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (mut call, _offered) = with_a_camera(&mut o);
    let client = o.shell(|s, _, _| s.client.clone());
    to_the_bar(&mut o);
    o.cx.simulate_keystrokes("right right");
    assert_eq!(focused(&mut o), "Camera");
    o.cx.simulate_keystrokes("down");
    assert!(tree(o.cx).has("Menu", "Camera"));
    assert_eq!(ticked(&mut o, "Blur"), Some(true), "as at first");
    // The camera's window, how strong the blur is, Blur, then No effect.
    o.cx.simulate_keystrokes("end up up up enter");
    assert_eq!(client.camera_effect(), CameraEffect::None);
    o.cx.run_until_parked();
    assert_eq!(ticked(&mut o, "No effect"), Some(true));
    assert!(!call.catch_up(), "still off");
    assert_eq!(client.camera(), YourCamera::Off);
}

#[gpui::test]
fn how_strong_the_blur_is_is_set_under_it_while_its_on(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (_call, _offered) = with_a_camera(&mut o);
    let client = o.shell(|s, _, _| s.client.clone());
    client.set_camera_effect(CameraEffect::None);
    let blur = |at| CameraEffect::Blur(BlurStrength::new(at));
    let slider = |o: &mut Opened<'_>| {
        let tree = tree(o.cx);
        let mut there = tree.with_role("Slider").into_iter();
        there
            .find(|n| n.label.as_deref() == Some("Blur strength"))
            .and_then(|n| n.value.clone())
    };
    to_the_bar(&mut o);
    o.cx.simulate_keystrokes("right right down");
    assert_eq!(slider(&mut o), None, "nothing is blurred");
    // The camera's window, then Blur: as strong as at first.
    o.press("end");
    o.press("up");
    o.press("enter");
    assert_eq!(client.camera_effect(), blur(50));
    assert_eq!(slider(&mut o).as_deref(), Some("50 %"), "still open");
    for (key, at) in [("down", 50), ("right", 55), ("home", 15), ("left", 15)] {
        o.press(key);
        assert_eq!(client.camera_effect(), blur(at), "{key}");
    }
    assert_eq!(slider(&mut o).as_deref(), Some("15 %"));
    // Off and on again: as strong as you had it.
    o.press("up");
    o.press("up");
    o.press("enter");
    assert_eq!(client.camera_effect(), CameraEffect::None);
    assert_eq!(slider(&mut o), None);
    o.press("down");
    o.press("enter");
    assert_eq!(client.camera_effect(), blur(15));
}

#[gpui::test]
fn a_background_you_have_is_among_the_effects_without_a_strength(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (_call, _offered) = with_a_camera(&mut o);
    let client = o.shell(|s, _, _| s.client.clone());
    client.set_camera_effect(CameraEffect::Background(BuiltinBackground::Dusk));
    to_the_bar(&mut o);
    o.cx.simulate_keystrokes("right right down");
    assert_eq!(ticked(&mut o, "Your background"), Some(true));
    assert_eq!(ticked(&mut o, "Blur"), Some(false));
    assert!(tree(o.cx).with_role("Slider").is_empty());
}

#[gpui::test]
fn the_cameras_key_shows_you_to_yourself_first(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (mut call, _offered) = with_a_camera(&mut o);
    press(&mut o, CAMERA);
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Camera)));
    assert!(!call.catch_up(), "not on from a key alone");
    press(&mut o, CAMERA);
    assert!(!o.shell(|s, _, _| s.has_modal()), "again closes it");
}

#[gpui::test]
fn the_cameras_key_turns_it_off(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::On);
    let (mut call, _offered) = with_a_camera(&mut o);
    press(&mut o, CAMERA);
    let off = o.until(|s| {
        call.catch_up();
        s.client.camera() != YourCamera::On
    });
    assert!(off && !o.shell(|s, _, _| s.has_modal()));
}

#[gpui::test]
fn the_shares_key_asks_what_to_share_and_stops_it(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (mut call, _offered) = with_a_camera(&mut o);
    press(&mut o, SHARE);
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::SharePicker)));
    o.cx.simulate_keystrokes("escape");
    let client = o.shell(|s, _, _| s.client.clone());
    client.pretend_sharing(ShareTarget::Screen(1), ShareStarted::default());
    press(&mut o, SHARE);
    let stopped = o.until(|s| {
        call.catch_up();
        s.client.screen_share().target().is_none()
    });
    assert!(stopped && !o.shell(|s, _, _| s.has_modal()));
}

/// A list that's a moment old says "Stop sharing" when the share has just ended.
#[gpui::test]
fn stop_sharing_never_starts_a_share(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (_call, _offered) = with_a_camera(&mut o);
    o.shell(|s, window, cx| s.run_command(Command::StopSharing, window, cx));
    assert!(!o.shell(|s, _, _| s.has_modal()));
}

#[gpui::test]
fn before_the_call_is_connected_the_keys_say_what_they_wait_for(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (mut call, _offered) = with_a_camera(&mut o);
    o.shell(|s, _, cx| {
        s.client.pretend_call_state(CallState::Connecting);
        cx.notify();
    });
    for key in [CAMERA, SHARE] {
        press(&mut o, key);
        assert!(!o.shell(|s, _, _| s.has_modal()), "{}", key.does);
        let said = tree(o.cx);
        let mut said = said.with_role("Status").into_iter();
        let waits = |label: &str| label.contains("once the call is connected");
        assert!(
            said.any(|n| n.label.as_deref().is_some_and(waits)),
            "{}",
            key.does
        );
    }
    assert!(!call.catch_up());
}

/// ⌘S saves in Settings and ⇧⌘S shares: neither does the other's.
#[gpui::test]
fn the_save_key_and_the_share_key_stay_apart_in_settings(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    o.shell(|s, window, cx| s.toggle_settings(window, cx));
    save_and_share_stay_apart(&mut o, ModalKind::Settings);
}

/// The same where a workspace is run, which saves with ⌘S too.
#[gpui::test]
fn the_save_key_and_the_share_key_stay_apart_where_a_workspace_is_run(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    o.shell(|s, window, cx| {
        s.open_run(0, RunPage::Roles, window, cx);
    });
    save_and_share_stay_apart(&mut o, ModalKind::Run);
}

fn save_and_share_stay_apart(o: &mut Opened<'_>, open: ModalKind) {
    let (_call, _offered) = with_a_camera(o);
    assert!(o.shell(|s, _, _| s.modal_is(open)));
    let ran = Rc::new(RefCell::new(Vec::new()));
    let heard = ran.clone();
    let _listening = o.cx.update(|_, cx| {
        cx.observe_keystrokes(move |key, _, _| {
            let action = key.action.as_ref();
            heard.borrow_mut().push(action.map(|action| action.name()));
        })
    });
    let save = crate::keys::all().find(|key| key.does == "Save your changes, in Settings");
    press(o, *save.expect("a key that saves"));
    press(o, SHARE);
    let names = [SaveChanges.name(), ToggleShare.name()];
    assert_eq!(*ran.borrow(), names.map(Some));
    // The picker is over the settings, and in no other dialog's place.
    let there = |s: &Shell| match open {
        ModalKind::Settings => s.settings_popup().is_some(),
        _ => s.modal_is(open),
    };
    assert!(o.shell(|s, _, _| there(s)));
}

#[gpui::test]
fn the_calls_keys_leave_an_open_dialog_alone(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (mut call, _offered) = with_a_camera(&mut o);
    o.shell(|s, window, cx| {
        s.open_run(0, RunPage::Roles, window, cx);
    });
    for key in [CAMERA, SHARE, STOP_EVERYTHING] {
        press(&mut o, key);
        assert!(
            o.shell(|s, _, _| s.modal_is(ModalKind::Run)),
            "{}",
            key.does
        );
    }
    assert!(!call.catch_up());
}

/// Your call goes on in the settings: what a key of the call asks first is asked over them.
#[gpui::test]
fn the_cameras_key_works_in_the_settings_and_leads_back_there(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let (_call, _offered) = with_a_camera(&mut o);
    o.shell(|s, window, cx| s.toggle_settings(window, cx));
    press(&mut o, CAMERA);
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Camera)));
    o.press("escape");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Settings)));
}

#[cfg(unix)]
#[gpui::test]
fn stop_everything_stops_what_you_send_and_nothing_else(cx: &mut TestAppContext) {
    for muted in [false, true] {
        let mut o = in_call(cx, YourCamera::On);
        let (mut call, _offered) = with_a_camera(&mut o);
        let client = o.shell(|s, _, _| s.client.clone());
        let mut answers = client.pretend_answers();
        seated(&mut o, muted, false);
        terminal_is(&mut o, YourTerminal::On { watchers: vec![] });
        let (choice, room) = (client.voice_choice(), client.my_voice_channel());
        press(&mut o, STOP_EVERYTHING);
        let off = o.until(|s| {
            call.catch_up();
            s.client.camera() != YourCamera::On
        });
        assert!(off, "the camera is off");
        assert_eq!(
            answers.next_answer(),
            Some(false),
            "the terminal is told to stop"
        );
        assert_eq!(client.voice_choice(), choice, "heard as before");
        assert_eq!(client.my_voice_channel(), room, "still in the call");
    }
}

#[cfg(unix)]
#[gpui::test]
fn one_row_stops_them_all_once_there_are_two(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::On);
    with_devices(&mut o);
    let offered = |o: &mut Opened<'_>| {
        to_the_bar(o);
        o.cx.simulate_keystrokes("end");
        o.press("enter");
        let there = tree(o.cx).has("MenuItem", "Stop everything you're sending");
        o.cx.simulate_keystrokes("escape");
        there
    };
    assert!(!offered(&mut o), "the camera's own button does");
    terminal_is(&mut o, YourTerminal::On { watchers: vec![] });
    assert!(offered(&mut o));
}
