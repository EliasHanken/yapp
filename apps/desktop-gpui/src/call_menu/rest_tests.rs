//! The quick settings of your call's buttons, opened by the pointer: when they come and go,
//! and what's in them. Time is made up.

use std::time::Duration;

use gpui::{Bounds, Modifiers, MouseButton, Pixels, Point, TestAppContext, point, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::KnownSounds;
use yapp_client_core::call::{
    AudioDeviceLists, BlurStrength, CallState, CameraEffect, Picture, ShareFrame, ShareStarted,
    ShareTarget, Speaker, YourCamera,
};
use yapp_domain::UserId;

use super::shell_tests::{ticked, with_a_camera, with_devices};
use crate::a11y_tree::tree;
use crate::call_controls::shell_tests::{focused, in_call, in_call_beside, seated};
use crate::shell::ModalKind;
use crate::shell_fixture::Opened;
use crate::theme::Theme;
use crate::watch_and_talk::tests::seat;

const MICROPHONE: &str = "voice-bar-0";
const HEADPHONES: &str = "voice-bar-1";
const CAMERA: &str = "voice-bar-camera";
const SHARE: &str = "voice-bar-share";
const PANEL: &str = "call-quick";

/// In a call with devices, a camera and what to share, all made up.
fn ready<'a>(cx: &'a mut TestAppContext, camera: YourCamera) -> (Opened<'a>, impl Sized) {
    let mut o = in_call(cx, camera);
    with_devices(&mut o);
    let made_up = with_a_camera(&mut o);
    o.cx.run_until_parked();
    (o, made_up)
}

fn at(o: &mut Opened<'_>, what: &'static str) -> Bounds<Pixels> {
    o.cx.debug_bounds(what)
        .unwrap_or_else(|| panic!("{what} isn't drawn"))
}

fn go(o: &mut Opened<'_>, to: Point<Pixels>) {
    o.cx.simulate_mouse_move(to, None, Modifiers::none());
    o.cx.run_until_parked();
}

fn go_on(o: &mut Opened<'_>, what: &'static str) {
    let to = at(o, what).center();
    go(o, to);
}

fn wait(o: &mut Opened<'_>, ms: u64) {
    o.cx.executor().advance_clock(Duration::from_millis(ms));
    o.cx.run_until_parked();
}

/// The name of the panel that's open.
fn open(o: &mut Opened<'_>) -> Option<String> {
    let tree = tree(o.cx);
    let menus = tree.with_role("Menu");
    assert!(menus.len() < 2, "one at a time");
    menus.first().and_then(|menu| menu.label.clone())
}

fn rest_on(o: &mut Opened<'_>, what: &'static str) {
    go_on(o, what);
    wait(o, 400);
}

const NOWHERE: Point<Pixels> = point(px(700.0), px(300.0));

#[gpui::test]
fn it_opens_after_a_rest_and_never_takes_the_keys(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    o.tab_to("Mute");
    go_on(&mut o, MICROPHONE);
    wait(&mut o, 340);
    assert_eq!(open(&mut o), None, "passing over it");
    wait(&mut o, 20);
    assert_eq!(open(&mut o).as_deref(), Some("Microphone"));
    assert_eq!(focused(&mut o), "Mute");
    assert!(
        o.cx.debug_bounds("menu title: Mute").is_some(),
        "in the tooltip's place"
    );
    wait(&mut o, 2000);
    assert!(o.cx.debug_bounds("tooltip").is_none());
    let (panel, row) = (at(&mut o, PANEL), at(&mut o, "voice-bar-buttons"));
    assert!(panel.bottom() <= row.top());
}

#[gpui::test]
fn a_microphone_that_nobody_hears_has_its_panel_too(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    let none = AudioDeviceLists::default();
    o.shell(|s, _, cx| s.toggle_microphone(cx));
    o.cx.run_until_parked();
    // Muted, then also with no sound in the call, then also with nothing plugged in.
    for (case, state, lists) in [
        ("muted", CallState::Connected, None),
        ("no voice service", CallState::Unavailable, None),
        ("no microphone", CallState::NoDevices, Some(none)),
    ] {
        o.shell(move |s, _, cx| {
            s.client.pretend_call_state(state);
            if let Some(lists) = lists {
                s.client.pretend_audio_devices(lists);
            }
            cx.notify();
        });
        for (button, name) in [(MICROPHONE, "Microphone"), (HEADPHONES, "Sound")] {
            go(&mut o, NOWHERE);
            wait(&mut o, 300);
            rest_on(&mut o, button);
            assert_eq!(open(&mut o).as_deref(), Some(name), "{case}");
            let rows = tree(o.cx);
            let rows: Vec<_> = (rows.with_role("MenuItem").iter())
                .filter_map(|row| row.label.clone())
                .collect();
            assert!(
                rows.iter().any(|row| row == "Voice settings…"),
                "{case}: {rows:?}"
            );
        }
    }
}

