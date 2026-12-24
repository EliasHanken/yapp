//! The call's controls in the shell: what each says while it's on, and what a press does.

use std::sync::Arc;

use gpui::{TestAppContext, px, size};
use yapp_client_core::call::{CallState, MicrophoneState, YourCamera, YourTerminal};
use yapp_client_core::{HeldBack, VoiceChoice};
use yapp_domain::{ChannelMedium, ChannelUse, Role};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::voice_host::HeldBackBy;

use super::{Gaps, gaps};
use crate::a11y_tree::{A11yTree, tree};
use crate::call_bar::Room;
use crate::call_menu::shell_tests::with_devices;
use crate::camera::CameraAction;
use crate::camera_view::shell_tests::OneCamera;
use crate::icons::Icon;
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, not_for_you, open, workspace};
use crate::ui::focus::RING_AROUND;

/// You alone in the open lounge's call, your camera being `camera`.
pub(crate) fn in_call(cx: &mut TestAppContext, camera: YourCamera) -> Opened<'_> {
    let mut home = workspace("Home", Role::Owner, &["lounge"]);
    home.channels[0].medium = ChannelMedium::Voice;
    let lounge = home.channels[0].id;
    let mut o = open(cx, vec![home], Vec::new());
    o.cx.simulate_resize(size(px(1200.0), px(900.0)));
    o.shell(move |s, _, cx| {
        let seat = VoiceStateDto {
            user_id: s.client.user_id(),
            channel_id: lounge,
            self_mute: false,
            self_deaf: false,
            sharing: None,
            camera: camera == YourCamera::On,
            muted_by_staff: false,
            terminal: None,
        };
        s.client.pretend_online();
        s.client.pretend_in_call(lounge, vec![seat], camera);
        s.select_channel(lounge, cx);
        cx.notify();
    });
    o
}

/// Your seat as the server has it: `mute`d, `deaf`ened.
pub(crate) fn seated(o: &mut Opened<'_>, mute: bool, deaf: bool) {
    o.shell(|s, _, cx| {
        let lounge = s.channel.expect("the lounge");
        let mut seats = s.client.voice_in(lounge);
        for seat in &mut seats {
            (seat.self_mute, seat.self_deaf) = (mute, deaf);
        }
        s.client.pretend_in_voice(lounge, seats);
        cx.notify();
    });
}

/// Whether the button `name` in the part called `part` is said to be on; `None` without one.
fn on(tree: &A11yTree, part: &str, name: &str) -> Option<bool> {
    fn find(tree: &A11yTree, node: &crate::a11y_tree::A11yNode, name: &str) -> Option<bool> {
        for child in tree.children_of(node) {
            if child.role == "Button" && child.label.as_deref() == Some(name) {
                return Some(child.toggled.as_deref() == Some("True"));
            }
            if let Some(found) = find(tree, child, name) {
                return Some(found);
            }
        }
        None
    }
    find(tree, tree.labelled(part), name)
}

const BAR: &str = "Call controls";
const VOICE_BAR: &str = "In voice: lounge";

#[gpui::test]
fn deafened_says_so_on_the_microphone_too(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    seated(&mut o, false, true);
    let tree = tree(o.cx);
    for part in [BAR, VOICE_BAR] {
        assert_eq!(on(&tree, part, "Deafen"), Some(true), "{part}");
        assert_eq!(
            on(&tree, part, "Mute"),
            Some(true),
            "{part}: nobody hears you"
        );
    }
}

#[gpui::test]
fn the_microphone_gives_both_back_while_deafened(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    seated(&mut o, false, true);
    o.shell(|s, _, cx| s.toggle_microphone(cx));
    let open = VoiceChoice {
        self_mute: false,
        self_deaf: false,
    };
    // Offline it can't be told; it's kept as what you asked for.
    assert!(o.until(move |s| s.client.voice_louder_not_told() == Some(open)));
}

