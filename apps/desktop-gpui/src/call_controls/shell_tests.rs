//! The call's controls in the shell: what each says while it's on, and what a press does.

use std::sync::Arc;

use gpui::{TestAppContext, px, size};
use yapp_client_core::call::YourCamera;
#[cfg(unix)]
use yapp_client_core::call::YourTerminal;
use yapp_client_core::{HeldBack, VoiceChoice};
use yapp_domain::{ChannelMedium, ChannelUse, Role};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::voice_host::HeldBackBy;

use crate::a11y_tree::{A11yTree, tree};
use crate::camera::CameraAction;
use crate::camera_view::shell_tests::OneCamera;
use crate::shell_fixture::{Opened, not_for_you, open, workspace};

/// You alone in the open lounge's call, your camera being `camera`.
fn in_call(cx: &mut TestAppContext, camera: YourCamera) -> Opened<'_> {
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
fn seated(o: &mut Opened<'_>, mute: bool, deaf: bool) {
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

#[cfg(unix)]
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
    o.tab_to("Share a terminal");
    o.press("enter");
    assert_eq!(answers.next_answer(), Some(false));
}