#[gpui::test]
fn passing_over_a_button_opens_nothing(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    for button in [MICROPHONE, HEADPHONES, CAMERA, SHARE] {
        go_on(&mut o, button);
        wait(&mut o, 200);
    }
    go(&mut o, NOWHERE);
    wait(&mut o, 1000);
    assert_eq!(open(&mut o), None);
}

#[gpui::test]
fn the_next_buttons_opens_at_once_while_one_is_open(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    rest_on(&mut o, MICROPHONE);
    let place = at(&mut o, PANEL);
    for (button, name) in [
        (HEADPHONES, "Sound"),
        (CAMERA, "Camera"),
        (SHARE, "Share your screen"),
    ] {
        go_on(&mut o, button);
        assert_eq!(open(&mut o).as_deref(), Some(name));
        let now = at(&mut o, PANEL);
        assert_eq!((now.left(), now.bottom()), (place.left(), place.bottom()));
    }
}

#[gpui::test]
fn it_stays_on_the_way_into_it_and_goes_once_you_left_both(cx: &mut TestAppContext) {
    for (button, name) in [(CAMERA, "the box"), ("stage-camera", "the bar")] {
        let (mut o, _made_up) = ready(cx, YourCamera::Off);
        rest_on(&mut o, button);
        assert_eq!(open(&mut o).as_deref(), Some("Camera"), "{name}");
        let (from, panel) = (at(&mut o, button).center(), at(&mut o, PANEL));
        // Slowly, from the button to the panel's lower edge.
        let mut y = from.y;
        while y > panel.bottom() - px(20.0) {
            go(&mut o, point(from.x, y));
            wait(&mut o, 250);
            assert_eq!(open(&mut o).as_deref(), Some("Camera"), "{name} at {y}");
            y -= px(1.0);
        }
        go(&mut o, NOWHERE);
        wait(&mut o, 150);
        assert!(open(&mut o).is_some(), "{name}: not at once");
        // Back in time.
        go(&mut o, panel.center());
        wait(&mut o, 1000);
        assert!(open(&mut o).is_some(), "{name}");
        go(&mut o, NOWHERE);
        wait(&mut o, 210);
        assert_eq!(open(&mut o), None, "{name}");
    }
}

#[gpui::test]
fn a_press_does_what_the_button_does_and_opens_nothing(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    let button = at(&mut o, SHARE).center();
    o.cx.simulate_click(button, Modifiers::none());
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::SharePicker)));
    o.press("escape");
    // The pointer is where it was, and moves a little.
    go(&mut o, button + point(px(1.0), px(0.0)));
    wait(&mut o, 2000);
    assert_eq!(open(&mut o), None);
    // Until it has been away, also under what the press opened.
    o.cx.simulate_click(button, Modifiers::none());
    o.cx.run_until_parked();
    go(&mut o, NOWHERE);
    o.press("escape");
    rest_on(&mut o, SHARE);
    assert!(open(&mut o).is_some());
    // Open, a press on the button closes it, and it's still a press.
    o.cx.simulate_click(button, Modifiers::none());
    o.cx.run_until_parked();
    assert_eq!(open(&mut o), None);
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::SharePicker)));
}

#[gpui::test]
fn nothing_opens_in_a_drag_over_another_menu_or_while_you_write(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    let button = at(&mut o, CAMERA).center();
    (o.cx).simulate_mouse_move(button, MouseButton::Left, Modifiers::none());
    wait(&mut o, 1000);
    assert_eq!(open(&mut o), None, "in a drag");
    go(&mut o, NOWHERE);

    // Another menu.
    let row = o.shell(|s, _, _| s.channel.expect("the lounge"));
    o.shell(move |s, window, cx| {
        let keys = s.channel_list.row_keys(row).cloned();
        window.focus(&keys.expect("its row"), cx);
    });
    o.press("shift-f10");
    let there = open(&mut o);
    assert!(there.is_some());
    rest_on(&mut o, CAMERA);
    assert_eq!(open(&mut o), there);
    o.press("escape");
    go(&mut o, NOWHERE);

    // Writing.
    o.shell(|s, _, cx| s.wrote_a_message(cx));
    rest_on(&mut o, CAMERA);
    assert_eq!(open(&mut o), None, "while you write");
    wait(&mut o, 700);
    go(&mut o, button + point(px(1.0), px(0.0)));
    wait(&mut o, 400);
    assert!(open(&mut o).is_some(), "you're done");
    o.shell(|s, _, cx| s.wrote_a_message(cx));
    o.cx.run_until_parked();
    assert_eq!(open(&mut o), None, "you write again");
}