#[gpui::test]
fn the_palette_offers_a_share_only_where_your_role_may(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let _call = o.shell(|s, _, _| {
        let engine = Arc::new(OneCamera::that_shares());
        s.client.pretend_engine(engine)
    });
    let offered = |o: &mut Opened<'_>| o.shell(|s, _, cx| s.here(&[], cx).may_share);
    assert!(offered(&mut o));
    o.shell(|s, _, _| {
        let (home, lounge) = (s.workspaces[0].id, s.channel.expect("the lounge"));
        (s.client).pretend_access(home, lounge, not_for_you(ChannelUse::Share));
    });
    assert!(!offered(&mut o));
}

/// Your microphone's hint, the same in the call's bar and the voice bar.
fn microphone_says(o: &mut Opened<'_>) -> String {
    let tree = tree(o.cx);
    let buttons = tree.with_role("Button").into_iter();
    let hints: Vec<_> = buttons
        .filter(|b| b.label.as_deref() == Some("Mute"))
        .map(|b| b.description.clone().unwrap_or_default())
        .collect();
    assert_eq!(hints.len(), 2, "the call's bar and the voice bar");
    assert_eq!(hints[0], hints[1]);
    hints[0].clone()
}

/// What takes your microphone away in a call, and what gives it back.
const GONE: [(CallState, MicrophoneState); 6] = [
    (CallState::Reconnecting, MicrophoneState::InTheCall),
    (CallState::Connected, MicrophoneState::GettingBack),
    (CallState::Connected, MicrophoneState::Lost),
    (CallState::Connected, MicrophoneState::NotAllowed),
    (CallState::NoDevices, MicrophoneState::InTheCall),
    (CallState::Unavailable, MicrophoneState::InTheCall),
];

/// `press` your microphone while it's gone, having been `mute`d and `deaf`ened; then it's back.
/// Whether you're muted then, and what you asked for that couldn't be told offline.
fn pressed_while_gone(
    cx: &mut TestAppContext,
    (call, microphone): (CallState, MicrophoneState),
    (mute, deaf): (bool, bool),
) -> (VoiceChoice, Option<VoiceChoice>) {
    let mut o = in_call(cx, YourCamera::Off);
    seated(&mut o, mute, deaf);
    o.shell(|s, _, cx| {
        s.client.pretend_call_state(call);
        s.client.pretend_microphone(microphone);
        s.toggle_microphone(cx);
    });
    o.run_jobs();
    o.shell(|s, _, _| {
        s.client.pretend_call_state(CallState::Connected);
        s.client.pretend_microphone(MicrophoneState::InTheCall);
        (s.client.voice_choice(), s.client.voice_louder_not_told())
    })
}

#[gpui::test]
fn muted_a_press_while_the_microphone_is_gone_leaves_you_muted(cx: &mut TestAppContext) {
    for gone in GONE {
        let (now, asked) = pressed_while_gone(cx, gone, (true, false));
        assert!(now.self_mute, "{gone:?}");
        assert_eq!(asked, None, "{gone:?}: nobody asked to be heard");
    }
}

#[gpui::test]
fn open_a_press_while_the_microphone_is_gone_mutes_you(cx: &mut TestAppContext) {
    for gone in GONE {
        let (now, asked) = pressed_while_gone(cx, gone, (false, false));
        assert!(now.self_mute && asked.is_none(), "{gone:?}");
    }
}

#[gpui::test]
fn deafened_a_press_while_the_microphone_is_gone_only_lets_you_hear(cx: &mut TestAppContext) {
    let only_hear = VoiceChoice {
        self_mute: true,
        self_deaf: false,
    };
    for gone in GONE {
        let (now, asked) = pressed_while_gone(cx, gone, (false, true));
        assert!(now.self_mute, "{gone:?}");
        assert_eq!(asked, Some(only_hear), "{gone:?}");
    }
}