#[gpui::test]
fn a_press_inside_pins_it_until_escape_or_a_press_outside(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    let client = o.shell(|s, _, _| s.client.clone());
    for by_keys in [true, false] {
        client.set_camera_effect(CameraEffect::None);
        go(&mut o, NOWHERE);
        o.tab_to("Mute");
        rest_on(&mut o, CAMERA);
        let blur = at(&mut o, "menu: Blur").center();
        o.cx.simulate_click(blur, Modifiers::none());
        o.cx.run_until_parked();
        let on = CameraEffect::Blur(BlurStrength::new(50));
        assert_eq!(client.camera_effect(), on, "the press counts");
        go(&mut o, NOWHERE);
        wait(&mut o, 2000);
        assert_eq!(open(&mut o).as_deref(), Some("Camera"), "it stays");
        match by_keys {
            true => o.press("escape"),
            false => {
                o.cx.simulate_click(NOWHERE, Modifiers::none());
                o.cx.run_until_parked();
            }
        }
        assert_eq!(open(&mut o), None);
        if by_keys {
            assert_eq!(focused(&mut o), "Mute", "the keys are back");
        }
    }
}

#[gpui::test]
fn a_right_click_opens_it_at_once_and_it_stays(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    let button = at(&mut o, HEADPHONES).center();
    let right_click = |o: &mut Opened<'_>| {
        (o.cx).simulate_mouse_down(button, MouseButton::Right, Modifiers::none());
        (o.cx).simulate_mouse_up(button, MouseButton::Right, Modifiers::none());
        o.cx.run_until_parked();
    };
    right_click(&mut o);
    assert_eq!(open(&mut o).as_deref(), Some("Sound"));
    go(&mut o, NOWHERE);
    wait(&mut o, 2000);
    assert_eq!(open(&mut o).as_deref(), Some("Sound"));
    // Another button's doesn't take its place.
    rest_on(&mut o, CAMERA);
    assert_eq!(open(&mut o).as_deref(), Some("Sound"));
    o.press("escape");
    assert_eq!(open(&mut o), None);
    // Over one the pointer opened, it pins that.
    go(&mut o, NOWHERE);
    rest_on(&mut o, HEADPHONES);
    right_click(&mut o);
    go(&mut o, NOWHERE);
    wait(&mut o, 2000);
    assert_eq!(open(&mut o).as_deref(), Some("Sound"));
}

#[gpui::test]
fn escape_puts_away_what_the_pointer_opened(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    rest_on(&mut o, MICROPHONE);
    o.press("escape");
    assert_eq!(open(&mut o), None);
}

#[gpui::test]
fn the_microphone_shows_how_loud_you_are_while_youre_heard(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    let speak = |o: &mut Opened<'_>, level: Option<f32>| {
        o.shell(move |s, _, cx| {
            let user = s.client.user_id();
            let you = level.map(|level| Speaker { user, level });
            s.client.pretend_speakers(you.into_iter().collect());
            s.on_event(Some(ClientEvent::SpeakingChanged), cx);
        });
        o.cx.run_until_parked();
    };
    rest_on(&mut o, MICROPHONE);
    assert!(o.cx.debug_bounds("how-loud-you-are").is_some());
    assert!(o.cx.debug_bounds("loud-0").is_none());
    speak(&mut o, Some(0.5));
    assert!(o.cx.debug_bounds("loud-10").is_some());
    assert!(o.cx.debug_bounds("loud-11").is_none());
    speak(&mut o, None);
    assert!(o.cx.debug_bounds("loud-0").is_none());
    assert_eq!(ticked(&mut o, "System default (Built-in)"), Some(true));
    assert!(ticked(&mut o, "Remove background noise").is_some());
    assert!(tree(o.cx).has("MenuItem", "Voice settings…"));
    seated(&mut o, true, false);
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds("menu title: Unmute").is_some());
    assert!(
        o.cx.debug_bounds("how-loud-you-are").is_none(),
        "nobody hears you"
    );
}