#[gpui::test]
fn the_microphone_says_its_gone_and_whether_youre_muted_too(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    o.shell(|s, _, cx| {
        s.client.pretend_microphone(MicrophoneState::GettingBack);
        cx.notify();
    });
    let open = "Your microphone is coming back. Press to stay muted.";
    assert_eq!(microphone_says(&mut o), open);
    seated(&mut o, true, false);
    let muted = "You're muted. Your microphone is coming back.";
    assert_eq!(microphone_says(&mut o), muted);
    // A computer without one.
    o.shell(|s, _, cx| {
        s.client.pretend_call_state(CallState::NoDevices);
        cx.notify();
    });
    let none = "You're muted. Your microphone is unavailable.";
    assert_eq!(microphone_says(&mut o), none);
}

/// It's said in the voice bar, and the keyboard alone puts it away.
#[gpui::test]
fn a_line_that_keeps_you_silent_is_said_with_the_way_to_change_it(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let says = |o: &mut Opened<'_>| {
        o.shell(|_, _, cx| cx.notify());
        o.cx.run_until_parked();
        o.cx.debug_bounds("voice-line-hint").is_some()
    };
    assert!(!says(&mut o));
    o.shell(|s, _, _| s.client.pretend_line_keeps_you_silent());
    assert!(says(&mut o));
    let labels: Vec<_> = (tree(o.cx).nodes.iter())
        .filter_map(|n| n.label.clone())
        .collect();
    assert!(labels.contains(&"Change".to_owned()), "{labels:?}");
    let on = |o: &mut Opened<'_>| {
        let tree = tree(o.cx);
        let node = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
        node.and_then(|n| n.label.clone())
    };
    for _ in 0..80 {
        if on(&mut o).as_deref() == Some("Not now") {
            break;
        }
        o.press("tab");
    }
    assert_eq!(on(&mut o).as_deref(), Some("Not now"));
    o.press("enter");
    assert!(!says(&mut o));
    o.shell(|s, _, _| s.client.pretend_line_keeps_you_silent());
    assert!(!says(&mut o), "not again in this call");
}

/// "Change" opens the setting with the keys on its choice, and Escape closes it.
#[gpui::test]
fn the_way_to_change_the_line_has_the_keys_on_it(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    o.shell(|s, _, cx| {
        s.client.pretend_line_keeps_you_silent();
        cx.notify();
    });
    o.cx.run_until_parked();
    let on = |o: &mut Opened<'_>| {
        let tree = tree(o.cx);
        let node = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
        node.and_then(|n| n.label.clone())
    };
    for _ in 0..80 {
        if on(&mut o).as_deref() == Some("Change") {
            break;
        }
        o.press("tab");
    }
    o.press("enter");
    o.cx.run_until_parked();
    assert_eq!(on(&mut o).as_deref(), Some("Automatic"));
    o.press("escape");
    assert!(o.cx.debug_bounds("settings").is_none(), "closed");
}

/// The sidebar is narrow: beside its links, the hint ran to the bar's very edge.
#[gpui::test]
fn the_hint_about_your_line_keeps_the_bars_margin(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    for larger in [1.0, 1.5] {
        o.shell(|s, _, cx| {
            s.theme.size.caption *= larger;
            s.theme.size.small *= larger;
            s.client.pretend_line_keeps_you_silent();
            cx.notify();
        });
        o.cx.run_until_parked();
        let bar = o.cx.debug_bounds("voice-bar-words").expect("in a call");
        let words = o.cx.debug_bounds("voice-line-hint-words").expect("said");
        let within = bar.right() - px(8.0);
        assert!(words.right() <= within, "{larger}: {words:?} in {bar:?}");
        let change = o.cx.debug_bounds("voice-line-hint-links").expect("said");
        assert!(words.bottom() <= change.top() && change.right() <= within);
    }
}

#[gpui::test]
fn held_back_by_a_moderator_the_microphone_is_off_and_says_who(cx: &mut TestAppContext) {
    held_back_says(cx, HeldBackBy::Mute, "Muted by a moderator");
}

#[gpui::test]
fn where_only_some_roles_may_speak_the_microphone_is_off_and_says_so(cx: &mut TestAppContext) {
    held_back_says(
        cx,
        HeldBackBy::Limited,
        "Only listening here. Only some roles",
    );
}