#[gpui::test]
fn the_share_has_how_to_start_one_and_then_what_to_do_with_it(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    rest_on(&mut o, SHARE);
    let start = "Share your screen…";
    assert!(tree(o.cx).has("MenuItem", start));
    let row = at(&mut o, "menu: Share your screen…").center();
    o.cx.simulate_click(row, Modifiers::none());
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::SharePicker)));
    o.press("escape");

    let client = o.shell(|s, _, _| s.client.clone());
    client.pretend_sharing(ShareTarget::Screen(1), ShareStarted::default());
    o.shell(|_, _, cx| cx.notify());
    go(&mut o, NOWHERE);
    rest_on(&mut o, SHARE);
    assert!(
        o.cx.debug_bounds("menu title: Stop sharing your screen")
            .is_some()
    );
    let tree = tree(o.cx);
    assert!(!tree.has("MenuItem", start));
    assert!(tree.has("MenuItem", "Stop sharing your screen"));
}

/// Where the frame around your call begins.
fn top_of_the_box(o: &mut Opened<'_>) -> Pixels {
    at(o, "foot").top() + Theme::space(2)
}

fn right_click(o: &mut Opened<'_>, what: &'static str) {
    let there = at(o, what).center();
    (o.cx).simulate_mouse_down(there, MouseButton::Right, Modifiers::none());
    (o.cx).simulate_mouse_up(there, MouseButton::Right, Modifiers::none());
    o.cx.run_until_parked();
}

const LEAVE: &str = "voice-leave";

/// Ada and Bo are in the call too. Ada shares a screen you watch, and you look at #general:
/// their faces and the picture are in the box.
fn with_faces_and_a_picture(o: &mut Opened<'_>) {
    let ada = UserId::new();
    // In the box, not in the corner (`call_in_view.rs`).
    o.shell(|s, _, _| s.client.set_keeps_call_in_view(false));
    o.shell(|s, _, cx| {
        let lounge = s.channel.expect("the lounge");
        let seats = s.client.voice_in(lounge).into_iter();
        let others = [seat(lounge, ada, true), seat(lounge, UserId::new(), false)];
        let seats = seats.chain(others).collect();
        s.client.pretend_in_call(lounge, seats, YourCamera::Off);
        s.client.watch_share(ada);
        s.select_channel(s.workspaces[0].channels[1].id, cx);
        cx.notify();
    });
    o.cx.run_until_parked();
    o.shell(|s, _, cx| {
        let frame = ShareFrame {
            width: 16,
            height: 9,
            picture: Picture::Bgra(std::sync::Arc::new(vec![128; 16 * 9 * 4])),
        };
        s.client.pretend_share_frame(ada, frame);
        s.share_frame_came(ada.into(), cx);
    });
    o.cx.run_until_parked();
    at(o, "call-faces");
    at(o, "live-call-picture");
}

#[gpui::test]
fn the_boxs_panel_covers_nothing_of_it_and_leave_is_pressed_past_it(cx: &mut TestAppContext) {
    for full in [false, true] {
        for button in [MICROPHONE, HEADPHONES, CAMERA, SHARE] {
            for pinned in [false, true] {
                let case = format!("{button}, pinned: {pinned}, full: {full}");
                let mut o = in_call_beside(cx, YourCamera::Off, &["general"]);
                with_devices(&mut o);
                let _made_up = with_a_camera(&mut o);
                if full {
                    with_faces_and_a_picture(&mut o);
                }
                match pinned {
                    true => right_click(&mut o, button),
                    false => rest_on(&mut o, button),
                }
                assert!(
                    at(&mut o, PANEL).bottom() <= top_of_the_box(&mut o),
                    "{case}"
                );
                let leave = at(&mut o, LEAVE).center();
                go(&mut o, leave);
                o.cx.simulate_click(leave, Modifiers::none());
                assert!(o.until(|s| s.client.voice_here().is_none()), "{case}");
                assert_eq!(open(&mut o), None, "{case}");
            }
        }
    }
}

#[gpui::test]
fn in_a_low_window_the_boxs_panel_is_beside_it(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    o.cx.simulate_resize(size(px(1200.0), px(380.0)));
    o.cx.run_until_parked();
    rest_on(&mut o, CAMERA);
    let (panel, call) = (at(&mut o, PANEL), at(&mut o, "foot"));
    assert!(
        panel.left() >= call.right() - Theme::space(2),
        "{panel:?} {call:?}"
    );
    assert!(panel.top() >= px(0.0) && panel.bottom() <= px(380.0));
}