/// Held back `by` that, both bars' microphones are off, and what they say starts with `why`.
fn held_back_says(cx: &mut TestAppContext, by: HeldBackBy, why: &str) {
    let mut o = in_call(cx, YourCamera::Off);
    assert_eq!(on(&tree(o.cx), BAR, "Mute"), Some(false));
    o.shell(|s, _, cx| {
        s.client.pretend_held_back(HeldBack { by, until: None });
        cx.notify();
    });
    let tree = tree(o.cx);
    let microphones = tree.with_role("Button").into_iter();
    let microphones: Vec<_> = microphones
        .filter(|n| n.label.as_deref() == Some("Mute"))
        .collect();
    assert_eq!(microphones.len(), 2, "the call's bar and the voice bar");
    for microphone in microphones {
        assert_eq!(microphone.toggled.as_deref(), Some("True"));
        let hint = microphone.description.as_deref().unwrap_or_default();
        assert!(hint.starts_with(why), "{hint}");
    }
}

#[gpui::test]
fn a_camera_only_others_may_turn_on_has_no_button_until_yours_is_on(cx: &mut TestAppContext) {
    // Asked of an app that offers a camera: a dev build draws no button for one that's off.
    let press = |o: &mut Opened<'_>| o.shell(|s, _, _| s.camera_action(true));
    for (camera, before, after) in [
        (YourCamera::Off, Some(CameraAction::TurnOn), None),
        // On its way out: it can always be turned off.
        (
            YourCamera::On,
            Some(CameraAction::TurnOff),
            Some(CameraAction::TurnOff),
        ),
    ] {
        let on_now = (camera == YourCamera::On).then_some(true);
        let mut o = in_call(cx, camera);
        let _call = o.shell(|s, _, _| s.client.pretend_engine(Arc::new(OneCamera::default())));
        assert_eq!(press(&mut o), before);
        o.shell(|s, _, cx| {
            let (home, lounge) = (s.workspaces[0].id, s.channel.expect("the lounge"));
            (s.client).pretend_access(home, lounge, not_for_you(ChannelUse::Camera));
            cx.notify();
        });
        assert_eq!(press(&mut o), after);
        for part in [BAR, VOICE_BAR] {
            assert_eq!(on(&tree(o.cx), part, "Camera"), on_now, "{part}");
        }
    }
}

#[gpui::test]
fn a_camera_that_is_on_says_so_in_both_bars(cx: &mut TestAppContext) {
    let o = in_call(cx, YourCamera::On);
    let tree = tree(o.cx);
    for part in [BAR, VOICE_BAR] {
        assert_eq!(on(&tree, part, "Camera"), Some(true), "{part}");
    }
}

#[gpui::test]
fn a_shared_terminal_keeps_its_button_and_a_press_stops_it(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let mut answers = o.shell(|s, _, cx| {
        let answers = s.client.pretend_answers();
        s.client
            .pretend_your_terminal(YourTerminal::On { watchers: vec![] });
        s.on_event(Some(yapp_client_core::ClientEvent::TerminalChanged), cx);
        cx.notify();
        answers
    });
    assert_eq!(on(&tree(o.cx), BAR, "Share a terminal"), Some(true));
    to_the_bar(&mut o);
    o.cx.simulate_keystrokes("home");
    o.press("enter");
    assert_eq!(answers.next_answer(), Some(false));
}

#[gpui::test]
fn your_own_tile_is_marked_while_your_microphone_is_gone(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let mut mark = |microphone| {
        o.shell(|s, _, _| {
            s.client.pretend_microphone(microphone);
            let seats = s.client.voice_in(s.channel.expect("the lounge"));
            s.mark_in_call(&seats[0])
        })
    };
    assert_eq!(mark(MicrophoneState::InTheCall), None);
    assert_eq!(mark(MicrophoneState::Lost), Some(Icon::Muted));
}

/// What the keys are on.
pub(crate) fn focused(o: &mut Opened<'_>) -> String {
    let tree = tree(o.cx);
    let mut on = (tree.nodes.iter()).filter(|n| Some(&n.key) == tree.focus.as_ref());
    on.next().and_then(|n| n.label.clone()).unwrap_or_default()
}

/// The keys on the bar's button that Tab goes to.
pub(crate) fn to_the_bar(o: &mut Opened<'_>) {
    o.tab_to("Leave");
    o.cx.simulate_keystrokes("shift-tab");
}

pub(crate) fn terminal_is(o: &mut Opened<'_>, state: YourTerminal) {
    o.shell(|s, _, cx| {
        s.client.pretend_your_terminal(state);
        s.on_event(Some(yapp_client_core::ClientEvent::TerminalChanged), cx);
        cx.notify();
    });
}

#[gpui::test]
fn the_bar_is_one_tab_stop_with_the_arrows_in_it(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::On);
    terminal_is(&mut o, YourTerminal::On { watchers: vec![] });
    to_the_bar(&mut o);
    // Where Tab goes first, though a terminal stands before it.
    assert_eq!(focused(&mut o), "Mute");
    for (key, on) in [
        ("right", "Deafen"),
        ("right", "Camera"),
        ("home", "Share a terminal"),
        ("left", "Share a terminal"),
        ("end", "More"),
    ] {
        o.cx.simulate_keystrokes(key);
        assert_eq!(focused(&mut o), on, "{key}");
    }
    // No arrow gets to Leave; Tab does, then to fold.
    o.cx.simulate_keystrokes("right");
    assert_eq!(focused(&mut o), "More");
    o.cx.simulate_keystrokes("tab");
    assert_eq!(focused(&mut o), "Leave");
    o.cx.simulate_keystrokes("right");
    assert_eq!(focused(&mut o), "Leave", "the arrows are the bar's");
    o.cx.simulate_keystrokes("tab");
    assert_eq!(focused(&mut o), "Fold the call away");
    o.cx.simulate_keystrokes("shift-tab shift-tab");
    assert_eq!(focused(&mut o), "More", "back where they were");
}

#[gpui::test]
fn a_terminal_that_starts_moves_nothing_and_stopping_it_lands_in_the_bar(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::On);
    with_devices(&mut o);
    for width in [1400.0, 900.0, 700.0, crate::NARROWEST_WINDOW] {
        o.cx.simulate_resize(size(px(width), px(800.0)));
        terminal_is(&mut o, YourTerminal::Off);
        let before = o.cx.debug_bounds("call-dock").expect("the dock");
        terminal_is(&mut o, YourTerminal::On { watchers: vec![] });
        let terminal = o.cx.debug_bounds("stage-terminal").expect("comes out");
        let after = o.cx.debug_bounds("call-dock").expect("the dock");
        // Its tile makes the stage over the bar higher; to the side nothing moves.
        assert_eq!(before.left(), after.left(), "at {width}");
        assert_eq!(before.size, after.size, "at {width}");
        assert!(terminal.right() <= after.left(), "at {width}");
    }
    to_the_bar(&mut o);
    o.cx.simulate_keystrokes("home");
    assert_eq!(focused(&mut o), "Share a terminal");
    terminal_is(&mut o, YourTerminal::Off);
    let on = focused(&mut o);
    assert!(["More", "Mute"].contains(&on.as_str()), "on {on:?}");
}

#[test]
fn the_ring_round_a_button_never_lies_over_the_next_one() {
    for room in [Room::Words, Room::Icons, Room::Narrow] {
        let Gaps { parts, close, .. } = gaps(room);
        assert!(parts >= RING_AROUND && close >= RING_AROUND, "{room:?}");
    }
}

/// While you join, nothing was lost yet: what you choose goes with the join.
#[gpui::test]
fn unmuting_while_you_join_still_counts(cx: &mut TestAppContext) {
    let joining = (CallState::Connecting, MicrophoneState::InTheCall);
    let (_, asked) = pressed_while_gone(cx, joining, (true, false));
    assert_eq!(asked, Some(VoiceChoice::default()));
}