#[gpui::test]
fn the_way_through_the_box_keeps_it_and_stopping_there_closes_it(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    rest_on(&mut o, SHARE);
    let (from, leave) = (at(&mut o, SHARE).center(), at(&mut o, LEAVE).center());
    // Up over Leave, at the pace of a hand.
    let steps = 8;
    for step in 1..=steps {
        go(&mut o, from + (leave - from) * (step as f32 / steps as f32));
        wait(&mut o, 40);
    }
    assert_eq!(
        open(&mut o).as_deref(),
        Some("Share your screen"),
        "on the way"
    );
    let panel = at(&mut o, PANEL);
    go(&mut o, point(leave.x, panel.bottom() - px(10.0)));
    wait(&mut o, 2000);
    assert!(open(&mut o).is_some(), "it got there");
    // The same, and it stops on Leave.
    go(&mut o, from);
    wait(&mut o, 20);
    for step in 1..=steps {
        go(&mut o, from + (leave - from) * (step as f32 / steps as f32));
        wait(&mut o, 40);
    }
    wait(&mut o, 450);
    assert_eq!(open(&mut o), None);
}

#[gpui::test]
fn crossing_the_next_buttons_corner_is_still_the_way_to_the_panel(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    // The stage takes its height once it's been drawn for a while.
    go(&mut o, NOWHERE);
    wait(&mut o, 2000);
    rest_on(&mut o, "stage-camera");
    let from = at(&mut o, "stage-camera").center();
    let next = at(&mut o, "stage-share");
    let corner = point(next.left() + px(3.0), next.top() + px(4.0));
    go(&mut o, corner);
    wait(&mut o, 40);
    assert_eq!(open(&mut o).as_deref(), Some("Camera"));
    let panel = at(&mut o, PANEL);
    go(&mut o, point(corner.x + px(9.0), panel.bottom() - px(9.0)));
    wait(&mut o, 2000);
    assert_eq!(open(&mut o).as_deref(), Some("Camera"));
    assert_eq!(at(&mut o, "stage-share"), next, "nothing moved");
    // Staying on the next one opens its own.
    go(&mut o, from);
    go(&mut o, corner);
    wait(&mut o, 450);
    assert_eq!(open(&mut o).as_deref(), Some("Share your screen"));
}

#[gpui::test]
fn a_step_aside_on_the_way_doesnt_open_the_next_at_once(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    go(&mut o, NOWHERE);
    wait(&mut o, 2000);
    for goes_on in [true, false] {
        rest_on(&mut o, "stage-camera");
        assert_eq!(open(&mut o).as_deref(), Some("Camera"));
        let next = at(&mut o, "stage-share");
        let corner = point(next.left() + px(3.0), next.top() + px(4.0));
        go(&mut o, corner);
        wait(&mut o, 20);
        let aside = corner + point(px(6.0), px(0.0));
        go(&mut o, aside);
        assert_eq!(open(&mut o).as_deref(), Some("Camera"), "one step");
        if goes_on {
            let panel = at(&mut o, PANEL);
            go(&mut o, point(aside.x, panel.bottom() - px(9.0)));
            wait(&mut o, 2000);
            assert_eq!(open(&mut o).as_deref(), Some("Camera"), "it went on");
            go(&mut o, NOWHERE);
            wait(&mut o, 1000);
        } else {
            wait(&mut o, 90);
            assert_eq!(open(&mut o).as_deref(), Some("Share your screen"));
        }
    }
}

/// The bar isn't on screen then: Escape has something else to close.
#[gpui::test]
fn a_picture_alone_in_the_window_closes_the_bars(cx: &mut TestAppContext) {
    let mut o = crate::watch_and_talk::tests::watching(cx, 1200.0);
    rest_on(&mut o, "stage-voice-0");
    assert_eq!(open(&mut o).as_deref(), Some("Microphone"));
    o.press("cmd-shift-f");
    assert!(o.shell(|s, _, _| s.picture_alone()));
    assert_eq!(o.shell(|s, _, _| s.call_bar.menu.open_for()), None);
    o.press("escape");
    assert!(!o.shell(|s, _, _| s.picture_alone()));
}