#[gpui::test]
fn everything_at_once_fits_the_narrowest_window_and_folding_waits_in_more(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::On);
    o.cx.simulate_resize(size(px(crate::NARROWEST_WINDOW), px(600.0)));
    seated(&mut o, false, false);
    terminal_is(&mut o, YourTerminal::On { watchers: vec![] });
    let tree_now = tree(o.cx);
    assert_eq!(
        on(&tree_now, BAR, "Deafen"),
        None,
        "at rest it waits in More"
    );
    seated(&mut o, false, true);
    assert_eq!(on(&tree(o.cx), BAR, "Deafen"), Some(true), "never hidden");
    let bar = o.cx.debug_bounds("call-controls").expect("the bar");
    for what in ["stage-terminal", "call-dock", "stage-leave", "stage-more"] {
        let is =
            o.cx.debug_bounds(what)
                .unwrap_or_else(|| panic!("no {what}"));
        assert!(
            is.left() >= bar.left() && is.right() <= bar.right(),
            "{what}: {is:?} in {bar:?}"
        );
    }
    to_the_bar(&mut o);
    o.cx.simulate_keystrokes("end");
    assert_eq!(focused(&mut o), "More");
    o.press("enter");
    assert!(tree(o.cx).has("MenuItem", "Fold the call away"));
    o.cx.simulate_keystrokes("escape");
    assert!(!tree(o.cx).has("Menu", "More"));
    assert_eq!(focused(&mut o), "More", "back on the button");
}

#[gpui::test]
fn folded_the_bar_stays_beside_the_faces(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    o.tab_to("Fold the call away");
    o.press("enter");
    assert_eq!(focused(&mut o), "Show the call", "the keys stay on it");
    let tree_now = tree(o.cx);
    assert_eq!(on(&tree_now, BAR, "Mute"), Some(false));
    let (bar, fold) = (
        o.cx.debug_bounds("call-controls").expect("the bar"),
        o.cx.debug_bounds("stage-fold").expect("fold"),
    );
    assert_eq!(fold.right(), bar.right());
    o.press("enter");
    assert_eq!(focused(&mut o), "Fold the call away");
}

#[gpui::test]
fn the_row_stands_still_as_the_call_connects(cx: &mut TestAppContext) {
    let _camera = crate::camera::testing::offered();
    let mut o = in_call(cx, YourCamera::Off);
    let _call = o.shell(|s, _, cx| {
        cx.notify();
        let engine = Arc::new(OneCamera::that_shares());
        s.client.pretend_engine(engine)
    });
    let mut in_state = |state: CallState| {
        o.shell(|s, _, cx| {
            s.client.pretend_call_state(state);
            cx.notify();
        });
        ["call-dock", "stage-leave", "voice-bar-buttons"].map(|part| o.cx.debug_bounds(part))
    };
    let connected = in_state(CallState::Connected);
    assert!(connected.iter().all(Option::is_some));
    for state in [CallState::Connecting, CallState::Reconnecting] {
        assert_eq!(in_state(state), connected, "{state:?}");
    }
}

#[gpui::test]
fn a_share_before_the_call_is_connected_says_why_not_and_opens_nothing(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let _call = o.shell(|s, _, cx| {
        cx.notify();
        s.client.pretend_call_state(CallState::Connecting);
        let engine = Arc::new(OneCamera::that_shares());
        s.client.pretend_engine(engine)
    });
    to_the_bar(&mut o);
    // Before More.
    o.cx.simulate_keystrokes("end left");
    assert_eq!(focused(&mut o), "Share your screen", "the keys get to it");
    let tree_now = tree(o.cx);
    let why = "You can share your screen once the call is connected";
    let mut buttons = tree_now.with_role("Button").into_iter();
    assert!(buttons.any(|b| b.description.as_deref() == Some(why)));
    o.press("enter");
    assert!(!o.shell(|s, _, _| s.modal_is(ModalKind::SharePicker)));
    o.shell(|s, _, cx| {
        s.client.pretend_call_state(CallState::Connected);
        cx.notify();
    });
    assert_eq!(focused(&mut o), "Share your screen", "and stay on it");
    o.press("enter");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::SharePicker)));
}