#[gpui::test]
fn the_panel_goes_with_the_call_and_doesnt_come_with_the_next(cx: &mut TestAppContext) {
    for case in ["about to open", "open", "pinned"] {
        let (mut o, _made_up) = ready(cx, YourCamera::Off);
        match case {
            "pinned" => right_click(&mut o, MICROPHONE),
            "open" => rest_on(&mut o, MICROPHONE),
            _ => {
                go_on(&mut o, MICROPHONE);
                wait(&mut o, 200);
            }
        }
        let seats = o.shell(|s, _, cx| {
            let lounge = s.channel.expect("the lounge");
            let seats = s.client.voice_in(lounge);
            s.client.pretend_left_call();
            s.on_event(Some(ClientEvent::VoiceChanged), cx);
            (lounge, seats)
        });
        wait(&mut o, 1000);
        let there = o.shell(|s, _, _| s.call_bar.menu.open_for());
        assert_eq!(there, None, "{case}");
        o.shell(move |s, _, cx| {
            let (lounge, seats) = seats;
            s.client.pretend_in_call(lounge, seats, YourCamera::Off);
            s.on_event(Some(ClientEvent::VoiceChanged), cx);
        });
        wait(&mut o, 1000);
        assert_eq!(open(&mut o), None, "{case}");
    }
}

#[gpui::test]
fn after_escape_it_stays_away_until_the_pointer_has_been(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    rest_on(&mut o, MICROPHONE);
    o.press("escape");
    let button = at(&mut o, MICROPHONE).center();
    go(&mut o, button + point(px(2.0), px(0.0)));
    wait(&mut o, 2000);
    assert_eq!(open(&mut o), None);
    go(&mut o, NOWHERE);
    rest_on(&mut o, MICROPHONE);
    assert!(open(&mut o).is_some());
}

#[gpui::test]
fn escape_closes_it_first_wherever_the_keys_are(cx: &mut TestAppContext) {
    let mut o = in_call_beside(cx, YourCamera::Off, &["general"]);
    // The messages' own Escape leaves the message box's things alone.
    o.shell(|s, window, cx| {
        s.select_channel(s.workspaces[0].channels[1].id, cx);
        window.focus(&s.list_focus, cx);
    });
    let on_the_messages =
        |o: &mut Opened<'_>| o.shell(|s, window, _| s.list_focus.is_focused(window));
    assert!(on_the_messages(&mut o));
    rest_on(&mut o, HEADPHONES);
    assert!(open(&mut o).is_some());
    o.press("escape");
    assert_eq!(open(&mut o), None);
    assert!(on_the_messages(&mut o));
}

#[gpui::test]
fn it_makes_way_for_what_a_shortcut_opens(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::Off);
    o.shell(|s, _, _| {
        let lounge = s.channel.expect("the lounge");
        s.client.pretend_server_has_soundboard(true);
        (s.client).pretend_call_sounds(s.workspaces[0].id, &[lounge], KnownSounds::Loading);
    });
    rest_on(&mut o, MICROPHONE);
    assert!(open(&mut o).is_some());
    o.shell(|s, window, cx| s.toggle_sounds(window, cx));
    o.cx.run_until_parked();
    assert_eq!(o.shell(|s, _, _| s.call_bar.menu.open_for()), None);
}

#[gpui::test]
fn every_place_says_it_has_settings_and_opens_them_with_down(cx: &mut TestAppContext) {
    let (mut o, _made_up) = ready(cx, YourCamera::On);
    let said = |o: &mut Opened<'_>| {
        let tree = tree(o.cx);
        let buttons = tree.with_role("Button").into_iter();
        let mutes = buttons.filter(|node| node.label.as_deref() == Some("Mute"));
        mutes.map(|node| node.expanded).collect::<Vec<_>>()
    };
    assert_eq!(said(&mut o), [Some(false); 2], "the box and the bar");
    o.tab_to("Mute");
    o.press("down");
    assert_eq!(open(&mut o).as_deref(), Some("Microphone"));
    assert_eq!(
        said(&mut o)
            .iter()
            .filter(|now| **now == Some(true))
            .count(),
        1
    );
    o.press("escape");
    assert_eq!(focused(&mut o), "Mute");
    // In the rail.
    o.shell(|s, window, cx| s.toggle_sidebar(window, cx));
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds("rail-call-0").is_some());
    assert_eq!(said(&mut o), [Some(false); 2], "the rail and the bar");
    o.tab_to("Mute");
    o.press("down");
    assert_eq!(open(&mut o).as_deref(), Some("Microphone"));
}
